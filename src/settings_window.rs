//! Native AppKit Settings window (Flint → Settings…, ⌘,).
//!
//! The window is created lazily on first open and retained for the lifetime of
//! the process so closing it only hides it. It uses a fixed two-column
//! System Settings-style layout: a translucent sidebar with General, Content
//! Blocker, and Browsing Data destinations, and a detail pane with grouped
//! cards. Controls target `AppController` selectors, matching the rest of the
//! app's menu/action wiring.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBezierPath, NSBorderType, NSBox, NSBoxType,
    NSButton, NSButtonType, NSColor, NSControl, NSControlStateValueOff,
    NSControlStateValueOn, NSEvent, NSFocusRingType, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSImage, NSImageAlignment, NSImageView, NSImageScaling,
    NSLineBreakMode, NSPopUpButton, NSScrollView, NSSwitch, NSTextAlignment,
    NSTextDidChangeNotification, NSTextField, NSTextView, NSTitlebarSeparatorStyle, NSTitlePosition,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSNotification, NSNotificationCenter, NSObject, NSPoint,
    NSRect, NSSize,
};

use crate::settings;
use crate::util::{self, nsstr};

const WINDOW_W: f64 = 760.0;
const WINDOW_H: f64 = 540.0;

// Sidebar geometry.
const SIDEBAR_W: f64 = 208.0;
const SIDEBAR_MARGIN: f64 = 10.0;
const SIDEBAR_ROW_H: f64 = 32.0;
const SIDEBAR_ROW_GAP: f64 = 2.0;
const SIDEBAR_ICON_SIZE: f64 = 22.0;
const SIDEBAR_ICON_X: f64 = 8.0;
const SIDEBAR_LABEL_X: f64 = 42.0;

// Detail pane geometry. Page-local coordinates: x starts at the detail edge.
const DETAIL_X: f64 = SIDEBAR_W;
const DETAIL_W: f64 = WINDOW_W - DETAIL_X;
const PAGE_PAD: f64 = 24.0;
const TITLE_X: f64 = PAGE_PAD;
const HEADER_TOP: f64 = 28.0;
const HEADER_H: f64 = 32.0;
const HEADING_X: f64 = PAGE_PAD + 12.0;
const HEADING_H: f64 = 16.0;
const STATUS_W: f64 = 260.0;

const CARD_X: f64 = PAGE_PAD;
const CARD_W: f64 = DETAIL_W - 2.0 * PAGE_PAD;
const CARD_PAD: f64 = 16.0;
const CARD_RADIUS: f64 = 10.0;
const INNER_X: f64 = CARD_X + CARD_PAD;
const TRAILING_RIGHT: f64 = CARD_X + CARD_W - CARD_PAD;

const ICON_SIZE: f64 = 26.0;
const TEXT_X: f64 = INNER_X + ICON_SIZE + 12.0;

const ROW_H: f64 = 44.0;
const TOGGLE_ROW_H: f64 = 60.0;
const DATA_ROW_H: f64 = 60.0;

const POPUP_W: f64 = 200.0;
const POPUP_H: f64 = 28.0;
const POPUP_X: f64 = TRAILING_RIGHT - POPUP_W;

// General page rhythm (top-down, page-local).
const GENERAL_CARD_TOP: f64 = 76.0;
const GENERAL_CARD_H: f64 = 3.0 * ROW_H;
const GENERAL_HEADING_TOP: f64 = GENERAL_CARD_TOP + GENERAL_CARD_H + 16.0;
const STARTUP_CARD_TOP: f64 = GENERAL_HEADING_TOP + 22.0;
const TOGGLE_TEXT_W: f64 = 384.0;

// Content Blocker page rhythm.
const BLOCKER_CARD_TOP: f64 = 76.0;
const BLOCKER_CARD_H: f64 = TOGGLE_ROW_H;
const EXCEPTIONS_HEADING_TOP: f64 = BLOCKER_CARD_TOP + BLOCKER_CARD_H + 16.0;
const EXCEPTIONS_CARD_TOP: f64 = EXCEPTIONS_HEADING_TOP + 22.0;
const HINT_TOP: f64 = EXCEPTIONS_CARD_TOP + 14.0;
const EDITOR_TOP: f64 = EXCEPTIONS_CARD_TOP + 40.0;
const EDITOR_H: f64 = 124.0;
const FOOTER_TOP: f64 = EDITOR_TOP + EDITOR_H + 10.0;
const FOOTER_H: f64 = 28.0;
const EXCEPTIONS_CARD_H: f64 = FOOTER_TOP + FOOTER_H + 16.0 - EXCEPTIONS_CARD_TOP;
const APPLY_W: f64 = 144.0;
const APPLY_X: f64 = TRAILING_RIGHT - APPLY_W;

// Browsing Data page rhythm.
const DATA_CARD_TOP: f64 = 76.0;
const DATA_CARD_H: f64 = 3.0 * DATA_ROW_H;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsPane {
    General,
    ContentBlocker,
    BrowsingData,
}

