//! Representative page-color extraction and header palette derivation.
//!
//! The header's ambient glass bed borrows its color fields from the active
//! page instead of a fixed palette. Page color comes from three inexpensive
//! sources, in order of visual authority:
//!
//! 1. A small `WKWebView` snapshot, analysed for its dominant chromatic hue.
//! 2. `meta[name="theme-color"]` and the computed root background colors,
//!    read with a short page script when the snapshot has no chromatic pixels.
//! 3. A quiet neutral bed when the page has no useful chromatic color.
//!
//! Colors are sampled and described in sRGB-like component space; only hue
//! and colorfulness seed the palette, whose lightness and saturation are
//! chosen for the current light or dark appearance at draw time.

use std::ptr;

use objc2::AllocAnyThread;
use objc2_app_kit::{
    NSBitmapImageRep, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSImageInterpolation,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

/// Quiet cool seed for the native start page's near-neutral canvas.
pub const START_PAGE_TINT: TintSeed = TintSeed {
    hue: 220.0,
    saturation: 0.22,
};

/// Script used when a visible snapshot has no chromatic pixels: return the
/// declared theme color and the computed root/body background colors, one per
/// line, so Rust can choose the first chromatic one.
pub const PAGE_COLOR_PROBE_JS: &str = r#"(()=>{const out=[];const add=v=>{if(v&&String(v).trim())out.push(String(v).trim());};try{document.querySelectorAll('meta[name="theme-color" i]').forEach(m=>add(m.getAttribute('content')));}catch(e){}try{const html=document.documentElement;if(html){add(getComputedStyle(html).backgroundColor);if(document.body)add(getComputedStyle(document.body).backgroundColor);}}catch(e){}return out.join('\n');})()"#;

const MIN_CHROMA: f64 = 0.055;
const MIN_SATURATION: f64 = 0.10;
const HUE_BIN_COUNT: usize = 24;

/// Hue (degrees, 0..360) and HSV-style colorfulness (0..1) of a representative
/// page color. Only these two values are needed to derive a header palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TintSeed {
    pub hue: f64,
    pub saturation: f64,
}

impl TintSeed {
    pub fn new(hue: f64, saturation: f64) -> Self {
        Self {
            hue: if hue.is_finite() {
                hue.rem_euclid(360.0)
            } else {
                0.0
            },
            saturation: if saturation.is_finite() {
                saturation.clamp(0.0, 1.0)
            } else {
                0.0
            },
        }
    }
}

/// Per-tab state for the adaptive header tint. Async snapshots and script
/// probes carry a generation token; navigation changes and error pages bump
/// it, so stale work from an earlier page can never repaint the header.
#[derive(Clone, Debug, Default)]
pub struct TintTracker {
    /// Displayed tint seed; `None` is the quiet neutral header used for
    /// unknown, error, and grayscale pages.
    pub seed: Option<TintSeed>,
    url: String,
    pending: bool,
    resolved: bool,
    seq: u64,
}

impl TintTracker {
    /// Forget any in-flight probe and cached URL association when a new
    /// navigation begins, while keeping the last seed on screen until the new
    /// page resolves.
    pub fn invalidate(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.url.clear();
        self.pending = false;
        self.resolved = false;
    }

    /// Error pages use the neutral header and must ignore stale snapshots.
    pub fn reset_neutral(&mut self) {
        self.seed = None;
        self.invalidate();
    }

    /// Reserve this URL for sampling if it has not already been requested or
    /// resolved. Returns the generation token for the async completions.
    pub fn begin(&mut self, url: &str) -> Option<u64> {
        let url = url.trim();
        if url.is_empty() || url == "about:blank" {
            return None;
        }
        if self.url == url && (self.pending || self.resolved) {
            return None;
        }
        self.seq = self.seq.wrapping_add(1);
        self.url = url.to_string();
        self.pending = true;
        self.resolved = false;
        Some(self.seq)
    }

    /// Apply an async probe result if it still belongs to the latest request.
    pub fn finish(&mut self, seq: u64, seed: Option<TintSeed>) -> bool {
        if seq != self.seq || !self.pending {
            return false;
        }
        self.pending = false;
        self.resolved = true;
        self.seed = seed;
        true
    }

