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

/// Friendly offline / failed-navigation page. Keeps the minimal Flint look and
/// follows the system light/dark appearance via `color-scheme`. The Retry
/// button is a `flint-retry:` link intercepted by the navigation delegate, so
/// no page script or privileged API is involved.
pub fn error_page(url: &str, detail: &str) -> String {
    let raw_url = url;
    let url = escape_html(raw_url);
    let detail = escape_html(detail);
    let retry_href = if raw_url.trim().is_empty() {
        String::new()
    } else {
        // Encode the original URL (not the HTML-escaped display copy) and then
        // escape the result for safe inclusion in the `href` attribute.
        escape_html(&format!("{RETRY_SCHEME}{}", encode_retry_target(raw_url.trim())))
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
  .actions { margin-top: 22px; }
  a.retry {
    display: inline-block; padding: 7px 20px; border-radius: 999px;
    background: AccentColor; color: AccentColorText; text-decoration: none;
    font-weight: 600; font-size: 13.5px; letter-spacing: -0.01em;
    -webkit-user-select: none; user-select: none;
  }
  a.retry:active { opacity: .82; }"#
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Can't open this page</title>
<style>
  :root {{ color-scheme: light dark; }}
  html, body {{ height: 100%; margin: 0; }}
  body {{
    display: flex; align-items: center; justify-content: center;
    font: 15px/1.55 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
    background: Canvas; color: CanvasText;
  }}
  .card {{ max-width: 460px; padding: 32px; text-align: center; }}
  .glyph {{ font-size: 34px; line-height: 1; margin-bottom: 18px; opacity: .28; }}
  h1 {{ font-size: 22px; font-weight: 650; margin: 0 0 10px; letter-spacing: -0.015em; }}
  p {{ margin: 6px 0; }}
  .url {{
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12px; word-break: break-all;
    color: color-mix(in srgb, CanvasText 58%, transparent);
  }}
  .detail {{ margin-top: 16px; font-size: 12.5px; opacity: .55; }}
  {retry_css}
</style>
</head>
<body>
  <div class="card">
    <div class="glyph">◌</div>
    <h1>Can't open this page</h1>
    <p class="url">{url}</p>
    <p class="detail">{detail}</p>
    <p class="detail">Check your connection and try again.</p>
    {retry_block}
  </div>
</body>
</html>"#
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
        assert!(html.contains("offline &lt;x&gt;"));
        assert!(html.contains("Try Again"));
        assert!(!error_page("", "x").contains("flint-retry:"));
    }
}
