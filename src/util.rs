//! Small Objective-C / AppKit helpers shared across the UI modules.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, Sel};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSColor, NSFont,
    NSFontAttributeName, NSFontWeightBold, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSGlassEffectView,
    NSGlassEffectViewStyle, NSImage, NSImageSymbolConfiguration, NSLineBreakMode,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSStringDrawing,
    NSStringDrawingOptions, NSStringNSExtendedStringDrawing, NSTextAlignment, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSDictionary, NSString};

/// Type-erase a reference to any Objective-C object.
pub fn any_ref<T: ?Sized>(obj: &T) -> &AnyObject {
    unsafe { &*(obj as *const T as *const AnyObject) }
}

pub fn nsstr(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// Opt-in diagnostics enabled by setting `RUSTI_DEBUG=1`.
pub fn debug_log(message: impl AsRef<str>) {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if *ENABLED.get_or_init(|| std::env::var_os("RUSTI_DEBUG").is_some()) {
        eprintln!("[rusti] {}", message.as_ref());
    }
}

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).ok().as_deref(),
        Some("1") | Some("true") | Some("TRUE") | Some("yes")
    )
}

/// Whether the system asks for reduced transparency. The env override
/// (`RUSTI_REDUCE_TRANSPARENCY=1`) exists so the fallback visual states can be
/// captured without changing the whole system's accessibility settings.
pub fn reduce_transparency() -> bool {
    env_flag("RUSTI_REDUCE_TRANSPARENCY")
        || NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

/// Whether the system asks for reduced motion. `RUSTI_REDUCE_MOTION=1` is the
/// matching diagnostic override.
pub fn reduce_motion() -> bool {
    env_flag("RUSTI_REDUCE_MOTION")
        || NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Whether the view currently resolves to the dark system appearance
/// (including high-contrast dark variants).
pub fn is_dark_appearance(view: &NSView) -> bool {
    let (dark, aqua) = unsafe { (NSAppearanceNameDarkAqua, NSAppearanceNameAqua) };
    let names = [dark, aqua];
    let appearances = NSArray::from_slice(&names);
    view.effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&appearances)
        .is_some_and(|name| name.isEqualToString(dark))
}

/// True when a view's animations should jump straight to their resting state:
/// reduced motion, app hidden, window minimized, or offscreen. Ticks call this
/// so transient timers can never keep running while nothing is visible.
pub fn effects_should_finish(view: &NSView, mtm: MainThreadMarker) -> bool {
    if reduce_motion() || NSApplication::sharedApplication(mtm).isHidden() {
        return true;
    }
    match view.window() {
        Some(window) => window.isMiniaturized() || !window.isVisible(),
        None => true,
    }
}

/// Build a sized/weighted SF Symbol image. Returns `None` if the symbol is unknown.
pub fn symbol_image(name: &str, size: f64, weight: f64) -> Option<Retained<NSImage>> {
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(&nsstr(name), None)?;
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, weight);
    base.imageWithSymbolConfiguration(&cfg)
}

/// Create a borderless, image-only button with an SF Symbol and the default
/// round Liquid Glass hover effect.
pub fn symbol_button(
    mtm: MainThreadMarker,
    symbol: &str,
    size: f64,
    weight: f64,
    tooltip: &str,
    target: &AnyObject,
    action: Sel,
) -> Retained<objc2_app_kit::NSButton> {
    symbol_button_with_fx(
        mtm,
        symbol,
        size,
        weight,
        tooltip,
        target,
        action,
        crate::fx::FxStyle::icon(),
    )
}

/// Like [`symbol_button`], but with a custom hover/press effect style.
pub fn symbol_button_with_fx(
    mtm: MainThreadMarker,
    symbol: &str,
    size: f64,
    weight: f64,
    tooltip: &str,
    target: &AnyObject,
    action: Sel,
    style: crate::fx::FxStyle,
) -> Retained<objc2_app_kit::NSButton> {
    let image = symbol_image(symbol, size, weight).unwrap_or_else(|| {
        symbol_image("circle", size, weight).expect("SF Symbol fallback must exist")
    });
    crate::fx::LiquidButton::new_with_image(mtm, &image, tooltip, target, action, style).into_super()
}

/// Like [`symbol_button_with_fx`], but the returned button does not register
/// its own hover tracking; the enclosing view forwards hover to it through
/// `LiquidButton::fx_hover_at` / `fx_hover_end`.
pub fn symbol_button_passive_with_fx(
    mtm: MainThreadMarker,
    symbol: &str,
    size: f64,
    weight: f64,
    tooltip: &str,
    target: &AnyObject,
    action: Sel,
    style: crate::fx::FxStyle,
) -> Retained<crate::fx::LiquidButton> {
    let image = symbol_image(symbol, size, weight).unwrap_or_else(|| {
        symbol_image("circle", size, weight).expect("SF Symbol fallback must exist")
    });
    crate::fx::LiquidButton::new_passive_with_image(mtm, &image, tooltip, target, action, style)
}

/// Configure a native Liquid Glass surface (macOS 26+). When `interactive` is
/// true and the OS supports it (macOS 27+), the glass also responds subtly to
/// pointer interaction.
pub fn configure_glass(
    view: &NSGlassEffectView,
    radius: f64,
    style: NSGlassEffectViewStyle,
    interactive: bool,
) {
    configure_glass_with_tint(view, radius, style, interactive, None);
}

