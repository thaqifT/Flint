//! Local browsing history and address-bar ranking. Purely in-memory plus
//! line-oriented `NSUserDefaults` persistence; no network suggestions.

use objc2_foundation::NSUserDefaults;

use crate::util::nsstr;

pub const MAX_ENTRIES: usize = 5000;
const KEY: &str = "dev.rusti.history.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// Seconds since the Unix epoch (used only for recency ordering).
    pub visited: u64,
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn clean_field(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

fn hex_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn hex_decode(s: &str) -> Option<String> {
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let pair = std::str::from_utf8(&bytes[i..i + 2]).ok()?;
        out.push(u8::from_str_radix(pair, 16).ok()?);
        i += 2;
    }
    String::from_utf8(out).ok()
}

pub fn encode_entries(entries: &[HistoryEntry]) -> String {
    let mut out = String::new();
    for e in entries {
        out.push_str(&e.visited.to_string());
        out.push('\t');
        out.push_str(&clean_field(&e.title));
        out.push('\t');
        out.push_str(&hex_encode(&e.url));
        out.push('\n');
    }
    out
}

pub fn decode_entries(raw: &str) -> Vec<HistoryEntry> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(ts) = parts.next() else { continue };
        let Some(title) = parts.next() else { continue };
        let Some(hex) = parts.next() else { continue };
        let Some(url) = hex_decode(hex) else { continue };
        if url.is_empty() {
            continue;
        }
        out.push(HistoryEntry {
            url,
            title: title.to_string(),
            visited: ts.parse().unwrap_or(0),
        });
        if out.len() >= MAX_ENTRIES {
            break;
        }
    }
    out
}

pub fn load() -> Vec<HistoryEntry> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&nsstr(KEY))
        .map(|s| decode_entries(&s.to_string()))
        .unwrap_or_default()
}

pub fn save(entries: &[HistoryEntry]) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let raw = nsstr(&encode_entries(entries));
    unsafe { defaults.setObject_forKey(Some(crate::util::any_ref(&*raw)), &nsstr(KEY)); }
}

pub fn record(entries: &mut Vec<HistoryEntry>, url: &str, title: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    if let Some(index) = entries.iter().position(|e| e.url == url) {
        let mut entry = entries.remove(index);
        if !title.is_empty() {
            entry.title = clean_field(title);
        }
        entry.visited = now_epoch();
        entries.insert(0, entry);
    } else {
        entries.insert(
            0,
            HistoryEntry {
                url: url.to_string(),
                title: clean_field(title),
                visited: now_epoch(),
            },
        );
    }
    entries.truncate(MAX_ENTRIES);
}

pub fn update_title(entries: &mut [HistoryEntry], url: &str, title: &str) -> bool {
    if title.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    // Only refresh recent entries so a passive title update never reorders
    // ancient history or churns storage.
    if let Some(entry) = entries.iter_mut().take(20).find(|e| e.url == url) {
        let title = clean_field(title);
        if entry.title != title {
            entry.title = title;
            return true;
        }
    }
    false
}