impl SettingsPane {
    const ALL: [Self; 3] = [
        Self::General,
        Self::ContentBlocker,
        Self::BrowsingData,
    ];

    fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::ContentBlocker => 1,
            Self::BrowsingData => 2,
        }
    }

    fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Self::General)
    }
}

#[derive(Debug, Default)]
struct SidebarIconIvars {}

define_class!(
    #[unsafe(super(NSImageView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SidebarIconIvars]
    struct SidebarIconView;

    impl SidebarIconView {
        // Let clicks on the icon fall through to the row button underneath.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }

    unsafe impl NSObjectProtocol for SidebarIconView {}
);

impl SidebarIconView {
    fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        image: &NSImage,
        tint: &NSColor,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SidebarIconIvars {});
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setImage(Some(image));
        view.setImageScaling(NSImageScaling::ScaleNone);
        view.setImageAlignment(NSImageAlignment::AlignCenter);
        view.setContentTintColor(Some(tint));
        view
    }
}

struct SidebarRowIvars {
    label: &'static str,
    tile_color: Retained<NSColor>,
    label_font: Retained<NSFont>,
    hovered: Cell<bool>,
    selected: Cell<bool>,
    pressed: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SidebarRowIvars]
    struct SidebarRowView;

    impl SidebarRowView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_row();
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            if !self.ivars().hovered.get() {
                self.ivars().hovered.set(true);
                self.invalidate();
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if self.ivars().hovered.get() {
                self.ivars().hovered.set(false);
                self.invalidate();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().pressed.set(true);
            self.invalidate();
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            self.ivars().pressed.set(false);
            self.invalidate();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.invalidate();
        }
    }

    unsafe impl NSObjectProtocol for SidebarRowView {}
);

impl SidebarRowView {
    fn new(
        mtm: MainThreadMarker,
        pane: SettingsPane,
        label: &'static str,
        symbol: &str,
        color: &Retained<NSColor>,
        selected: bool,
        target: &AnyObject,
        action: Sel,
        frame: NSRect,
    ) -> Retained<Self> {
        let ivars = SidebarRowIvars {
            label,
            tile_color: color.clone(),
            label_font: NSFont::systemFontOfSize_weight(13.0, util::w_medium()),
            hovered: Cell::new(false),
            selected: Cell::new(selected),
            pressed: Cell::new(false),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let row: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        row.setButtonType(NSButtonType::MomentaryChange);
        row.setBordered(false);
        row.setTitle(&nsstr(label));
        row.setFocusRingType(NSFocusRingType::None);
        row.setRefusesFirstResponder(true);
        unsafe {
            row.setTarget(Some(target));
            row.setAction(Some(action));
        }
        row.setTag(pane.index() as isize);
        row.setAccessibilityLabel(Some(&nsstr(label)));
        row.setAccessibilitySelected(selected);

        let icon = util::symbol_image(symbol, 13.0, util::w_semibold()).unwrap_or_else(|| {
            util::symbol_image("circle", 13.0, util::w_semibold())
                .expect("SF Symbol fallback must exist")
        });
        let icon_frame = NSRect::new(
            NSPoint::new(
                SIDEBAR_ICON_X,
                ((SIDEBAR_ROW_H - SIDEBAR_ICON_SIZE) / 2.0).round(),
            ),
            NSSize::new(SIDEBAR_ICON_SIZE, SIDEBAR_ICON_SIZE),
        );
        let icon_view = SidebarIconView::new(mtm, icon_frame, &icon, color);
        row.addSubview(&icon_view);

        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                options,
                Some(util::any_ref(&*row)),
                None,
            )
        };
        row.addTrackingArea(&area);
        row
    }

    fn invalidate(&self) {
        let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
    }

    fn set_selected(&self, selected: bool) {
        if self.ivars().selected.get() != selected {
            self.ivars().selected.set(selected);
            self.setAccessibilitySelected(selected);
            self.invalidate();
        }
    }

    fn draw_row(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        let w = bounds.size.width;
        let h = bounds.size.height;
        if w <= 1.0 || h <= 1.0 {
            return;
        }

        let selected = iv.selected.get();
        let pressed = iv.pressed.get();
        let hovered = iv.hovered.get();
        let background = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 8.0, 8.0);
        if selected {
            let alpha = if pressed { 0.26 } else { 0.18 };
            NSColor::selectedContentBackgroundColor()
                .colorWithAlphaComponent(alpha)
                .setFill();
            background.fill();
        } else if pressed {
            NSColor::labelColor()
                .colorWithAlphaComponent(0.10)
                .setFill();
            background.fill();
        } else if hovered {
            NSColor::labelColor()
                .colorWithAlphaComponent(0.06)
                .setFill();
            background.fill();
        }

        let tile_size = SIDEBAR_ICON_SIZE;
        let tile_rect = NSRect::new(
            NSPoint::new(SIDEBAR_ICON_X, ((h - tile_size) / 2.0).floor()),
            NSSize::new(tile_size, tile_size),
        );
        iv.tile_color
            .colorWithAlphaComponent(0.16)
            .setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(tile_rect, 6.0, 6.0).fill();

        let text_rect = util::optical_text_rect_y(
            SIDEBAR_LABEL_X,
            0.0,
            (w - SIDEBAR_LABEL_X - 8.0).max(0.0),
            h,
            &iv.label_font,
        );
        util::draw_text(
            iv.label,
            text_rect,
            &iv.label_font,
            &NSColor::labelColor(),
            NSTextAlignment::Left,
            NSLineBreakMode::ByTruncatingTail,
        );
    }
}