    /// Whether the active tab should start sampling this URL.
    pub fn needs_sample(&self, url: &str) -> bool {
        let url = url.trim();
        if url.is_empty() || url == "about:blank" {
            return false;
        }
        !(self.url == url && (self.pending || self.resolved))
    }
}

/// One radial color field painted behind the header glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeaderLobeColor {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub alpha: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsl {
    hue: f64,
    saturation: f64,
    lightness: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgba {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

#[derive(Clone, Copy, Default)]
struct HueBin {
    weight: f64,
    saturation: f64,
    sin_sum: f64,
    cos_sum: f64,
}

fn rgb_to_hsl(rgb: Rgb) -> Hsl {
    let max = rgb.r.max(rgb.g).max(rgb.b);
    let min = rgb.r.min(rgb.g).min(rgb.b);
    let chroma = max - min;
    let lightness = (max + min) * 0.5;
    if chroma <= f64::EPSILON {
        return Hsl {
            hue: 0.0,
            saturation: 0.0,
            lightness,
        };
    }
    let saturation = if lightness > 0.5 {
        chroma / (2.0 - max - min)
    } else {
        chroma / (max + min)
    };
    let sector = if max == rgb.r {
        ((rgb.g - rgb.b) / chroma).rem_euclid(6.0)
    } else if max == rgb.g {
        (rgb.b - rgb.r) / chroma + 2.0
    } else {
        (rgb.r - rgb.g) / chroma + 4.0
    };
    Hsl {
        hue: (sector * 60.0).rem_euclid(360.0),
        saturation: saturation.clamp(0.0, 1.0),
        lightness: lightness.clamp(0.0, 1.0),
    }
}

fn hsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> Rgb {
    let h = hue.rem_euclid(360.0) / 360.0;
    let s = saturation.clamp(0.0, 1.0);
    let l = lightness.clamp(0.0, 1.0);
    if s <= f64::EPSILON {
        return Rgb { r: l, g: l, b: l };
    }
    fn hue_channel(p: f64, q: f64, mut t: f64) -> f64 {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    Rgb {
        r: hue_channel(p, q, h + 1.0 / 3.0).clamp(0.0, 1.0),
        g: hue_channel(p, q, h).clamp(0.0, 1.0),
        b: hue_channel(p, q, h - 1.0 / 3.0).clamp(0.0, 1.0),
    }
}

/// Convert a color to a header seed if it is colorful enough to read as an
/// intentional page color instead of neutral chrome.
fn seed_from_rgb(r: f64, g: f64, b: f64) -> Option<TintSeed> {
    let rgb = Rgb {
        r: r.clamp(0.0, 1.0),
        g: g.clamp(0.0, 1.0),
        b: b.clamp(0.0, 1.0),
    };
    let max = rgb.r.max(rgb.g).max(rgb.b);
    let min = rgb.r.min(rgb.g).min(rgb.b);
    let chroma = max - min;
    if chroma < MIN_CHROMA || max <= f64::EPSILON {
        return None;
    }
    // HSV-style saturation keeps pale tints gentle and vivid fills strong.
    let saturation = (chroma / max).clamp(0.0, 1.0);
    if saturation < MIN_SATURATION {
        return None;
    }
    let hsl = rgb_to_hsl(rgb);
    Some(TintSeed::new(hsl.hue, saturation))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_rgb_component(part: &str) -> Option<f64> {
    if let Some(percent) = part.strip_suffix('%') {
        percent
            .parse::<f64>()
            .ok()
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        part.parse::<f64>()
            .ok()
            .map(|v| (v / 255.0).clamp(0.0, 1.0))
    }
}

fn parse_unit_component(part: &str) -> Option<f64> {
    if let Some(percent) = part.strip_suffix('%') {
        percent
            .parse::<f64>()
            .ok()
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        part.parse::<f64>()
            .ok()
            .map(|v| v.clamp(0.0, 1.0))
    }
}

fn parse_alpha(part: &str) -> Option<f64> {
    parse_unit_component(part)
}

fn named_color(name: &str) -> Option<Rgba> {
    let channels = |r: u8, g: u8, b: u8| Rgba {
        r: r as f64 / 255.0,
        g: g as f64 / 255.0,
        b: b as f64 / 255.0,
        a: 1.0,
    };
    Some(match name {
        "transparent" => Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        },
        "aliceblue" => channels(240, 248, 255),
        "antiquewhite" => channels(250, 235, 215),
        "aqua" | "cyan" => channels(0, 255, 255),
        "aquamarine" => channels(127, 255, 212),
        "azure" => channels(240, 255, 255),
        "beige" => channels(245, 245, 220),
        "bisque" => channels(255, 228, 196),
        "black" => channels(0, 0, 0),
        "blanchedalmond" => channels(255, 235, 205),
        "blue" => channels(0, 0, 255),
        "blueviolet" => channels(138, 43, 226),
        "brown" => channels(165, 42, 42),
        "burlywood" => channels(222, 184, 135),
        "cadetblue" => channels(95, 158, 160),
        "chartreuse" => channels(127, 255, 0),
        "chocolate" => channels(210, 105, 30),
        "coral" => channels(255, 127, 80),
        "cornflowerblue" => channels(100, 149, 237),
        "cornsilk" => channels(255, 248, 220),
        "crimson" => channels(220, 20, 60),
        "darkblue" => channels(0, 0, 139),
        "darkcyan" => channels(0, 139, 139),
        "darkgoldenrod" => channels(184, 134, 11),
        "darkgray" | "darkgrey" => channels(169, 169, 169),
        "darkgreen" => channels(0, 100, 0),
        "darkkhaki" => channels(189, 183, 107),
        "darkmagenta" => channels(139, 0, 139),
        "darkolivegreen" => channels(85, 107, 47),
        "darkorange" => channels(255, 140, 0),
        "darkorchid" => channels(153, 50, 204),
        "darkred" => channels(139, 0, 0),
        "darksalmon" => channels(233, 150, 122),
        "darkseagreen" => channels(143, 188, 143),
        "darkslateblue" => channels(72, 61, 139),
        "darkslategray" | "darkslategrey" => channels(47, 79, 79),
        "darkturquoise" => channels(0, 206, 209),
        "darkviolet" => channels(148, 0, 211),
        "deeppink" => channels(255, 20, 147),
        "deepskyblue" => channels(0, 191, 255),
        "dimgray" | "dimgrey" => channels(105, 105, 105),
        "dodgerblue" => channels(30, 144, 255),
        "firebrick" => channels(178, 34, 34),
        "floralwhite" => channels(255, 250, 240),
        "forestgreen" => channels(34, 139, 34),
        "fuchsia" | "magenta" => channels(255, 0, 255),
        "gainsboro" => channels(220, 220, 220),
        "ghostwhite" => channels(248, 248, 255),
        "gold" => channels(255, 215, 0),
        "goldenrod" => channels(218, 165, 32),
        "gray" | "grey" => channels(128, 128, 128),
        "green" => channels(0, 128, 0),
        "greenyellow" => channels(173, 255, 47),
        "honeydew" => channels(240, 255, 240),
        "hotpink" => channels(255, 105, 180),
        "indianred" => channels(205, 92, 92),
        "indigo" => channels(75, 0, 130),
        "ivory" => channels(255, 255, 240),
        "khaki" => channels(240, 230, 140),
        "lavender" => channels(230, 230, 250),
        "lavenderblush" => channels(255, 240, 245),
        "lawngreen" => channels(124, 252, 0),
        "lemonchiffon" => channels(255, 250, 205),
        "lightblue" => channels(173, 216, 230),
        "lightcoral" => channels(240, 128, 128),
        "lightcyan" => channels(224, 255, 255),
        "lightgoldenrodyellow" => channels(250, 250, 210),
        "lightgray" | "lightgrey" => channels(211, 211, 211),
        "lightgreen" => channels(144, 238, 144),
        "lightpink" => channels(255, 182, 193),
        "lightsalmon" => channels(255, 160, 122),
        "lightseagreen" => channels(32, 178, 170),
        "lightskyblue" => channels(135, 206, 250),
        "lightslategray" | "lightslategrey" => channels(119, 136, 153),
        "lightsteelblue" => channels(176, 196, 222),
        "lightyellow" => channels(255, 255, 224),
        "lime" => channels(0, 255, 0),
        "limegreen" => channels(50, 205, 50),
        "linen" => channels(250, 240, 230),
        "maroon" => channels(128, 0, 0),
        "mediumaquamarine" => channels(102, 205, 170),
        "mediumblue" => channels(0, 0, 205),
        "mediumorchid" => channels(186, 85, 211),
        "mediumpurple" => channels(147, 112, 219),
        "mediumseagreen" => channels(60, 179, 113),
        "mediumslateblue" => channels(123, 104, 238),
        "mediumspringgreen" => channels(0, 250, 154),
        "mediumturquoise" => channels(72, 209, 204),
        "mediumvioletred" => channels(199, 21, 133),
        "midnightblue" => channels(25, 25, 112),
        "mintcream" => channels(245, 255, 250),
        "mistyrose" => channels(255, 228, 225),
        "moccasin" => channels(255, 228, 181),
        "navajowhite" => channels(255, 222, 173),
        "navy" => channels(0, 0, 128),
        "oldlace" => channels(253, 245, 230),
        "olive" => channels(128, 128, 0),
        "olivedrab" => channels(107, 142, 35),
        "orange" => channels(255, 165, 0),
        "orangered" => channels(255, 69, 0),
        "orchid" => channels(218, 112, 214),
        "palegoldenrod" => channels(238, 232, 170),
        "palegreen" => channels(152, 251, 152),
        "paleturquoise" => channels(175, 238, 238),
        "palevioletred" => channels(219, 112, 147),
        "papayawhip" => channels(255, 239, 213),
        "peachpuff" => channels(255, 218, 185),
        "peru" => channels(205, 133, 63),
        "pink" => channels(255, 192, 203),
        "plum" => channels(221, 160, 221),
        "powderblue" => channels(176, 224, 230),
        "purple" => channels(128, 0, 128),
        "rebeccapurple" => channels(102, 51, 153),
        "red" => channels(255, 0, 0),
        "rosybrown" => channels(188, 143, 143),
        "royalblue" => channels(65, 105, 225),
        "saddlebrown" => channels(139, 69, 19),
        "salmon" => channels(250, 128, 114),
        "sandybrown" => channels(244, 164, 96),
        "seagreen" => channels(46, 139, 87),
        "seashell" => channels(255, 245, 238),
        "sienna" => channels(160, 82, 45),
        "silver" => channels(192, 192, 192),
        "skyblue" => channels(135, 206, 235),
        "slateblue" => channels(106, 90, 205),
        "slategray" | "slategrey" => channels(112, 128, 144),
        "snow" => channels(255, 250, 250),
        "springgreen" => channels(0, 255, 127),
        "steelblue" => channels(70, 130, 180),
        "tan" => channels(210, 180, 140),
        "teal" => channels(0, 128, 128),
        "thistle" => channels(216, 191, 216),
        "tomato" => channels(255, 99, 71),
        "turquoise" => channels(64, 224, 208),
        "violet" => channels(238, 130, 238),
        "wheat" => channels(245, 222, 179),
        "white" => channels(255, 255, 255),
        "whitesmoke" => channels(245, 245, 245),
        "yellow" => channels(255, 255, 0),
        "yellowgreen" => channels(154, 205, 50),
        _ => return None,
    })
}

fn parse_hue_component(part: &str) -> Option<f64> {
    let lower = part.to_ascii_lowercase();
    if let Some(value) = lower.strip_suffix("deg") {
        value.parse::<f64>().ok()
    } else if let Some(value) = lower.strip_suffix("turn") {
        value.parse::<f64>().ok().map(|v| v * 360.0)
    } else if let Some(value) = lower.strip_suffix("rad") {
        value.parse::<f64>().ok().map(f64::to_degrees)
    } else if let Some(value) = lower.strip_suffix("grad") {
        value.parse::<f64>().ok().map(|v| v * 0.9)
    } else {
        lower.parse::<f64>().ok()
    }
}

fn parse_percent_component(part: &str) -> Option<f64> {
    let value = part.strip_suffix('%').unwrap_or(part);
    Some((value.parse::<f64>().ok()? / 100.0).clamp(0.0, 1.0))
}

fn parse_css_color(input: &str) -> Option<Rgba> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(hex) = raw.strip_prefix('#') {
        let bytes = hex.as_bytes();
        let values: Vec<u8> = match bytes.len() {
            3 | 4 => bytes
                .iter()
                .map(|&b| hex_nibble(b).map(|n| n * 17))
                .collect::<Option<Vec<_>>>()?,
            6 | 8 => bytes
                .chunks_exact(2)
                .map(|pair| Some(hex_nibble(pair[0])? * 16 + hex_nibble(pair[1])?))
                .collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        let (r, g, b, a) = match values.as_slice() {
            [r, g, b] => (*r, *g, *b, 255),
            [r, g, b, a] => (*r, *g, *b, *a),
            _ => return None,
        };
        return Some(Rgba {
            r: r as f64 / 255.0,
            g: g as f64 / 255.0,
            b: b as f64 / 255.0,
            a: a as f64 / 255.0,
        });
    }

    let lower = raw.to_ascii_lowercase();
    if let Some(color) = named_color(lower.as_str()) {
        return Some(color);
    }

    let open = lower.find('(')?;
    if !lower.ends_with(')') {
        return None;
    }
    let function = lower[..open].trim();
    let inner = &lower[open + 1..lower.len() - 1];
    let mut parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if function == "color" {
        let space = *parts.first()?;
        if !matches!(space, "srgb" | "display-p3") {
            return None;
        }
        parts.remove(0);
        if parts.len() < 3 {
            return None;
        }
        let r = parse_unit_component(parts[0])?;
        let g = parse_unit_component(parts[1])?;
        let b = parse_unit_component(parts[2])?;
        let a = match parts.get(3) {
            Some(part) => parse_alpha(part)?,
            None => 1.0,
        };
        return Some(Rgba { r, g, b, a });
    }
    if function == "hsl" || function == "hsla" {
        if parts.len() < 3 {
            return None;
        }
        let hue = parse_hue_component(parts[0])?;
        let saturation = parse_percent_component(parts[1])?;
        let lightness = parse_percent_component(parts[2])?;
        let a = match parts.get(3) {
            Some(part) => parse_alpha(part)?,
            None => 1.0,
        };
        let rgb = hsl_to_rgb(hue, saturation, lightness);
        return Some(Rgba {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
            a,
        });
    }
    if function != "rgb" && function != "rgba" {
        return None;
    }
    if parts.len() < 3 {
        return None;
    }
    let r = parse_rgb_component(parts[0])?;
    let g = parse_rgb_component(parts[1])?;
    let b = parse_rgb_component(parts[2])?;
    let a = match parts.get(3) {
        Some(part) => parse_alpha(part)?,
        None => 1.0,
    };
    Some(Rgba { r, g, b, a })
}

/// Parse one CSS color into a tint seed. Transparent and neutral colors do not
/// contribute a tint.
pub fn tint_from_css_color(input: &str) -> Option<TintSeed> {
    let rgba = parse_css_color(input)?;
    if rgba.a < 0.5 {
        return None;
    }
    seed_from_rgb(rgba.r, rgba.g, rgba.b)
}

/// Pick the first chromatic color from the line-delimited CSS probe result.
pub fn tint_from_css_list(raw: &str) -> Option<TintSeed> {
    raw.lines().find_map(tint_from_css_color)
}

/// Analyze packed RGBA pixels (for example a downscaled web-view snapshot) and
/// return the colorfulness-weighted dominant hue. Neutral pixels are ignored so
/// a mostly white or black page still reports its colored header, hero, or
/// background field.
pub fn tint_from_rgba_pixels(
    pixels: &[u8],
    width: usize,
    height: usize,
    bytes_per_row: usize,
) -> Option<TintSeed> {
    if width == 0 || height == 0 || bytes_per_row < width.checked_mul(4)? {
        return None;
    }
    let required = bytes_per_row.checked_mul(height)?;
    if pixels.len() < required {
        return None;
    }
    let mut bins = [HueBin::default(); HUE_BIN_COUNT];
    let mut total_weight = 0.0;
    for y in 0..height {
        let row = y * bytes_per_row;
        for x in 0..width {
            let offset = row + x * 4;
            if pixels[offset + 3] < 128 {
                continue;
            }
            let r = pixels[offset] as f64 / 255.0;
            let g = pixels[offset + 1] as f64 / 255.0;
            let b = pixels[offset + 2] as f64 / 255.0;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let chroma = max - min;
            if chroma < MIN_CHROMA || max <= f64::EPSILON {
                continue;
            }
            let saturation = (chroma / max).clamp(0.0, 1.0);
            if saturation < MIN_SATURATION {
                continue;
            }
            let hsl = rgb_to_hsl(Rgb { r, g, b });
            let weight = chroma * (0.35 + 0.65 * saturation);
            if weight <= 0.0 {
                continue;
            }
            let bin_index =
                ((hsl.hue / 360.0) * HUE_BIN_COUNT as f64).floor() as usize % HUE_BIN_COUNT;
            let bin = &mut bins[bin_index];
            let radians = hsl.hue.to_radians();
            bin.weight += weight;
            bin.saturation += saturation * weight;
            bin.sin_sum += radians.sin() * weight;
            bin.cos_sum += radians.cos() * weight;
            total_weight += weight;
        }
    }
    if total_weight <= 0.0001 {
        return None;
    }

    let peak = bins
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.weight.total_cmp(&b.weight))
        .map(|(index, _)| index)?;
    // Include the two neighboring hue bins so a dominant color straddling a
    // bin boundary keeps its true hue instead of snapping to a bin edge.
    let mut weight = 0.0;
    let mut sat_sum = 0.0;
    let mut sin_sum = 0.0;
    let mut cos_sum = 0.0;
    for delta in [-1isize, 0, 1] {
        let index = (peak as isize + delta).rem_euclid(HUE_BIN_COUNT as isize) as usize;
        let bin = bins[index];
        weight += bin.weight;
        sat_sum += bin.saturation;
        sin_sum += bin.sin_sum;
        cos_sum += bin.cos_sum;
    }
    if weight <= 0.0001 {
        return None;
    }
    let hue = sin_sum.atan2(cos_sum).to_degrees().rem_euclid(360.0);
    let saturation = (sat_sum / weight).clamp(0.0, 1.0);
    Some(TintSeed::new(hue, saturation))
}

/// Draw the snapshot into a tiny RGBA bitmap and extract its dominant hue.
/// The bitmap draw also gives the snapshot a consistent color space regardless
/// of the display's native gamut.
pub fn tint_from_nsimage(image: &NSImage) -> Option<TintSeed> {
    let size = image.size();
    if !(size.width.is_finite() && size.height.is_finite())
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return None;
    }
    let target_w = 120usize;
    let target_h = ((size.height / size.width) * target_w as f64)
        .round()
        .clamp(8.0, 480.0) as usize;
    let bytes_per_row = target_w * 4;
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            ptr::null_mut(),
            target_w as isize,
            target_h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    if rep.samplesPerPixel() != 4 || rep.bitsPerPixel() != 32 {
        return None;
    }
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    let row_bytes = rep.bytesPerRow() as usize;
    if row_bytes < bytes_per_row {
        return None;
    }
    let needed = row_bytes.checked_mul(target_h)?;
    unsafe {
        std::ptr::write_bytes(data, 0, needed);
    }
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    context.setImageInterpolation(NSImageInterpolation::High);
    image.drawInRect(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(target_w as f64, target_h as f64),
    ));
    NSGraphicsContext::restoreGraphicsState_class();

    let bytes = unsafe { std::slice::from_raw_parts(data, needed) };
    tint_from_rgba_pixels(bytes, target_w, target_h, row_bytes)
}

