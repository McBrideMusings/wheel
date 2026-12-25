//! A page's small reads of a video or sound, answered from one bigger read. WebKit asks for media
//! opened under a custom scheme a few bytes at a time, one request after another, and each would
//! cross to wheeld on its own. Once a reply has named an address video or sound, a small range
//! of it is asked for as a whole [`BLOCK`], which answers the reads after it.
//!
//! A player starts a file at its first byte, so a read from there always goes to wheeld and drops
//! what was held: a file written again is never mixed with its old bytes.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use wheel_proto::fetch::{PageRequest, Streamed};

/// What one read from wheeld asks for.
const BLOCK: u64 = 256 * 1024;
/// How long a block answers: a player reads through one in a second or two.
const FRESH: Duration = Duration::from_secs(10);
/// Blocks held at once, over every page, and addresses remembered as media.
const HELD: usize = 16;
const KNOWN: usize = 64;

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
/// The addresses whose replies named them video or sound, each with its length.
static MEDIA: Mutex<Vec<(Key, u64)>> = Mutex::new(Vec::new());

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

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

/// Video or sound its server lets be held. wheeld marks every file `no-cache`, which is about a
/// later load, and a later load reads from the first byte again.
fn media(headers: &[(String, String)]) -> bool {
    header(headers, "content-type").is_some_and(|t| t.starts_with("video/") || t.starts_with("audio/"))
        && !header(headers, "cache-control").is_some_and(|c| c.contains("no-store"))
        && header(headers, "set-cookie").is_none()
}

/// Record what a partial reply for `key` says it is.
fn learn(key: &Key, headers: &[(String, String)]) {
    let mut known = lock(&MEDIA);
    known.retain(|(k, _)| k != key);
    if let Some((_, _, total)) = header(headers, "content-range").and_then(content_range).filter(|_| media(headers)) {
        if known.len() >= KNOWN {
            known.remove(0);
        }
        known.push((key.clone(), total));
    }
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
    let mut blocks = lock(&BLOCKS);
    blocks.retain(|b| b.read.elapsed() < FRESH);
    let holds = |b: &&Block| {
        let end = b.start + b.body.len() as u64;
        b.key == *key && b.start <= first && first < end && last.min(b.total - 1) < end
    };
    let Some(b) = blocks.iter().find(holds) else { return false };
    answer(&b.headers, b.start, &b.body, b.total, first, last, on);
    true
}

/// `request` to the wheeld named `wheeld` through `send`, its reply handed to `on`: a small range
/// of a video or sound is answered from a block, anything else goes as it is.
pub fn send<E>(wheeld: &str, request: PageRequest, mut on: impl FnMut(Streamed), send: impl FnOnce(PageRequest, &mut dyn FnMut(Streamed)) -> Result<(), E>) -> Result<(), E> {
    let range = header(&request.headers, "range").and_then(closed_range).filter(|_| request.method == "GET");
    let Some((first, last)) = range else { return send(request, &mut on) };
    let key = Key { wheeld: wheeld.to_owned(), target: request.target.clone(), headers: request.headers.iter().filter(|(n, _)| !n.eq_ignore_ascii_case("range")).cloned().collect() };
    if first == 0 {
        lock(&BLOCKS).retain(|b| b.key != key);
    } else if held(&key, first, last, &mut on) {
        return Ok(());
    }
    let total = lock(&MEDIA).iter().find(|(k, _)| *k == key).map(|(_, total)| *total);
    let Some(total) = total.filter(|total| first > 0 && first < *total && last - first < BLOCK - 1) else {
        return send(request, &mut |streamed| {
            if let Streamed::Head { status: 206, headers } = &streamed {
                learn(&key, headers);
            }
            on(streamed);
        });
    };
    let end = first.saturating_add(BLOCK).min(total) - 1;
    let mut wider = request;
    wider.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("range"));
    wider.headers.push(("Range".into(), format!("bytes={first}-{end}")));
    // Only the partial answer asked for is gathered to be cut; anything else passes through.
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
    if media(&headers) && body.len() as u64 == end - first + 1 {
        let mut blocks = lock(&BLOCKS);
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

    /// A server holding `file`, marking it as wheeld marks its files, noting each range it is asked for.
    fn ask(target: &str, kind: &str, file: &[u8], first: u64, last: u64, asked: &mut Vec<(u64, u64)>) -> Vec<u8> {
        let request = PageRequest { method: "GET".into(), target: target.into(), headers: vec![("Range".into(), format!("bytes={first}-{last}"))], body: vec![] };
        let mut got = vec![];
        send::<()>(
            "w",
            request,
            |s| {
                if let Streamed::Chunk(c) = s {
                    got.extend(c);
                }
            },
            |sent, on| {
                let (a, b) = closed_range(header(&sent.headers, "range").unwrap()).unwrap();
                asked.push((a, b));
                let b = b.min(file.len() as u64 - 1);
                let headers = vec![("content-type".into(), kind.into()), ("cache-control".into(), "no-cache".into()), ("content-range".into(), format!("bytes {a}-{b}/{}", file.len()))];
                on(Streamed::Head { status: 206, headers });
                on(Streamed::Chunk(file[a as usize..=b as usize].to_vec()));
                Ok(())
            },
        )
        .unwrap();
        got
    }

    fn file(salt: u32) -> Vec<u8> {
        (0..600_000u32).map(|i| ((i + salt) % 251) as u8).collect()
    }

    #[test]
    fn small_reads_of_a_video_reach_wheeld_once_a_block_and_never_past_its_end() {
        let (file, mut asked) = (file(0), vec![]);
        assert_eq!(ask("/v", "video/mp4", &file, 0, 1, &mut asked), &file[0..2]);
        for at in (8..800).step_by(8) {
            assert_eq!(ask("/v", "video/mp4", &file, at, at + 7, &mut asked), &file[at as usize..at as usize + 8]);
        }
        assert_eq!(asked, [(0, 1), (8, 262_151)]);
        assert_eq!(ask("/v", "video/mp4", &file, 599_996, 600_100, &mut asked), &file[599_996..]);
        assert_eq!(asked[2], (599_996, 599_999));
        ask("/v", "video/mp4", &file, 599_999, 599_999, &mut asked);
        assert_eq!(asked.len(), 3);
    }

    #[test]
    fn a_read_from_the_first_byte_drops_what_was_held() {
        let (old, new, mut asked) = (file(0), file(1), vec![]);
        ask("/again", "audio/mp4", &old, 0, 1, &mut asked);
        ask("/again", "audio/mp4", &old, 100, 107, &mut asked);
        ask("/again", "audio/mp4", &new, 0, 1, &mut asked);
        assert_eq!(ask("/again", "audio/mp4", &new, 100, 107, &mut asked), &new[100..108]);
    }

    #[test]
    fn what_is_not_video_or_sound_is_asked_for_as_the_page_asked() {
        let (file, mut asked) = (file(0), vec![]);
        for _ in 0..2 {
            assert_eq!(ask("/zip", "application/zip", &file, 4, 11, &mut asked), &file[4..12]);
        }
        assert_eq!(asked, [(4, 11), (4, 11)]);
    }
}
