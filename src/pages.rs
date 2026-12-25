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

/// Friendly offline / failed-navigation page. Uses Flint's app icon, ambient
/// color field, and glass card so error states feel like part of the browser
/// rather than a generic WebKit page. Follows the system light/dark appearance
/// via `color-scheme`. The Retry button is a `flint-retry:` link intercepted by
/// the navigation delegate, so no page script or privileged API is involved.
pub fn error_page(url: &str, detail: &str) -> String {
    let raw_url = url;
    let escaped_url = escape_html(raw_url);
    let detail = escape_html(detail);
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
        format!(
            r#"<div class="url"><span class="url-dot" aria-hidden="true"></span><span>{escaped_url}</span></div>"#
        )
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
  .actions { margin: 22px 0 0; }
  a.retry {
    display: inline-flex; align-items: center; justify-content: center;
    min-width: 132px; padding: 9px 24px; border-radius: 999px;
    background: AccentColor; color: AccentColorText; text-decoration: none;
    font-weight: 600; font-size: 13.5px; letter-spacing: -0.01em;
    box-shadow: 0 1px 2px rgba(0,0,0,.16),
      0 8px 22px color-mix(in srgb, AccentColor 28%, transparent);
    -webkit-user-select: none; user-select: none;
    transition: transform 120ms ease, filter 120ms ease, opacity 120ms ease;
  }
  a.retry:hover { filter: brightness(1.06); }
  a.retry:active { transform: scale(.97); opacity: .86; }
  a.retry:focus-visible {
    outline: 3px solid color-mix(in srgb, AccentColor 40%, transparent);
    outline-offset: 3px;
  }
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
<title>Can't open this page</title>
<style>
  :root {{
    color-scheme: light dark;
    --bg: #f4f5f8;
    --text: #161a21;
    --secondary: rgba(22, 26, 33, .62);
    --card-bg: rgba(255, 255, 255, .72);
    --card-solid: #ffffff;
    --card-border: rgba(22, 28, 40, .10);
    --card-shadow: 0 28px 70px rgba(23, 31, 46, .16),
      0 2px 8px rgba(23, 31, 46, .06), inset 0 1px 0 rgba(255, 255, 255, .9);
    --chip-bg: rgba(22, 26, 33, .055);
    --chip-border: rgba(22, 26, 33, .08);
    --ember: #d97706;
    --ember-halo: rgba(217, 119, 6, .16);
    --glow-blue: rgba(10, 132, 255, .22);
    --glow-purple: rgba(147, 92, 246, .18);
    --glow-teal: rgba(20, 158, 174, .17);
    --glow-pink: rgba(235, 99, 154, .13);
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{
      --bg: #111319;
      --text: #f5f6f8;
      --secondary: rgba(245, 246, 248, .68);
      --card-bg: rgba(28, 31, 39, .70);
      --card-solid: #1b1e25;
      --card-border: rgba(255, 255, 255, .11);
      --card-shadow: 0 30px 80px rgba(0, 0, 0, .48),
        0 2px 10px rgba(0, 0, 0, .35), inset 0 1px 0 rgba(255, 255, 255, .08);
      --chip-bg: rgba(255, 255, 255, .065);
      --chip-border: rgba(255, 255, 255, .09);
      --ember: #f3a43b;
      --ember-halo: rgba(243, 164, 59, .16);
      --glow-blue: rgba(64, 156, 255, .22);
      --glow-purple: rgba(163, 121, 255, .21);
      --glow-teal: rgba(46, 186, 200, .17);
      --glow-pink: rgba(241, 104, 165, .14);
    }}
  }}
  * {{ box-sizing: border-box; }}
  html, body {{ min-height: 100%; margin: 0; }}
  body {{
    min-height: 100vh;
    display: flex; align-items: center; justify-content: center;
    padding: 28px 20px;
    background: var(--bg);
    color: var(--text);
    font: 14px/1.5 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
    -webkit-font-smoothing: antialiased;
  }}
  .ambient {{
    position: fixed; inset: 0; pointer-events: none;
    background:
      radial-gradient(48% 54% at 16% 10%, var(--glow-blue), transparent 72%),
      radial-gradient(46% 50% at 86% 12%, var(--glow-purple), transparent 72%),
      radial-gradient(54% 58% at 76% 90%, var(--glow-teal), transparent 74%),
      radial-gradient(46% 50% at 10% 88%, var(--glow-pink), transparent 72%);
  }}
  .card {{
    position: relative; z-index: 1;
    width: min(100%, 472px);
    padding: 32px 32px 30px;
    text-align: center;
    background: var(--card-bg);
    border: 1px solid var(--card-border);
    border-radius: 26px;
    box-shadow: var(--card-shadow);
    -webkit-backdrop-filter: blur(24px) saturate(160%);
    backdrop-filter: blur(24px) saturate(160%);
  }}
  .mark {{
    display: block;
    width: 78px; height: 78px;
    margin: 0 auto 14px;
    filter: drop-shadow(0 10px 18px rgba(16, 23, 36, .22));
  }}
  .eyebrow {{
    margin: 0 0 9px;
    font-size: 10.5px; font-weight: 700;
    letter-spacing: .16em; text-transform: uppercase;
    color: var(--secondary);
  }}
  h1 {{
    margin: 0;
    font-size: 24px; font-weight: 680; line-height: 1.2;
    letter-spacing: -0.022em;
  }}
  .url {{
    display: inline-flex; align-items: flex-start; justify-content: center; gap: 8px;
    max-width: 100%; margin: 14px auto 0;
    padding: 7px 12px;
    border-radius: 10px;
    background: var(--chip-bg);
    border: 1px solid var(--chip-border);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 11.5px; line-height: 1.45; color: var(--secondary);
    word-break: break-all; text-align: left;
  }}
  .url-dot {{
    flex: none; width: 6px; height: 6px; margin-top: 5px;
    border-radius: 50%;
    background: var(--ember);
    box-shadow: 0 0 0 3px var(--ember-halo);
  }}
  .detail {{
    margin: 16px 0 0;
    font-size: 14.5px; font-weight: 500; line-height: 1.45;
    color: var(--text);
  }}
  .hint {{
    margin: 6px 0 0;
    font-size: 12.5px; line-height: 1.5;
    color: var(--secondary);
  }}
  {retry_css}
  @media (prefers-reduced-transparency: reduce) {{
    .card {{
      background: var(--card-solid);
      -webkit-backdrop-filter: none;
      backdrop-filter: none;
    }}
    .ambient {{ opacity: .45; }}
  }}
