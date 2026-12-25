//! Native AppKit Settings window (Flint → Settings…, ⌘,).
//!
//! The window is created lazily on first open and retained for the lifetime of
//! the process so closing it only hides it. It is laid out as a single page of
//! grouped cards that follow the system appearance, with native pop-ups and
//! switches. Controls target `AppController` selectors, matching the rest of
//! the app's menu/action wiring.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBorderType, NSBox, NSBoxType, NSButton,
    NSColor, NSControl, NSControlStateValueOff, NSControlStateValueOn, NSFocusRingType, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSImageView, NSImageAlignment,
    NSImageScaling, NSLineBreakMode, NSPopUpButton, NSScrollView, NSSwitch, NSTextAlignment,
    NSTextDidChangeNotification, NSTextField, NSTextView, NSTitlePosition, NSView, NSWindow,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize,
};

use crate::settings;
use crate::util::{self, nsstr};

const WINDOW_W: f64 = 620.0;
const WINDOW_H: f64 = 718.0;
const PAD: f64 = 24.0;
const CARD_W: f64 = WINDOW_W - 2.0 * PAD;
const CARD_PAD: f64 = 16.0;
const HEADER_X: f64 = PAD + 12.0;
const HEADER_H: f64 = 16.0;
const CARD_RADIUS: f64 = 10.0;

const ICON_SIZE: f64 = 26.0;
const ICON_X: f64 = PAD + CARD_PAD;
const TEXT_X: f64 = ICON_X + ICON_SIZE + 12.0;
const TRAILING_RIGHT: f64 = WINDOW_W - PAD - CARD_PAD;

const POPUP_W: f64 = 210.0;
const POPUP_X: f64 = TRAILING_RIGHT - POPUP_W;
const POPUP_H: f64 = 28.0;
const ROW_H: f64 = 42.0;

const TOGGLE_ROW_H: f64 = 50.0;
const DATA_ROW_H: f64 = 50.0;

// Vertical rhythm (top-down, in content coordinates).
const GENERAL_HEADER_TOP: f64 = 16.0;
const GENERAL_TOP: f64 = 38.0;
const GENERAL_BOTTOM: f64 = GENERAL_TOP + 3.0 * ROW_H; // 164
const BROWSING_HEADER_TOP: f64 = GENERAL_BOTTOM + 16.0; // 180
const BROWSING_TOP: f64 = BROWSING_HEADER_TOP + 22.0; // 202
const BROWSING_BOTTOM: f64 = BROWSING_TOP + 2.0 * TOGGLE_ROW_H; // 302
const EXCEPTIONS_HEADER_TOP: f64 = BROWSING_BOTTOM + 16.0; // 318
const EXCEPTIONS_TOP: f64 = EXCEPTIONS_HEADER_TOP + 22.0; // 340
const EXCEPTIONS_H: f64 = 174.0;
const EXCEPTIONS_BOTTOM: f64 = EXCEPTIONS_TOP + EXCEPTIONS_H; // 514
const DATA_HEADER_TOP: f64 = EXCEPTIONS_BOTTOM + 16.0; // 530
const DATA_TOP: f64 = DATA_HEADER_TOP + 22.0; // 552

const EDITOR_TOP: f64 = EXCEPTIONS_TOP + 34.0;
const EDITOR_H: f64 = 92.0;
const FOOTER_TOP: f64 = EDITOR_TOP + EDITOR_H + 10.0;
const FOOTER_H: f64 = 28.0;
const APPLY_W: f64 = 144.0;
const APPLY_X: f64 = TRAILING_RIGHT - APPLY_W;

#[derive(Debug, Default)]
struct SettingsTextViewIvars {}

define_class!(
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SettingsTextViewIvars]
    struct SettingsTextView;

    impl SettingsTextView {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let result: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if result {
                EXCEPTIONS_FOCUSED.with(|c| c.set(true));
                update_editor_state();
            }
            result
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let result: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if result {
                EXCEPTIONS_FOCUSED.with(|c| c.set(false));
                update_editor_state();
            }
            result
        }

        // One host per line: Tab moves keyboard focus instead of inserting
        // whitespace into the list.
        #[unsafe(method(insertTab:))]
        fn insert_tab(&self, _sender: Option<&AnyObject>) {
            move_key_focus(self, true);
        }

        #[unsafe(method(insertBacktab:))]
        fn insert_backtab(&self, _sender: Option<&AnyObject>) {
            move_key_focus(self, false);
        }
    }

    unsafe impl NSObjectProtocol for SettingsTextView {}
);

impl SettingsTextView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SettingsTextViewIvars {});
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }
}

