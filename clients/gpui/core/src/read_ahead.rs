//! A page's small range requests, answered from one bigger read. WebKit asks for a video or sound
//! opened under a custom scheme a few bytes at a time, one request after another, and each would
//! cross to wheeld on its own. A range smaller than [`BLOCK`] is asked for as a whole block
//! instead, and for video and sound the block answers the reads after it.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use wheel_proto::fetch::{PageRequest, Streamed};

/// What one read from wheeld asks for.
const BLOCK: u64 = 256 * 1024;
/// How long a block answers: a player reads through one in a second or two, and an address may come to name other bytes.
const FRESH: Duration = Duration::from_secs(10);
/// Blocks held at once, over every page.
const HELD: usize = 16;

struct Block {
    key: Key,
    start: u64,
    body: Vec<u8>,
    total: u64,
    headers: Vec<(String, String)>,
    read: Instant,
}

/// Everything that decides the bytes: the wheeld, the address and the headers but `Range`, cookies among them.
#[derive(PartialEq, Clone)]
struct Key {
    wheeld: String,
    target: String,
    headers: Vec<(String, String)>,
}

static BLOCKS: Mutex<Vec<Block>> = Mutex::new(Vec::new());

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// `bytes=a-b`, both ends given.
fn closed_range(value: &str) -> Option<(u64, u64)> {
    let (first, last) = value.strip_prefix("bytes=")?.split_once('-')?;
    let (first, last) = (first.parse().ok()?, last.parse().ok()?);
    (first <= last).then_some((first, last))
}

/// `bytes a-b/total`, every number given.
fn content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?, total.parse().ok()?))
}

/// Video or sound that its server lets be held.
fn holdable(headers: &[(String, String)]) -> bool {
    header(headers, "content-type").is_some_and(|t| t.starts_with("video/") || t.starts_with("audio/"))
        && !header(headers, "cache-control").is_some_and(|c| c.contains("no-store") || c.contains("no-cache"))
        && header(headers, "set-cookie").is_none()
}

/// The 206 for bytes `first..=last` out of a block starting at `start`.
fn answer(headers: &[(String, String)], start: u64, body: &[u8], total: u64, first: u64, last: u64, on: &mut impl FnMut(Streamed)) {
    let last = last.min(start + body.len() as u64 - 1);
    let mut out: Vec<(String, String)> = headers.iter().filter(|(n, _)| !n.eq_ignore_ascii_case("content-range") && !n.eq_ignore_ascii_case("content-length")).cloned().collect();
    out.push(("content-range".into(), format!("bytes {first}-{last}/{total}")));
    out.push(("content-length".into(), (last - first + 1).to_string()));
    on(Streamed::Head { status: 206, headers: out });
    on(Streamed::Chunk(body[(first - start) as usize..=(last - start) as usize].to_vec()));
}

/// The block's answer to `first..=last`, when a fresh one holds all of it.
fn held(key: &Key, first: u64, last: u64, on: &mut impl FnMut(Streamed)) -> bool {
    let mut blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    blocks.retain(|b| b.read.elapsed() < FRESH);
    let holds = |b: &&Block| {
        let end = b.start + b.body.len() as u64;
        b.key == *key && b.start <= first && first < end && last.min(b.total - 1) < end
    };
    let Some(b) = blocks.iter().find(holds) else { return false };
    answer(&b.headers, b.start, &b.body, b.total, first, last, on);
    true
}

