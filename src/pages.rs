//! Embedded HTML shown inside the web view for local error states.

pub const RETRY_SCHEME: &str = "flint-retry:";

const DEFAULT_HEADING: &str = "Flint couldn’t open this page";

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Percent-encode a URL for the custom-retry link (RFC 3986 unreserved kept).
pub fn encode_retry_target(url: &str) -> String {
    let mut out = String::with_capacity(url.len() * 3);
    for b in url.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decode the target of a `flint-retry:` link.
pub fn decode_retry_target(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix(RETRY_SCHEME)?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Native failed-navigation page for Flint. A compact, non-scrolling state is
/// centered in the web view on a flat porcelain (light) or obsidian (dark)
/// surface: Flint's fractured-spark mark, a plain heading and reason, the
/// failed URL in quiet monospace, and one Try Again action. No scripts,
/// external resources, or diagnostic claims beyond recognized errors. Retry
/// remains a `flint-retry:` link intercepted by the navigation delegate and is
/// omitted when there is no URL to retry.
pub fn error_page(url: &str, detail: &str) -> String {
    let raw_url = url.trim();
    let escaped_url = escape_html(raw_url);
    let detail_trimmed = detail.trim();
    let lower = detail.to_ascii_lowercase();

    let invalid_url = lower.contains("address is not valid")
        || lower.contains("invalid url")
        || lower.contains("unsupported url")
        || lower.contains("url can't be shown")
        || lower.contains("url can’t be shown");
    let offline = lower.contains("offline")
        || lower.contains("not connected to the internet")
        || lower.contains("internet connection appears");
    let timed_out = lower.contains("timed out") || lower.contains("timeout");
    let host_missing = lower.contains("specified hostname")
        || lower.contains("hostname could not be found")
        || lower.contains("could not find the server")
        || lower.contains("could not resolve")
        || lower.contains("name not resolved")
        || lower.contains("host not found");
    let certificate = lower.contains("certificate")
        || lower.contains("server trust")
        || lower.contains("secure connection")
        || lower.contains("ssl");
    let refused = lower.contains("refused")
        || lower.contains("could not connect")
        || lower.contains("cannot connect");

    let (heading, reason) = if invalid_url {
        (
            "That address doesn’t look right",
            "Check the address for typos, then try again.".to_string(),
        )
    } else if offline {
        (
            "You’re offline",
            "Connect to the internet, then try again.".to_string(),
        )
    } else if timed_out {
        (
            DEFAULT_HEADING,
            "The server took too long to respond.".to_string(),
        )
    } else if host_missing {
        (
            DEFAULT_HEADING,
            "The server’s address couldn’t be found.".to_string(),
        )
    } else if certificate {
        (
            "This connection isn’t secure",
            "A secure connection couldn’t be established.".to_string(),
        )
    } else if refused {
        (
            DEFAULT_HEADING,
            "The server refused the connection.".to_string(),
        )
    } else if detail_trimmed.is_empty() {
        (DEFAULT_HEADING, "The page didn’t load.".to_string())
    } else {
        (DEFAULT_HEADING, escape_html(detail_trimmed))
    };

    let retry_href = if raw_url.is_empty() {
        String::new()
    } else {
        // Encode the original URL (not the HTML-escaped display copy) and then
        // escape the result for safe inclusion in the `href` attribute.
        escape_html(&format!(
            "{RETRY_SCHEME}{}",
            encode_retry_target(raw_url)
        ))
    };
    let has_retry = !retry_href.is_empty();
    let url_block = if has_retry {
        format!(r#"<p class="url">{escaped_url}</p>"#)
    } else {
        String::new()
    };
    let actions = if has_retry {
        format!(
            r#"<div class="actions"><a class="retry" href="{retry_href}">Try Again</a></div>"#
        )
    } else {
        String::new()
    };

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{heading}</title>
<style>{css}</style>
</head>
<body>
  <main class="error">
    <svg class="mark" viewBox="176 176 672 672" aria-hidden="true" focusable="false">
      <defs>
        <path id="flint-spark" fill-rule="evenodd" d="M512 224 C538 396 628 486 800 512 C628 538 538 628 512 800 C486 628 396 538 224 512 C396 486 486 396 512 224 Z M512 388 C499 462 462 499 388 512 C462 525 499 562 512 636 C525 562 562 525 636 512 C562 499 525 462 512 388 Z"/>
        <mask id="flint-break">
          <rect width="1024" height="1024" fill="white"/>
          <polygon points="560,120 660,120 464,904 364,904" fill="black"/>
        </mask>
      </defs>
      <use href="#flint-spark" mask="url(#flint-break)" fill="currentColor"/>
    </svg>
    <h1>{heading}</h1>
    <p class="reason">{reason}</p>
    {url_block}
    {actions}
  </main>
</body>
</html>"##,
        heading = heading,
        css = ERROR_PAGE_CSS,
        reason = reason,
        url_block = url_block,
        actions = actions,
    )
}

const ERROR_PAGE_CSS: &str = r#"
  :root {
    color-scheme: light dark;
    --bg: #f5f6f8;
    --ink: #171c26;
    --text: #4d5768;
    --url: #5c6779;
    --icon: #1f2633;
    --button-bg: #1b2330;
    --button-bg-hover: #2a3446;
    --button-bg-active: #121823;
    --button-text: #f8fafc;
    --focus: rgba(0, 113, 227, .45);
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --bg: #141820;
      --ink: #f1f4f8;
      --text: #a7b0bf;
      --url: #8c97a9;
      --icon: #e6ebf2;
      --button-bg: #eef1f6;
      --button-bg-hover: #ffffff;
      --button-bg-active: #d5dce7;
      --button-text: #141820;
      --focus: rgba(90, 169, 255, .65);
    }
  }
  * { box-sizing: border-box; }
  html, body { height: 100%; margin: 0; overflow: hidden; overscroll-behavior: none; }
  body {
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: clamp(104px, 26vh, 260px) 24px 32px;
    background: var(--bg);
    color: var(--text);
    font: 15px/1.5 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
    -webkit-font-smoothing: antialiased;
    -webkit-text-size-adjust: 100%;
  }
  .error {
    width: 100%;
    max-width: 460px;
    text-align: left;
  }
  .mark {
    display: block;
    width: 36px;
    height: 36px;
    margin: 0 0 20px;
    color: var(--icon);
    -webkit-user-select: none;
    user-select: none;
  }
  h1 {
    margin: 0;
    color: var(--ink);
    font-size: 26px;
    font-weight: 600;
    line-height: 1.24;
    letter-spacing: -0.024em;
    overflow-wrap: anywhere;
    text-wrap: balance;
  }
  .reason {
    margin: 9px 0 0;
    color: var(--text);
    font-size: 15px;
    line-height: 1.5;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    overflow: hidden;
  }
  .url {
    margin: 11px 0 0;
    color: var(--url);
    font-family: ui-monospace, "SF Mono", SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    line-height: 1.5;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    overflow: hidden;
  }
  .actions { margin-top: 24px; }
  a.retry {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    height: 38px;
    padding: 0 18px;
    border-radius: 9px;
    background: var(--button-bg);
    color: var(--button-text);
    font-size: 14px;
    font-weight: 600;
    letter-spacing: -0.01em;
    text-decoration: none;
    -webkit-user-select: none;
    user-select: none;
    transition: background-color 120ms ease;
  }
  a.retry:hover { background: var(--button-bg-hover); }
  a.retry:active { background: var(--button-bg-active); }
  a.retry:focus-visible {
    outline: 3px solid var(--focus);
    outline-offset: 2px;
  }
  @media (prefers-contrast: more) {
    :root {
      --bg: #ffffff;
      --ink: #000000;
      --text: #1a1f29;
      --url: #1a1f29;
      --icon: #000000;
      --button-bg: #000000;
      --button-bg-hover: #000000;
      --button-bg-active: #000000;
      --button-text: #ffffff;
    }
  }
  @media (prefers-contrast: more) and (prefers-color-scheme: dark) {
    :root {
      --bg: #0d1016;
      --ink: #ffffff;
      --text: #f2f5f9;
      --url: #e0e6ef;
      --icon: #ffffff;
      --button-bg: #ffffff;
      --button-bg-hover: #ffffff;
      --button-bg-active: #ffffff;
      --button-text: #0d1016;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    a.retry { transition: none; }
  }
  @media (max-width: 420px) {
    body {
      padding-left: 20px;
      padding-right: 20px;
    }
    h1 { font-size: 23px; }
  }
  @media (max-height: 360px) {
    body {
      padding-top: 32px;
      padding-bottom: 20px;
    }
    .mark { width: 28px; height: 28px; margin-bottom: 14px; }
    h1 { font-size: 21px; }
    .reason { margin-top: 6px; font-size: 14px; }
    .url { margin-top: 6px; font-size: 12px; }
    .actions { margin-top: 16px; }
    a.retry { height: 34px; font-size: 13px; }
  }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_target_round_trips() {
        let url = "https://example.com/a b?x=1&y=é";
        let encoded = encode_retry_target(url);
        assert!(!encoded.contains(' ') && !encoded.contains('é'));
        let href = format!("{RETRY_SCHEME}{encoded}");
        assert_eq!(decode_retry_target(&href).as_deref(), Some(url));
        assert_eq!(decode_retry_target("https://example.com"), None);
        assert_eq!(decode_retry_target("flint-retry:%ZZ"), None);
    }

    #[test]
    fn error_page_has_retry_link_and_escapes() {
        let html = error_page(
            "https://example.com/?a=1&b=2",
            "The network connection was lost.",
        );
        assert!(html.contains("flint-retry:https%3A%2F%2Fexample.com%2F%3Fa%3D1%26b%3D2"));
        assert!(html.contains("https://example.com/?a=1&amp;b=2"));
        assert!(html.contains("The network connection was lost."));
        assert!(html.contains("<h1>Flint couldn’t open this page</h1>"));
        assert!(html.contains(">Try Again</a>"));
        assert_eq!(html.matches("href=\"").count(), 2);
        assert_eq!(html.matches("<a ").count(), 1);
        assert!(!html.contains("<script"));

        let escaped = error_page(
            "https://example.com/?a=1&b=2",
            "The connection <x> was lost.",
        );
        assert!(escaped.contains("The connection &lt;x&gt; was lost."));
        assert!(!escaped.contains("<x>"));

        let attr = error_page(
            "https://example.com/\" onmouseover=\"x",
            "The network connection was lost.",
        );
        assert!(!attr.contains("\" onmouseover=\"x"));
        assert!(attr.contains("&quot; onmouseover=&quot;x"));

        let empty = error_page("", "x");
        assert!(!empty.contains("flint-retry:"));
        assert!(!empty.contains("class=\"url\""));
        assert!(!empty.contains("class=\"actions\""));
        assert!(!empty.contains("Try Again"));
        assert!(empty.contains("<h1>Flint couldn’t open this page</h1>"));
        assert!(empty.contains("<p class=\"reason\">x</p>"));

        let blank = error_page("   ", "x");
        assert!(!blank.contains("flint-retry:"));
        assert!(!blank.contains("class=\"actions\""));
    }

    #[test]
    fn error_page_maps_common_errors() {
        let refused = error_page("http://localhost:56383/", "Could not connect to the server.");
        assert!(refused.contains("<h1>Flint couldn’t open this page</h1>"));
        assert!(refused.contains("<p class=\"reason\">The server refused the connection.</p>"));

        let dns = error_page(
            "https://missing.example/path",
            "A server with the specified hostname could not be found.",
        );
        assert!(dns.contains(
            "<p class=\"reason\">The server’s address couldn’t be found.</p>"
        ));

        let timed = error_page("https://slow.example/", "The request timed out.");
        assert!(timed.contains(
            "<p class=\"reason\">The server took too long to respond.</p>"
        ));

        let offline = error_page(
            "https://example.com/",
            "The Internet connection appears to be offline.",
        );
        assert!(offline.contains("<h1>You’re offline</h1>"));
        assert!(offline.contains("<title>You’re offline</title>"));
        assert!(offline.contains(
            "<p class=\"reason\">Connect to the internet, then try again.</p>"
        ));
        assert!(offline.contains("Try Again"));

        let invalid = error_page("http://exa mple", "The address is not valid.");
        assert!(invalid.contains("<h1>That address doesn’t look right</h1>"));
        assert!(invalid.contains(
            "<p class=\"reason\">Check the address for typos, then try again.</p>"
        ));

        let cert = error_page(
            "https://self-signed.example/",
            "The certificate for this server is invalid.",
        );
        assert!(cert.contains("<h1>This connection isn’t secure</h1>"));
        assert!(cert.contains(
            "<p class=\"reason\">A secure connection couldn’t be established.</p>"
        ));

        let unknown = error_page("https://example.com/", "  Something unexpected stopped the load.  ");
        assert!(unknown.contains(
            "<p class=\"reason\">Something unexpected stopped the load.</p>"
        ));

        let blank_detail = error_page("https://example.com/", "   ");
        assert!(blank_detail.contains("<p class=\"reason\">The page didn’t load.</p>"));
    }

    #[test]
    fn error_page_is_minimal_and_adaptive() {
        let html = error_page("http://localhost:8080/missing", "Could not connect to the server.");
        assert!(html.contains("color-scheme: light dark"));
        assert!(html.contains("prefers-color-scheme: dark"));
        assert!(html.contains("prefers-contrast: more"));
        assert!(html.contains("prefers-reduced-motion: reduce"));
        assert!(html.contains("overflow: hidden"));
        assert!(html.contains("overscroll-behavior: none"));
        assert!(html.contains("overflow-wrap: anywhere"));
        assert!(html.contains("align-items: flex-start"));
        assert!(html.contains("padding: clamp(104px, 26vh, 260px) 24px 32px"));
        assert!(html.contains("max-width: 460px"));
        assert!(!html.contains("grid"));
        // Flint's own fractured-spark mark, not a third-party broken-page glyph.
        assert!(html.contains("id=\"flint-spark\""));
        assert!(html.contains("id=\"flint-break\""));
        assert!(html.contains("use href=\"#flint-spark\""));
        // Native, restrained palette and type scale; no Chrome-style error-page cues.
        assert!(html.contains("height: 38px"));
        assert!(html.contains("font-size: 26px"));
        assert!(!html.contains("This site can’t be reached"));
        assert!(!html.contains("ERR_"));
        assert!(!html.contains("Try:"));
        assert!(!html.contains("Reload"));
        assert!(!html.contains("#1a73e8"));
        assert!(!html.contains("#8ab4f8"));
        assert!(!html.contains("backdrop-filter"));
        assert!(!html.contains("radial-gradient"));
        assert!(!html.contains("linear-gradient"));
        assert!(!html.contains("class=\"card\""));
        assert!(!html.contains("class=\"ambient\""));
        assert!(!html.contains("<script"));
    }
}
