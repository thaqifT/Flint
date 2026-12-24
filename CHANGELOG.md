# Changelog

All notable changes to Flint are recorded here. Flint follows [Semantic Versioning](https://semver.org/): new features bump the minor version, fixes bump the patch version, and breaking changes bump the major version.

## [Unreleased]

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
