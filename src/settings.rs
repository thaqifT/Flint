//! User preferences and their `NSUserDefaults` persistence.

use objc2_foundation::NSUserDefaults;

use crate::util::nsstr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchEngine {
    DuckDuckGo,
    Brave,
    Startpage,
    Google,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 4] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Brave,
        SearchEngine::Startpage,
        SearchEngine::Google,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Brave => "Brave Search",
            SearchEngine::Startpage => "Startpage",
            SearchEngine::Google => "Google",
        }
    }

    /// Query prefix, without the encoded query.
    pub fn search_prefix(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=",
            SearchEngine::Brave => "https://search.brave.com/search?q=",
            SearchEngine::Startpage => "https://www.startpage.com/sp/search?query=",
            SearchEngine::Google => "https://www.google.com/search?q=",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "duckduckgo",
            SearchEngine::Brave => "brave",
            SearchEngine::Startpage => "startpage",
            SearchEngine::Google => "google",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.key() == key.to_ascii_lowercase())
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|e| *e == self).unwrap_or(0)
    }

    pub fn search_url(self, query: &str) -> String {
        format!("{}{}", self.search_prefix(), crate::address::encode_query(query))
    }

    pub fn is_search_url(self, url: &str) -> bool {
        url.starts_with(self.search_prefix())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn display_name(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
        }
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or(Appearance::System)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLayout {
    Horizontal,
    Left,
    Right,
}

impl TabLayout {
    pub const ALL: [TabLayout; 3] = [TabLayout::Horizontal, TabLayout::Left, TabLayout::Right];

    pub fn display_name(self) -> &'static str {
        match self {
            TabLayout::Horizontal => "Horizontal",
            TabLayout::Left => "Left",
            TabLayout::Right => "Right",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or(TabLayout::Horizontal)
    }

    pub fn is_vertical(self) -> bool {
        !matches!(self, TabLayout::Horizontal)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub search_engine: SearchEngine,
    pub appearance: Appearance,
    pub tab_layout: TabLayout,
    pub restore_session: bool,
    pub blocker_enabled: bool,
    pub site_exceptions: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search_engine: SearchEngine::DuckDuckGo,
            appearance: Appearance::System,
            tab_layout: TabLayout::Horizontal,
            restore_session: true,
            blocker_enabled: true,
            site_exceptions: Vec::new(),
        }
    }
}

const KEY_SEARCH: &str = "dev.rusti.searchEngine";
const KEY_APPEARANCE: &str = "dev.rusti.appearance";
const KEY_TAB_LAYOUT: &str = "dev.rusti.tabLayout";
const KEY_RESTORE_SESSION: &str = "dev.rusti.restoreSession";
const KEY_BLOCKER: &str = "dev.rusti.blockerEnabled";
const KEY_EXCEPTIONS: &str = "dev.rusti.blockerExceptions";

impl Settings {
    pub fn load() -> Self {
        let defaults = NSUserDefaults::standardUserDefaults();
        let d = Self::default();

        let search_engine = defaults
            .stringForKey(&nsstr(KEY_SEARCH))
            .and_then(|s| SearchEngine::from_key(&s.to_string()))
            .unwrap_or(d.search_engine);
        let appearance = defaults
            .objectForKey(&nsstr(KEY_APPEARANCE))
            .map(|_| Appearance::from_index(defaults.integerForKey(&nsstr(KEY_APPEARANCE)) as usize))
            .unwrap_or(d.appearance);
        let tab_layout = defaults
            .objectForKey(&nsstr(KEY_TAB_LAYOUT))
            .map(|_| TabLayout::from_index(defaults.integerForKey(&nsstr(KEY_TAB_LAYOUT)) as usize))
            .unwrap_or(d.tab_layout);
        let restore_session = defaults
            .objectForKey(&nsstr(KEY_RESTORE_SESSION))
            .map(|_| defaults.boolForKey(&nsstr(KEY_RESTORE_SESSION)))
            .unwrap_or(d.restore_session);
        let blocker_enabled = defaults
            .objectForKey(&nsstr(KEY_BLOCKER))
            .map(|_| defaults.boolForKey(&nsstr(KEY_BLOCKER)))
            .unwrap_or(d.blocker_enabled);
        let site_exceptions = defaults
            .stringForKey(&nsstr(KEY_EXCEPTIONS))
            .map(|s| parse_exceptions(&s.to_string()))
            .unwrap_or_default();

        Self {
            search_engine,
            appearance,
            tab_layout,
            restore_session,
            blocker_enabled,
            site_exceptions,
        }
    }

