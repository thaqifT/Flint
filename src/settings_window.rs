//! Native AppKit Settings window (Flint → Settings…, ⌘,).
//!
//! The window is created lazily on first open and retained for the lifetime of
//! the process so closing it only hides it. Controls target `AppController`
//! selectors, matching the rest of the app's menu/action wiring.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBorderType, NSButton, NSColor, NSFont,
    NSAutoresizingMaskOptions, NSPopUpButton, NSScrollView, NSTextField, NSTextView, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::config::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS};
use crate::settings;
use crate::util::{self, nsstr};

const WINDOW_W: f64 = 560.0;
const WINDOW_H: f64 = 520.0;
const PAD: f64 = 24.0;
const INNER_W: f64 = WINDOW_W - 2.0 * PAD;
const POPUP_W: f64 = 232.0;
const POPUP_X: f64 = WINDOW_W - PAD - POPUP_W;
const ROW_H: f64 = 28.0;
const HEADING_H: f64 = SPACE_LG;

struct SettingsUi {
    window: Retained<NSWindow>,
    engine_popup: Retained<NSPopUpButton>,
    appearance_popup: Retained<NSPopUpButton>,
    layout_popup: Retained<NSPopUpButton>,
    restore_checkbox: Retained<NSButton>,
    blocker_checkbox: Retained<NSButton>,
    exceptions_view: Retained<NSTextView>,
    status_label: Retained<NSTextField>,
}

thread_local! {
    static UI: RefCell<Option<SettingsUi>> = const { RefCell::new(None) };
    /// Last text programmatically written into / synced from the exceptions box.
    static LAST_SYNCED_EXCEPTIONS: RefCell<String> = const { RefCell::new(String::new()) };
    static STATUS: RefCell<String> = const { RefCell::new(String::new()) };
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

fn small_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(11.0, util::w_regular())
}

fn add_heading(content: &NSView, mtm: MainThreadMarker, text: &str, top: f64) {
    let font = heading_font();
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    label.setFrame(optical_row_frame(PAD, top, INNER_W, HEADING_H, &font));
    content.addSubview(&label);
}

fn add_row_label(content: &NSView, mtm: MainThreadMarker, text: &str, top: f64) {
    let font = body_font();
    let label = NSTextField::labelWithString(&nsstr(text), mtm);
    label.setFont(Some(&font));
    label.setTextColor(Some(&NSColor::labelColor()));
    label.setFrame(optical_row_frame(PAD, top, POPUP_X - PAD - SPACE_MD, ROW_H, &font));
    content.addSubview(&label);
}

fn make_popup(
    mtm: MainThreadMarker,
    top: f64,
    titles: &[&str],
    target: &AnyObject,
    action: Sel,
) -> Retained<NSPopUpButton> {
    let frame = top_rect(POPUP_X, top + (ROW_H - 26.0) / 2.0, POPUP_W, 26.0);
    let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), frame, false);
    for title in titles {
        popup.addItemWithTitle(&nsstr(title));
    }
    popup.setFont(Some(&body_font()));
    unsafe {
        popup.setTarget(Some(target));
        popup.setAction(Some(action));
    }
    popup
}