#[derive(Debug, Default)]
struct SettingsNavIvars {}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SettingsNavIvars]
    struct SettingsNavTarget;

    impl SettingsNavTarget {
        #[unsafe(method(sidebarSelected:))]
        fn sidebar_selected(&self, sender: Option<&AnyObject>) {
            if let Some(button) = sender.and_then(|obj| obj.downcast_ref::<NSButton>()) {
                select_pane(SettingsPane::from_index(button.tag().max(0) as usize));
            }
        }
    }

    unsafe impl NSObjectProtocol for SettingsNavTarget {}
);

impl SettingsNavTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SettingsNavIvars {});
        unsafe { msg_send![super(this), init] }
    }
}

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

/// Move keyboard focus through the window's key view loop, skipping disabled,
/// hidden, and non-focusable views.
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
        let visible = !view.isHiddenOrHasHiddenAncestor();
        if enabled
            && visible
            && view.acceptsFirstResponder()
            && window.makeFirstResponder(Some(&view))
        {
            return;
        }
        candidate = step(&view);
    }
}

struct SettingsUi {
    window: Retained<NSWindow>,
    pages: [Retained<NSView>; 3],
    sidebar_rows: [Retained<SidebarRowView>; 3],
    current_pane: Cell<SettingsPane>,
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
    history_button: Retained<NSButton>,
    cookies_button: Retained<NSButton>,
    clear_all_button: Retained<NSButton>,
    _nav_target: Retained<SettingsNavTarget>,
    _text_observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

struct GeneralControls {
    engine_popup: Retained<NSPopUpButton>,
    appearance_popup: Retained<NSPopUpButton>,
    layout_popup: Retained<NSPopUpButton>,
    restore_switch: Retained<NSSwitch>,
    general_status_label: Retained<NSTextField>,
}

struct BlockerControls {
    blocker_switch: Retained<NSSwitch>,
    exceptions_view: Retained<SettingsTextView>,
    placeholder_label: Retained<NSTextField>,
    status_label: Retained<NSTextField>,
    apply_button: Retained<NSButton>,
}

struct DataControls {
    data_status_label: Retained<NSTextField>,
    history_button: Retained<NSButton>,
    cookies_button: Retained<NSButton>,
    clear_all_button: Retained<NSButton>,
}

thread_local! {
    static UI: RefCell<Option<SettingsUi>> = const { RefCell::new(None) };
    /// Last text programmatically written into / synced from the exceptions box.
    static LAST_SYNCED_EXCEPTIONS: RefCell<String> = const { RefCell::new(String::new()) };
    static STATUS: RefCell<String> = const { RefCell::new(String::new()) };
    static GENERAL_STATUS: RefCell<String> = const { RefCell::new(String::new()) };
    static DATA_STATUS: RefCell<String> = const { RefCell::new(String::new()) };
    /// Remembered sidebar destination while the app runs (not persisted).
    static SELECTED_PANE: Cell<SettingsPane> = const { Cell::new(SettingsPane::General) };
    /// Guard so programmatic text updates do not read as user edits.
    static SYNCING_TEXT: Cell<bool> = const { Cell::new(false) };
    /// True while the exceptions editor is first responder (tracked directly
    /// because AppKit updates the window's first responder after this callback).
    static EXCEPTIONS_FOCUSED: Cell<bool> = const { Cell::new(false) };
}

/// Convert a top-down rect (origin at the top-left of the window content) to
/// AppKit's bottom-left coordinate space. Page views are full window height, so
/// the same conversion applies inside them.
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

fn title_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(22.0, util::w_semibold())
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

fn make_page(mtm: MainThreadMarker) -> Retained<NSView> {
    NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(DETAIL_W, WINDOW_H)),
    )
}

fn add_page_title(page: &NSView, mtm: MainThreadMarker, text: &str) {
    let font = title_font();
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::labelColor()));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label.setFrame(optical_row_frame(
        TITLE_X,
        HEADER_TOP,
        DETAIL_W - TITLE_X - PAGE_PAD - STATUS_W,
        HEADER_H,
        &font,
    ));
    page.addSubview(&label);
}

