//! A web link as the composer and a sent message draw it (ADR-0067): where the links are, what a
//! chip reads before its page title is known, and which links are safe to fetch for one.
use std::ops::Range;

/// The schemes a link clicked in a page may hand to the system, before what `links.schemes` adds.
/// Any other (`smb:`, `ssh:`, an app's own) lets a hostile page reach a host or an app in one click.
pub const OPEN_SCHEMES: [&str; 6] = ["http", "https", "mailto", "tel", "sms", "facetime"];

/// Whether the system may be handed `url`: `added` is the `links.schemes` setting, comma separated.
#[uniffi::export]
pub fn system_may_open(url: &str, added: &str) -> bool {
    let Some((scheme, _)) = url.trim().split_once(':') else { return false };
    let is = |allowed: &str| allowed.trim().trim_end_matches('/').trim_end_matches(':').eq_ignore_ascii_case(scheme);
    !scheme.is_empty() && (OPEN_SCHEMES.iter().any(|s| is(s)) || added.split(',').any(is))
}

#[cfg(test)]
mod scheme_tests {
    use super::system_may_open;

    #[test]
    fn only_listed_schemes_reach_the_system() {
        for url in ["http://a", "HTTPS://a", "mailto:a@b.c", "tel:+1", "sms:+1", "facetime:a@b.c"] {
            assert!(system_may_open(url, ""), "{url}");
        }
        for url in ["smb://host/share", "ssh://host", "file:///etc/passwd", "x-apple.systempreferences:a", "vscode://a", "data:text/html,a", "wheel://pane/p1", "noscheme", ":a", ""] {
            assert!(!system_may_open(url, ""), "{url}");
        }
        assert!(system_may_open("obsidian://open", "vscode, obsidian://"));
        assert!(system_may_open("VSCode://a", "vscode:"));
        assert!(!system_may_open("smb://h", "vscode,,"));
    }
}

/// A link's place in a text, as byte offsets.
pub fn find(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|at| from + at) {
        from = at + 4;
        let rest = &text[at..];
        let Some(host) = rest.strip_prefix("https://").or_else(|| rest.strip_prefix("http://")) else { continue };
        let scheme = rest.len() - host.len();
        let mut url = &rest[..rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '`' | '"' | '\'' | '[' | ']' | '\u{2062}' | '\u{2063}')).unwrap_or(rest.len())];
        // Punctuation that ends a sentence, and a bracket the link never opened, are not the link's.
        loop {
            let unopened = url.ends_with(')') && url.matches('(').count() < url.matches(')').count();
            match url.chars().next_back() {
                Some('.' | ',' | ';' | ':' | '!' | '?') => url = &url[..url.len() - 1],
                _ if unopened => url = &url[..url.len() - 1],
                _ => break,
            }
        }
        if url.len() > scheme {
            out.push(at..at + url.len());
            from = at + url.len();
        }
    }
    out
}

/// The places of the links that draw as chips: an odd number of backticks before one leaves it
/// inside a code span or fence, and `](` before one makes it a Markdown link's own address.
pub fn outside_code(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    find(text).into_iter().filter(|r| text[..r.start].matches('`').count() % 2 == 0 && !text[..r.start].ends_with("]("))
}

/// The links in `text` that draw as chips, in order.
#[uniffi::export]
pub fn links_in(text: String) -> Vec<String> {
    outside_code(&text).map(|r| text[r].to_owned()).collect()
}

/// The most of a title a chip shows, so it fits one line of a narrow pane.
const LABEL: usize = 28;

/// A title or host as a chip reads it: one line, at most `LABEL` characters.
#[uniffi::export]
pub fn link_label(name: String) -> String {
    let words = name.split(|c: char| c.is_whitespace() || c.is_control() || c == '\u{2062}' || c == '\u{2063}').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if words.chars().count() <= LABEL {
        return words;
    }
    format!("{}…", words.chars().take(LABEL - 1).collect::<String>().trim_end())
}