/// Move keyboard focus through the window's key view loop, skipping disabled
/// and non-focusable views.
fn move_key_focus(from: &NSView, forward: bool) {
    let Some(window) = from.window() else {
        return;
    };
    let step = |view: &NSView| -> Option<Retained<NSView>> {
        if forward {
            unsafe { view.nextKeyView() }
        } else {
            unsafe { view.previousKeyView() }
        }
    };
    let mut candidate = step(from);
    for _ in 0..32 {
        let Some(view) = candidate else {
            return;
        };
        if std::ptr::eq(&*view, from) {
            return;
        }
        let enabled = view
            .downcast_ref::<NSControl>()
            .map(|control| control.isEnabled())
            .unwrap_or(true);
        if enabled && view.acceptsFirstResponder() && window.makeFirstResponder(Some(&view)) {
            return;
        }
        candidate = step(&view);
    }
}

struct SettingsUi {
    window: Retained<NSWindow>,
    engine_popup: Retained<NSPopUpButton>,
    appearance_popup: Retained<NSPopUpButton>,
    layout_popup: Retained<NSPopUpButton>,
    restore_switch: Retained<NSSwitch>,
    blocker_switch: Retained<NSSwitch>,
    exceptions_view: Retained<SettingsTextView>,
    placeholder_label: Retained<NSTextField>,
    status_label: Retained<NSTextField>,
    general_status_label: Retained<NSTextField>,
    data_status_label: Retained<NSTextField>,
    apply_button: Retained<NSButton>,
    _text_observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

thread_local! {
    static UI: RefCell<Option<SettingsUi>> = const { RefCell::new(None) };
    /// Last text programmatically written into / synced from the exceptions box.
    static LAST_SYNCED_EXCEPTIONS: RefCell<String> = const { RefCell::new(String::new()) };
    static STATUS: RefCell<String> = const { RefCell::new(String::new()) };
    static GENERAL_STATUS: RefCell<String> = const { RefCell::new(String::new()) };
    static DATA_STATUS: RefCell<String> = const { RefCell::new(String::new()) };
    /// Guard so programmatic text updates do not read as user edits.
    static SYNCING_TEXT: Cell<bool> = const { Cell::new(false) };
    /// True while the exceptions editor is first responder (tracked directly
    /// because AppKit updates the window's first responder after this callback).
    static EXCEPTIONS_FOCUSED: Cell<bool> = const { Cell::new(false) };
}

/// Convert a top-down rect (origin at the top-left of the window content) to
/// AppKit's bottom-left coordinate space.
fn top_rect(x: f64, top: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(x, WINDOW_H - top - height),
        NSSize::new(width, height),
    )
}

/// Frame for a single-line label optically centered inside a `row_h` row that
/// starts `top` points from the top of the window content.
fn optical_row_frame(x: f64, top: f64, width: f64, row_h: f64, font: &NSFont) -> NSRect {
    let r = util::optical_field_frame(x, width, row_h, font);
    NSRect::new(
        NSPoint::new(x, WINDOW_H - (top + r.origin.y + r.size.height)),
        r.size,
    )
}

fn heading_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(12.0, util::w_semibold())
}

fn body_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(13.0, util::w_regular())
}

fn subtitle_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(11.0, util::w_regular())
}

fn mono_font() -> Retained<NSFont> {
    NSFont::monospacedSystemFontOfSize_weight(12.0, util::w_regular())
}

fn add_heading(content: &NSView, mtm: MainThreadMarker, text: &str, top: f64) {
    let font = heading_font();
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    label.setFrame(optical_row_frame(HEADER_X, top, CARD_W - 24.0, HEADER_H, &font));
    content.addSubview(&label);
}

fn add_single_line_label(
    content: &NSView,
    mtm: MainThreadMarker,
    text: &str,
    x: f64,
    top: f64,
    width: f64,
    row_h: f64,
    font: &NSFont,
    color: &NSColor,
) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(font));
    label.setTextColor(Some(color));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label.setFrame(optical_row_frame(x, top, width, row_h, font));
    content.addSubview(&label);
    label
}

fn add_two_line_labels(
    content: &NSView,
    mtm: MainThreadMarker,
    title: &str,
    subtitle: &str,
    row_top: f64,
    width: f64,
) {
    let title_font = body_font();
    let sub_font = subtitle_font();
    let title_label = NSTextField::labelWithString(&nsstr(title), mtm);
    title_label.setFont(Some(&title_font));
    title_label.setTextColor(Some(&NSColor::labelColor()));
    title_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    title_label.setFrame(optical_row_frame(TEXT_X, row_top + 5.0, width, 22.0, &title_font));
    content.addSubview(&title_label);

    let sub_label = NSTextField::labelWithString(&nsstr(subtitle), mtm);
    sub_label.setFont(Some(&sub_font));
    sub_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    sub_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    sub_label.setFrame(optical_row_frame(TEXT_X, row_top + 23.0, width, 18.0, &sub_font));
    content.addSubview(&sub_label);
}

