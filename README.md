<p align="center">
  <img src="assets/flint_icon.svg" width="112" height="112" alt="Flint app icon">
</p>

<h1 align="center">Flint</h1>

<p align="center">
  A fast, quiet browser for macOS.<br>
  <sub>Native AppKit chrome · WebKit pages · Nothing in the way.</sub>
</p>

---

Flint wraps a native `WKWebView` in hand-built AppKit chrome and Liquid Glass. It is one small Rust binary — no Electron, CEF, Tauri, web UI, private WebKit APIs or feature flags — so pages render with Safari's engine while the browser around them stays out of the way.

## Why Flint

- **Native from top to bottom.** Rust, AppKit and the system WebKit engine. Tabs are real AppKit views, and dialogs and Settings are native.
- **Quiet Liquid Glass.** A floating glass header, active-tab glass and centered address pill. Spring motion runs only while something is moving, then stops. Reduce Motion and Reduce Transparency are respected.
- **Fast by default.** KVO drives title, URL, progress and back/forward state instead of polling. Restored tabs load lazily, and an idle window schedules no periodic UI work.
- **Made for everyday browsing.** Persistent logins and cookies, session restore, history, bookmarks, downloads, a conservative content blocker with per-site exceptions, find in page, printing, zoom and two-finger swipe navigation.

## Run

Requires macOS 26 or later.

```sh
git clone https://github.com/thaqifT/Flint.git
cd Flint
./scripts/bundle.sh
open Flint.app
```

Or run straight from Cargo:

```sh
cargo run --release
```

<details>
<summary>Keyboard shortcuts</summary>

| Action | Shortcut |
| --- | --- |
| Focus address bar | `⌘L` |
| New / close tab | `⌘T` / `⌘W` |
| Reopen closed tab | `⇧⌘T` |
| Next / previous tab | `⌃Tab` / `⌃⇧Tab` |
| Reload / stop | `⌘R` / `⌘.` |
| Back / forward | `⌘[` / `⌘]` |
| Find in page | `⌘F` |
| Bookmark page | `⌘D` |
| Tab overview | `⇧⌘\` |
| Downloads | `⌥⌘L` |
| Print | `⌘P` |
| Settings | `⌘,` |
| Zoom in / out / reset | `⌘+` / `⌘−` / `⌘0` |
| Window full screen | `⌃⌘F` |

</details>

<details>
<summary>Project layout</summary>

```text
src/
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
scripts/
  bundle.sh           builds and ad-hoc signs Flint.app
  make_icon.swift     generates AppIcon.icns from the SVG source
```

</details>

<p align="center">
  <sub>Rust · AppKit · WKWebView · macOS 26+</sub><br>
  Built by Thaqif · <a href="https://github.com/thaqifT">@thaqifT</a>
</p>