/// A chip's `url` as it goes into text between `before` and `after`, spaced so the link neither
/// runs on from a word nor takes in what was typed against its chip.
#[uniffi::export]
pub fn link_between(before: String, url: String, after: String) -> String {
    let lead = before.chars().next_back().is_some_and(char::is_alphanumeric);
    let tail = after.chars().next().is_some_and(|c| !c.is_whitespace() && !".,;:!?)]}>'\"`".contains(c));
    format!("{}{url}{}", if lead { " " } else { "" }, if tail { " " } else { "" })
}

/// The host a link names, without `www.`: what its chip reads until the page's title arrives.
#[uniffi::export]
pub fn link_host(url: String) -> String {
    let after = url.split_once("://").map_or(url.as_str(), |(_, a)| a);
    let authority = &after[..after.find(['/', '?', '#']).unwrap_or(after.len())];
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}

/// Whether a chip may load `url` for its title and icon: a public host, and nothing in the address
/// that reads as a one-time sign-in or action, which a load nobody asked for could use up.
#[uniffi::export]
pub fn link_previews(url: String) -> bool {
    let host = link_host(url.clone()).to_ascii_lowercase();
    let host = host.split(':').next().unwrap_or_default().trim_end_matches('.');
    let private = !host.contains('.')
        || [".local", ".internal", ".ts.net", ".lan", ".home.arpa"].iter().any(|s| host.ends_with(s))
        // A short or odd numeric address such as `127.1` is still an address.
        || (host.chars().all(|c| c.is_ascii_digit() || c == '.') && host.parse::<std::net::Ipv4Addr>().is_err())
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.octets()[0] == 100);
    let userinfo = url.split_once("://").is_some_and(|(_, a)| a[..a.find(['/', '?', '#']).unwrap_or(a.len())].contains('@'));
    let lower = url.to_ascii_lowercase();
    let secret = lower.split(['?', '&', '#']).skip(1).any(|p| {
        let name = p.split('=').next().unwrap_or_default().replace(['-', '_'], "");
        ["token", "code", "key", "sig", "auth", "otp", "secret", "password", "passwd", "session", "ticket", "nonce"].iter().any(|k| name.contains(k))
    }) || lower.split(['?', '#']).next().unwrap_or_default().split('/').skip(3).any(|s| ["unsubscribe", "verify", "confirm", "reset", "magic", "invite", "activate"].iter().any(|k| s.contains(k)));
    !private && !userinfo && !secret
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(t: &str) -> Vec<&str> {
        find(t).into_iter().map(|r| &t[r]).collect()
    }

    #[test]
    fn links_end_before_a_sentence_and_keep_their_own_brackets() {
        assert_eq!(found("see https://a.com/x. (also http://b.io/y) and https://w.org/A_(b)!"), ["https://a.com/x", "http://b.io/y", "https://w.org/A_(b)"]);
        assert_eq!(found("httpx https:// `https://c.de/z`"), ["https://c.de/z"]);
    }

    #[test]
    fn a_link_is_spaced_from_what_was_typed_against_its_chip() {
        let at = |before: &str, after: &str| link_between(before.into(), "U".into(), after.into());
        assert_eq!(at("see", "this"), " U ");
        assert_eq!(at("see ", ", then"), "U");
        assert_eq!(at("(", ")"), "U");
        assert_eq!(links_in("`https://a.com/x` [t](https://c.de) https://b.io".into()), ["https://b.io"]);
    }

    #[test]
    fn private_and_one_time_links_are_not_loaded() {
        assert_eq!(link_host("https://www.store.steampowered.com/app/1".into()), "store.steampowered.com");
        assert!(link_previews("https://store.steampowered.com/app/3414580/Forbidden_Solitaire/".into()));
        for no in ["http://localhost:3000", "https://box.tail1.ts.net/x", "http://192.168.1.2/a", "https://u:p@a.com", "https://a.com/reset?x=1", "https://a.com/?access_token=1", "https://a.com/__/auth/action?oobCode=1", "https://a.com/?apiKey=1", "https://a.com/?api-key=1", "https://a.com/password-reset/1", "http://box.local./", "http://nas.lan", "http://pi.home.arpa", "http://127.1"] {
            assert!(!link_previews(no.into()), "{no}");
        }
    }
}