fn make_checkbox(
    mtm: MainThreadMarker,
    title: &str,
    top: f64,
    target: &AnyObject,
    action: Sel,
) -> Retained<NSButton> {
    let checkbox = unsafe {
        NSButton::checkboxWithTitle_target_action(&nsstr(title), Some(target), Some(action), mtm)
    };
    checkbox.setFont(Some(&body_font()));
    checkbox.setFrame(top_rect(PAD, top, INNER_W, 22.0));
    checkbox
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
    window.center();
    let content = window.contentView().expect("settings window content view");

    // ---- General ----
    add_heading(&content, mtm, "General", 18.0);

    add_row_label(&content, mtm, "Search engine", 40.0);
    let engine_titles: Vec<&str> = settings::SearchEngine::ALL
        .iter()
        .map(|e| e.display_name())
        .collect();
    let engine_popup = make_popup(
        mtm,
        40.0,
        &engine_titles,
        target,
        sel!(settingsSearchEngineChanged:),
    );
    engine_popup.selectItemAtIndex(snapshot.search_engine.index() as isize);
    content.addSubview(&engine_popup);

    add_row_label(&content, mtm, "Appearance", 74.0);
    let appearance_titles: Vec<&str> = settings::Appearance::ALL
        .iter()
        .map(|a| a.display_name())
        .collect();
    let appearance_popup = make_popup(
        mtm,
        74.0,
        &appearance_titles,
        target,
        sel!(settingsAppearanceChanged:),
    );
    appearance_popup.selectItemAtIndex(snapshot.appearance.index() as isize);
    content.addSubview(&appearance_popup);

    add_row_label(&content, mtm, "Tab placement", 108.0);
    let layout_titles: Vec<&str> = settings::TabLayout::ALL
        .iter()
        .map(|l| l.display_name())
        .collect();
    let layout_popup = make_popup(
        mtm,
        108.0,
        &layout_titles,
        target,
        sel!(settingsTabLayoutChanged:),
    );
    layout_popup.selectItemAtIndex(snapshot.tab_layout.index() as isize);
    content.addSubview(&layout_popup);

    // ---- Startup & content blocking ----
    add_heading(&content, mtm, "Startup & Content Blocking", 148.0);

    let restore_checkbox = make_checkbox(
        mtm,
        "Restore previous tabs when Flint opens",
        168.0,
        target,
        sel!(settingsRestoreSessionChanged:),
    );
    restore_checkbox.setState(if snapshot.restore_session { 1 } else { 0 });
    content.addSubview(&restore_checkbox);

    let blocker_checkbox = make_checkbox(
        mtm,
        "Enable content blocker",
        196.0,
        target,
        sel!(settingsBlockerChanged:),
    );
    blocker_checkbox.setState(if snapshot.blocker_enabled { 1 } else { 0 });
    content.addSubview(&blocker_checkbox);

    // ---- Site exceptions ----
    add_heading(&content, mtm, "Content Blocker Exceptions", 234.0);

    let hint_font = small_font();
    let hint = NSTextField::labelWithString(
        &nsstr("One host per line. Sites listed here load without content blocking (for example, example.com)."),
        mtm,
    );
    hint.setFont(Some(&hint_font));
    hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
    hint.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    let hint_top = 234.0 + HEADING_H + SPACE_XS;
    hint.setFrame(optical_row_frame(PAD, hint_top, INNER_W, HEADING_H, &hint_font));
    content.addSubview(&hint);

    let scroll_frame = top_rect(PAD, hint_top + HEADING_H + SPACE_XS, INNER_W, 110.0);
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), scroll_frame);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(false);
    scroll.setAutohidesScrollers(true);
    scroll.setBorderType(NSBorderType::BezelBorder);
    scroll.setDrawsBackground(true);

    let text_size = NSSize::new(scroll_frame.size.width, scroll_frame.size.height);
    let exceptions_view = NSTextView::initWithFrame(
        NSTextView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), text_size),
    );
    exceptions_view.setEditable(true);
    exceptions_view.setSelectable(true);
    exceptions_view.setRichText(false);
    exceptions_view.setAllowsUndo(true);
    exceptions_view.setDrawsBackground(true);
    exceptions_view.setFont(Some(&NSFont::monospacedSystemFontOfSize_weight(
        12.0,
        util::w_regular(),
    )));
    exceptions_view.setTextColor(Some(&NSColor::labelColor()));
    exceptions_view.setTextContainerInset(NSSize::new(6.0, 6.0));
    exceptions_view.setMinSize(NSSize::new(0.0, 0.0));
    exceptions_view.setMaxSize(NSSize::new(text_size.width, f64::MAX));
    exceptions_view.setVerticallyResizable(true);
    exceptions_view.setHorizontallyResizable(false);
    exceptions_view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    exceptions_view.setAutomaticQuoteSubstitutionEnabled(false);
    exceptions_view.setAutomaticDashSubstitutionEnabled(false);
    exceptions_view.setAutomaticTextReplacementEnabled(false);
    exceptions_view.setAutomaticSpellingCorrectionEnabled(false);
    if let Some(container) = unsafe { exceptions_view.textContainer() } {
        container.setWidthTracksTextView(true);
        container.setContainerSize(NSSize::new(text_size.width, f64::MAX));
    }
    scroll.setDocumentView(Some(&exceptions_view));
    content.addSubview(&scroll);

    let status_font = small_font();
    let status_label = NSTextField::labelWithString(&nsstr(""), mtm);
    status_label.setFont(Some(&status_font));
    status_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    status_label.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    status_label.setFrame(optical_row_frame(PAD, 392.0, 338.0, 26.0, &status_font));
    content.addSubview(&status_label);

    let apply_button = make_button(
        mtm,
        "Apply Exceptions",
        WINDOW_W - PAD - 150.0,
        392.0,
        150.0,
        26.0,
        target,
        sel!(settingsApplyExceptions:),
    );
    content.addSubview(&apply_button);

    // ---- Browsing data ----
    add_heading(&content, mtm, "Browsing Data", 434.0);

    let clear_history = make_button(
        mtm,
        "Clear History…",
        PAD,
        458.0,
        122.0,
        28.0,
        target,
        sel!(settingsClearHistory:),
    );
    content.addSubview(&clear_history);

    let clear_cookies = make_button(
        mtm,
        "Clear Cookies & Site Data…",
        PAD + 122.0 + SPACE_SM,
        458.0,
        194.0,
        28.0,
        target,
        sel!(settingsClearCookies:),
    );
    content.addSubview(&clear_cookies);

    let clear_all = make_button(
        mtm,
        "Clear All…",
        PAD + 122.0 + SPACE_SM + 194.0 + SPACE_SM,
        458.0,
        98.0,
        28.0,
        target,
        sel!(settingsClearAll:),
    );
    content.addSubview(&clear_all);

    UI.with(|cell| {
        *cell.borrow_mut() = Some(SettingsUi {
            window,
            engine_popup,
            appearance_popup,
            layout_popup,
            restore_checkbox,
            blocker_checkbox,
            exceptions_view,
            status_label,
        });
    });

    let pending_status = STATUS.with(|c| c.borrow().clone());
    if !pending_status.is_empty() {
        set_status(&pending_status);
    }
}