</style>
</head>
<body>
  <div class="ambient" aria-hidden="true"></div>
  <main class="card">
    <svg class="mark" viewBox="0 0 1024 1024" role="img" aria-label="Flint">
      <defs>
        <radialGradient id="flintStudioBg" cx="42%" cy="22%" r="82%" fx="42%" fy="22%">
          <stop offset="0%" stop-color="#FFFFFF"/>
          <stop offset="52%" stop-color="#F1F3F7"/>
          <stop offset="100%" stop-color="#DCE1EA"/>
        </radialGradient>
        <linearGradient id="flintFacetTL" x1="224" y1="224" x2="512" y2="512" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#3B4559"/>
          <stop offset="100%" stop-color="#252C3B"/>
        </linearGradient>
        <linearGradient id="flintFacetTR" x1="512" y1="224" x2="800" y2="512" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#2B3344"/>
          <stop offset="100%" stop-color="#1B212E"/>
        </linearGradient>
        <linearGradient id="flintFacetBL" x1="224" y1="512" x2="512" y2="800" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#202634"/>
          <stop offset="100%" stop-color="#141924"/>
        </linearGradient>
        <linearGradient id="flintFacetBR" x1="512" y1="512" x2="800" y2="800" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#161B26"/>
          <stop offset="100%" stop-color="#0D1017"/>
        </linearGradient>
        <linearGradient id="flintRimHighlight" x1="224" y1="224" x2="720" y2="720" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.38"/>
          <stop offset="45%" stop-color="#FFFFFF" stop-opacity="0.12"/>
          <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0"/>
        </linearGradient>
        <clipPath id="flintTileClip">
          <rect x="100" y="100" width="824" height="824" rx="185"/>
        </clipPath>
        <clipPath id="flintSparkClip">
          <path fill-rule="evenodd" clip-rule="evenodd"
            d="M512 224 C538 396, 628 486, 800 512 C628 538, 538 628, 512 800 C486 628, 396 538, 224 512 C396 486, 486 396, 512 224 Z M512 388 C499 462, 462 499, 388 512 C462 525, 499 562, 512 636 C525 562, 562 525, 636 512 C562 499, 525 462, 512 388 Z"/>
        </clipPath>
      </defs>
      <g clip-path="url(#flintTileClip)">
        <rect x="100" y="100" width="824" height="824" fill="url(#flintStudioBg)"/>
        <g clip-path="url(#flintSparkClip)">
          <polygon points="512,512 512,200 200,200 200,512" fill="url(#flintFacetTL)"/>
          <polygon points="512,512 512,200 824,200 824,512" fill="url(#flintFacetTR)"/>
          <polygon points="512,512 200,512 200,824 512,824" fill="url(#flintFacetBL)"/>
          <polygon points="512,512 824,512 824,824 512,824" fill="url(#flintFacetBR)"/>
        </g>
        <path d="M224 512 C396 486, 486 396, 512 224 C538 396, 628 486, 800 512"
          fill="none" stroke="url(#flintRimHighlight)" stroke-width="2" stroke-linecap="round"/>
      </g>
    </svg>
    <p class="eyebrow">Flint</p>
    <h1>Can't open this page</h1>
    {url_block}
    <p class="detail">{detail}</p>
    <p class="hint">Check your connection and try again.</p>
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
        assert!(html.contains("aria-label=\"Flint\""));
        assert!(html.contains("Try Again"));
        let empty = error_page("", "x");
        assert!(!empty.contains("flint-retry:"));
        assert!(!empty.contains("class=\"url\""));
    }
}