/// Like [`configure_glass`], with an optional semantic tint. `None` clears
/// any previous tint so the system material stays neutral.
pub fn configure_glass_with_tint(
    view: &NSGlassEffectView,
    radius: f64,
    style: NSGlassEffectViewStyle,
    interactive: bool,
    tint: Option<&NSColor>,
) {
    view.setStyle(style);
    view.setCornerRadius(radius);
    view.setTintColor(tint);
    if interactive && view.respondsToSelector(sel!(setEffectIsInteractive:)) {
        let _: () = unsafe { msg_send![view, setEffectIsInteractive: Bool::YES] };
    }
}

pub fn w_regular() -> f64 {
    unsafe { NSFontWeightRegular }
}
pub fn w_medium() -> f64 {
    unsafe { NSFontWeightMedium }
}
pub fn w_semibold() -> f64 {
    unsafe { NSFontWeightSemibold }
}
pub fn w_bold() -> f64 {
    unsafe { NSFontWeightBold }
}

/// Top-down origin for a single line of text whose visible capital-height
/// block is optically centered in `container_height`. Drawing a font's whole
/// line box centers ascenders and descenders instead, which makes caps and
/// lowercase text sit visibly high in buttons, tabs and fields.
pub fn optical_text_origin_y(container_height: f64, font: &NSFont) -> f64 {
    let ascent = font.ascender();
    let cap = font.capHeight().max(font.xHeight());
    let baseline = container_height / 2.0 + cap / 2.0;
    (baseline - ascent).round()
}

/// A top-down text rectangle centered by visible cap height inside a container.
pub fn optical_text_rect(x: f64, width: f64, container_height: f64, font: &NSFont) -> objc2_foundation::NSRect {
    let ascent = font.ascender();
    let descent = font.descender();
    let line_height = (ascent - descent + font.leading()).ceil().max(font.pointSize() + 2.0);
    objc2_foundation::NSRect::new(
        objc2_foundation::NSPoint::new(x, optical_text_origin_y(container_height, font)),
        objc2_foundation::NSSize::new(width.max(0.0), line_height),
    )
}

/// Real single-line height from font metrics (ascent + descent + leading).
pub fn line_height(font: &NSFont) -> f64 {
    (font.ascender() - font.descender() + font.leading())
        .ceil()
        .max(font.pointSize() + 2.0)
}

/// A top-down text rectangle centered by visible cap height inside a
/// container starting at `top` (for drawing inset from the top of a view).
pub fn optical_text_rect_y(
    x: f64,
    top: f64,
    width: f64,
    container_height: f64,
    font: &NSFont,
) -> objc2_foundation::NSRect {
    let mut rect = optical_text_rect(x, width, container_height, font);
    rect.origin.y += top;
    rect
}

/// Frame for a native single-line text field whose text should read optically
/// centered inside a container of `container_height`. The field frame is the
/// real font line height (so AppKit has no extra leading to center) and begins
/// at the optical top offset.
pub fn optical_field_frame(
    x: f64,
    width: f64,
    container_height: f64,
    font: &NSFont,
) -> objc2_foundation::NSRect {
    objc2_foundation::NSRect::new(
        objc2_foundation::NSPoint::new(x, optical_text_origin_y(container_height, font)),
        objc2_foundation::NSSize::new(width.max(0.0), line_height(font)),
    )
}

/// Draw wrapped text inside `rect`, truncating the last visible line if needed.
pub fn draw_text_multiline(
    text: &str,
    rect: objc2_foundation::NSRect,
    font: &NSFont,
    color: &NSColor,
    align: NSTextAlignment,
    line_break: NSLineBreakMode,
) {
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(align);
    // NSStringDrawing truncates the final visible line in the rect when
    // `TruncatesLastVisibleLine` is set; the paragraph must wrap normally for
    // earlier lines to flow before that truncation happens.
    para.setLineBreakMode(if line_break == NSLineBreakMode::ByTruncatingTail {
        NSLineBreakMode::ByWordWrapping
    } else {
        line_break
    });
    let (font_key, color_key, para_key) = unsafe {
        (
            NSFontAttributeName,
            NSForegroundColorAttributeName,
            NSParagraphStyleAttributeName,
        )
    };
    let attrs = NSDictionary::from_slices(
        &[font_key, color_key, para_key],
        &[any_ref(font), any_ref(color), any_ref(&*para)],
    );
    let string = nsstr(text);
    unsafe {
        string.drawWithRect_options_attributes_context(
            rect,
            NSStringDrawingOptions::UsesLineFragmentOrigin
                | NSStringDrawingOptions::UsesFontLeading
                | NSStringDrawingOptions::TruncatesLastVisibleLine,
            Some(&attrs),
            None,
        );
    }
}

/// Width of a single line of text in `font` without truncation.
pub fn text_width(text: &str, font: &NSFont) -> f64 {
    let font_key = unsafe { NSFontAttributeName };
    let attrs = NSDictionary::from_slices(&[font_key], &[any_ref(font)]);
    let string = nsstr(text);
    unsafe { string.sizeWithAttributes(Some(&attrs)).width }
}

/// Draw a single line of text with paragraph truncation inside `rect`.
pub fn draw_text(
    text: &str,
    rect: objc2_foundation::NSRect,
    font: &NSFont,
    color: &NSColor,
    align: NSTextAlignment,
    line_break: NSLineBreakMode,
) {
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(align);
    para.setLineBreakMode(line_break);
    let (font_key, color_key, para_key) = unsafe {
        (
            NSFontAttributeName,
            NSForegroundColorAttributeName,
            NSParagraphStyleAttributeName,
        )
    };
    let attrs = NSDictionary::from_slices(
        &[font_key, color_key, para_key],
        &[any_ref(font), any_ref(color), any_ref(&*para)],
    );
    let string = nsstr(text);
    unsafe {
        string.drawInRect_withAttributes(rect, Some(&attrs));
    }
}