/// `request` to the wheeld named `wheeld` through `send`, its reply handed to `on`: a small closed
/// range is answered from a block, anything else goes as it is.
pub fn send<E>(wheeld: &str, request: PageRequest, mut on: impl FnMut(Streamed), send: impl FnOnce(PageRequest, &mut dyn FnMut(Streamed)) -> Result<(), E>) -> Result<(), E> {
    let range = header(&request.headers, "range").and_then(closed_range).filter(|(a, b)| request.method == "GET" && b - a < BLOCK);
    let Some((first, last)) = range else { return send(request, &mut on) };
    let key = Key { wheeld: wheeld.to_owned(), target: request.target.clone(), headers: request.headers.iter().filter(|(n, _)| !n.eq_ignore_ascii_case("range")).cloned().collect() };
    if held(&key, first, last, &mut on) {
        return Ok(());
    }
    let mut wider = request;
    wider.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("range"));
    wider.headers.push(("Range".into(), format!("bytes={first}-{}", first + BLOCK - 1)));
    // Only a partial answer is gathered to be cut; a whole file or a refusal passes through as it comes.
    let mut part: Option<(Vec<(String, String)>, u64)> = None;
    let mut body = vec![];
    send(wider, &mut |streamed| match streamed {
        Streamed::Head { status: 206, headers } => match header(&headers, "content-range").and_then(content_range) {
            Some((start, _, total)) if start == first => part = Some((headers, total)),
            _ => on(Streamed::Head { status: 206, headers }),
        },
        Streamed::Chunk(chunk) if part.is_some() => body.extend_from_slice(&chunk),
        other => on(other),
    })?;
    // An empty body is a request stopped before its bytes came: nothing to answer.
    let Some((headers, total)) = part.filter(|_| !body.is_empty()) else { return Ok(()) };
    answer(&headers, first, &body, total, first, last, &mut on);
    // A block cut short by a stop would answer as though the file ended there.
    if holdable(&headers) && body.len() as u64 == BLOCK.min(total.saturating_sub(first)) {
        let mut blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
        if blocks.len() >= HELD {
            blocks.remove(0);
        }
        blocks.push(Block { key, start: first, body, total, headers, read: Instant::now() });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server holding `file`, counting what reaches it.
    fn ask(target: &str, kind: &str, file: &[u8], range: &str, asked: &mut u32) -> (u16, String, Vec<u8>) {
        let request = PageRequest { method: "GET".into(), target: target.into(), headers: vec![("Range".into(), range.into())], body: vec![] };
        let (mut status, mut got_range, mut got) = (0, String::new(), vec![]);
        send::<()>(
            "w",
            request,
            |s| match s {
                Streamed::Head { status: s, headers } => (status, got_range) = (s, header(&headers, "content-range").unwrap_or_default().to_owned()),
                Streamed::Chunk(c) => got.extend(c),
            },
            |sent, on| {
                *asked += 1;
                let (a, b) = closed_range(header(&sent.headers, "range").unwrap()).unwrap();
                let b = b.min(file.len() as u64 - 1);
                on(Streamed::Head { status: 206, headers: vec![("content-type".into(), kind.into()), ("content-range".into(), format!("bytes {a}-{b}/{}", file.len()))] });
                on(Streamed::Chunk(file[a as usize..=b as usize].to_vec()));
                Ok(())
            },
        )
        .unwrap();
        (status, got_range, got)
    }

    fn file() -> Vec<u8> {
        (0..600_000u32).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn small_reads_of_a_video_reach_wheeld_once_a_block_and_get_their_own_bytes() {
        let (file, mut asked) = (file(), 0);
        for at in (0..800).step_by(8) {
            let (status, range, got) = ask("/v", "video/mp4", &file, &format!("bytes={at}-{}", at + 7), &mut asked);
            assert_eq!((status, range), (206, format!("bytes {at}-{}/600000", at + 7)));
            assert_eq!(got, &file[at..at + 8]);
        }
        assert_eq!(asked, 1);
        // Past the block, and past the end of the file.
        let (_, range, got) = ask("/v", "video/mp4", &file, "bytes=599996-600100", &mut asked);
        assert_eq!((range.as_str(), got.as_slice(), asked), ("bytes 599996-599999/600000", &file[599_996..], 2));
    }

    #[test]
    fn what_is_not_video_or_sound_is_cut_to_what_was_asked_and_not_held() {
        let (file, mut asked) = (file(), 0);
        for _ in 0..2 {
            let (_, _, got) = ask("/zip", "application/zip", &file, "bytes=4-11", &mut asked);
            assert_eq!(got, &file[4..12]);
        }
        assert_eq!(asked, 2);
    }
}