fn add_header_status_label(page: &NSView, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let font = subtitle_font();
    let label = NSTextField::labelWithString(&nsstr(""), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    label.setAlignment(NSTextAlignment::Right);
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label.setFrame(optical_row_frame(
        DETAIL_W - PAGE_PAD - STATUS_W,
        HEADER_TOP,
        STATUS_W,
        HEADER_H,
        &font,
    ));
    page.addSubview(&label);
    label
}

fn add_heading(page: &NSView, mtm: MainThreadMarker, text: &str, top: f64) {
    let font = heading_font();
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    label.setFrame(optical_row_frame(
        HEADING_X,
        top,
        DETAIL_W - HEADING_X - PAGE_PAD,
        HEADING_H,
        &font,
    ));
    page.addSubview(&label);
}

fn add_single_line_label(
    page: &NSView,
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
    page.addSubview(&label);
    label
}

fn add_two_line_labels(
    page: &NSView,
    mtm: MainThreadMarker,
    title: &str,
    subtitle: &str,
    row_top: f64,
    row_h: f64,
    width: f64,
) {
    let title_font = body_font();
    let sub_font = subtitle_font();
    let offset = ((row_h - 40.0) / 2.0).max(0.0).floor();

    let title_label = NSTextField::labelWithString(&nsstr(title), mtm);
    title_label.setFont(Some(&title_font));
    title_label.setTextColor(Some(&NSColor::labelColor()));
    title_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    title_label.setFrame(optical_row_frame(
        TEXT_X,
        row_top + offset,
        width,
        22.0,
        &title_font,
    ));
    page.addSubview(&title_label);

    let sub_label = NSTextField::labelWithString(&nsstr(subtitle), mtm);
    sub_label.setFont(Some(&sub_font));
    sub_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    sub_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    sub_label.setFrame(optical_row_frame(
        TEXT_X,
        row_top + offset + 18.0,
        width,
        18.0,
        &sub_font,
    ));
    page.addSubview(&sub_label);
}

fn make_card(
    mtm: MainThreadMarker,
    x: f64,
    top: f64,
    width: f64,
    height: f64,
) -> Retained<NSBox> {
    let card = NSBox::initWithFrame(NSBox::alloc(mtm), top_rect(x, top, width, height));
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

fn add_separator(page: &NSView, mtm: MainThreadMarker, x: f64, top: f64, width: f64) {
    let sep = NSBox::initWithFrame(NSBox::alloc(mtm), top_rect(x, top, width, 1.0));
    sep.setBoxType(NSBoxType::Custom);
    sep.setTitlePosition(NSTitlePosition::NoTitle);
    sep.setTransparent(false);
    sep.setContentViewMargins(NSSize::new(0.0, 0.0));
    sep.setFillColor(&NSColor::separatorColor());
    sep.setBorderWidth(0.0);
    sep.setCornerRadius(0.0);
    page.addSubview(&sep);
}

fn add_row_icon(
    page: &NSView,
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
    page.addSubview(&tile);

    if let Some(image) = util::symbol_image(symbol, 13.0, util::w_semibold()) {
        let image_view = NSImageView::imageViewWithImage(&image, mtm);
        image_view.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(ICON_SIZE, ICON_SIZE),
        ));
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
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(&nsstr(title), Some(target), Some(action), mtm)
    };
    button.setFont(Some(&body_font()));
    button.setFrame(top_rect(x, top, width, height));
    button
}

fn add_sidebar_heading(sidebar: &NSVisualEffectView, mtm: MainThreadMarker, text: &str, top: f64) {
    let font = NSFont::systemFontOfSize_weight(11.0, util::w_semibold());
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    label.setFrame(optical_row_frame(
        18.0,
        top,
        SIDEBAR_W - 36.0,
        HEADING_H,
        &font,
    ));
    sidebar.addSubview(&label);
}