fn make_card(mtm: MainThreadMarker, top: f64, height: f64) -> Retained<NSBox> {
    let card = NSBox::initWithFrame(NSBox::alloc(mtm), top_rect(PAD, top, CARD_W, height));
    card.setBoxType(NSBoxType::Custom);
    card.setTitlePosition(NSTitlePosition::NoTitle);
    card.setTransparent(false);
    card.setContentViewMargins(NSSize::new(0.0, 0.0));
    card.setFillColor(&NSColor::controlBackgroundColor());
    card.setBorderColor(&NSColor::separatorColor());
    card.setBorderWidth(1.0);
    card.setCornerRadius(CARD_RADIUS);
    card
}

fn add_separator(content: &NSView, mtm: MainThreadMarker, x: f64, top: f64, width: f64) {
    let sep = NSBox::initWithFrame(NSBox::alloc(mtm), top_rect(x, top, width, 1.0));
    sep.setBoxType(NSBoxType::Custom);
    sep.setTitlePosition(NSTitlePosition::NoTitle);
    sep.setTransparent(false);
    sep.setContentViewMargins(NSSize::new(0.0, 0.0));
    sep.setFillColor(&NSColor::separatorColor());
    sep.setBorderWidth(0.0);
    sep.setCornerRadius(0.0);
    content.addSubview(&sep);
}

fn add_row_icon(
    content: &NSView,
    mtm: MainThreadMarker,
    symbol: &str,
    color: &NSColor,
    x: f64,
    top: f64,
) {
    let tile = NSBox::initWithFrame(NSBox::alloc(mtm), top_rect(x, top, ICON_SIZE, ICON_SIZE));
    tile.setBoxType(NSBoxType::Custom);
    tile.setTitlePosition(NSTitlePosition::NoTitle);
    tile.setTransparent(false);
    tile.setContentViewMargins(NSSize::new(0.0, 0.0));
    tile.setFillColor(&color.colorWithAlphaComponent(0.15));
    tile.setBorderWidth(0.0);
    tile.setCornerRadius(7.0);
    content.addSubview(&tile);

    if let Some(image) = util::symbol_image(symbol, 13.0, util::w_semibold()) {
        let image_view = NSImageView::imageViewWithImage(&image, mtm);
        image_view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(ICON_SIZE, ICON_SIZE)));
        image_view.setImageScaling(NSImageScaling::ScaleNone);
        image_view.setImageAlignment(NSImageAlignment::AlignCenter);
        image_view.setContentTintColor(Some(color));
        tile.addSubview(&image_view);
    }
}

fn make_popup(
    mtm: MainThreadMarker,
    x: f64,
    top: f64,
    width: f64,
    titles: &[&str],
    label: &str,
    target: &AnyObject,
    action: Sel,
) -> Retained<NSPopUpButton> {
    let frame = top_rect(x, top, width, POPUP_H);
    let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), frame, false);
    for title in titles {
        popup.addItemWithTitle(&nsstr(title));
    }
    popup.setFont(Some(&body_font()));
    popup.setAccessibilityLabel(Some(&nsstr(label)));
    unsafe {
        popup.setTarget(Some(target));
        popup.setAction(Some(action));
    }
    popup
}

fn make_switch(
    mtm: MainThreadMarker,
    top: f64,
    row_h: f64,
    on: bool,
    label: &str,
    target: &AnyObject,
    action: Sel,
) -> Retained<NSSwitch> {
    let toggle = NSSwitch::new(mtm);
    toggle.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    toggle.setAccessibilityLabel(Some(&nsstr(label)));
    unsafe {
        toggle.setTarget(Some(target));
        toggle.setAction(Some(action));
    }
    toggle.sizeToFit();
    let mut size = toggle.frame().size;
    if size.width <= 0.0 || size.height <= 0.0 {
        size = NSSize::new(38.0, 22.0);
    }
    toggle.setFrame(top_rect(
        TRAILING_RIGHT - size.width,
        top + (row_h - size.height) / 2.0,
        size.width,
        size.height,
    ));
    toggle
}

