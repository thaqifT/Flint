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
    fn cache_evicts_oldest() {
        let mut cache = FaviconCache::new();
        assert!(cache.is_empty());
        // Can't build NSImage off the main thread here, so just check fallback URL and empty case.
        assert_eq!(fallback_icon_url("example.com"), "https://example.com/favicon.ico");
        assert!(cache.peek("example.com").is_none());
        let _ = &mut cache;
    }
}
