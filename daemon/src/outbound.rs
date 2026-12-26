//! Addresses wheeld sends to. What it sends there holds what agents ran and the tokens it was
//! given, so it goes over TLS, or in the clear only to this machine.

/// The host of `url`'s authority, lowercased, without userinfo, port or an IPv6 literal's brackets.
fn host(authority: &str) -> String {
    let at = authority.rsplit('@').next().unwrap_or_default();
    let host = match at.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => at.split(':').next().unwrap_or_default(),
    };
    host.to_ascii_lowercase()
}

/// Whether wheeld may send to `url`: `tls://` to any host, `plain://` only to this machine. The
/// refusal names the address without its userinfo and says what to write.
pub(crate) fn check(url: &str, tls: &str, plain: &str) -> Result<(), String> {
    let shown = without_userinfo(url);
    let (scheme, rest) = url
        .split_once("://")
        .filter(|(scheme, _)| *scheme == tls || *scheme == plain)
        .ok_or_else(|| format!("{shown:?} is not a {tls}:// or {plain}:// URL"))?;
    let host = host(rest.split(['/', '?', '#']).next().unwrap_or_default());
    if host.is_empty() || url.contains(char::is_whitespace) {
        return Err(format!("{shown:?} has no host, or holds a space"));
    }
    let here = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if scheme == plain && !here {
        return Err(format!(
            "{shown:?} would send in the clear to another machine: write {tls}://, or {plain}:// only for localhost, 127.0.0.1 or [::1]"
        ));
    }
    Ok(())
}

/// `url` without the `user:password@` of its authority, for a log line or a message.
pub(crate) fn without_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{check, without_userinfo};

    #[test]
    fn tls_goes_anywhere_and_plaintext_only_to_this_machine() {
        for url in [
            "https://logs.example/loki/api/v1/push",
            "https://10.0.0.5:3100/push",
            "https://user:pw@[2001:db8::1]:3100/push",
            "http://127.0.0.1:3100/loki/api/v1/push",
            "http://localhost/push",
            "http://LOCALHOST:8080",
            "http://[::1]:3100/push",
            "http://user:pw@127.0.0.1:3100/push",
        ] {
            assert_eq!(check(url, "https", "http"), Ok(()), "{url}");
        }
        for url in [
            "http://10.0.0.5:3100/loki/api/v1/push",
            "http://logs.example/push",
            "http://[2001:db8::1]:3100/push",
            "http://127.0.0.1@evil.example/push",
            "http://localhost.evil.example/push",
        ] {
            let refused = check(url, "https", "http").unwrap_err();
            assert!(refused.contains("in the clear"), "{url}: {refused}");
        }
        assert!(check("ftp://host/x", "https", "http").unwrap_err().contains("is not a https:// or http:// URL"));
        assert!(check("https:///x", "https", "http").unwrap_err().contains("no host"));
        assert_eq!(check("wss://backend.example/rpc", "wss", "ws"), Ok(()));
        assert!(check("ws://backend.example/rpc", "wss", "ws").is_err());
    }

    #[test]
    fn a_refusal_and_a_log_line_carry_no_password() {
        assert_eq!(without_userinfo("https://user:pw@host:3100/push?x=1"), "https://host:3100/push?x=1");
        assert_eq!(without_userinfo("https://host/a@b"), "https://host/a@b");
        assert_eq!(without_userinfo("not a url"), "not a url");
        let refused = check("http://user:pw@10.0.0.5/push", "https", "http").unwrap_err();
        assert!(!refused.contains("pw"), "{refused}");
    }
}