fn make_button(
    mtm: MainThreadMarker,
    title: &str,
    x: f64,
    top: f64,
    width: f64,
    height: f64,
    target: &AnyObject,
    action: Sel,
) -> Retained<NSButton> {
    let button =
        unsafe { NSButton::buttonWithTitle_target_action(&nsstr(title), Some(target), Some(action), mtm) };
    button.setFont(Some(&body_font()));
    button.setFrame(top_rect(x, top, width, height));
    button
}

fn build(mtm: MainThreadMarker) {
    let snapshot = crate::app::settings_snapshot();
    let controller = crate::app::settings_controller();
    let target: &AnyObject = util::any_ref(&*controller);

    let window = unsafe {
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WINDOW_W, WINDOW_H)),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    window.setTitle(&nsstr("Flint Settings"));
    window.setBackgroundColor(Some(&NSColor::underPageBackgroundColor()));
    window.center();
    let content = window.contentView().expect("settings window content view");

    // ---- Card backgrounds (added first so controls sit above them) ----
    let general_card = make_card(mtm, GENERAL_TOP, GENERAL_BOTTOM - GENERAL_TOP);
    let browsing_card = make_card(mtm, BROWSING_TOP, BROWSING_BOTTOM - BROWSING_TOP);
    let exceptions_card = make_card(mtm, EXCEPTIONS_TOP, EXCEPTIONS_H);
    let data_card = make_card(mtm, DATA_TOP, 3.0 * DATA_ROW_H);
    for card in [&general_card, &browsing_card, &exceptions_card, &data_card] {
        content.addSubview(card);
    }

    // ---- General ----
    add_heading(&content, mtm, "General", GENERAL_HEADER_TOP);
    let general_status_font = subtitle_font();
    let general_status_label = NSTextField::labelWithString(&nsstr(""), mtm);
    general_status_label.setFont(Some(&general_status_font));
    general_status_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    general_status_label.setAlignment(NSTextAlignment::Right);
    general_status_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    general_status_label.setFrame(optical_row_frame(
        WINDOW_W - PAD - 12.0 - 300.0,
        GENERAL_HEADER_TOP,
        300.0,
        HEADER_H,
        &general_status_font,
    ));
    content.addSubview(&general_status_label);

    let engine_titles: Vec<&str> = settings::SearchEngine::ALL
        .iter()
        .map(|e| e.display_name())
        .collect();
    let engine_popup = make_popup(
        mtm,
        POPUP_X,
        GENERAL_TOP + (ROW_H - POPUP_H) / 2.0,
        POPUP_W,
        &engine_titles,
        "Search engine",
        target,
        sel!(settingsSearchEngineChanged:),
    );
    engine_popup.selectItemAtIndex(snapshot.search_engine.index() as isize);
    add_row_icon(
        &content,
        mtm,
        "magnifyingglass",
        &NSColor::systemBlueColor(),
        ICON_X,
        GENERAL_TOP + (ROW_H - ICON_SIZE) / 2.0,
    );
    add_single_line_label(
        &content,
        mtm,
        "Search engine",
        TEXT_X,
        GENERAL_TOP,
        POPUP_X - TEXT_X - 16.0,
        ROW_H,
        &body_font(),
        &NSColor::labelColor(),
    );
    content.addSubview(&engine_popup);
    add_separator(
        &content,
        mtm,
        TEXT_X,
        GENERAL_TOP + ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let appearance_titles: Vec<&str> = settings::Appearance::ALL
        .iter()
        .map(|a| a.display_name())
        .collect();
    let appearance_popup = make_popup(
        mtm,
        POPUP_X,
        GENERAL_TOP + ROW_H + (ROW_H - POPUP_H) / 2.0,
        POPUP_W,
        &appearance_titles,
        "Appearance",
        target,
        sel!(settingsAppearanceChanged:),
    );
    appearance_popup.selectItemAtIndex(snapshot.appearance.index() as isize);
    add_row_icon(
        &content,
        mtm,
        "circle.lefthalf.filled",
        &NSColor::systemIndigoColor(),
        ICON_X,
        GENERAL_TOP + ROW_H + (ROW_H - ICON_SIZE) / 2.0,
    );
    add_single_line_label(
        &content,
        mtm,
        "Appearance",
        TEXT_X,
        GENERAL_TOP + ROW_H,
        POPUP_X - TEXT_X - 16.0,
        ROW_H,
        &body_font(),
        &NSColor::labelColor(),
    );
    content.addSubview(&appearance_popup);
    add_separator(
        &content,
        mtm,
        TEXT_X,
        GENERAL_TOP + 2.0 * ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let layout_titles: Vec<&str> = settings::TabLayout::ALL
        .iter()
        .map(|l| l.display_name())
        .collect();
    let layout_popup = make_popup(
        mtm,
        POPUP_X,
        GENERAL_TOP + 2.0 * ROW_H + (ROW_H - POPUP_H) / 2.0,
        POPUP_W,
        &layout_titles,
        "Tab placement",
        target,
        sel!(settingsTabLayoutChanged:),
    );
    layout_popup.selectItemAtIndex(snapshot.tab_layout.index() as isize);
    add_row_icon(
        &content,
        mtm,
        "sidebar.left",
        &NSColor::systemTealColor(),
        ICON_X,
        GENERAL_TOP + 2.0 * ROW_H + (ROW_H - ICON_SIZE) / 2.0,
    );
    add_single_line_label(
        &content,
        mtm,
        "Tab placement",
        TEXT_X,
        GENERAL_TOP + 2.0 * ROW_H,
        POPUP_X - TEXT_X - 16.0,
        ROW_H,
        &body_font(),
        &NSColor::labelColor(),
    );
    content.addSubview(&layout_popup);

    // ---- Startup & Content Blocking ----
    add_heading(&content, mtm, "Startup & Content Blocking", BROWSING_HEADER_TOP);

    let restore_switch = make_switch(
        mtm,
        BROWSING_TOP,
        TOGGLE_ROW_H,
        snapshot.restore_session,
        "Restore previous tabs when Flint opens",
        target,
        sel!(settingsRestoreSessionChanged:),
    );
    add_row_icon(
        &content,
        mtm,
        "clock.arrow.circlepath",
        &NSColor::systemBlueColor(),
        ICON_X,
        BROWSING_TOP + (TOGGLE_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &content,
        mtm,
        "Restore previous tabs",
        "Reopen your tabs and windows when Flint launches.",
        BROWSING_TOP,
        404.0,
    );
    content.addSubview(&restore_switch);
    add_separator(
        &content,
        mtm,
        TEXT_X,
        BROWSING_TOP + TOGGLE_ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let blocker_switch = make_switch(
        mtm,
        BROWSING_TOP + TOGGLE_ROW_H,
        TOGGLE_ROW_H,
        snapshot.blocker_enabled,
        "Enable content blocker",
        target,
        sel!(settingsBlockerChanged:),
    );
    add_row_icon(
        &content,
        mtm,
        "shield.lefthalf.filled",
        &NSColor::systemGreenColor(),
        ICON_X,
        BROWSING_TOP + TOGGLE_ROW_H + (TOGGLE_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &content,
        mtm,
        "Content blocker",
        "Filter ads and trackers by default. Toggle per site from the address pill.",
        BROWSING_TOP + TOGGLE_ROW_H,
        520.0,
    );
    content.addSubview(&blocker_switch);

    // ---- Content Blocker Exceptions ----
    add_heading(
        &content,
        mtm,
        "Content Blocker Exceptions",
        EXCEPTIONS_HEADER_TOP,
    );
    add_single_line_label(
        &content,
        mtm,
        "Sites listed here load without content blocking. Enter one host per line.",
        ICON_X,
        EXCEPTIONS_TOP + 12.0,
        CARD_W - 2.0 * CARD_PAD,
        15.0,
        &subtitle_font(),
        &NSColor::secondaryLabelColor(),
    );

    let editor_box = {
        let b = NSBox::initWithFrame(
            NSBox::alloc(mtm),
            top_rect(ICON_X, EDITOR_TOP, CARD_W - 2.0 * CARD_PAD, EDITOR_H),
        );
        b.setBoxType(NSBoxType::Custom);
        b.setTitlePosition(NSTitlePosition::NoTitle);
        b.setTransparent(false);
        b.setContentViewMargins(NSSize::new(0.0, 0.0));
        b.setFillColor(&NSColor::underPageBackgroundColor());
        b.setBorderColor(&NSColor::separatorColor());
        b.setBorderWidth(1.0);
        b.setCornerRadius(8.0);
        b
    };
    content.addSubview(&editor_box);

    let scroll_frame = top_rect(
        ICON_X + 2.0,
        EDITOR_TOP + 2.0,
        CARD_W - 2.0 * CARD_PAD - 4.0,
        EDITOR_H - 4.0,
    );
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), scroll_frame);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(false);
    scroll.setAutohidesScrollers(true);
    scroll.setBorderType(NSBorderType::NoBorder);
    scroll.setDrawsBackground(false);
    scroll.setFocusRingType(NSFocusRingType::None);

    let text_size = scroll_frame.size;
    let exceptions_view = SettingsTextView::new(
        mtm,
        NSRect::new(NSPoint::new(0.0, 0.0), text_size),
    );
    exceptions_view.setEditable(true);
    exceptions_view.setSelectable(true);
    exceptions_view.setRichText(false);
    exceptions_view.setAllowsUndo(true);
    exceptions_view.setDrawsBackground(false);
    exceptions_view.setFont(Some(&mono_font()));
    exceptions_view.setTextColor(Some(&NSColor::labelColor()));
    exceptions_view.setTextContainerInset(NSSize::new(8.0, 7.0));
    exceptions_view.setMinSize(NSSize::new(0.0, 0.0));
    exceptions_view.setMaxSize(NSSize::new(text_size.width, f64::MAX));
    exceptions_view.setVerticallyResizable(true);
    exceptions_view.setHorizontallyResizable(false);
    exceptions_view
        .setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable);
    exceptions_view.setAutomaticQuoteSubstitutionEnabled(false);
    exceptions_view.setAutomaticDashSubstitutionEnabled(false);
    exceptions_view.setAutomaticTextReplacementEnabled(false);
    exceptions_view.setAutomaticSpellingCorrectionEnabled(false);
    exceptions_view.setAccessibilityLabel(Some(&nsstr("Content blocker exception hosts")));
    if let Some(container) = unsafe { exceptions_view.textContainer() } {
        container.setWidthTracksTextView(true);
        container.setContainerSize(NSSize::new(text_size.width, f64::MAX));
    }

    let placeholder_font = mono_font();
    let placeholder_label = NSTextField::labelWithString(&nsstr("example.com"), mtm);
    placeholder_label.setFont(Some(&placeholder_font));
    placeholder_label.setTextColor(Some(&NSColor::placeholderTextColor()));
    placeholder_label.setFrame(optical_row_frame(
        ICON_X + 10.0,
        EDITOR_TOP + 9.0,
        200.0,
        16.0,
        &placeholder_font,
    ));
    content.addSubview(&placeholder_label);

    scroll.setDocumentView(Some(&exceptions_view));
    content.addSubview(&scroll);

    let status_label = add_single_line_label(
        &content,
        mtm,
        "",
        ICON_X,
        FOOTER_TOP,
        APPLY_X - ICON_X - 12.0,
        FOOTER_H,
        &subtitle_font(),
        &NSColor::secondaryLabelColor(),
    );

    let apply_button = make_button(
        mtm,
        "Apply Exceptions",
        APPLY_X,
        FOOTER_TOP,
        APPLY_W,
        FOOTER_H,
        target,
        sel!(settingsApplyExceptions:),
    );
    content.addSubview(&apply_button);

    // ---- Browsing Data ----
    add_heading(&content, mtm, "Browsing Data", DATA_HEADER_TOP);
    let data_status_font = subtitle_font();
    let data_status_label = NSTextField::labelWithString(&nsstr(""), mtm);
    data_status_label.setFont(Some(&data_status_font));
    data_status_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    data_status_label.setAlignment(NSTextAlignment::Right);
    data_status_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    data_status_label.setFrame(optical_row_frame(
        WINDOW_W - PAD - 12.0 - 300.0,
        DATA_HEADER_TOP,
        300.0,
        HEADER_H,
        &data_status_font,
    ));
    content.addSubview(&data_status_label);

    let history_button = make_button(
        mtm,
        "Clear History…",
        TRAILING_RIGHT - 126.0,
        DATA_TOP + (DATA_ROW_H - 28.0) / 2.0,
        126.0,
        28.0,
        target,
        sel!(settingsClearHistory:),
    );
    add_row_icon(
        &content,
        mtm,
        "clock",
        &NSColor::systemOrangeColor(),
        ICON_X,
        DATA_TOP + (DATA_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &content,
        mtm,
        "History",
        "Removes visited pages and address suggestions.",
        DATA_TOP,
        TRAILING_RIGHT - 126.0 - 12.0 - TEXT_X,
    );
    content.addSubview(&history_button);
    add_separator(
        &content,
        mtm,
        TEXT_X,
        DATA_TOP + DATA_ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let cookies_button = make_button(
        mtm,
        "Clear Cookies & Site Data…",
        TRAILING_RIGHT - 198.0,
        DATA_TOP + DATA_ROW_H + (DATA_ROW_H - 28.0) / 2.0,
        198.0,
        28.0,
        target,
        sel!(settingsClearCookies:),
    );
    add_row_icon(
        &content,
        mtm,
        "globe",
        &NSColor::systemIndigoColor(),
        ICON_X,
        DATA_TOP + DATA_ROW_H + (DATA_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &content,
        mtm,
        "Cookies & Site Data",
        "Signs you out and removes local storage.",
        DATA_TOP + DATA_ROW_H,
        TRAILING_RIGHT - 198.0 - 12.0 - TEXT_X,
    );
    content.addSubview(&cookies_button);
    add_separator(
        &content,
        mtm,
        TEXT_X,
        DATA_TOP + 2.0 * DATA_ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let clear_all_button = make_button(
        mtm,
        "Clear All…",
        TRAILING_RIGHT - 102.0,
        DATA_TOP + 2.0 * DATA_ROW_H + (DATA_ROW_H - 28.0) / 2.0,
        102.0,
        28.0,
        target,
        sel!(settingsClearAll:),
    );
    clear_all_button.setHasDestructiveAction(true);
    let destructive_font = body_font();
    let destructive_color = NSColor::systemRedColor();
    let destructive_keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let destructive_values = [
        util::any_ref(&*destructive_font),
        util::any_ref(&*destructive_color),
    ];
    let destructive_attrs =
        NSDictionary::from_slices(&destructive_keys, &destructive_values);
    let destructive_title = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &nsstr("Clear All…"),
            Some(&destructive_attrs),
        )
    };
    clear_all_button.setAttributedTitle(&destructive_title);
    add_row_icon(
        &content,
        mtm,
        "trash",
        &NSColor::systemRedColor(),
        ICON_X,
        DATA_TOP + 2.0 * DATA_ROW_H + (DATA_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &content,
        mtm,
        "All Browsing Data",
        "Clears history, cookies, site data, and session.",
        DATA_TOP + 2.0 * DATA_ROW_H,
        TRAILING_RIGHT - 102.0 - 12.0 - TEXT_X,
    );
    content.addSubview(&clear_all_button);

    // Explicit keyboard navigation loop for Tab / Shift-Tab.
    let key_views: [&NSView; 10] = [
        &engine_popup,
        &appearance_popup,
        &layout_popup,
        &restore_switch,
        &blocker_switch,
        &exceptions_view,
        &apply_button,
        &history_button,
        &cookies_button,
        &clear_all_button,
    ];
    for (index, view) in key_views.iter().enumerate() {
        let next = key_views[(index + 1) % key_views.len()];
        unsafe { view.setNextKeyView(Some(next)) };
    }
    window.setAutorecalculatesKeyViewLoop(false);

    // Mark text changes so unsaved edits are visible and Apply is enabled.
    let text_change_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        exceptions_text_did_change();
    });
    let text_observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSTextDidChangeNotification),
            Some(util::any_ref(&*exceptions_view)),
            None,
            &text_change_block,
        )
    };

    UI.with(|cell| {
        *cell.borrow_mut() = Some(SettingsUi {
            window,
            engine_popup,
            appearance_popup,
            layout_popup,
            restore_switch,
            blocker_switch,
            exceptions_view,
            placeholder_label,
            status_label,
            general_status_label,
            data_status_label,
            apply_button,
            _text_observer: text_observer,
        });
    });

    let pending_status = STATUS.with(|c| c.borrow().clone());
    if !pending_status.is_empty() {
        set_status(&pending_status);
    }
    let pending_general_status = GENERAL_STATUS.with(|c| c.borrow().clone());
    if !pending_general_status.is_empty() {
        set_general_status(&pending_general_status);
    }
    let pending_data_status = DATA_STATUS.with(|c| c.borrow().clone());
    if !pending_data_status.is_empty() {
        set_data_status(&pending_data_status);
    }
    update_editor_state();
}