    pub fn save(&self) {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key_value = nsstr(self.search_engine.key());
        unsafe { defaults.setObject_forKey(Some(crate::util::any_ref(&*key_value)), &nsstr(KEY_SEARCH)); }
        defaults.setInteger_forKey(self.appearance.index() as isize, &nsstr(KEY_APPEARANCE));
        defaults.setInteger_forKey(self.tab_layout.index() as isize, &nsstr(KEY_TAB_LAYOUT));
        defaults.setBool_forKey(self.restore_session, &nsstr(KEY_RESTORE_SESSION));
        defaults.setBool_forKey(self.blocker_enabled, &nsstr(KEY_BLOCKER));
        let exceptions = nsstr(&format_exceptions(&self.site_exceptions));
        unsafe { defaults.setObject_forKey(Some(crate::util::any_ref(&*exceptions)), &nsstr(KEY_EXCEPTIONS)); }
        let _ = defaults.synchronize();
    }

    pub fn is_site_exception(&self, host: &str) -> bool {
        let host = normalize_host(host);
        !host.is_empty() && self.site_exceptions.iter().any(|h| h == &host)
    }

    pub fn set_site_exception(&mut self, host: &str, excepted: bool) {
        let host = normalize_host(host);
        if host.is_empty() {
            return;
        }
        let was = self.site_exceptions.iter().any(|h| h == &host);
        if excepted && !was {
            self.site_exceptions.push(host);
            self.site_exceptions.sort();
        } else if !excepted && was {
            self.site_exceptions.retain(|h| h != &host);
        }
    }
}

pub fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn parse_exceptions(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let host = normalize_host(line);
        if !host.is_empty() && !out.contains(&host) {
            out.push(host);
        }
    }
    out.sort();
    out
}

fn format_exceptions(list: &[String]) -> String {
    let mut hosts: Vec<String> = list
        .iter()
        .map(|h| normalize_host(h))
        .filter(|h| !h.is_empty())
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_keys_round_trip() {
        for engine in SearchEngine::ALL {
            assert_eq!(SearchEngine::from_key(engine.key()), Some(engine));
            assert_eq!(SearchEngine::ALL[engine.index()], engine);
        }
        assert_eq!(SearchEngine::from_key("nope"), None);
    }

    #[test]
    fn engine_search_urls() {
        assert_eq!(
            SearchEngine::DuckDuckGo.search_url("rust browser"),
            "https://duckduckgo.com/?q=rust+browser"
        );
        assert_eq!(
            SearchEngine::Brave.search_url("a b"),
            "https://search.brave.com/search?q=a+b"
        );
        assert_eq!(
            SearchEngine::Startpage.search_url("c++"),
            "https://www.startpage.com/sp/search?query=c%2B%2B"
        );
        assert!(SearchEngine::Google.search_url("x").starts_with("https://www.google.com/search?q="));
    }

    #[test]
    fn exceptions_are_normalized_and_deduplicated() {
        let parsed = parse_exceptions("Example.com\n example.com \n\nfoo.test.");
        assert_eq!(parsed, vec!["example.com".to_string(), "foo.test".to_string()]);
        assert_eq!(format_exceptions(&parsed), "example.com\nfoo.test");
        let mut s = Settings::default();
        s.set_site_exception("Example.COM.", true);
        assert!(s.is_site_exception("example.com"));
        s.set_site_exception("example.com", false);
        assert!(!s.is_site_exception("example.com"));
    }

    #[test]
    fn indices_clamp_to_defaults() {
        assert_eq!(Appearance::from_index(99), Appearance::System);
        assert_eq!(TabLayout::from_index(99), TabLayout::Horizontal);
        assert_eq!(TabLayout::ALL[TabLayout::Right.index()], TabLayout::Right);
    }
}