/// Returns true when the exceptions text view is currently first responder.
fn exceptions_editor_focused(window: &NSWindow, view: &NSTextView) -> bool {
    let Some(responder) = window.firstResponder() else {
        return false;
    };
    let any: &AnyObject = util::any_ref(&*responder);
    any.downcast_ref::<NSTextView>()
        .map(|tv| std::ptr::eq(tv as *const NSTextView, view as *const NSTextView))
        .unwrap_or(false)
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
        ui.restore_checkbox
            .setState(if snapshot.restore_session { 1 } else { 0 });
        ui.blocker_checkbox
            .setState(if snapshot.blocker_enabled { 1 } else { 0 });

        let current = ui.exceptions_view.string().to_string();
        let last = LAST_SYNCED_EXCEPTIONS.with(|c| c.borrow().clone());
        let editing = exceptions_editor_focused(&ui.window, &ui.exceptions_view);
        // Preserve unsaved edits: only replace the text when the editor is not
        // focused and its contents still match what we last synced.
        if force_text || (!editing && current == last) {
            let text = snapshot.site_exceptions.join("\n");
            if text != current {
                ui.exceptions_view.setString(&nsstr(&text));
            }
            LAST_SYNCED_EXCEPTIONS.with(|c| *c.borrow_mut() = text);
        }
    });
}

/// Show (creating on first use) the Settings window.
pub fn show(mtm: MainThreadMarker) {
    let exists = UI.with(|cell| cell.borrow().is_some());
    if !exists {
        build(mtm);
    }
    sync(mtm);
    UI.with(|cell| {
        if let Some(ui) = cell.borrow().as_ref() {
            ui.window.makeKeyAndOrderFront(None);
        }
    });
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
            ui.status_label.setStringValue(&nsstr(text));
        }
    });
}
