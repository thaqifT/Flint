# Changelog

All notable changes to Flint are recorded here. Flint follows [Semantic Versioning](https://semver.org/): new features bump the minor version, fixes bump the patch version, and breaking changes bump the major version.

## [Unreleased]

### Added

- `File > Open File…` (`⌘O`) for opening local HTML, PDF, image, and text files in a tab.
- `View > Force Reload` (`⌥⌘R`), plus `Tab Layout` and `Appearance` submenus with live checkmarks.
- Help menu links for Flint Help, Keyboard Shortcuts, Release Notes, and reporting an issue.

### Changed

- Redesigned the Settings window as a fixed two-column System Settings-style layout, with a translucent sidebar for General, Content Blocker, and Browsing Data, grouped detail cards, SF Symbol row icons, native switches, an exceptions editor with placeholder and unsaved/saved status, contextual browsing-data feedback, and a clearly marked destructive Clear All action.
- Refined the start page around a standalone adaptive Flint spark in place of the wordmark, removed the subtitle, softened the ambient backdrop, enlarged favorite tiles with two-line centered names, added quieter hover and pressed states with a pointing-hand cursor that respect Reduce Motion, and redesigned the empty state around a native `⌘D` keycap.
- Added keyboard and VoiceOver navigation to start-page favorites: Tab or Shift-Tab from an empty address bar enters the grid, arrows and Home/End move between tiles, Return or Space opens the focused tile, Escape returns to the address bar, and every favorite exposes a button role and title label.
- Redesigned failed-navigation pages as a compact, non-scrolling native Flint state: content set in the upper third at a larger readable scale, with Flint’s fractured-spark mark, plain heading and reason, the failed URL in quiet monospace, and one Try Again action on a porcelain or obsidian surface, adapting to light, dark, high-contrast, and reduced-motion preferences.
- Restyled start-page favorites as desktop app icons: larger rounded favicon tiles with soft shadows and names underneath, no surrounding cards, centered final rows, automatic favicon discovery for bookmarked sites before first visit, and accent-letter fallbacks when no favicon is available.
- Cleaned up the menu bar: removed duplicate Help entries, duplicate Next/Previous Tab pairs, the single-window `Cycle Through Windows` item, and the `Select Tab 1–8` / `Last Tab` entries (`⌘1`–`⌘9`). Tab switching stays on `⌃Tab` / `⌃⇧Tab` and Tab Overview.

## [1.0.0] - 2026-12-25

First stable release.

### Added

- Native macOS browser built with Rust, AppKit, and the system `WKWebView` engine — no Electron, CEF, Tauri, or embedded web UI.
- Native Liquid Glass chrome with a floating header, active-tab glass, and centered address pill, plus idle-aware motion and Reduce Motion / Reduce Transparency support.
- Horizontal tabs or a full-height left/right sidebar, tab overview with search, and reopen closed tab.
- Session restore with lazy loading, history, bookmarks, downloads, find in page, printing, zoom, swipe navigation, and favicons.
- On-by-default content blocker with a per-site toggle from the address pill and exception management in Settings.
- Native menu bar, Settings window, dialogs, and accessibility support.
- Release bundling and ad-hoc signing via `scripts/bundle.sh`, plus icon generation via `scripts/make_icon.swift`.

[Unreleased]: https://github.com/thaqifT/Flint/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/thaqifT/Flint/releases/tag/v1.0.0
