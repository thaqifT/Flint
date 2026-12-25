//! Embedded HTML shown inside the web view for local error states.

pub const RETRY_SCHEME: &str = "flint-retry:";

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

/// Minimal failed-navigation page inspired by Chrome's plain error layout
/// and refined with native Apple typography and system colors. Content is a
/// single centered column on a flat adaptive surface: a quiet line glyph,
/// concise copy, the failed URL, and one Retry action. No ambient fields,
/// glass cards, scripts, or privileged APIs. Follows the system light/dark
/// appearance via `color-scheme`. The Retry button is a `flint-retry:` link
/// intercepted by the navigation delegate.
pub fn error_page(url: &str, detail: &str) -> String {
    let raw_url = url;
    let escaped_url = escape_html(raw_url);
    let escaped_detail = escape_html(detail);
    let hint = if detail.to_ascii_lowercase().contains("address") {
        "Check the address for typos, then try again."
    } else {
        "Check your connection and try again."
    };
    let retry_href = if raw_url.trim().is_empty() {
        String::new()
    } else {
        // Encode the original URL (not the HTML-escaped display copy) and then
        // escape the result for safe inclusion in the `href` attribute.
        escape_html(&format!("{RETRY_SCHEME}{}", encode_retry_target(raw_url.trim())))
    };
    let url_block = if raw_url.trim().is_empty() {
        String::new()
    } else {
        format!(r#"<p class="url">{escaped_url}</p>"#)
    };
    let retry_block = if retry_href.is_empty() {
        String::new()
    } else {
        format!(
            r#"<p class="actions"><a class="retry" href="{retry_href}">Try Again</a></p>"#
        )
    };
    let retry_css = if retry_href.is_empty() {
        ""
    } else {
        r#"
  .actions { margin: 28px 0 0; }
  a.retry {
    display: inline-flex; align-items: center; justify-content: center;
    min-width: 148px; height: 44px; padding: 0 26px; border-radius: 999px;
    background: var(--button-bg); color: var(--button-text); text-decoration: none;
    font-size: 15px; font-weight: 600; letter-spacing: -0.012em;
    -webkit-user-select: none; user-select: none;
    transition: background-color 120ms ease, transform 120ms ease;
  }
  a.retry:hover { background: var(--button-bg-hover); }
  a.retry:active { background: var(--button-bg-active); transform: scale(.98); }
  a.retry:focus-visible { outline: 3px solid var(--focus); outline-offset: 3px; }
  @media (prefers-reduced-motion: reduce) {
    a.retry { transition: none; }
    a.retry:active { transform: none; }
  }"#
    };
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Can’t open this page</title>
<style>
  :root {{
    color-scheme: light dark;
    --bg: #f5f5f7;
    --text: #1d1d1f;
    --secondary: #6e6e73;
    --icon: #6e6e73;
    --icon-bg: rgba(0, 0, 0, .045);
    --icon-border: rgba(0, 0, 0, .06);
    --button-bg: #0071e3;
    --button-bg-hover: #0077ed;
    --button-bg-active: #0068d1;
    --button-text: #ffffff;
    --focus: rgba(0, 113, 227, .38);
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{
      --bg: #1c1c1e;
      --text: #f5f5f7;
      --secondary: #a1a1a6;
      --icon: #a1a1a6;
      --icon-bg: rgba(255, 255, 255, .065);
      --icon-border: rgba(255, 255, 255, .075);
      --button-bg: #0a84ff;
      --button-bg-hover: #1a8fff;
      --button-bg-active: #0077ed;
    }}
  }}
  * {{ box-sizing: border-box; }}
  html, body {{ min-height: 100%; margin: 0; }}
  body {{
    min-height: 100vh;
    display: flex; align-items: center; justify-content: center;
    padding: 56px clamp(28px, 6vw, 72px);
    background: var(--bg);
    color: var(--text);
    font: 14px/1.5 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
    -webkit-font-smoothing: antialiased;
  }}
  .error {{
    width: 100%;
    max-width: 480px;
    text-align: center;
  }}
  .glyph {{
    display: block;
    width: 80px; height: 80px;
    padding: 14px;
    margin: 0 auto 24px;
    border: 1px solid var(--icon-border);
    border-radius: 23px;
    background: var(--icon-bg);
    color: var(--icon);
  }}
  h1 {{
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", "SF Pro Text", system-ui, sans-serif;
    font-size: 32px; font-weight: 600; line-height: 1.14;
    letter-spacing: -0.028em;
    text-wrap: balance;
  }}
  .detail {{
    margin: 14px 0 0;
    font-size: 16.5px; font-weight: 500; line-height: 1.4;
    letter-spacing: -0.012em;
    color: var(--text);
    text-wrap: balance;
  }}
  .url {{
    max-width: 460px;
    margin: 12px auto 0;
    font-size: 12.5px; line-height: 1.55;
    color: var(--secondary);
    overflow-wrap: anywhere;
    text-wrap: pretty;
  }}
  .hint {{
    max-width: 360px;
    margin: 26px auto 0;
    font-size: 14px; line-height: 1.45;
    color: var(--secondary);
    text-wrap: balance;
  }}
  {retry_css}
  @media (prefers-contrast: more) {{
    .glyph {{ color: var(--text); border-color: var(--text); background: transparent; }}
    .url, .hint {{ color: var(--text); }}
  }}
  @media (max-width: 520px) {{
    body {{ padding: 40px 24px; }}
    .glyph {{ width: 68px; height: 68px; padding: 11px; border-radius: 20px; margin-bottom: 20px; }}
    h1 {{ font-size: 27px; }}
    .detail {{ font-size: 15px; }}
  }}
</style>
</head>
<body>
  <main class="error">
    <svg class="glyph" viewBox="0 0 40 40" role="img" aria-label="Page unavailable">
      <path fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"
        d="M11.5 5h10.6L29.5 12.4V33a2 2 0 0 1-2 2h-16a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2Z"/>
      <path fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"
        d="M22 5v5.4a2 2 0 0 0 2 2h5.5"/>
      <path fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"
        d="M20.5 18.5v5.5"/>
      <circle cx="20.5" cy="28.5" r="1" fill="currentColor"/>
    </svg>
    <h1>Can’t open this page</h1>
    <p class="detail">{escaped_detail}</p>
    {url_block}
    <p class="hint">{hint}</p>
    {retry_block}
  </main>
</body>
</html>"##
    )
}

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
        let html = error_page("https://example.com/?a=1&b=2", "offline <x>");
        assert!(html.contains("flint-retry:https%3A%2F%2Fexample.com%2F%3Fa%3D1%26b%3D2"));
        assert!(html.contains("https://example.com/?a=1&amp;b=2"));
        assert!(html.contains("offline &lt;x&gt;"));
        assert!(html.contains("aria-label=\"Page unavailable\""));
        assert!(html.contains("Can’t open this page"));
        assert!(html.contains("Try Again"));
        let empty = error_page("", "x");
        assert!(!empty.contains("flint-retry:"));
        assert!(!empty.contains("class=\"url\""));
        assert!(!empty.contains("class=\"actions\""));
    }

    #[test]
    fn error_page_is_minimal_and_adaptive() {
        let html = error_page("http://localhost:8080/missing", "Could not connect to the server.");
        assert!(html.contains("color-scheme: light dark"));
        assert!(html.contains("prefers-color-scheme: dark"));
        assert!(html.contains("prefers-reduced-motion: reduce"));
        assert!(html.contains("overflow-wrap: anywhere"));
        assert!(html.contains("align-items: center; justify-content: center"));
        assert!(html.contains("text-align: center"));
        assert!(!html.contains("backdrop-filter"));
        assert!(!html.contains("radial-gradient"));
        assert!(!html.contains("class=\"card\""));
        assert!(!html.contains("class=\"ambient\""));
        assert!(!html.contains("<script"));
    }
}
