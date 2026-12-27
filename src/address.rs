//! Turns what the user typed in the address bar into a URL to load.

/// The name shown in address suggestions.
pub const SEARCH_NAME: &str = "Google";
/// `%s` is replaced with the encoded query. Change this to use another engine.
pub const SEARCH: &str = "https://www.google.com/search?q=%s";

pub fn resolve(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let known = ["http://", "https://", "file://", "ferrite://", "about:"];
    if known.iter().any(|s| lower.starts_with(s)) {
        return Some(text.to_string());
    }
    if text.starts_with('/') && std::path::Path::new(text).exists() {
        return Some(format!("file://{}", encode(text, b"/")));
    }
    if !text.contains(char::is_whitespace) {
        let end = text.find(['/', '?', '#']).unwrap_or(text.len());
        match host_kind(&text[..end]) {
            Host::Local => return Some(format!("http://{text}")),
            Host::Public => return Some(format!("https://{text}")),
            Host::None => {}
        }
    }
    Some(search(text))
}

pub fn search(text: &str) -> String {
    SEARCH.replace("%s", &encode(text.trim(), b""))
}

enum Host {
    Local,
    Public,
    None,
}

fn host_kind(authority: &str) -> Host {
    // user@host looks like an email address, so search for it instead.
    if authority.contains('@') {
        return Host::None;
    }
    if authority.starts_with('[') {
        let inner = authority[1..].split(']').next().unwrap_or("");
        return match inner.parse::<std::net::Ipv6Addr>() {
            Ok(_) => Host::Local,
            Err(_) => Host::None,
        };
    }
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if port.parse::<u16>().is_ok() => h,
        Some(_) => return Host::None,
        None => authority,
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || host.parse::<std::net::Ipv4Addr>().is_ok()
    {
        return Host::Local;
    }
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    let tld = labels.last().copied().unwrap_or("");
    let tld_ok = tld.starts_with("xn--")
        || (tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic));
    let labels_ok = labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        });
    if tld_ok && labels_ok {
        Host::Public
    } else {
        Host::None
    }
}

fn encode(text: &str, keep: &[u8]) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::resolve;
    fn r(s: &str) -> String {
        resolve(s).unwrap()
    }

    #[test]
    fn addresses() {
        assert_eq!(resolve("   "), None);
        assert_eq!(r("example.com"), "https://example.com");
        assert_eq!(r(" en.wikipedia.org/wiki/Rust?a=1 "), "https://en.wikipedia.org/wiki/Rust?a=1");
        assert_eq!(r("http://example.com"), "http://example.com");
        assert_eq!(r("example.com:8443/x"), "https://example.com:8443/x");
        assert_eq!(r("münchen.de"), "https://münchen.de");
    }

    #[test]
    fn local_addresses_use_http() {
        assert_eq!(r("localhost:3000"), "http://localhost:3000");
        assert_eq!(r("127.0.0.1:8080/a"), "http://127.0.0.1:8080/a");
        assert_eq!(r("[::1]:9000"), "http://[::1]:9000");
    }

    #[test]
    fn everything_else_is_a_search() {
        assert_eq!(r("rust lang"), "https://www.google.com/search?q=rust%20lang");
        assert_eq!(r("c++ & c#"), "https://www.google.com/search?q=c%2B%2B%20%26%20c%23");
        for s in ["rust", "3.14", "me@example.com", "javascript:alert(1)", "a..com", "what is example.com"] {
            assert!(r(s).starts_with("https://www.google.com/search"), "{s}");
        }
    }
}