fn set_status_label(label: &NSTextField, text: &str, color: &NSColor) {
    label.setStringValue(&nsstr(text));
    label.setTextColor(Some(color));
    if text.is_empty() {
        label.setToolTip(None);
    } else {
        let tooltip = nsstr(text);
        label.setToolTip(Some(&tooltip));
    }
}

/// Sync placeholder visibility, the Apply button's enabled state, and the
/// unsaved-changes indicator from the current text.
fn update_editor_state_impl(ui: &SettingsUi, user_edit: bool) {
    let text = ui.exceptions_view.string().to_string();
    let focused = EXCEPTIONS_FOCUSED.with(|c| c.get());
    ui.placeholder_label.setHidden(focused || !text.is_empty());
    let last = LAST_SYNCED_EXCEPTIONS.with(|c| c.borrow().clone());
    let dirty = text != last;
    ui.apply_button.setEnabled(dirty);
    if dirty {
        set_status_label(
            &ui.status_label,
            "Unsaved changes",
            &NSColor::systemOrangeColor(),
        );
    } else if user_edit {
        set_status_label(&ui.status_label, "", &NSColor::secondaryLabelColor());
    }
}

fn update_editor_state() {
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            update_editor_state_impl(ui, false);
        }
    });
}

fn exceptions_text_did_change() {
    if SYNCING_TEXT.with(|c| c.get()) {
        return;
    }
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            update_editor_state_impl(ui, true);
        }
    });
}

