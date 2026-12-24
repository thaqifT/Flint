//! Pure-Rust omnibox parsing: turns whatever the user typed into a URL.

use crate::settings::SearchEngine;

/// Resolve address-bar input into a URL string to load using the default
/// search engine. Returns `None` for empty input.
#[cfg(test)]
pub fn resolve_input(input: &str) -> Option<String> {
    resolve_input_with_engine(input, SearchEngine::DuckDuckGo)
}

/// Resolve address-bar input using the selected search engine.
pub fn resolve_input_with_engine(input: &str, engine: SearchEngine) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    for scheme in ["https://", "http://", "file://"] {
        if lower.starts_with(scheme) {
            return Some(trimmed.to_string());
        }
    }
    if lower.starts_with("about:") {
        // Allow about:blank and similar internal pages, but not javascript: etc.
        return Some(trimmed.to_string());
    }

    if trimmed.chars().any(char::is_whitespace) {
        return Some(engine.search_url(trimmed));
    }

    if let Some(host) = host_like(trimmed) {
        let scheme = if is_local_host(host) { "http://" } else { "https://" };
        return Some(format!("{scheme}{trimmed}"));
    }

    Some(engine.search_url(trimmed))
}

pub fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// If the input looks like a host (with optional port/path), return the host part.
fn host_like(input: &str) -> Option<&str> {
    // Split authority from path/query/fragment.
    let authority_end = input
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(input.len());
    let authority = &input[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    // Strip optional :port
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => (h, Some(p)),
        _ => (authority, None),
    };
    let _ = port;
    if host.is_empty() {
        return None;
    }

    if host.eq_ignore_ascii_case("localhost") {
        return Some(host);
    }
    if is_ipv4(host) {
        return Some(host);
    }

    // Domain: at least two labels, last one alphabetic and >= 2 chars.
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return None;
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
    }
    let tld = labels.last().copied().unwrap_or("");
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(host)
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.chars().all(|c| c.is_ascii_digit())
                && p.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
        })
}

fn is_local_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || is_ipv4(host) || host.ends_with(".local")
}

/// Compact form of a URL for the unfocused address pill (like Safari).
pub fn pretty_url(url: &str) -> String {
    if url.is_empty() || url == "about:blank" {
        return String::new();
    }
    let mut s = url;
    for scheme in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(scheme) {
            s = rest;
            break;
        }
    }
    let s = s.strip_prefix("www.").unwrap_or(s);
    if let Some((host, rest)) = s.split_once('/') {
        if rest.is_empty() {
            host.to_string()
        } else {
            format!("{host}/{rest}")
        }
    } else {
        s.to_string()
    }
}

/// True when the URL uses TLS (for the lock glyph).
pub fn is_https(url: &str) -> bool {
    url.starts_with("https://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_domain_gets_https() {
        assert_eq!(resolve_input("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(
            resolve_input("  github.com/rust-lang  ").as_deref(),
            Some("https://github.com/rust-lang")
        );
    }

    #[test]
    fn localhost_and_ip_use_http() {
        assert_eq!(resolve_input("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(resolve_input("127.0.0.1:8080/x").as_deref(), Some("http://127.0.0.1:8080/x"));
        assert_eq!(resolve_input("192.168.1.20").as_deref(), Some("http://192.168.1.20"));
    }

    #[test]
    fn explicit_scheme_is_kept() {
        assert_eq!(resolve_input("http://example.com").as_deref(), Some("http://example.com"));
        assert_eq!(resolve_input("https://example.com/a").as_deref(), Some("https://example.com/a"));
        assert_eq!(resolve_input("about:blank").as_deref(), Some("about:blank"));
    }

    #[test]
    fn queries_become_searches() {
        assert_eq!(
            resolve_input("rust browser").as_deref(),
            Some("https://duckduckgo.com/?q=rust+browser")
        );
        assert_eq!(
            resolve_input("c++").as_deref(),
            Some("https://duckduckgo.com/?q=c%2B%2B")
        );
        // No TLD -> search
        assert_eq!(
            resolve_input("foobar").as_deref(),
            Some("https://duckduckgo.com/?q=foobar")
        );
    }

    #[test]
    fn empty_is_none() {
        assert_eq!(resolve_input("   "), None);
    }

    #[test]
    fn pretty_strips_scheme_and_www() {
        assert_eq!(pretty_url("https://example.com/"), "example.com");
        assert_eq!(pretty_url("https://www.example.com/"), "example.com");
        assert_eq!(pretty_url("https://github.com/foo/bar"), "github.com/foo/bar");
        assert_eq!(pretty_url("http://localhost:3000/"), "localhost:3000");
        assert_eq!(pretty_url("about:blank"), "");
        assert_eq!(pretty_url(""), "");
    }
}
