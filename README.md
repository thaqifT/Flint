<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/banner-dark.webp">
    <img src="assets/readme/banner-light.webp" width="100%" alt="Flint — a fast, quiet browser for macOS">
  </picture>
</p>

<p align="center">
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/Version-1.0.0-1B212E?style=flat-square&labelColor=3B4559" alt="Version 1.0.0"></a>
  <img src="https://img.shields.io/badge/Status-STABLE-1B212E?style=flat-square&labelColor=3B4559" alt="Stable release">
  <img src="https://img.shields.io/badge/macOS-26%2B-1B212E?style=flat-square&labelColor=3B4559&logo=apple&logoColor=white" alt="macOS 26 or later">
  <img src="https://img.shields.io/badge/Rust-2024-1B212E?style=flat-square&labelColor=3B4559&logo=rust&logoColor=white" alt="Rust 2024">
  <img src="https://img.shields.io/badge/Engine-WKWebView-1B212E?style=flat-square&labelColor=3B4559" alt="WebKit engine">
</p>

<p align="center">
  <a href="#why-flint">Why Flint</a> &nbsp;·&nbsp;
  <a href="#quick-start">Quick start</a> &nbsp;·&nbsp;
  <a href="#keyboard-shortcuts">Shortcuts</a> &nbsp;·&nbsp;
  <a href="#project-layout">Project layout</a>
</p>

**Flint 1.0.0** is a stable, fast, quiet browser for macOS. It wraps a native `WKWebView` in hand-built AppKit chrome and Liquid Glass — one small Rust binary with no Electron, CEF, Tauri, embedded web UI, private WebKit APIs, or feature flags — so pages render with Safari's engine while the browser around them stays out of the way.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/browser-dark.webp">
    <img src="assets/readme/browser-light.webp" width="100%" alt="Flint showing a vertical Liquid Glass tab sidebar beside the Swift website">
  </picture>
</p>

<p align="center"><sub>Liquid Glass chrome, a vertical tab sidebar, and real WebKit pages — in light and dark appearance.</sub></p>

## Why Flint

<table width="100%">
  <tr>
    <td width="50%" valign="top">
      <h4><img src="assets/readme/features/native.svg" width="38" height="38" align="absmiddle" alt="">&nbsp;&nbsp;Native from top to bottom</h4>
      <p><sub>Rust, AppKit, and the system WebKit engine. Real AppKit tabs, native dialogs, and a proper macOS Settings window.</sub><br>&nbsp;</p>
    </td>
    <td width="50%" valign="top">
      <h4><img src="assets/readme/features/glass.svg" width="38" height="38" align="absmiddle" alt="">&nbsp;&nbsp;Quiet Liquid Glass</h4>
      <p><sub>A floating glass header, active-tab glass, and centered address pill. Motion settles when idle, and Reduce Motion and Reduce Transparency are respected.</sub><br>&nbsp;</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h4><img src="assets/readme/features/fast.svg" width="38" height="38" align="absmiddle" alt="">&nbsp;&nbsp;Fast by default</h4>
      <p><sub>KVO keeps title, URL, progress, and navigation state in sync — no polling. Restored tabs load lazily, and an idle window schedules no periodic UI work.</sub><br>&nbsp;</p>
    </td>
    <td width="50%" valign="top">
      <h4><img src="assets/readme/features/everyday.svg" width="38" height="38" align="absmiddle" alt="">&nbsp;&nbsp;Made for every day</h4>
      <p><sub>Session restore, history, bookmarks, downloads, find in page, printing, zoom, and swipe navigation. Cookies and logins persist between launches.</sub><br>&nbsp;</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h4><img src="assets/readme/features/blocker.svg" width="38" height="38" align="absmiddle" alt="">&nbsp;&nbsp;Calmer content blocking</h4>
      <p><sub>A conservative blocker is on by default. Toggle it per site from the address pill, and review exceptions in Settings.</sub><br>&nbsp;</p>
    </td>
    <td width="50%" valign="top">
      <h4><img src="assets/readme/features/tabs.svg" width="38" height="38" align="absmiddle" alt="">&nbsp;&nbsp;Tabs, your way</h4>
      <p><sub>Horizontal tabs or a full-height sidebar on the left or right, plus tab overview with search (<code>⇧⌘\</code>).</sub><br>&nbsp;</p>
    </td>
  </tr>
</table>

> **Small on purpose.** WebKit renders the page, AppKit draws the browser, and Flint stays out of the way.

## Quick start

Requires **macOS 26 or later** and a Rust toolchain (edition 2024).

```sh
git clone https://github.com/thaqifT/Flint.git
cd Flint
./scripts/bundle.sh
open Flint.app
```

`bundle.sh` builds the release binary, creates `Flint.app`, and ad-hoc signs it for local use. To run straight from Cargo instead:

```sh
cargo run --release
```

## Keyboard shortcuts

<details>
<summary><strong>Show shortcuts</strong></summary>
<br>

| Action | Shortcut |
| --- | --- |
| Focus address bar | `⌘L` |
| Open file | `⌘O` |
| New / close tab | `⌘T` / `⌘W` |
| Reopen closed tab | `⇧⌘T` |
| Next / previous tab | `⌃Tab` / `⌃⇧Tab` |
| Reload / force reload / stop | `⌘R` / `⌥⌘R` / `⌘.` |
| Back / forward | `⌘[` / `⌘]` |
| Find in page | `⌘F` |
| Find next / previous | `⌘G` / `⇧⌘G` |
| Bookmark page | `⌘D` |
| Tab overview | `⇧⌘\` |
| Downloads | `⌥⌘L` |
| Print | `⌘P` |
| Settings | `⌘,` |
| Zoom in / out / reset | `⌘+` / `⌘−` / `⌘0` |
| Window full screen | `⌃⌘F` |

</details>

## Project layout

<details>
<summary><strong>Show source map</strong></summary>
<br>

```text
CHANGELOG.md          release history
src/
  main.rs             app entry point, NSApplication and menu wiring
  app.rs              window, tabs, actions, layout, KVO and chrome sync
  chrome.rs           glass chrome, tab strip, address pill, start page, overview
  fx.rs               pointer effects, analytic springs and idle-aware timers
  webview.rs          WKWebView subclass, swipe handling, observers and delegates
  menu.rs             native menu bar and dynamic menus
  settings.rs         settings model and NSUserDefaults persistence
  settings_window.rs  native AppKit Settings window
  session.rs          session restore and closed-tab stack
  history.rs          history store and host parsing
  bookmarks.rs        bookmark store
  downloads.rs        WKDownloadDelegate and downloads popover
  favicon.rs          favicon discovery and LRU cache
  blocker.rs          content-blocker compilation and per-site exceptions
  pages.rs            embedded error page
  address.rs          omnibox parsing and suggestions
  config.rs           sizes, tokens and constants
  util.rs             SF Symbol buttons, glass helpers, accessibility flags
assets/
  flint_icon.svg      app icon source
  AppIcon.icns        generated macOS icon
  blocker.json        content-blocker rules
  readme/             README banner, screenshots and feature icons
scripts/
  bundle.sh           builds and ad-hoc signs Flint.app
  make_icon.swift     generates AppIcon.icns from the SVG source
```

</details>

<p align="center">
  <sub>Flint 1.0.0 · Stable · Rust · AppKit · WKWebView · macOS 26+</sub><br>
  <sub>Built by Thaqif · <a href="https://github.com/thaqifT">@thaqifT</a></sub>
</p>