fn apply_snapshot(snapshot: &settings::Settings, force_text: bool) {
    UI.with(|cell| {
        let borrow = cell.borrow();
        let Some(ui) = borrow.as_ref() else {
            return;
        };
        ui.engine_popup
            .selectItemAtIndex(snapshot.search_engine.index() as isize);
        ui.appearance_popup
            .selectItemAtIndex(snapshot.appearance.index() as isize);
        ui.layout_popup
            .selectItemAtIndex(snapshot.tab_layout.index() as isize);
        ui.restore_switch.setState(if snapshot.restore_session {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        ui.blocker_switch.setState(if snapshot.blocker_enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });

        let current = ui.exceptions_view.string().to_string();
        let last = LAST_SYNCED_EXCEPTIONS.with(|c| c.borrow().clone());
        let editing = EXCEPTIONS_FOCUSED.with(|c| c.get());
        // Preserve unsaved edits: only replace the text when the editor is not
        // focused and its contents still match what we last synced.
        if force_text || (!editing && current == last) {
            let text = snapshot.site_exceptions.join("\n");
            if text != current {
                SYNCING_TEXT.with(|c| c.set(true));
                ui.exceptions_view.setString(&nsstr(&text));
                SYNCING_TEXT.with(|c| c.set(false));
            }
            LAST_SYNCED_EXCEPTIONS.with(|c| *c.borrow_mut() = text);
        }
        update_editor_state_impl(ui, false);
    });
}

/// Show (creating on first use) the Settings window.
pub fn show(mtm: MainThreadMarker) {
    let created = UI.with(|cell| cell.borrow().is_none());
    if created {
        build(mtm);
    }
    let was_visible = UI.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|ui| ui.window.isVisible())
            .unwrap_or(false)
    });
    sync(mtm);
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            ui.window.makeKeyAndOrderFront(None);
            if !was_visible {
                // Open with neutral focus so the exceptions editor only takes
                // the caret when the user clicks it.
                if ui.window.makeFirstResponder(None) {
                    EXCEPTIONS_FOCUSED.with(|c| c.set(false));
                }
            }
        }
    });
    if !was_visible {
        update_editor_state();
    }
    NSApplication::sharedApplication(mtm).activate();
}

