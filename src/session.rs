//! Session snapshots and closed-tab / tab-reorder helpers.

use objc2_foundation::NSUserDefaults;

use crate::util::nsstr;

const KEY: &str = "dev.rusti.session.v1";
pub const MAX_SESSION_TABS: usize = 100;
pub const MAX_CLOSED_TABS: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    pub zoom: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active: usize,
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

fn clean_field(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

pub fn encode_session(session: &Session) -> String {
    let mut out = format!("{}\n", session.active.min(session.tabs.len().saturating_sub(1)));
    for t in session.tabs.iter().take(MAX_SESSION_TABS) {
        out.push_str(&format!("{:.4}\t{}\t{}\n", t.zoom, clean_field(&t.title), hex_encode(&t.url)));
    }
    out
}

pub fn decode_session(raw: &str) -> Option<Session> {
    let mut lines = raw.lines();
    let active: usize = lines.next()?.parse().ok()?;
    let mut tabs = Vec::new();
    for line in lines {
        let mut parts = line.splitn(3, '\t');
        let zoom: f64 = parts.next()?.parse().ok()?;
        let title = parts.next()?.to_string();
        let url = hex_decode(parts.next()?)?;
        if url.is_empty() {
            continue;
        }
        tabs.push(SessionTab {
            url,
            title,
            zoom: if zoom.is_finite() { zoom.clamp(0.5, 3.0) } else { 1.0 },
        });
        if tabs.len() >= MAX_SESSION_TABS {
            break;
        }
    }
    if tabs.is_empty() {
        return None;
    }
    let active = active.min(tabs.len() - 1);
    Some(Session { tabs, active })
}

pub fn save_session(session: &Session) {
    let defaults = NSUserDefaults::standardUserDefaults();
    let raw = nsstr(&encode_session(session));
    unsafe { defaults.setObject_forKey(Some(crate::util::any_ref(&*raw)), &nsstr(KEY)); }
}

pub fn load_session() -> Option<Session> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&nsstr(KEY))
        .and_then(|s| decode_session(&s.to_string()))
}

pub fn clear_session() {
    let defaults = NSUserDefaults::standardUserDefaults();
    defaults.removeObjectForKey(&nsstr(KEY));
}

/// A closed tab with enough state to reopen it. `index` is its old tab slot.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub zoom: f64,
    pub index: usize,
}

#[derive(Default, Debug)]
pub struct ClosedStack {
    items: Vec<ClosedTab>,
}

impl ClosedStack {
    pub fn push(&mut self, tab: ClosedTab) {
        if tab.url.is_empty() {
            return;
        }
        self.items.push(tab);
        if self.items.len() > MAX_CLOSED_TABS {
            self.items.remove(0);
        }
    }

    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.items.pop()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Move `from` to the slot currently occupied by `to`. Returns false when the
/// indices are invalid or identical. Keeps the active index pointing at the
/// same logical item.
pub fn move_item<T>(list: &mut Vec<T>, from: usize, to: usize, active: usize) -> Option<usize> {
    if from >= list.len() || to >= list.len() {
        return None;
    }
    if from == to {
        return Some(active);
    }
    let item = list.remove(from);
    list.insert(to, item);
    Some(if active == from {
        to
    } else if from < active && active <= to {
        active - 1
    } else if to <= active && active < from {
        active + 1
    } else {
        active
    })
}

/// Filter open tabs for the tab overview, matching title or URL.
pub fn filter_tabs<'a>(tabs: &'a [(String, String)], query: &str) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    tabs.iter()
        .enumerate()
        .filter(|(_, (title, url))| {
            q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || url.to_ascii_lowercase().contains(&q)
        })
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_round_trip_and_clamp() {
        let session = Session {
            tabs: vec![
                SessionTab { url: "https://example.com/".into(), title: "Example".into(), zoom: 1.0 },
                SessionTab { url: "https://rust-lang.org/".into(), title: "Rust 日本".into(), zoom: 1.25 },
            ],
            active: 1,
        };
        assert_eq!(decode_session(&encode_session(&session)), Some(session));
        assert_eq!(decode_session(""), None);
        let raw = encode_session(&Session { tabs: vec![SessionTab { url: "about:blank".into(), title: String::new(), zoom: 9.0 }], active: 99 });
        assert_eq!(decode_session(&raw).unwrap().tabs[0].zoom, 3.0);
    }

    #[test]
    fn closed_stack_pops_lifo_and_ignores_blank() {
        let mut stack = ClosedStack::default();
        stack.push(ClosedTab { url: String::new(), title: String::new(), zoom: 1.0, index: 0 });
        assert!(stack.is_empty());
        stack.push(ClosedTab { url: "https://a.test/".into(), title: "A".into(), zoom: 1.0, index: 0 });
        stack.push(ClosedTab { url: "https://b.test/".into(), title: "B".into(), zoom: 1.0, index: 1 });
        assert_eq!(stack.pop().unwrap().url, "https://b.test/");
        assert_eq!(stack.pop().unwrap().url, "https://a.test/");
        assert!(stack.pop().is_none());
    }

    #[test]
    fn move_item_tracks_active_index() {
        let mut list = vec!["a", "b", "c", "d"];
        assert_eq!(move_item(&mut list, 0, 2, 0), Some(2));
        assert_eq!(list, vec!["b", "c", "a", "d"]);
        assert_eq!(move_item(&mut list, 3, 1, 1), Some(2));
        assert_eq!(list, vec!["b", "d", "c", "a"]);
        assert_eq!(move_item(&mut list, 0, 0, 1), Some(1));
        assert_eq!(move_item(&mut list, 0, 9, 1), None);
    }

    #[test]
    fn tab_filter_matches_title_or_url() {
        let tabs = vec![
            ("Rust Home".to_string(), "https://rust-lang.org/".to_string()),
            ("YouTube".to_string(), "https://youtube.com/".to_string()),
        ];
        assert_eq!(filter_tabs(&tabs, "rust"), vec![0]);
        assert_eq!(filter_tabs(&tabs, "youtu"), vec![1]);
        assert_eq!(filter_tabs(&tabs, ""), vec![0, 1]);
        assert!(filter_tabs(&tabs, "no-match").is_empty());
    }
}