fn lobe_colors(
    hues: [f64; 4],
    saturations: [f64; 4],
    lightnesses: [f64; 4],
    alphas: [f64; 4],
) -> [HeaderLobeColor; 4] {
    let mut out = [HeaderLobeColor {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        alpha: 0.0,
    }; 4];
    for i in 0..4 {
        let rgb = hsl_to_rgb(hues[i], saturations[i], lightnesses[i]);
        out[i] = HeaderLobeColor {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
            alpha: alphas[i],
        };
    }
    out
}

/// Build the four broad ambient color fields painted behind the header glass.
/// A chromatic seed fans out into an analogous palette centered on the page's
/// hue; an absent seed produces a quiet neutral sheen with no fixed cast.
pub fn header_palette(tint: Option<TintSeed>, dark: bool) -> [HeaderLobeColor; 4] {
    let geometry_alphas = [0.14, 0.11, 0.12, 0.06];
    let Some(seed) = tint else {
        let (level, alphas) = if dark {
            (190.0 / 255.0, [0.060, 0.045, 0.050, 0.025])
        } else {
            (118.0 / 255.0, [0.035, 0.027, 0.031, 0.014])
        };
        return lobe_colors([0.0; 4], [0.0; 4], [level; 4], alphas);
    };

    let seed = TintSeed::new(seed.hue, seed.saturation);
    let base_sat = (0.44 + 0.46 * seed.saturation).clamp(0.44, 0.90);
    let base_light = if dark { 0.565 } else { 0.515 };
    let hue_offsets = [-14.0, 18.0, -34.0, 44.0];
    let mut hues = [0.0; 4];
    for (hue, offset) in hues.iter_mut().zip(hue_offsets) {
        *hue = (seed.hue + offset).rem_euclid(360.0);
    }
    let saturations = [
        base_sat,
        base_sat * 0.88,
        base_sat * 0.95,
        base_sat * 0.80,
    ];
    let lightnesses = [
        base_light,
        base_light + 0.030,
        base_light + 0.010,
        base_light - 0.020,
    ];
    lobe_colors(hues, saturations, lightnesses, geometry_alphas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_and_named_colors() {
        let red = tint_from_css_color("#f00").expect("red");
        assert!(red.hue.abs() < 0.01 || (red.hue - 360.0).abs() < 0.01);
        assert!((red.saturation - 1.0).abs() < 0.01);

        let green = tint_from_css_color("#00ff00").expect("green");
        assert!((green.hue - 120.0).abs() < 0.01);
        assert!((green.saturation - 1.0).abs() < 0.01);

        let blue = tint_from_css_color("rgb(0, 0, 255)").expect("blue");
        assert!((blue.hue - 240.0).abs() < 0.01);

        let orange = tint_from_css_color("rgba(255 165 0 / 100%)").expect("orange");
        assert!((orange.hue - 38.8).abs() < 1.5);

        let navy = tint_from_css_color("navy").expect("navy");
        assert!((navy.hue - 240.0).abs() < 0.01);

        let p3 = tint_from_css_color("color(srgb 0 0.5 0)").expect("srgb color");
        assert!((p3.hue - 120.0).abs() < 0.01);

        let translucent = tint_from_css_color("#336699cc").expect("8-digit hex");
        assert!((translucent.hue - 210.0).abs() < 1.0);

        let rebecca = tint_from_css_color("rebeccapurple").expect("named");
        assert!((rebecca.hue - 270.0).abs() < 1.0);
        let crimson = tint_from_css_color("crimson").expect("named");
        assert!((crimson.hue - 348.0).abs() < 1.0);

        let violet = tint_from_css_color("hsl(271 68% 45%)").expect("hsl");
        assert!((violet.hue - 271.0).abs() < 1.0);
        let green_hsl = tint_from_css_color("hsla(120deg, 100%, 50%, 1)").expect("hsla");
        assert!((green_hsl.hue - 120.0).abs() < 1.0);
        let half_turn = tint_from_css_color("hsl(0.5turn 100% 50% / 100%)").expect("turn");
        assert!((half_turn.hue - 180.0).abs() < 1.0);
    }

    #[test]
    fn ignores_transparent_neutral_and_invalid_css_colors() {
        assert_eq!(tint_from_css_color("rgba(0, 0, 0, 0)"), None);
        assert_eq!(tint_from_css_color("rgba(255, 0, 0, 0.25)"), None);
        assert_eq!(tint_from_css_color("#ffffff"), None);
        assert_eq!(tint_from_css_color("#808080"), None);
        assert_eq!(tint_from_css_color("#eef4ff"), None);
        assert_eq!(tint_from_css_color("#gggggg"), None);
        assert_eq!(tint_from_css_color("#12345"), None);
        assert_eq!(tint_from_css_color("not a color"), None);
    }

    #[test]
    fn picks_first_chromatic_color_from_probe_list() {
        let raw = "\nrgba(0, 0, 0, 0)\n#eef4ff\n#d0021b\nrgb(0, 128, 0)\n";
        let seed = tint_from_css_list(raw).expect("theme color");
        assert!(seed.hue < 10.0 || seed.hue > 350.0);
        assert_eq!(tint_from_css_list("\n\n"), None);
    }

    #[test]
    fn dominant_pixel_hue_ignores_white_and_alpha() {
        let mut pixels = Vec::new();
        // 4x2 image: two red pixels, three white, two transparent green, one blue.
        let samples: [[u8; 4]; 8] = [
            [255, 0, 0, 255],
            [255, 0, 0, 255],
            [255, 255, 255, 255],
            [255, 255, 255, 255],
            [255, 255, 255, 255],
            [0, 255, 0, 0],
            [0, 255, 0, 0],
            [0, 0, 255, 255],
        ];
        for sample in samples {
            pixels.extend_from_slice(&sample);
        }
        let seed = tint_from_rgba_pixels(&pixels, 4, 2, 16).expect("red dominates");
        assert!(seed.hue < 1.0 || seed.hue > 359.0);

        let gray = vec![128u8, 128, 128, 255, 255, 255, 255, 255];
        assert_eq!(tint_from_rgba_pixels(&gray, 2, 1, 8), None);
    }

    #[test]
    fn dominant_pixel_hue_handles_row_padding_and_majority() {
        // 2x2 green-dominant pixels with 4 bytes of row padding.
        let mut pixels = Vec::new();
        for _ in 0..2 {
            pixels.extend_from_slice(&[0, 200, 0, 255]);
            pixels.extend_from_slice(&[0, 190, 30, 255]);
            pixels.extend_from_slice(&[0, 0, 0, 0]);
        }
        let seed = tint_from_rgba_pixels(&pixels, 2, 2, 12).expect("green");
        assert!((seed.hue - 124.0).abs() < 10.0);
        assert!(seed.saturation > 0.8);

        // Buffers shorter than the declared row layout are rejected.
        assert_eq!(tint_from_rgba_pixels(&pixels[..pixels.len() - 1], 2, 2, 12), None);
    }

    #[test]
    fn palette_tracks_seed_hue_in_both_appearances() {
        let red = TintSeed::new(0.0, 0.9);
        let red_dark = header_palette(Some(red), true);
        let red_light = header_palette(Some(red), false);
        for lobe in red_dark.into_iter().chain(red_light) {
            let hue = rgb_to_hsl(Rgb {
                r: lobe.r,
                g: lobe.g,
                b: lobe.b,
            })
            .hue;
            let distance = (hue - 0.0_f64).abs().min((hue - 360.0).abs());
            assert!(distance < 55.0, "hue {hue} drifted from seed");
            assert!(lobe.alpha > 0.0);
        }
        let blue = TintSeed::new(240.0, 0.9);
        let blue_dark = header_palette(Some(blue), true);
        for lobe in blue_dark {
            let hue = rgb_to_hsl(Rgb {
                r: lobe.r,
                g: lobe.g,
                b: lobe.b,
            })
            .hue;
            let distance = (hue - 240.0_f64).abs();
            assert!(distance < 55.0, "hue {hue} drifted from blue seed");
        }
    }

    #[test]
    fn neutral_palette_has_no_color_cast() {
        for dark in [true, false] {
            let palette = header_palette(None, dark);
            for lobe in palette {
                assert!((lobe.r - lobe.g).abs() < 1e-9);
                assert!((lobe.g - lobe.b).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn start_page_seed_is_a_quiet_cool_tone() {
        assert!((START_PAGE_TINT.hue - 220.0).abs() < 1.0);
        assert!(START_PAGE_TINT.saturation > 0.10);
        assert!(START_PAGE_TINT.saturation < 0.40);
    }

    #[test]
    fn tint_tracker_discards_stale_completions() {
        let mut tracker = TintTracker::default();
        assert_eq!(tracker.begin("about:blank"), None);
        let first = tracker.begin("https://red.example").expect("first sample");
        assert_eq!(tracker.begin("https://red.example"), None);
        assert!(!tracker.needs_sample("https://red.example"));
        assert!(tracker.needs_sample("https://green.example"));

        // A new navigation invalidates the in-flight sample but keeps any
        // previously displayed seed until the replacement resolves.
        tracker.invalidate();
        assert!(!tracker.finish(first, Some(TintSeed::new(0.0, 1.0))));
        assert_eq!(tracker.seed, None);
        let second = tracker.begin("https://green.example").expect("second sample");
        assert!(tracker.finish(second, Some(TintSeed::new(120.0, 0.9))));
        assert_eq!(tracker.seed.expect("green seed").hue, 120.0);
        assert!(!tracker.finish(second, Some(TintSeed::new(0.0, 1.0))));
        assert_eq!(tracker.begin("https://green.example"), None);

        // A SPA URL change starts a new generation; the old result is stale.
        let spa = tracker.begin("https://green.example/route").expect("spa sample");
        tracker.reset_neutral();
        assert_eq!(tracker.seed, None);
        assert!(!tracker.finish(spa, Some(TintSeed::new(240.0, 1.0))));
    }
}
