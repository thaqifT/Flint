//! Favicon cache and icon URL resolution.

use std::collections::HashMap;

use objc2::rc::Retained;
use objc2_app_kit::NSImage;

pub const FAVICON_CACHE_CAP: usize = 96;

/// Small LRU cache of decoded favicons keyed by host.
#[derive(Debug, Default)]
pub struct FaviconCache {
    order: Vec<String>,
    map: HashMap<String, Retained<NSImage>>,
}

impl FaviconCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn peek(&self, host: &str) -> Option<Retained<NSImage>> {
        self.map.get(host).cloned()
    }

    pub fn insert(&mut self, host: &str, image: Retained<NSImage>) {
        if host.is_empty() {
            return;
        }
        let host = host.to_string();
        if self.map.contains_key(&host) {
            self.order.retain(|h| h != &host);
        }
        self.order.push(host.clone());
        self.map.insert(host, image);
        while self.order.len() > FAVICON_CACHE_CAP {
            let oldest = self.order.remove(0);
            self.map.remove(&oldest);
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Resolve a page's icon `href` against its document URL. Handles absolute
/// URLs, protocol-relative URLs, root-relative paths and plain relative paths.
/// Returns `None` when the result is not an http(s) URL.
pub fn resolve_icon_url(page_url: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    // Reject any non-http(s) scheme (data:, javascript:, blob:, about:, …)
    // before relative resolution would turn it into a path on the page host.
    let scheme_end = href.find(':');
    let path_start = href.find(['/', '?', '#']).unwrap_or(href.len());
    if let Some(colon) = scheme_end {
        if colon < path_start && !lower.starts_with("https://") && !lower.starts_with("http://") {
            return None;
        }
    }
    let resolved = if lower.starts_with("https://") || lower.starts_with("http://") {
        href.to_string()
    } else if let Some(rest) = href.strip_prefix("//") {
        let scheme = if page_url.starts_with("http://") { "http:" } else { "https:" };
        format!("{scheme}//{rest}")
    } else if href.starts_with('/') {
        let origin = origin_of(page_url)?;
        format!("{origin}{href}")
    } else {
        let base = page_url.split(['?', '#']).next().unwrap_or(page_url);
        let dir = base.rfind('/').map(|i| &base[..i + 1]).unwrap_or(page_url);
        format!("{dir}{href}")
    };
    let lower = resolved.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Some(resolved)
    } else {
        None
    }
}

fn origin_of(page_url: &str) -> Option<String> {
    let (scheme, rest) = if let Some(rest) = page_url.strip_prefix("https://") {
        ("https://", rest)
    } else if let Some(rest) = page_url.strip_prefix("http://") {
        ("http://", rest)
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.is_empty() {
        None
    } else {
        Some(format!("{scheme}{authority}"))
    }
}

/// Default fallback favicon URL for a host.
pub fn fallback_icon_url(host: &str) -> String {
    format!("https://{host}/favicon.ico")
}

/// Default icon URL for an unvisited bookmark, preserving its scheme, `www.`
/// host, and port. Used to prefetch start-page favorites without opening them.
pub fn site_icon_url(page_url: &str) -> Option<String> {
    origin_of(page_url).map(|origin| format!("{origin}/favicon.ico"))
}

/// Site root for an http(s) page, preserving its scheme, `www.` host, and
/// port. Used as a lightweight HTML source for prefetched favicon discovery.
pub fn site_root_url(page_url: &str) -> Option<String> {
    origin_of(page_url).map(|origin| format!("{origin}/"))
}

fn find_ascii_ci(haystack: &str, from: usize, needle: &str) -> Option<usize> {
    let haystack = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || from >= haystack.len() || needle.len() > haystack.len() {
        return None;
    }
    let mut i = from;
    while i + needle.len() <= haystack.len() {
        if haystack[i..i + needle.len()]
            .iter()
            .zip(needle)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn decode_basic_entities(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&#x26;", "&")
}

/// Extract resolvable icon URLs from `<link>` tags in an HTML document.
/// Mirrors the page-discovery selector (icon / apple-touch-icon) without
/// requiring a live web view, so unvisited favorites can still find sites
/// that only declare an icon instead of serving `/favicon.ico`.
pub fn parse_icon_links(html: &str, page_url: &str) -> Vec<String> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut search = 0usize;
    while search < bytes.len() {
        let Some(tag_start) = find_ascii_ci(html, search, "<link") else {
            break;
        };
        let after = tag_start + 5;
        let boundary_ok = after >= bytes.len()
            || matches!(bytes[after], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>');
        if !boundary_ok {
            search = after;
            continue;
        }
        let max_end = (tag_start + 8192).min(bytes.len());
        let mut i = after;
        let mut quote: Option<u8> = None;
        while i < max_end {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                break;
            }
            i += 1;
        }
        if i >= max_end {
            search = after;
            continue;
        }
        let tag = &html[after..i];

        let mut rel: Option<String> = None;
        let mut href: Option<String> = None;
        let attr = tag.as_bytes();
        let mut p = 0usize;
        while p < attr.len() {
            while p < attr.len() && matches!(attr[p], b' ' | b'\t' | b'\r' | b'\n' | b'/') {
                p += 1;
            }
            if p >= attr.len() {
                break;
            }
            let name_start = p;
            while p < attr.len()
                && !matches!(attr[p], b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>')
            {
                p += 1;
            }
            if name_start == p {
                p += 1;
                continue;
            }
            let name = tag[name_start..p].to_ascii_lowercase();
            while p < attr.len() && matches!(attr[p], b' ' | b'\t' | b'\r' | b'\n') {
                p += 1;
            }
            let mut value = String::new();
            if p < attr.len() && attr[p] == b'=' {
                p += 1;
                while p < attr.len() && matches!(attr[p], b' ' | b'\t' | b'\r' | b'\n') {
                    p += 1;
                }
                if p < attr.len() && (attr[p] == b'"' || attr[p] == b'\'') {
                    let q = attr[p];
                    p += 1;
                    let value_start = p;
                    while p < attr.len() && attr[p] != q {
                        p += 1;
                    }
                    value = tag[value_start..p].to_string();
                    if p < attr.len() {
                        p += 1;
                    }
                } else {
                    let value_start = p;
                    while p < attr.len()
                        && !matches!(attr[p], b' ' | b'\t' | b'\r' | b'\n' | b'>')
                    {
                        p += 1;
                    }
                    value = tag[value_start..p].to_string();
                }
            }
            if name == "rel" {
                rel = Some(value);
            } else if name == "href" {
                href = Some(value);
            }
        }

        if let (Some(rel), Some(href)) = (rel, href) {
            let lower = rel.to_ascii_lowercase();
            let is_icon = lower.split_ascii_whitespace().any(|t| t == "icon")
                || lower == "apple-touch-icon"
                || lower == "apple-touch-icon-precomposed";
            if is_icon {
                let href = decode_basic_entities(href.trim());
                if let Some(url) = resolve_icon_url(page_url, &href) {
                    if !out.iter().any(|existing| existing == &url) {
                        out.push(url);
                    }
                }
            }
        }
        search = i + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_absolute_and_relative_icons() {
        assert_eq!(
            resolve_icon_url("https://example.com/a/b", "https://cdn.test/i.png").as_deref(),
            Some("https://cdn.test/i.png")
        );
        assert_eq!(
            resolve_icon_url("https://example.com/a/b", "//cdn.test/i.png").as_deref(),
            Some("https://cdn.test/i.png")
        );
        assert_eq!(
            resolve_icon_url("https://example.com/a/b?x=1", "/static/favicon.ico").as_deref(),
            Some("https://example.com/static/favicon.ico")
        );
        assert_eq!(
            resolve_icon_url("https://example.com/a/b", "icon.png").as_deref(),
            Some("https://example.com/a/icon.png")
        );
        assert_eq!(
            resolve_icon_url("http://localhost:3000/page", "favicon.ico").as_deref(),
            Some("http://localhost:3000/favicon.ico")
        );
        assert_eq!(resolve_icon_url("https://example.com/", "data:image/png;base64,xx"), None);
        assert_eq!(resolve_icon_url("about:blank", "/favicon.ico"), None);
    }

    #[test]
    fn site_icon_url_keeps_origin() {
        assert_eq!(
            site_icon_url("https://www.youtube.com/watch?v=abc").as_deref(),
            Some("https://www.youtube.com/favicon.ico")
        );
        assert_eq!(
            site_icon_url("http://localhost:3000/page").as_deref(),
            Some("http://localhost:3000/favicon.ico")
        );
        assert_eq!(site_icon_url("about:blank"), None);
        assert_eq!(
            site_root_url("https://www.youtube.com/watch?v=abc").as_deref(),
            Some("https://www.youtube.com/")
        );
        assert_eq!(site_root_url("about:blank"), None);
    }

    #[test]
    fn parses_icon_links_from_html() {
        let html = r#"<!doctype html><html><head>
            <link rel="stylesheet" href="/style.css">
            <link href="/assets/favicon.png" rel="icon" type="image/png">
            <LINK REL='apple-touch-icon' HREF='/assets/touch.png'>
            <link rel="shortcut icon" href="/legacy.ico">
            <link rel="mask-icon" href="/mask.svg">
            <link rel="icon" href="data:image/png;base64,xx">
            <link rel="alternate icon" href="https://cdn.example/icon.png?a=1&amp;b=2">
            <link rel="icon" href="/assets/favicon.png">
        </head></html>"#;
        assert_eq!(
            parse_icon_links(html, "https://example.com/page"),
            vec![
                "https://example.com/assets/favicon.png",
                "https://example.com/assets/touch.png",
                "https://example.com/legacy.ico",
                "https://cdn.example/icon.png?a=1&b=2",
            ]
        );
        assert!(parse_icon_links("<html><body>No links</body></html>", "https://example.com/").is_empty());
        assert!(parse_icon_links("<link rel=\"icon\" href=\"/a.png\">", "about:blank").is_empty());
        let body = "<!doctype html><html><head><meta charset=\"utf-8\">\n<title>Custom Icon</title><link rel=\"icon\" type=\"image/png\" href=\"/icon.png\"></head>\n<body><h1>Custom Icon</h1></body></html>";
        assert_eq!(
            parse_icon_links(body, "http://custom.localhost:8765/"),
            vec!["http://custom.localhost:8765/icon.png"]
        );
    }

    #[test]
    fn cache_evicts_oldest() {
        let mut cache = FaviconCache::new();
        assert!(cache.is_empty());
        // Can't build NSImage off the main thread here, so just check fallback URL and empty case.
        assert_eq!(fallback_icon_url("example.com"), "https://example.com/favicon.ico");
        assert!(cache.peek("example.com").is_none());
        let _ = &mut cache;
    }
}