fn build_general_page(
    mtm: MainThreadMarker,
    snapshot: &settings::Settings,
    target: &AnyObject,
) -> (Retained<NSView>, GeneralControls) {
    let page = make_page(mtm);

    let settings_card = make_card(mtm, CARD_X, GENERAL_CARD_TOP, CARD_W, GENERAL_CARD_H);
    let startup_card = make_card(mtm, CARD_X, STARTUP_CARD_TOP, CARD_W, TOGGLE_ROW_H);
    page.addSubview(&settings_card);
    page.addSubview(&startup_card);

    add_page_title(&page, mtm, "General");
    let general_status_label = add_header_status_label(&page, mtm);

    let engine_titles: Vec<&str> = settings::SearchEngine::ALL
        .iter()
        .map(|e| e.display_name())
        .collect();
    let engine_popup = make_popup(
        mtm,
        POPUP_X,
        GENERAL_CARD_TOP + (ROW_H - POPUP_H) / 2.0,
        POPUP_W,
        &engine_titles,
        "Search engine",
        target,
        sel!(settingsSearchEngineChanged:),
    );
    engine_popup.selectItemAtIndex(snapshot.search_engine.index() as isize);
    add_row_icon(
        &page,
        mtm,
        "magnifyingglass",
        &NSColor::systemBlueColor(),
        INNER_X,
        GENERAL_CARD_TOP + (ROW_H - ICON_SIZE) / 2.0,
    );
    add_single_line_label(
        &page,
        mtm,
        "Search engine",
        TEXT_X,
        GENERAL_CARD_TOP,
        POPUP_X - TEXT_X - 16.0,
        ROW_H,
        &body_font(),
        &NSColor::labelColor(),
    );
    page.addSubview(&engine_popup);
    add_separator(
        &page,
        mtm,
        TEXT_X,
        GENERAL_CARD_TOP + ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let appearance_titles: Vec<&str> = settings::Appearance::ALL
        .iter()
        .map(|a| a.display_name())
        .collect();
    let appearance_popup = make_popup(
        mtm,
        POPUP_X,
        GENERAL_CARD_TOP + ROW_H + (ROW_H - POPUP_H) / 2.0,
        POPUP_W,
        &appearance_titles,
        "Appearance",
        target,
        sel!(settingsAppearanceChanged:),
    );
    appearance_popup.selectItemAtIndex(snapshot.appearance.index() as isize);
    add_row_icon(
        &page,
        mtm,
        "circle.lefthalf.filled",
        &NSColor::systemIndigoColor(),
        INNER_X,
        GENERAL_CARD_TOP + ROW_H + (ROW_H - ICON_SIZE) / 2.0,
    );
    add_single_line_label(
        &page,
        mtm,
        "Appearance",
        TEXT_X,
        GENERAL_CARD_TOP + ROW_H,
        POPUP_X - TEXT_X - 16.0,
        ROW_H,
        &body_font(),
        &NSColor::labelColor(),
    );
    page.addSubview(&appearance_popup);
    add_separator(
        &page,
        mtm,
        TEXT_X,
        GENERAL_CARD_TOP + 2.0 * ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let layout_titles: Vec<&str> = settings::TabLayout::ALL
        .iter()
        .map(|l| l.display_name())
        .collect();
    let layout_popup = make_popup(
        mtm,
        POPUP_X,
        GENERAL_CARD_TOP + 2.0 * ROW_H + (ROW_H - POPUP_H) / 2.0,
        POPUP_W,
        &layout_titles,
        "Tab placement",
        target,
        sel!(settingsTabLayoutChanged:),
    );
    layout_popup.selectItemAtIndex(snapshot.tab_layout.index() as isize);
    add_row_icon(
        &page,
        mtm,
        "sidebar.left",
        &NSColor::systemTealColor(),
        INNER_X,
        GENERAL_CARD_TOP + 2.0 * ROW_H + (ROW_H - ICON_SIZE) / 2.0,
    );
    add_single_line_label(
        &page,
        mtm,
        "Tab placement",
        TEXT_X,
        GENERAL_CARD_TOP + 2.0 * ROW_H,
        POPUP_X - TEXT_X - 16.0,
        ROW_H,
        &body_font(),
        &NSColor::labelColor(),
    );
    page.addSubview(&layout_popup);

    add_heading(&page, mtm, "Startup", GENERAL_HEADING_TOP);

    let restore_switch = make_switch(
        mtm,
        STARTUP_CARD_TOP,
        TOGGLE_ROW_H,
        snapshot.restore_session,
        "Restore previous tabs when Flint opens",
        target,
        sel!(settingsRestoreSessionChanged:),
    );
    add_row_icon(
        &page,
        mtm,
        "clock.arrow.circlepath",
        &NSColor::systemBlueColor(),
        INNER_X,
        STARTUP_CARD_TOP + (TOGGLE_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &page,
        mtm,
        "Restore previous tabs",
        "Reopen your tabs and windows when Flint launches.",
        STARTUP_CARD_TOP,
        TOGGLE_ROW_H,
        TOGGLE_TEXT_W,
    );
    page.addSubview(&restore_switch);

    (
        page,
        GeneralControls {
            engine_popup,
            appearance_popup,
            layout_popup,
            restore_switch,
            general_status_label,
        },
    )
}

fn build_blocker_page(
    mtm: MainThreadMarker,
    snapshot: &settings::Settings,
    target: &AnyObject,
) -> (Retained<NSView>, BlockerControls) {
    let page = make_page(mtm);

    let enable_card = make_card(mtm, CARD_X, BLOCKER_CARD_TOP, CARD_W, BLOCKER_CARD_H);
    let exceptions_card = make_card(
        mtm,
        CARD_X,
        EXCEPTIONS_CARD_TOP,
        CARD_W,
        EXCEPTIONS_CARD_H,
    );
    page.addSubview(&enable_card);
    page.addSubview(&exceptions_card);

    add_page_title(&page, mtm, "Content Blocker");

    let blocker_switch = make_switch(
        mtm,
        BLOCKER_CARD_TOP,
        TOGGLE_ROW_H,
        snapshot.blocker_enabled,
        "Enable content blocker",
        target,
        sel!(settingsBlockerChanged:),
    );
    add_row_icon(
        &page,
        mtm,
        "shield.lefthalf.filled",
        &NSColor::systemGreenColor(),
        INNER_X,
        BLOCKER_CARD_TOP + (TOGGLE_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &page,
        mtm,
        "Enable content blocker",
        "Filter ads and trackers by default. Toggle per site from the address pill.",
        BLOCKER_CARD_TOP,
        TOGGLE_ROW_H,
        TOGGLE_TEXT_W,
    );
    page.addSubview(&blocker_switch);

    add_heading(&page, mtm, "Exceptions", EXCEPTIONS_HEADING_TOP);
    add_single_line_label(
        &page,
        mtm,
        "Sites listed here load without content blocking. Enter one host per line.",
        INNER_X,
        HINT_TOP,
        CARD_W - 2.0 * CARD_PAD,
        16.0,
        &subtitle_font(),
        &NSColor::secondaryLabelColor(),
    );

    let editor_box = {
        let b = NSBox::initWithFrame(
            NSBox::alloc(mtm),
            top_rect(INNER_X, EDITOR_TOP, CARD_W - 2.0 * CARD_PAD, EDITOR_H),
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
    page.addSubview(&editor_box);

    let scroll_frame = top_rect(
        INNER_X + 2.0,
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
        INNER_X + 10.0,
        EDITOR_TOP + 9.0,
        200.0,
        16.0,
        &placeholder_font,
    ));
    page.addSubview(&placeholder_label);

    scroll.setDocumentView(Some(&exceptions_view));
    page.addSubview(&scroll);

    let status_label = add_single_line_label(
        &page,
        mtm,
        "",
        INNER_X,
        FOOTER_TOP,
        APPLY_X - INNER_X - 12.0,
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
    page.addSubview(&apply_button);

    (
        page,
        BlockerControls {
            blocker_switch,
            exceptions_view,
            placeholder_label,
            status_label,
            apply_button,
        },
    )
}

fn build_data_page(
    mtm: MainThreadMarker,
    target: &AnyObject,
) -> (Retained<NSView>, DataControls) {
    let page = make_page(mtm);

    let data_card = make_card(mtm, CARD_X, DATA_CARD_TOP, CARD_W, DATA_CARD_H);
    page.addSubview(&data_card);

    add_page_title(&page, mtm, "Browsing Data");
    let data_status_label = add_header_status_label(&page, mtm);

    let history_button = make_button(
        mtm,
        "Clear History…",
        TRAILING_RIGHT - 126.0,
        DATA_CARD_TOP + (DATA_ROW_H - 28.0) / 2.0,
        126.0,
        28.0,
        target,
        sel!(settingsClearHistory:),
    );
    add_row_icon(
        &page,
        mtm,
        "clock",
        &NSColor::systemOrangeColor(),
        INNER_X,
        DATA_CARD_TOP + (DATA_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &page,
        mtm,
        "History",
        "Removes visited pages and address suggestions.",
        DATA_CARD_TOP,
        DATA_ROW_H,
        TRAILING_RIGHT - 126.0 - 12.0 - TEXT_X,
    );
    page.addSubview(&history_button);
    add_separator(
        &page,
        mtm,
        TEXT_X,
        DATA_CARD_TOP + DATA_ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let cookies_button = make_button(
        mtm,
        "Clear Cookies & Site Data…",
        TRAILING_RIGHT - 198.0,
        DATA_CARD_TOP + DATA_ROW_H + (DATA_ROW_H - 28.0) / 2.0,
        198.0,
        28.0,
        target,
        sel!(settingsClearCookies:),
    );
    add_row_icon(
        &page,
        mtm,
        "globe",
        &NSColor::systemIndigoColor(),
        INNER_X,
        DATA_CARD_TOP + DATA_ROW_H + (DATA_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &page,
        mtm,
        "Cookies & Site Data",
        "Signs you out and removes local storage.",
        DATA_CARD_TOP + DATA_ROW_H,
        DATA_ROW_H,
        TRAILING_RIGHT - 198.0 - 12.0 - TEXT_X,
    );
    page.addSubview(&cookies_button);
    add_separator(
        &page,
        mtm,
        TEXT_X,
        DATA_CARD_TOP + 2.0 * DATA_ROW_H,
        TRAILING_RIGHT - TEXT_X,
    );

    let clear_all_button = make_button(
        mtm,
        "Clear All…",
        TRAILING_RIGHT - 102.0,
        DATA_CARD_TOP + 2.0 * DATA_ROW_H + (DATA_ROW_H - 28.0) / 2.0,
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
    let destructive_attrs = NSDictionary::from_slices(&destructive_keys, &destructive_values);
    let destructive_title = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &nsstr("Clear All…"),
            Some(&destructive_attrs),
        )
    };
    clear_all_button.setAttributedTitle(&destructive_title);
    add_row_icon(
        &page,
        mtm,
        "trash",
        &NSColor::systemRedColor(),
        INNER_X,
        DATA_CARD_TOP + 2.0 * DATA_ROW_H + (DATA_ROW_H - ICON_SIZE) / 2.0,
    );
    add_two_line_labels(
        &page,
        mtm,
        "All Browsing Data",
        "Clears history, cookies, site data, and session.",
        DATA_CARD_TOP + 2.0 * DATA_ROW_H,
        DATA_ROW_H,
        TRAILING_RIGHT - 102.0 - 12.0 - TEXT_X,
    );
    page.addSubview(&clear_all_button);

    (
        page,
        DataControls {
            data_status_label,
            history_button,
            cookies_button,
            clear_all_button,
        },
    )
}

fn link_key_views(views: &[&NSView]) {
    if views.is_empty() {
        return;
    }
    for (index, view) in views.iter().enumerate() {
        let next = views[(index + 1) % views.len()];
        unsafe { view.setNextKeyView(Some(next)) };
    }
}

fn configure_key_loop(ui: &SettingsUi, pane: SettingsPane) {
    match pane {
        SettingsPane::General => {
            let views: [&NSView; 4] = [
                &ui.engine_popup,
                &ui.appearance_popup,
                &ui.layout_popup,
                &ui.restore_switch,
            ];
            link_key_views(&views);
        }
        SettingsPane::ContentBlocker => {
            let views: [&NSView; 3] = [&ui.blocker_switch, &ui.exceptions_view, &ui.apply_button];
            link_key_views(&views);
        }
        SettingsPane::BrowsingData => {
            let views: [&NSView; 3] = [
                &ui.history_button,
                &ui.cookies_button,
                &ui.clear_all_button,
            ];
            link_key_views(&views);
        }
    }
}

fn apply_pane_selection(ui: &SettingsUi, pane: SettingsPane) {
    let old = ui.current_pane.replace(pane);
    if old == pane {
        return;
    }

    // Leaving a pane ends editing in that pane only; returning never steals
    // focus back to the exceptions editor.
    if let Some(responder) = ui.window.firstResponder() {
        if let Some(view) = responder.downcast_ref::<NSView>() {
            let old_page: &NSView = &ui.pages[old.index()];
            let inside = std::ptr::eq(view as *const NSView, old_page as *const NSView)
                || view.isDescendantOf(old_page);
            if inside {
                let _ = ui.window.makeFirstResponder(None);
            }
        }
    }

    for (index, page) in ui.pages.iter().enumerate() {
        page.setHidden(index != pane.index());
    }
    for (index, row) in ui.sidebar_rows.iter().enumerate() {
        row.set_selected(index == pane.index());
    }
    configure_key_loop(ui, pane);
    update_editor_state();
}

fn select_pane(pane: SettingsPane) {
    SELECTED_PANE.with(|c| c.set(pane));
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            apply_pane_selection(ui, pane);
        }
    });
}

fn build(mtm: MainThreadMarker) {
    let snapshot = crate::app::settings_snapshot();
    let controller = crate::app::settings_controller();
    let target: &AnyObject = util::any_ref(&*controller);
    let initial_pane = SELECTED_PANE.with(|c| c.get());

    let window = unsafe {
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::FullSizeContentView;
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
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setMovableByWindowBackground(true);
    window.center();
    let content = window.contentView().expect("settings window content view");

    // ---- Sidebar ----
    let nav_target = SettingsNavTarget::new(mtm);
    let sidebar = NSVisualEffectView::initWithFrame(
        NSVisualEffectView::alloc(mtm),
        top_rect(0.0, 0.0, SIDEBAR_W, WINDOW_H),
    );
    sidebar.setMaterial(NSVisualEffectMaterial::Sidebar);
    sidebar.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    sidebar.setState(NSVisualEffectState::FollowsWindowActiveState);
    content.addSubview(&sidebar);

    let browser_header_top = 50.0;
    let general_row_top = 70.0;
    let blocker_row_top = general_row_top + SIDEBAR_ROW_H + SIDEBAR_ROW_GAP;
    let privacy_header_top = blocker_row_top + SIDEBAR_ROW_H + 20.0;
    let data_row_top = privacy_header_top + HEADING_H + 4.0;

    add_sidebar_heading(&sidebar, mtm, "Browser", browser_header_top);
    add_sidebar_heading(&sidebar, mtm, "Privacy & Security", privacy_header_top);

    let row_w = SIDEBAR_W - 2.0 * SIDEBAR_MARGIN;
    let nav_any: &AnyObject = util::any_ref(&*nav_target);
    let make_row = |pane: SettingsPane,
                    label: &'static str,
                    symbol: &str,
                    color: Retained<NSColor>,
                    top: f64,
                    selected: bool| {
        SidebarRowView::new(
            mtm,
            pane,
            label,
            symbol,
            &color,
            selected,
            nav_any,
            sel!(sidebarSelected:),
            top_rect(SIDEBAR_MARGIN, top, row_w, SIDEBAR_ROW_H),
        )
    };
    let general_row = make_row(
        SettingsPane::General,
        "General",
        "gearshape.fill",
        NSColor::systemBlueColor(),
        general_row_top,
        initial_pane == SettingsPane::General,
    );
    let blocker_row = make_row(
        SettingsPane::ContentBlocker,
        "Content Blocker",
        "shield.lefthalf.filled",
        NSColor::systemGreenColor(),
        blocker_row_top,
        initial_pane == SettingsPane::ContentBlocker,
    );
    let data_row = make_row(
        SettingsPane::BrowsingData,
        "Browsing Data",
        "clock.arrow.circlepath",
        NSColor::systemOrangeColor(),
        data_row_top,
        initial_pane == SettingsPane::BrowsingData,
    );
    sidebar.addSubview(&general_row);
    sidebar.addSubview(&blocker_row);
    sidebar.addSubview(&data_row);
    let sidebar_rows = [general_row, blocker_row, data_row];

    // ---- Detail pane background & divider ----
    let detail_bg = NSBox::initWithFrame(
        NSBox::alloc(mtm),
        top_rect(DETAIL_X, 0.0, DETAIL_W, WINDOW_H),
    );
    detail_bg.setBoxType(NSBoxType::Custom);
    detail_bg.setTitlePosition(NSTitlePosition::NoTitle);
    detail_bg.setTransparent(false);
    detail_bg.setContentViewMargins(NSSize::new(0.0, 0.0));
    detail_bg.setFillColor(&NSColor::underPageBackgroundColor());
    detail_bg.setBorderWidth(0.0);
    detail_bg.setCornerRadius(0.0);
    content.addSubview(&detail_bg);

    let divider = NSBox::initWithFrame(
        NSBox::alloc(mtm),
        top_rect(DETAIL_X, 0.0, 1.0, WINDOW_H),
    );
    divider.setBoxType(NSBoxType::Custom);
    divider.setTitlePosition(NSTitlePosition::NoTitle);
    divider.setTransparent(false);
    divider.setContentViewMargins(NSSize::new(0.0, 0.0));
    divider.setFillColor(&NSColor::separatorColor());
    divider.setBorderWidth(0.0);
    divider.setCornerRadius(0.0);
    content.addSubview(&divider);

    // ---- Pages ----
    let (general_page, general) = build_general_page(mtm, &snapshot, target);
    let (blocker_page, blocker) = build_blocker_page(mtm, &snapshot, target);
    let (data_page, data) = build_data_page(mtm, target);

    let page_frame = NSRect::new(NSPoint::new(DETAIL_X, 0.0), NSSize::new(DETAIL_W, WINDOW_H));
    general_page.setFrame(page_frame);
    blocker_page.setFrame(page_frame);
    data_page.setFrame(page_frame);

    general_page.setHidden(initial_pane != SettingsPane::General);
    blocker_page.setHidden(initial_pane != SettingsPane::ContentBlocker);
    data_page.setHidden(initial_pane != SettingsPane::BrowsingData);

    content.addSubview(&general_page);
    content.addSubview(&blocker_page);
    content.addSubview(&data_page);
    let pages = [general_page, blocker_page, data_page];

    // Explicit keyboard navigation loops, one per pane.
    window.setAutorecalculatesKeyViewLoop(false);

    // Mark text changes so unsaved edits are visible and Apply is enabled.
    let text_change_block = RcBlock::new(move |_note: NonNull<NSNotification>| {
        exceptions_text_did_change();
    });
    let text_observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSTextDidChangeNotification),
            Some(util::any_ref(&*blocker.exceptions_view)),
            None,
            &text_change_block,
        )
    };

    UI.with(|cell| {
        *cell.borrow_mut() = Some(SettingsUi {
            window,
            pages,
            sidebar_rows,
            current_pane: Cell::new(initial_pane),
            engine_popup: general.engine_popup,
            appearance_popup: general.appearance_popup,
            layout_popup: general.layout_popup,
            restore_switch: general.restore_switch,
            blocker_switch: blocker.blocker_switch,
            exceptions_view: blocker.exceptions_view,
            placeholder_label: blocker.placeholder_label,
            status_label: blocker.status_label,
            general_status_label: general.general_status_label,
            data_status_label: data.data_status_label,
            apply_button: blocker.apply_button,
            history_button: data.history_button,
            cookies_button: data.cookies_button,
            clear_all_button: data.clear_all_button,
            _nav_target: nav_target,
            _text_observer: text_observer,
        });
    });

    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            configure_key_loop(ui, initial_pane);
        }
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

/// Update the status message shown in the General pane header.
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

/// Update the status message shown in the Browsing Data pane header.
pub fn set_data_status(text: &str) {
    DATA_STATUS.with(|c| *c.borrow_mut() = text.to_string());
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            set_status_label(
                &ui.data_status_label,
                text,
                &NSColor::secondaryLabelColor(),
            );
        }
    });
}
