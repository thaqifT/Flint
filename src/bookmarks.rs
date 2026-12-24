//! Bookmarks / favorites with local persistence.

use objc2_foundation::NSUserDefaults;

use crate::util::nsstr;

const KEY: &str = "dev.rusti.bookmarks.v1";
pub const MAX_BOOKMARKS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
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

pub fn encode_bookmarks(list: &[Bookmark]) -> String {
    let mut out = String::new();
    for b in list {
        out.push_str(&clean_field(&b.title));
        out.push('\t');
        out.push_str(&hex_encode(&b.url));
        out.push('\n');
    }
    out
}

pub fn decode_bookmarks(raw: &str) -> Vec<Bookmark> {
    let mut out: Vec<Bookmark> = Vec::new();
    for line in raw.lines() {
        let Some((title, hex)) = line.split_once('\t') else { continue };
        let Some(url) = hex_decode(hex) else { continue };
        if url.is_empty() || out.iter().any(|b| b.url == url) {
            continue;
        }
        out.push(Bookmark {
            url,
            title: title.to_string(),
        });
        if out.len() >= MAX_BOOKMARKS {
            break;
        }
    }
    out
}

pub fn load() -> Vec<Bookmark> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&nsstr(KEY))
        .map(|s| decode_bookmarks(&s.to_string()))
        .unwrap_or_default()
}

pub fn save(list: &[Bookmark]) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let raw = nsstr(&encode_bookmarks(list));
    unsafe { defaults.setObject_forKey(Some(crate::util::any_ref(&*raw)), &nsstr(KEY)); }
}

pub fn contains(list: &[Bookmark], url: &str) -> bool {
    list.iter().any(|b| b.url == url)
}

/// Add or remove a bookmark. Returns true when the URL is bookmarked after the
/// call.
pub fn toggle(list: &mut Vec<Bookmark>, url: &str, title: &str) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    if let Some(index) = list.iter().position(|b| b.url == url) {
        list.remove(index);
        false
    } else {
        let fallback = crate::address::pretty_url(url);
        let title = if title.trim().is_empty() { fallback } else { clean_field(title) };
        list.insert(
            0,
            Bookmark {
                url: url.to_string(),
                title,
            },
        );
        list.truncate(MAX_BOOKMARKS);
        true
    }
}

pub fn update_title(list: &mut [Bookmark], url: &str, title: &str) -> bool {
    if title.trim().is_empty() {
        return false;
    }
    if let Some(b) = list.iter_mut().find(|b| b.url == url) {
        let title = clean_field(title);
        if b.title != title {
            b.title = title;
            return true;
        }
    }
    false
}

/// Case-insensitive filter used by address-bar suggestions and tab search.
pub fn filter(list: &[Bookmark], query: &str, limit: usize) -> Vec<Bookmark> {
    let q = query.trim().to_ascii_lowercase();
    list.iter()
        .filter(|b| {
            q.is_empty()
                || b.title.to_ascii_lowercase().contains(&q)
                || b.url.to_ascii_lowercase().contains(&q)
        })
        .take(limit)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_and_round_trip() {
        let mut list = Vec::new();
        assert!(toggle(&mut list, "https://example.com/", "Example"));
        assert!(contains(&list, "https://example.com/"));
        assert!(!toggle(&mut list, "https://example.com/", "Example"));
        assert!(list.is_empty());
        assert!(!toggle(&mut list, "about:blank", "Blank"));
    }

    #[test]
    fn encode_decode_unicode() {
        let list = vec![
            Bookmark { url: "https://example.com/?a=1".into(), title: "Example".into() },
            Bookmark { url: "https://rust-lang.org/".into(), title: "Rust — 日本語".into() },
        ];
        assert_eq!(decode_bookmarks(&encode_bookmarks(&list)), list);
    }

    #[test]
    fn filter_matches_title_or_url() {
        let list = vec![
            Bookmark { url: "https://docs.rs/".into(), title: "Docs.rs".into() },
            Bookmark { url: "https://news.test/".into(), title: "Rust news".into() },
        ];
        assert_eq!(filter(&list, "rust", 8).len(), 1);
        assert_eq!(filter(&list, "docs", 8)[0].title, "Docs.rs");
        assert_eq!(filter(&list, "", 1).len(), 1);
    }
}