/// Update controls from the live settings without stealing unsaved text.
pub fn sync(_mtm: MainThreadMarker) {
    let snapshot = current_settings();
    apply_snapshot(&snapshot, false);
}

/// Update controls and overwrite the exceptions text with the normalized list.
pub fn force_sync(_mtm: MainThreadMarker) {
    let snapshot = current_settings();
    apply_snapshot(&snapshot, true);
}

fn current_settings() -> settings::Settings {
    // `settings_snapshot` reads the live AppState; fall back to persisted
    // defaults if the window is somehow queried before state exists.
    if crate::app::has_state() {
        crate::app::settings_snapshot()
    } else {
        settings::Settings::load()
    }
}

/// Current contents of the exceptions text editor.
pub fn current_exceptions_text() -> String {
    UI.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|ui| ui.exceptions_view.string().to_string())
            .unwrap_or_else(|| {
                crate::app::settings_snapshot().site_exceptions.join("\n")
            })
    })
}

/// Update the status message shown next to Apply Exceptions.
pub fn set_status(text: &str) {
    STATUS.with(|c| *c.borrow_mut() = text.to_string());
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            set_status_label(&ui.status_label, text, &NSColor::secondaryLabelColor());
        }
    });
}

/// Update the status message shown beside the General heading.
pub fn set_general_status(text: &str) {
    GENERAL_STATUS.with(|c| *c.borrow_mut() = text.to_string());
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            set_status_label(
                &ui.general_status_label,
                text,
                &NSColor::secondaryLabelColor(),
            );
        }
    });
}

/// Update the status message shown beside the Browsing Data heading.
pub fn set_data_status(text: &str) {
    DATA_STATUS.with(|c| *c.borrow_mut() = text.to_string());
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            ui.data_status_label.setStringValue(&nsstr(text));
            if text.is_empty() {
                ui.data_status_label.setToolTip(None);
            } else {
                let tooltip = nsstr(text);
                ui.data_status_label.setToolTip(Some(&tooltip));
            }
        }
    });
}