pub fn host_of(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = auth.rsplit('@').next().unwrap_or(auth);
    let host = host.split(':').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// Host plus explicit port for the favorites list's secondary detail.
/// `localhost:port` bookmarks collapse to the port alone since the bookmark
/// title already names the local host.
pub fn host_detail(url: &str) -> String {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return String::new();
    }
    let host = host_of(url);
    if host.is_empty() {
        return host;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host_port = auth.rsplit('@').next().unwrap_or(auth);
    let port = host_port
        .rsplit_once(':')
        .map(|(_, port)| port)
        .filter(|port| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
    match (host.as_str(), port) {
        ("localhost", Some(port)) => format!(":{port}"),
        (_, Some(port)) => format!("{host}:{port}"),
        _ => host,
    }
}

/// Rank history entries against an address-bar query. Every whitespace token
/// must match either the title or URL; title/domain prefix matches win.
pub fn search(entries: &[HistoryEntry], query: &str, limit: usize) -> Vec<HistoryEntry> {
    let q = query.trim().to_ascii_lowercase();
    if limit == 0 {
        return Vec::new();
    }
    if q.is_empty() {
        return entries.iter().take(limit).cloned().collect();
    }
    let tokens: Vec<&str> = q.split_whitespace().collect();
    let mut scored: Vec<(i32, usize, &HistoryEntry)> = Vec::new();
    for (idx, e) in entries.iter().enumerate() {
        let title = e.title.to_ascii_lowercase();
        let url = e.url.to_ascii_lowercase();
        let host = host_of(&e.url).to_ascii_lowercase();
        if !tokens.iter().all(|t| title.contains(t) || url.contains(t)) {
            continue;
        }
        let mut score = 0i32;
        if title.starts_with(&q) {
            score += 140;
        }
        if host.starts_with(&q) {
            score += 130;
        }
        if url.contains(&q) {
            score += 40;
        }
        if title.contains(&q) {
            score += 60;
        }
        for t in &tokens {
            if title.starts_with(t) {
                score += 20;
            }
            if host.starts_with(t) {
                score += 18;
            }
        }
        // Mild recency bonus without erasing strong text matches.
        if e.visited > 0 {
            score += 1;
        }
        scored.push((score, idx, e));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, e)| e.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, title: &str, visited: u64) -> HistoryEntry {
        HistoryEntry {
            url: url.to_string(),
            title: title.to_string(),
            visited,
        }
    }

    #[test]
    fn encoding_round_trips_unicode_and_tabs() {
        let list = vec![
            entry("https://example.com/a?b=1", "Example\tPage", 123),
            entry("https://rust-lang.org/", "Rust 言語", 456),
        ];
        let encoded = encode_entries(&list);
        let decoded = decode_entries(&encoded);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[1], list[1]);
        assert_eq!(decoded[0].url, list[0].url);
        assert_eq!(decoded[0].title, "Example Page");
    }

    #[test]
    fn record_deduplicates_and_moves_to_front() {
        let mut list = vec![
            entry("https://a.test/", "A", 1),
            entry("https://b.test/", "B", 2),
        ];
        record(&mut list, "https://b.test/", "B new");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].url, "https://b.test/");
        assert_eq!(list[0].title, "B new");
        record(&mut list, "about:blank", "Blank");
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn search_prefers_title_and_domain_prefixes() {
        let list = vec![
            entry("https://docs.rs/serde", "serde — docs", 5),
            entry("https://serde.rs/", "Serde", 4),
            entry("https://example.com/serde", "An example", 3),
        ];
        let found = search(&list, "serde", 10);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].url, "https://serde.rs/");
        let found = search(&list, "example serde", 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://example.com/serde");
    }

    #[test]
    fn host_extraction_strips_www_and_port() {
        assert_eq!(host_of("https://www.example.com:8443/x"), "example.com");
        assert_eq!(host_of("http://localhost:3000/"), "localhost");
    }

    #[test]
    fn host_detail_keeps_ports_and_formats_localhost() {
        assert_eq!(host_detail("https://www.github.com/foo"), "github.com");
        assert_eq!(host_detail("https://linear.app"), "linear.app");
        assert_eq!(
            host_detail("https://www.example.com:8443/x"),
            "example.com:8443"
        );
        assert_eq!(host_detail("http://localhost:56383/"), ":56383");
        assert_eq!(host_detail("http://localhost/"), "localhost");
        assert_eq!(
            host_detail("http://dev.localhost:8765/"),
            "dev.localhost:8765"
        );
        assert_eq!(host_detail("http://user@localhost:8765/x"), ":8765");
        assert_eq!(host_detail("https://example.com:notaport/"), "example.com");
        assert_eq!(host_detail("about:blank"), "");
    }
}
