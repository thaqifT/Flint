//! Central configuration constants for Flint.

pub const APP_NAME: &str = "Flint";

/// Public project links used by the Help menu.
pub const HELP_URL: &str = "https://github.com/thaqifT/Flint#readme";
pub const SHORTCUTS_URL: &str = "https://github.com/thaqifT/Flint#keyboard-shortcuts";
pub const RELEASES_URL: &str = "https://github.com/thaqifT/Flint/releases";
pub const ISSUES_URL: &str = "https://github.com/thaqifT/Flint/issues";

/// Height of the top row: traffic lights, glass tab chips and the `+` button.
pub const TAB_BAR_HEIGHT: f64 = 40.0;
/// Height of the second row: back/forward/reload and the address pill.
pub const NAV_BAR_HEIGHT: f64 = 48.0;
/// Total height of the horizontal Liquid Glass header (both rows).
pub const HEADER_HEIGHT: f64 = TAB_BAR_HEIGHT + NAV_BAR_HEIGHT;
/// Space reserved on the left of the tab row for the native traffic lights.
pub const TRAFFIC_LIGHTS_WIDTH: f64 = 82.0;

/// Full-height vertical tab sidebar width.
pub const SIDEBAR_WIDTH: f64 = 216.0;
/// Centered address pill: preferred fraction of the content column and cap.
pub const PILL_WIDTH_RATIO: f64 = 0.60;
pub const PILL_MAX_WIDTH: f64 = 660.0;
/// Height of the address pill and its trailing controls.
pub const PILL_HEIGHT: f64 = 36.0;
pub const PILL_BUTTON: f64 = 26.0;

/// Appended to WebKit's default user agent so sites treat Flint like Safari.
pub const USER_AGENT_SUFFIX: &str = "Version/18.5 Safari/605.1.15";

/// Bundled tracker/ad blocker identifiers and rule list.
pub const ENABLE_BLOCKER: bool = true;
pub const BLOCKER_IDENTIFIER: &str = "rusti-blocker-v1";
pub const BLOCKER_EXCEPTIONS_IDENTIFIER: &str = "rusti-blocker-exceptions-v1";
pub const BLOCKER_RULES: &str = include_str!("../assets/blocker.json");

/// Zoom limits.
pub const MIN_ZOOM: f64 = 0.5;
pub const MAX_ZOOM: f64 = 3.0;
pub const ZOOM_STEP: f64 = 0.1;

/// Spacing tokens used across custom-drawn chrome.
pub const SPACE_XS: f64 = 4.0;
pub const SPACE_SM: f64 = 8.0;
pub const SPACE_MD: f64 = 12.0;
pub const SPACE_LG: f64 = 16.0;
