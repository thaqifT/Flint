//! Application state, controller, window/chrome layout and browser actions.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationDelegate, NSAccessibility, NSBackingStoreType,
    NSButton, NSColor, NSControl, NSControlTextEditingDelegate, NSEvent, NSEventMask,
    NSFocusRingType, NSFont, NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSGlassEffectView, NSGlassEffectViewStyle, NSImage, NSImageView, NSLineBreakMode, NSMenu,
    NSMenuItem, NSModalResponseOK, NSOpenPanel, NSPopUpButton, NSPopover, NSPopoverBehavior, NSPrintInfo,
    NSResponder, NSReturnTextMovement, NSScreen, NSSearchField,
    NSSearchFieldDelegate, NSSwitch, NSTextAlignment, NSTextField, NSTextFieldDelegate,
    NSTextMovementUserInfoKey, NSTextView, NSView, NSViewController, NSWindow, NSWindowButton,
    NSWindowCollectionBehavior, NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
    NSWorkspace,
};
use objc2_foundation::{
    ns_string, NSArray, NSData, NSDate, NSEdgeInsets, NSError, NSNotification, NSNumber, NSObject,
    NSOperationQueue, NSPoint, NSBundle, NSRange, NSRect, NSRectEdge, NSRunLoop, NSRunLoopCommonModes,
    NSSize, NSString, NSTimer, NSURLErrorCancelled, NSURL, NSURLRequest, NSURLRequestCachePolicy,
    NSURLResponse, NSURLSession,
};
use objc2_web_kit::{
    WKBackForwardListItem, WKContentRuleList, WKDownload, WKFindConfiguration, WKFindResult,
    WKFullscreenState,
    WKInactiveSchedulingPolicy, WKNavigationAction, WKSnapshotConfiguration, WKUserContentController,
    WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};

use crate::address;
use crate::blocker;
use crate::bookmarks::{self, Bookmark};
use crate::chrome::{
    AddressField, ChromeView, HeaderBackdropView, HeaderContentView, HostContentView, OverviewCard,
    OverviewView, PillHitView, PillRingView, SidebarBackdropView, StartPageView, Suggestion,
    SuggestionKind, SuggestionsView, TabItemView, TabStripView,
};
use crate::config;
use crate::downloads::{DownloadDelegate, DownloadItem, DownloadState, DownloadsListView};
use crate::favicon::{self, FaviconCache};
use crate::fx::{FxStyle, LiquidFxView, SpringRect, MOTION_OMEGA, MOTION_ZETA};
use crate::history::{self, HistoryEntry};
use crate::pages;
use crate::pagetint::{self, TintSeed, TintTracker};
use crate::session::{self, ClosedStack, ClosedTab, Session, SessionTab};
use crate::settings::{self, Settings, TabLayout};
use crate::util::{self, nsstr};
use crate::webview::{self, RustiWebView, WebDelegate, WebObserver};

// ---------------------------------------------------------------------------
// State model
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Tab {
    pub(crate) webview: Option<Retained<RustiWebView>>,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) loading: bool,
    pub(crate) progress: f64,
    pub(crate) can_go_back: bool,
    pub(crate) can_go_forward: bool,
    pub(crate) error_page: bool,
    pub(crate) zoom: f64,
    /// URL of an in-flight navigation; prevents stale webview URLs from
    /// overwriting the address bar before commit.
    pending_url: Option<String>,
    /// Restored session tab whose web view is created lazily on activation.
    deferred: bool,
    /// Representative page color for the adaptive header gradient, cached per
    /// tab and guarded against stale async samples.
    tint: TintTracker,
}

impl Tab {
    fn blank() -> Self {
        Self {
            webview: None,
            title: String::new(),
            url: String::new(),
            loading: false,
            progress: 0.0,
            can_go_back: false,
            can_go_forward: false,
            error_page: false,
            zoom: 1.0,
            pending_url: None,
            deferred: false,
            tint: TintTracker::default(),
        }
    }

    fn from_session(t: &SessionTab) -> Self {
        Self {
            webview: None,
            title: t.title.clone(),
            url: t.url.clone(),
            loading: false,
            progress: 0.0,
            can_go_back: false,
            can_go_forward: false,
            error_page: false,
            zoom: t.zoom,
            pending_url: None,
            deferred: !t.url.is_empty(),
            tint: TintTracker::default(),
        }
    }

    fn display_title(&self) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else if !self.url.is_empty() {
            address::pretty_url(&self.url)
        } else {
            "New Tab".to_string()
        }
    }
}

/// Tint the header should display for a tab: the native start page keeps its
/// quiet cool tone, web pages use their sampled color (neutral while unknown),
/// and error pages stay neutral.
fn header_tint_for_tab(tab: &Tab) -> Option<TintSeed> {
    if tab.error_page {
        return None;
    }
    if tab.webview.is_none() {
        return Some(pagetint::START_PAGE_TINT);
    }
    tab.tint.seed
}

#[derive(Clone, Copy, Debug)]
struct TabDrag {
    start: NSPoint,
    offset: NSPoint,
    current_index: usize,
    started: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabLayoutMode {
    /// Normal layout: chips and active glass jump straight to their slots.
    Snap,
    /// Mid-drag reorder: chips ease to new slots while the glass stays under
    /// the pointer.
    DragReorder,
    /// Drag release: chips settle and the active glass eases back into its slot.
    DragSettle,
}

#[derive(Clone, Debug)]
enum BlockerReload {
    AllLoaded,
    Hosts(Vec<String>),
}

struct AppState {
    window: Retained<NSWindow>,
    content: Retained<NSView>,
    web_container: Retained<NSView>,
    sidebar_backdrop: Retained<SidebarBackdropView>,
    header_backdrop: Retained<HeaderBackdropView>,
    header_content: Retained<HeaderContentView>,
    chrome: Retained<ChromeView>,
    pill_host: Retained<HostContentView>,
    tab_strip: Retained<TabStripView>,
    tab_plus_glass: Retained<NSGlassEffectView>,
    tab_strip_plus: Retained<NSButton>,
    start_page: Retained<StartPageView>,
    back_btn: Retained<NSButton>,
    forward_btn: Retained<NSButton>,
    reload_btn: Retained<NSButton>,
    downloads_btn: Retained<NSButton>,
    pill_glass: Retained<NSGlassEffectView>,
    pill_fx: Retained<LiquidFxView>,
    pill_ring: Retained<PillRingView>,
    pill_hit: Retained<PillHitView>,
    address_field: Retained<AddressField>,
    address_icon: Retained<NSImageView>,
    address_font: Retained<NSFont>,
    shield_btn: Retained<NSButton>,
    bookmark_btn: Retained<NSButton>,

    // Find bar, zoom HUD, suggestions and tab overview overlays.
    find_bar: Retained<NSGlassEffectView>,
    find_host: Retained<HostContentView>,
    find_field: Retained<NSSearchField>,
    find_label: Retained<NSTextField>,
    find_prev: Retained<NSButton>,
    find_next: Retained<NSButton>,
    find_close: Retained<NSButton>,
    find_visible: bool,
    find_text: String,

    zoom_hud: Retained<NSGlassEffectView>,
    zoom_hud_host: Retained<HostContentView>,
    zoom_hud_label: Retained<NSTextField>,
    zoom_hud_timer: Option<Retained<NSTimer>>,

    suggestions: Retained<SuggestionsView>,
    suggestions_items: Vec<Suggestion>,
    suggestion_index: Option<usize>,

    overview: Retained<OverviewView>,
    overview_visible: bool,
    overview_query: String,

    downloads_popover: Option<Retained<NSPopover>>,
    /// Kept alive alongside the popover's content view controller.
    _downloads_popover_vc: Option<Retained<NSViewController>>,
    downloads_list: Retained<DownloadsListView>,
    downloads: Vec<DownloadItem>,
    download_delegate: Retained<DownloadDelegate>,

    tabs: Vec<Tab>,
    tab_items: Vec<Retained<TabItemView>>,
    active: usize,
    tab_drag: Option<TabDrag>,
    settings: Settings,
    history: Vec<HistoryEntry>,
    bookmarks: Vec<Bookmark>,
    closed_tabs: ClosedStack,
    last_session: Option<Session>,
    favicon_cache: FaviconCache,
    favicon_inflight: HashSet<String>,
    favicon_attempted: HashSet<String>,
    favicon_prefetch_attempted: HashSet<String>,
    /// Page icon lookups that arrived while another favicon fetch for the same
    /// host was in flight. Replayed when that fetch finishes without an icon.
    favicon_pending_page: HashMap<String, PendingPageFavicon>,
    address_focused: bool,
    initial_focus_done: bool,
    tab_strip_detached: bool,
    last_tab_layout: Option<TabLayout>,

    controller: Retained<AppController>,
    web_delegate: Retained<WebDelegate>,
    web_observer: Retained<WebObserver>,
    content_controller: Retained<WKUserContentController>,
    blocker_rules: Option<Retained<WKContentRuleList>>,
    blocker_attached: bool,
    blocker_exceptions_rules: Option<Retained<WKContentRuleList>>,
    blocker_exceptions_attached: bool,
    blocker_reload_pending: Option<BlockerReload>,
    _key_monitor: Option<Retained<AnyObject>>,

    // Spring-driven chrome motion for the `+` button and address pill. The
    // shared timer runs only while a spring is in flight.
    plus_motion: SpringRect,
    plus_motion_primed: bool,
    pill_motion: SpringRect,
    pill_motion_primed: bool,
    motion_timer: Option<Retained<NSTimer>>,

    // Last values pushed to native controls, to avoid redundant redraws.
    last_back_enabled: bool,
    last_forward_enabled: bool,
    last_loading_icon: bool,
    last_icon: String,
    last_display_text: String,
    last_window_title: String,
    last_shield_state: u8,
    last_bookmark_state: u8,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = RefCell::new(None);
    static PENDING_URLS: RefCell<Vec<String>> = RefCell::new(Vec::new());
}

fn with_state<R>(f: impl FnOnce(&AppState) -> R) -> R {
    STATE.with(|cell| {
        let borrow = cell.borrow();
        let state = borrow.as_ref().expect("Rusti state not initialized");
        f(state)
    })
}

fn with_state_mut<R>(f: impl FnOnce(&mut AppState) -> R) -> R {
    STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let state = borrow.as_mut().expect("Rusti state not initialized");
        f(state)
    })
}

fn find_tab_index(state: &AppState, web_view: &WKWebView) -> Option<usize> {
    let target = web_view as *const WKWebView;
    state.tabs.iter().position(|tab| {
        tab.webview
            .as_ref()
            .map(|wv| (&***wv as *const WKWebView) == target)
            .unwrap_or(false)
    })
}

fn as_responder(wv: &WKWebView) -> &NSResponder {
    // WKWebView inherits NSResponder through NSView; same object address.
    unsafe { &*(wv as *const WKWebView as *const NSResponder) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldTarget {
    Address,
    Find,
    Overview,
    Other,
}

fn field_target_for_control(control: &NSControl) -> FieldTarget {
    let target = control as *const NSControl;
    with_state(|s| {
        let address = &*s.address_field as *const AddressField as *const NSControl;
        if target == address {
            return FieldTarget::Address;
        }
        let find = &*s.find_field as *const NSSearchField as *const NSControl;
        if target == find {
            return FieldTarget::Find;
        }
        let overview = &*s.overview.search_field() as *const NSSearchField as *const NSControl;
        if target == overview {
            return FieldTarget::Overview;
        }
        FieldTarget::Other
    })
}

fn editing_target_kind(notification: &NSNotification) -> Option<FieldTarget> {
    let object = notification.object()?;
    let control = object.downcast_ref::<NSControl>()?;
    Some(field_target_for_control(control))
}

// ---------------------------------------------------------------------------
// Controller declaration (app delegate + window delegate + text field delegate
// + all target/action selectors)
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct AppControllerIvars {}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = AppControllerIvars]
    pub struct AppController;

    impl AppController {
        // ---- toolbar / tab item button actions ----
        #[unsafe(method(backClicked:))]
        fn back_clicked(&self, _sender: Option<&AnyObject>) {
            go_back();
        }

        #[unsafe(method(forwardClicked:))]
        fn forward_clicked(&self, _sender: Option<&AnyObject>) {
            go_forward();
        }

        #[unsafe(method(reloadClicked:))]
        fn reload_clicked(&self, _sender: Option<&AnyObject>) {
            reload_or_stop();
        }

        #[unsafe(method(newTabClicked:))]
        fn new_tab_clicked(&self, _sender: Option<&AnyObject>) {
            new_tab(true);
        }

        #[unsafe(method(closeTabClicked:))]
        fn close_tab_clicked(&self, sender: Option<&AnyObject>) {
            if let Some(index) = sender
                .and_then(|obj| obj.downcast_ref::<NSButton>())
                .map(|button| button.tag() as usize)
            {
                close_tab(index);
            }
        }

        // ---- menu actions ----
        #[unsafe(method(newTab:))]
        fn new_tab_action(&self, _sender: Option<&AnyObject>) {
            new_tab(true);
        }

        #[unsafe(method(closeTab:))]
        fn close_tab_action(&self, _sender: Option<&AnyObject>) {
            let index = with_state(|s| s.active);
            close_tab(index);
        }

        #[unsafe(method(focusAddress:))]
        fn focus_address_action(&self, _sender: Option<&AnyObject>) {
            focus_address_bar();
        }

        #[unsafe(method(reloadPage:))]
        fn reload_page_action(&self, _sender: Option<&AnyObject>) {
            reload_active();
        }

        #[unsafe(method(stopLoading:))]
        fn stop_loading_action(&self, _sender: Option<&AnyObject>) {
            stop_loading();
        }

        #[unsafe(method(goBack:))]
        fn go_back_action(&self, _sender: Option<&AnyObject>) {
            go_back();
        }

        #[unsafe(method(goForward:))]
        fn go_forward_action(&self, _sender: Option<&AnyObject>) {
            go_forward();
        }

        #[unsafe(method(zoomIn:))]
        fn zoom_in_action(&self, _sender: Option<&AnyObject>) {
            zoom_step(config::ZOOM_STEP);
        }

        #[unsafe(method(zoomOut:))]
        fn zoom_out_action(&self, _sender: Option<&AnyObject>) {
            zoom_step(-config::ZOOM_STEP);
        }

        #[unsafe(method(zoomReset:))]
        fn zoom_reset_action(&self, _sender: Option<&AnyObject>) {
            zoom_reset();
        }

        #[unsafe(method(nextTab:))]
        fn next_tab_action(&self, _sender: Option<&AnyObject>) {
            next_tab();
        }

        #[unsafe(method(previousTab:))]
        fn previous_tab_action(&self, _sender: Option<&AnyObject>) {
            previous_tab();
        }

        // ---- extra menu / toolbar actions ----
        #[unsafe(method(openSettings:))]
        fn open_settings_action(&self, _sender: Option<&AnyObject>) {
            open_settings_window();
        }

        #[unsafe(method(openFile:))]
        fn open_file_action(&self, _sender: Option<&AnyObject>) {
            open_file_dialog();
        }

        #[unsafe(method(forceReload:))]
        fn force_reload_action(&self, _sender: Option<&AnyObject>) {
            force_reload_active();
        }

        #[unsafe(method(selectTabLayout:))]
        fn select_tab_layout_action(&self, sender: Option<&AnyObject>) {
            if let Some(item) = sender.and_then(|obj| obj.downcast_ref::<NSMenuItem>()) {
                let layout = TabLayout::from_index(item.tag().max(0) as usize);
                if with_state(|s| s.settings.tab_layout != layout) {
                    set_tab_layout(layout);
                }
            }
        }

        #[unsafe(method(selectAppearance:))]
        fn select_appearance_action(&self, sender: Option<&AnyObject>) {
            if let Some(item) = sender.and_then(|obj| obj.downcast_ref::<NSMenuItem>()) {
                let appearance = settings::Appearance::from_index(item.tag().max(0) as usize);
                if with_state(|s| s.settings.appearance != appearance) {
                    set_appearance(appearance);
                }
            }
        }

        #[unsafe(method(openHelp:))]
        fn open_help_action(&self, _sender: Option<&AnyObject>) {
            open_help_link(config::HELP_URL);
        }

        #[unsafe(method(openShortcuts:))]
        fn open_shortcuts_action(&self, _sender: Option<&AnyObject>) {
            open_help_link(config::SHORTCUTS_URL);
        }

        #[unsafe(method(openReleaseNotes:))]
        fn open_release_notes_action(&self, _sender: Option<&AnyObject>) {
            open_help_link(config::RELEASES_URL);
        }

        #[unsafe(method(reportIssue:))]
        fn report_issue_action(&self, _sender: Option<&AnyObject>) {
            open_help_link(config::ISSUES_URL);
        }

        #[unsafe(method(reopenClosedTab:))]
        fn reopen_closed_tab_action(&self, _sender: Option<&AnyObject>) {
            reopen_closed_tab();
        }

        #[unsafe(method(printPage:))]
        fn print_page_action(&self, _sender: Option<&AnyObject>) {
            print_active_page();
        }

        #[unsafe(method(toggleBookmark:))]
        fn toggle_bookmark_action(&self, _sender: Option<&AnyObject>) {
            toggle_bookmark_active();
        }

        #[unsafe(method(showDownloads:))]
        fn show_downloads_action(&self, _sender: Option<&AnyObject>) {
            toggle_downloads_popover();
        }

        #[unsafe(method(shieldClicked:))]
        fn shield_clicked_action(&self, _sender: Option<&AnyObject>) {
            toggle_blocker_for_active_site();
        }

        #[unsafe(method(bookmarkClicked:))]
        fn bookmark_clicked_action(&self, _sender: Option<&AnyObject>) {
            toggle_bookmark_active();
        }

        #[unsafe(method(showFind:))]
        fn show_find_action(&self, _sender: Option<&AnyObject>) {
            // ⌘F always reveals and focuses the find bar (selecting any
            // existing query); Esc or the close button dismisses it.
            show_find_bar();
        }

        #[unsafe(method(findNextAction:))]
        fn find_next_action(&self, _sender: Option<&AnyObject>) {
            find_step(false);
        }

        #[unsafe(method(findPreviousAction:))]
        fn find_previous_action(&self, _sender: Option<&AnyObject>) {
            find_step(true);
        }

        #[unsafe(method(closeFind:))]
        fn close_find_action(&self, _sender: Option<&AnyObject>) {
            close_find_bar();
        }

        #[unsafe(method(toggleOverview:))]
        fn toggle_overview_action(&self, _sender: Option<&AnyObject>) {
            toggle_overview();
        }

        #[unsafe(method(overviewQueryChanged:))]
        fn overview_query_changed_action(&self, _sender: Option<&AnyObject>) {
            update_overview_query();
        }

        #[unsafe(method(makeDefaultBrowser:))]
        fn make_default_browser_action(&self, _sender: Option<&AnyObject>) {
            make_default_browser();
        }

        #[unsafe(method(openBackForwardStep:))]
        fn open_back_forward_step_action(&self, sender: Option<&AnyObject>) {
            if let Some(item) = sender.and_then(|obj| obj.downcast_ref::<NSMenuItem>()) {
                open_back_forward_step(item.tag());
            }
        }

        #[unsafe(method(openHistoryEntry:))]
        fn open_history_entry_action(&self, sender: Option<&AnyObject>) {
            open_represented_url(sender, false);
        }

        #[unsafe(method(openBookmark:))]
        fn open_bookmark_action(&self, sender: Option<&AnyObject>) {
            open_represented_url(sender, false);
        }

        #[unsafe(method(clearHistoryMenu:))]
        fn clear_history_menu_action(&self, _sender: Option<&AnyObject>) {
            confirm_clear_history();
        }

        #[unsafe(method(tabContextNewTab:))]
        fn tab_context_new_tab(&self, _sender: Option<&AnyObject>) {
            new_tab(true);
        }

        #[unsafe(method(tabContextReload:))]
        fn tab_context_reload(&self, sender: Option<&AnyObject>) {
            if let Some(context) = context_tab_index(sender) {
                activate_tab(context, true);
                reload_active();
            }
        }

        #[unsafe(method(tabContextDuplicate:))]
        fn tab_context_duplicate(&self, sender: Option<&AnyObject>) {
            if let Some(index) = context_tab_index(sender) {
                duplicate_tab(index);
            }
        }

        #[unsafe(method(tabContextClose:))]
        fn tab_context_close(&self, sender: Option<&AnyObject>) {
            if let Some(index) = context_tab_index(sender) {
                close_tab(index);
            }
        }

        #[unsafe(method(tabContextCloseOthers:))]
        fn tab_context_close_others(&self, sender: Option<&AnyObject>) {
            if let Some(index) = context_tab_index(sender) {
                close_other_tabs(index);
            }
        }

        #[unsafe(method(tabContextCloseRight:))]
        fn tab_context_close_right(&self, sender: Option<&AnyObject>) {
            if let Some(index) = context_tab_index(sender) {
                close_tabs_to_right(index);
            }
        }

        // ---- settings window actions ----
        #[unsafe(method(settingsSearchEngineChanged:))]
        fn settings_search_engine_changed(&self, sender: Option<&AnyObject>) {
            if let Some(popup) = sender.and_then(|obj| obj.downcast_ref::<NSPopUpButton>()) {
                let idx = popup.indexOfSelectedItem().max(0) as usize;
                let engine = settings::SearchEngine::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(settings::SearchEngine::DuckDuckGo);
                set_search_engine(engine);
            }
        }

        #[unsafe(method(settingsAppearanceChanged:))]
        fn settings_appearance_changed(&self, sender: Option<&AnyObject>) {
            if let Some(popup) = sender.and_then(|obj| obj.downcast_ref::<NSPopUpButton>()) {
                let idx = popup.indexOfSelectedItem().max(0) as usize;
                let appearance = settings::Appearance::from_index(idx);
                set_appearance(appearance);
            }
        }

        #[unsafe(method(settingsTabLayoutChanged:))]
        fn settings_tab_layout_changed(&self, sender: Option<&AnyObject>) {
            if let Some(popup) = sender.and_then(|obj| obj.downcast_ref::<NSPopUpButton>()) {
                let idx = popup.indexOfSelectedItem().max(0) as usize;
                let layout = settings::TabLayout::from_index(idx);
                set_tab_layout(layout);
            }
        }

        #[unsafe(method(settingsRestoreSessionChanged:))]
        fn settings_restore_session_changed(&self, sender: Option<&AnyObject>) {
            if let Some(toggle) = sender.and_then(|obj| obj.downcast_ref::<NSSwitch>()) {
                set_restore_session(toggle.state() != 0);
            }
        }

        #[unsafe(method(settingsBlockerChanged:))]
        fn settings_blocker_changed(&self, sender: Option<&AnyObject>) {
            if let Some(toggle) = sender.and_then(|obj| obj.downcast_ref::<NSSwitch>()) {
                set_blocker_enabled(toggle.state() != 0);
            }
        }

        #[unsafe(method(settingsApplyExceptions:))]
        fn settings_apply_exceptions(&self, _sender: Option<&AnyObject>) {
            apply_exceptions_from_settings_window();
        }

        #[unsafe(method(settingsClearHistory:))]
        fn settings_clear_history(&self, _sender: Option<&AnyObject>) {
            confirm_clear_history();
        }

        #[unsafe(method(settingsClearCookies:))]
        fn settings_clear_cookies(&self, _sender: Option<&AnyObject>) {
            confirm_clear_cookies();
        }

        #[unsafe(method(settingsClearAll:))]
        fn settings_clear_all(&self, _sender: Option<&AnyObject>) {
            confirm_clear_all();
        }

        // ---- address field action & motion timer ----
        #[unsafe(method(addressSubmitted:))]
        fn address_submitted(&self, _sender: Option<&AnyObject>) {
            submit_address();
        }

        #[unsafe(method(motionTick:))]
        fn motion_tick(&self, _timer: &NSTimer) {
            on_motion_tick();
        }

        #[unsafe(method(zoomHudTick:))]
        fn zoom_hud_tick(&self, _timer: &NSTimer) {
            hide_zoom_hud();
        }
    }

    unsafe impl NSObjectProtocol for AppController {}

    unsafe impl NSApplicationDelegate for AppController {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            on_app_launched();
        }

        #[unsafe(method(applicationDidHide:))]
        fn did_hide(&self, _notification: &NSNotification) {
            finish_dynamic_effects();
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn should_terminate_after_last_window_closed(&self, _sender: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn supports_secure_restorable_state(&self, _app: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(
            &self,
            _sender: &NSApplication,
            has_visible_windows: bool,
        ) -> bool {
            if !has_visible_windows {
                reopen_window();
            }
            true
        }

        #[unsafe(method(application:openURLs:))]
        fn application_open_urls(&self, _sender: &NSApplication, urls: &NSArray<NSURL>) {
            handle_open_urls(urls);
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn application_will_terminate(&self, _notification: &NSNotification) {
            with_state_mut(|s| save_session_now(s));
        }
    }

    unsafe impl NSWindowDelegate for AppController {
        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notification: &NSNotification) {
            handle_layout();
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            util::debug_log("windowDidBecomeKey");
            handle_layout();
            maybe_focus_address_on_first_key();
        }

        #[unsafe(method(windowDidChangeScreen:))]
        fn window_did_change_screen(&self, _notification: &NSNotification) {
            handle_layout();
        }

        #[unsafe(method(windowDidMiniaturize:))]
        fn window_did_miniaturize(&self, _notification: &NSNotification) {
            finish_dynamic_effects();
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn window_did_enter_full_screen(&self, _notification: &NSNotification) {
            handle_layout();
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn window_did_exit_full_screen(&self, _notification: &NSNotification) {
            handle_layout();
        }
    }

    unsafe impl NSControlTextEditingDelegate for AppController {
        #[unsafe(method(controlTextDidBeginEditing:))]
        fn begin_editing(&self, notification: &NSNotification) {
            if editing_target_kind(notification) == Some(FieldTarget::Address) {
                on_address_editing_began();
            }
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn end_editing(&self, notification: &NSNotification) {
            if editing_target_kind(notification) != Some(FieldTarget::Address) {
                return;
            }
            // On Return, AppKit ends editing *before* sending the text field's
            // action. Keep the edited text and focus state intact so
            // `addressSubmitted:` can read and navigate to it.
            let movement = notification.userInfo().and_then(|info| {
                let key = unsafe { NSTextMovementUserInfoKey };
                info.objectForKey(util::any_ref(key))
                    .and_then(|value| value.downcast_ref::<NSNumber>().map(|n| n.integerValue()))
            });
            if movement == Some(NSReturnTextMovement as isize) {
                util::debug_log("controlTextDidEndEditing (Return; action follows)");
                return;
            }
            on_address_editing_ended();
        }

        #[unsafe(method(controlTextDidChange:))]
        fn change_editing(&self, notification: &NSNotification) {
            match editing_target_kind(notification) {
                Some(FieldTarget::Address) => on_address_text_changed(),
                Some(FieldTarget::Find) => on_find_text_changed(),
                Some(FieldTarget::Overview) => update_overview_query(),
                _ => {}
            }
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        unsafe fn do_command(
            &self,
            control: &NSControl,
            _text_view: &NSTextView,
            command_selector: Sel,
        ) -> Bool {
            match field_target_for_control(control) {
                FieldTarget::Find => {
                    if command_selector == sel!(cancelOperation:) {
                        close_find_bar();
                        return Bool::YES;
                    }
                    if command_selector == sel!(insertNewline:)
                        || command_selector == sel!(insertNewlineIgnoringFieldEditor:)
                    {
                        let mtm = MainThreadMarker::new().expect("main thread");
                        let shift = NSApplication::sharedApplication(mtm)
                            .currentEvent()
                            .map(|event| {
                                event
                                    .modifierFlags()
                                    .contains(objc2_app_kit::NSEventModifierFlags::Shift)
                            })
                            .unwrap_or(false);
                        find_step(shift);
                        return Bool::YES;
                    }
                    Bool::NO
                }
                FieldTarget::Overview => {
                    if command_selector == sel!(cancelOperation:) {
                        hide_overview();
                        return Bool::YES;
                    }
                    if command_selector == sel!(insertNewline:)
                        || command_selector == sel!(insertNewlineIgnoringFieldEditor:)
                    {
                        activate_first_overview_result();
                        return Bool::YES;
                    }
                    Bool::NO
                }
                FieldTarget::Address => {
                    if command_selector == sel!(cancelOperation:) {
                        cancel_address_editing();
                        return Bool::YES;
                    }
                    // Control-Tab / Control-Shift-Tab switch browser tabs even while
                    // the address field has focus (the field editor would otherwise
                    // move key focus around the window).
                    if command_selector == sel!(selectNextKeyView:) {
                        next_tab();
                        return Bool::YES;
                    }
                    if command_selector == sel!(selectPreviousKeyView:) {
                        previous_tab();
                        return Bool::YES;
                    }
                    if command_selector == sel!(moveUp:) {
                        move_suggestion_selection(-1);
                        return Bool::YES;
                    }
                    if command_selector == sel!(moveDown:) {
                        move_suggestion_selection(1);
                        return Bool::YES;
                    }
                    if command_selector == sel!(insertNewline:)
                        || command_selector == sel!(insertNewlineIgnoringFieldEditor:)
                    {
                        if choose_current_suggestion() {
                            return Bool::YES;
                        }
                        return Bool::NO;
                    }
                    if command_selector == sel!(insertTab:)
                        || command_selector == sel!(insertBacktab:)
                    {
                        let forward = command_selector == sel!(insertTab:);
                        if forward && choose_current_suggestion() {
                            return Bool::YES;
                        }
                        if enter_start_page_favorites(forward) {
                            return Bool::YES;
                        }
                        return Bool::NO;
                    }
                    Bool::NO
                }
                FieldTarget::Other => Bool::NO,
            }
        }
    }

    unsafe impl NSTextFieldDelegate for AppController {}

    unsafe impl NSSearchFieldDelegate for AppController {}
);

impl AppController {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(AppControllerIvars {});
        unsafe { msg_send![super(this), init] }
    }
}

// ---------------------------------------------------------------------------
// Launch / lifecycle
// ---------------------------------------------------------------------------

pub fn launch(mtm: MainThreadMarker, controller: Retained<AppController>) {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;

    let window = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1200.0, 780.0)),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    window.setTitle(&nsstr(config::APP_NAME));
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setTitlebarAppearsTransparent(true);
    window.setMovableByWindowBackground(false);
    window.setMinSize(NSSize::new(720.0, 480.0));
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::FullScreenPrimary | NSWindowCollectionBehavior::Managed,
    );
    let autosave_name = nsstr("RustiMainWindow");
    let restored_frame = window.setFrameUsingName(&autosave_name);
    if !restored_frame || !window_frame_on_screen(&window, mtm) {
        window.center();
    }
    let _ = window.setFrameAutosaveName(&autosave_name);
    window.setDelegate(Some(ProtocolObject::from_ref(&*controller)));

    let settings = Settings::load();
    apply_appearance(mtm, settings.appearance);
    let loaded_session = session::load_session();
    let last_session_init = loaded_session.clone();
    let restored_session = if settings.restore_session {
        loaded_session
    } else {
        None
    };
    let (initial_tabs, initial_active) = match restored_session {
        Some(sess) if !sess.tabs.is_empty() => {
            let tabs: Vec<Tab> = sess.tabs.iter().map(Tab::from_session).collect();
            let active = sess.active.min(tabs.len() - 1);
            (tabs, active)
        }
        _ => (vec![Tab::blank()], 0),
    };

    let content = window.contentView().expect("window has a content view");
    let target = util::any_ref(&*controller);

    // Full-window content container: web views and the native start page
    // extend under the floating glass header, with page content inset below
    // it via `WKWebView.obscuredContentInsets`.
    let web_container = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1200.0, 780.0)),
    );
    content.addSubview(&web_container);

    let start_page = StartPageView::new(mtm);
    start_page.setFrame(web_container.bounds());
    web_container.addSubview(&start_page);

    // Full-height plate behind a vertical tab sidebar; hidden in horizontal mode.
    let sidebar_backdrop = SidebarBackdropView::new(mtm);
    sidebar_backdrop.setHidden(true);
    content.addSubview(&sidebar_backdrop);

    // Floating Liquid Glass header: an NSGlassEffectContainerView grouping
    // every glass surface over the custom-drawn ambient glass bed, with no
    // full-width blur layer so glass samples live page pixels underneath.
    let header_backdrop = HeaderBackdropView::new(mtm);
    let header_content = HeaderContentView::new(mtm);
    let chrome = ChromeView::new(mtm, &header_content);
    content.addSubview(&header_backdrop);
    content.addSubview(&chrome);

    // Row 1: tab chips and the glass `+` button. The tab strip is always
    // present, mirroring the reference layout.
    let tab_strip = TabStripView::new(mtm, target);
    header_content.addSubview(&tab_strip);

    let tab_plus_glass = NSGlassEffectView::initWithFrame(
        NSGlassEffectView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(28.0, 28.0)),
    );
    util::configure_glass(
        &tab_plus_glass,
        14.0,
        NSGlassEffectViewStyle::Regular,
        true,
    );
    tab_strip.addSubview(&tab_plus_glass);

    let tab_strip_plus = util::symbol_button_with_fx(
        mtm,
        "plus",
        12.5,
        util::w_medium(),
        "New Tab",
        target,
        sel!(newTabClicked:),
        FxStyle::glass(60.0),
    );
    tab_strip_plus.setContentTintColor(Some(&NSColor::labelColor()));
    tab_strip_plus.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(28.0, 28.0),
    ));
    tab_plus_glass.setContentView(Some(&tab_strip_plus));

    // Navigation buttons.
    let back_btn = util::symbol_button(
        mtm,
        "chevron.left",
        15.0,
        util::w_semibold(),
        "Back",
        target,
        sel!(backClicked:),
    );
    back_btn.setContentTintColor(Some(&NSColor::labelColor()));
    back_btn.setEnabled(false);
    header_content.addSubview(&back_btn);

    let forward_btn = util::symbol_button(
        mtm,
        "chevron.right",
        15.0,
        util::w_semibold(),
        "Forward",
        target,
        sel!(forwardClicked:),
    );
    forward_btn.setContentTintColor(Some(&NSColor::labelColor()));
    forward_btn.setEnabled(false);
    header_content.addSubview(&forward_btn);
    let back_menu = crate::menu::make_dynamic_menu(
        mtm,
        "Back History",
        crate::menu::DynamicMenuKind::Back,
        target,
    );
    let forward_menu = crate::menu::make_dynamic_menu(
        mtm,
        "Forward History",
        crate::menu::DynamicMenuKind::Forward,
        target,
    );
    unsafe {
        back_btn.setMenu(Some(&back_menu));
        forward_btn.setMenu(Some(&forward_menu));
    }

    // Right-side navigation control.
    let reload_btn = util::symbol_button(
        mtm,
        "arrow.clockwise",
        14.0,
        util::w_medium(),
        "Reload",
        target,
        sel!(reloadClicked:),
    );
    reload_btn.setContentTintColor(Some(&NSColor::labelColor()));
    header_content.addSubview(&reload_btn);

    // Compact Downloads button at the trailing edge of the navigation row.
    let downloads_btn = util::symbol_button(
        mtm,
        "arrow.down.circle",
        14.5,
        util::w_medium(),
        "Downloads",
        target,
        sel!(showDownloads:),
    );
    downloads_btn.setContentTintColor(Some(&NSColor::labelColor()));
    header_content.addSubview(&downloads_btn);

    // Wide Liquid Glass address pill, with a click-transparent ring overlay
    // for the focus halo.
    let pill_glass = NSGlassEffectView::initWithFrame(
        NSGlassEffectView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(600.0, 36.0)),
    );
    util::configure_glass(
        &pill_glass,
        18.0,
        NSGlassEffectViewStyle::Regular,
        true,
    );
    header_content.addSubview(&pill_glass);

    // Every persistent control inside the pill lives in the glass view's
    // contentView so it composites above the glass material.
    let pill_host = HostContentView::new(mtm, NSSize::new(600.0, 36.0));
    pill_glass.setContentView(Some(&pill_host));

    // Pointer-reactive specular overlay above the glass, below the text.
    let pill_fx = LiquidFxView::new(mtm, FxStyle::glass(120.0));
    pill_host.addSubview(&pill_fx);
    chrome.set_pill_fx(pill_fx.clone());

    let pill_ring = PillRingView::new(mtm);
    pill_host.addSubview(&pill_ring);

    // Address pill leading icon.
    let icon_image = util::symbol_image("magnifyingglass", 13.0, util::w_semibold())
        .expect("magnifyingglass SF Symbol");
    let address_icon = NSImageView::imageViewWithImage(&icon_image, mtm);
    address_icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    pill_host.addSubview(&address_icon);

    // Click surface for the non-text parts of the pill (glass padding and the
    // leading icon). It stays below the text field so editing is untouched.
    let pill_hit = PillHitView::new(mtm);
    pill_host.addSubview(&pill_hit);

    // Address text field.
    let address_field = AddressField::new(mtm);
    address_field.setStringValue(ns_string!(""));
    address_field.setBezeled(false);
    address_field.setBordered(false);
    address_field.setDrawsBackground(false);
    address_field.setEditable(true);
    address_field.setSelectable(true);
    address_field.setFocusRingType(NSFocusRingType::None);
    let address_font = NSFont::systemFontOfSize_weight(13.5, util::w_regular());
    address_field.setFont(Some(&address_font));
    // Opaque dynamic text color (white in dark, black in light) holds
    // >= 4.5:1 contrast over the glass pill even above bright pages.
    address_field.setTextColor(Some(&NSColor::textColor()));
    address_field.setPlaceholderString(Some(ns_string!("Search or enter website")));
    address_field.setUsesSingleLineMode(true);
    address_field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    address_field.setAlignment(NSTextAlignment::Left);
    unsafe {
        address_field.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
        address_field.setTarget(Some(target));
        address_field.setAction(Some(sel!(addressSubmitted:)));
    }
    pill_host.addSubview(&address_field);

    // Per-site blocker shield and bookmark star live inside the trailing end
    // of the address pill.
    let shield_btn = util::symbol_button(
        mtm,
        "shield",
        12.0,
        util::w_medium(),
        "Content blocker",
        target,
        sel!(shieldClicked:),
    );
    shield_btn.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    pill_host.addSubview(&shield_btn);

    let bookmark_btn = util::symbol_button(
        mtm,
        "star",
        12.0,
        util::w_medium(),
        "Bookmark this page",
        target,
        sel!(bookmarkClicked:),
    );
    bookmark_btn.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    pill_host.addSubview(&bookmark_btn);

    // Native find bar overlay (shown by ⌘F).
    let find_bar = NSGlassEffectView::initWithFrame(
        NSGlassEffectView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(340.0, 36.0)),
    );
    util::configure_glass(&find_bar, 12.0, NSGlassEffectViewStyle::Regular, true);
    let find_host = HostContentView::new(mtm, NSSize::new(340.0, 36.0));
    find_bar.setContentView(Some(&find_host));

    let find_field = NSSearchField::new(mtm);
    find_field.setPlaceholderString(Some(ns_string!("Find in page")));
    find_field.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, util::w_regular())));
    find_field.setSendsWholeSearchString(false);
    find_field.setSendsSearchStringImmediately(false);
    unsafe {
        find_field.setDelegate(Some(ProtocolObject::<dyn NSSearchFieldDelegate>::from_ref(
            &*controller,
        )));
    }
    find_host.addSubview(&find_field);

    let find_label = NSTextField::labelWithString(ns_string!(""), mtm);
    find_label.setFont(Some(&NSFont::systemFontOfSize_weight(11.5, util::w_regular())));
    find_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    find_label.setAlignment(NSTextAlignment::Center);
    find_label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    find_host.addSubview(&find_label);

    let find_prev = util::symbol_button(
        mtm,
        "chevron.up",
        11.0,
        util::w_semibold(),
        "Previous Match",
        target,
        sel!(findPreviousAction:),
    );
    find_prev.setContentTintColor(Some(&NSColor::labelColor()));
    find_host.addSubview(&find_prev);

    let find_next = util::symbol_button(
        mtm,
        "chevron.down",
        11.0,
        util::w_semibold(),
        "Next Match",
        target,
        sel!(findNextAction:),
    );
    find_next.setContentTintColor(Some(&NSColor::labelColor()));
    find_host.addSubview(&find_next);

    let find_close = util::symbol_button(
        mtm,
        "xmark",
        10.0,
        util::w_bold(),
        "Close Find Bar",
        target,
        sel!(closeFind:),
    );
    find_close.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    find_host.addSubview(&find_close);
    find_bar.setHidden(true);
    content.addSubview(&find_bar);

    // Transient page-zoom HUD.
    let zoom_hud = NSGlassEffectView::initWithFrame(
        NSGlassEffectView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(84.0, 32.0)),
    );
    util::configure_glass(&zoom_hud, 16.0, NSGlassEffectViewStyle::Regular, false);
    let zoom_hud_host = HostContentView::new(mtm, NSSize::new(84.0, 32.0));
    zoom_hud.setContentView(Some(&zoom_hud_host));
    let zoom_hud_label = NSTextField::labelWithString(ns_string!("100%"), mtm);
    zoom_hud_label.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, util::w_semibold())));
    zoom_hud_label.setTextColor(Some(&NSColor::labelColor()));
    zoom_hud_label.setAlignment(NSTextAlignment::Center);
    zoom_hud_host.addSubview(&zoom_hud_label);
    zoom_hud.setHidden(true);
    content.addSubview(&zoom_hud);

    // Address autocomplete overlay.
    let suggestions = SuggestionsView::new(mtm);
    suggestions.setHidden(true);
    content.addSubview(&suggestions);

    // Full-window tab overview (⇧⌘\).
    let overview = OverviewView::new(mtm, target);
    unsafe {
        overview.search_field().setDelegate(Some(
            ProtocolObject::<dyn NSSearchFieldDelegate>::from_ref(&*controller),
        ));
    }
    overview.setHidden(true);
    content.addSubview(&overview);

    // Downloads popover, list and WKDownload delegate.
    let downloads_list = DownloadsListView::new(mtm);
    let downloads_size = DownloadsListView::preferred_size(0);
    downloads_list.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), downloads_size));
    let downloads_popover_vc = NSViewController::new(mtm);
    downloads_popover_vc.setView(&downloads_list);
    let downloads_popover = NSPopover::new(mtm);
    downloads_popover.setBehavior(NSPopoverBehavior::Transient);
    downloads_popover.setContentViewController(Some(&downloads_popover_vc));
    downloads_popover.setContentSize(downloads_size);
    let download_delegate = DownloadDelegate::new(mtm);

    // WebKit shared objects. KVO on each web view replaces the old 10 Hz
    // polling timer, so an idle window schedules no periodic UI work.
    let content_controller = unsafe { WKUserContentController::new(mtm) };
    let swipe_script = unsafe {
        WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(mtm),
            &nsstr(webview::SWIPE_USER_SCRIPT),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
        )
    };
    unsafe {
        content_controller.addUserScript(&swipe_script);
    }
    let web_delegate = WebDelegate::new(mtm);
    let web_observer = WebObserver::new(mtm);

    let _key_monitor = if std::env::var_os("RUSTI_DEBUG").is_some() {
        use block2::RcBlock;
                let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let event = unsafe { event.as_ref() };
            util::debug_log(format!(
                "keyDown code={} flags={:#x} chars={:?}",
                event.keyCode(),
                event.modifierFlags().0,
                event.charactersIgnoringModifiers().map(|s| s.to_string())
            ));
            event as *const NSEvent as *mut NSEvent
        });
        unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
        }
    } else {
        None
    };

    let mut state = AppState {
        window,
        content,
        web_container,
        sidebar_backdrop,
        header_backdrop,
        header_content,
        chrome,
        pill_host,
        tab_strip,
        tab_plus_glass,
        tab_strip_plus,
        start_page,
        back_btn,
        forward_btn,
        reload_btn,
        downloads_btn,
        pill_glass,
        pill_fx,
        pill_ring,
        pill_hit,
        address_field,
        address_icon,
        address_font,
        shield_btn,
        bookmark_btn,
        find_bar,
        find_host,
        find_field,
        find_label,
        find_prev,
        find_next,
        find_close,
        find_visible: false,
        find_text: String::new(),
        zoom_hud,
        zoom_hud_host,
        zoom_hud_label,
        zoom_hud_timer: None,
        suggestions,
        suggestions_items: Vec::new(),
        suggestion_index: None,
        overview,
        overview_visible: false,
        overview_query: String::new(),
        downloads_popover: Some(downloads_popover),
        _downloads_popover_vc: Some(downloads_popover_vc),
        downloads_list,
        downloads: Vec::new(),
        download_delegate,
        tabs: initial_tabs,
        tab_items: Vec::new(),
        active: initial_active,
        tab_drag: None,
        settings,
        history: history::load(),
        bookmarks: bookmarks::load(),
        closed_tabs: ClosedStack::default(),
        last_session: last_session_init,
        favicon_cache: FaviconCache::new(),
        favicon_inflight: HashSet::new(),
        favicon_attempted: HashSet::new(),
        favicon_prefetch_attempted: HashSet::new(),
        favicon_pending_page: HashMap::new(),
        address_focused: false,
        initial_focus_done: false,
        tab_strip_detached: false,
        last_tab_layout: None,
        controller,
        web_delegate,
        web_observer,
        content_controller,
        blocker_rules: None,
        blocker_attached: false,
        blocker_exceptions_rules: None,
        blocker_exceptions_attached: false,
        blocker_reload_pending: None,
        _key_monitor,
        plus_motion: SpringRect::new(NSRect::default(), MOTION_OMEGA, MOTION_ZETA),
        plus_motion_primed: false,
        pill_motion: SpringRect::new(NSRect::default(), MOTION_OMEGA, MOTION_ZETA),
        pill_motion_primed: false,
        motion_timer: None,
        last_back_enabled: false,
        last_forward_enabled: false,
        last_loading_icon: false,
        last_icon: String::new(),
        last_display_text: String::new(),
        last_window_title: String::new(),
        last_shield_state: 255,
        last_bookmark_state: 255,
    };

    sync_tab_items(&mut state, mtm);
    update_visibility(&mut state);
    layout(&mut state);
    refresh_chrome_inner(&mut state, true);

    STATE.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });
    with_state_mut(|s| {
        layout(s);
        refresh_chrome_inner(s, true);
        update_start_page_favorites(s);
        update_favicons(s);
    });
    // Populate start-page favorites without requiring the user to visit each
    // bookmarked site first.
    prefetch_favorite_favicons();

    // Restored tabs are lazy: only the active one starts loading at launch.
    let deferred_start = with_state(|s| {
        s.tabs.get(s.active).and_then(|t| {
            if t.deferred && !t.url.is_empty() {
                Some(t.url.clone())
            } else {
                None
            }
        })
    });
    if let Some(url) = deferred_start {
        if let Some(tab) = with_state_mut(|s| {
            let active = s.active;
            s.tabs.get_mut(active).map(|t| {
                t.deferred = false;
                t.url.clone()
            })
        }) {
            navigate_active(tab);
        }
        let _ = url;
    }

    let exceptions = with_state(|s| s.settings.site_exceptions.clone());
    blocker::compile_exceptions(mtm, &exceptions);
    blocker::install(mtm);
}

fn window_frame_on_screen(window: &NSWindow, mtm: MainThreadMarker) -> bool {
    let f = window.frame();
    if f.size.width < 320.0 || f.size.height < 240.0 {
        return false;
    }
    for screen in NSScreen::screens(mtm).iter() {
        let v = screen.visibleFrame();
        let overlap_w = (f.origin.x + f.size.width).min(v.origin.x + v.size.width) - f.origin.x.max(v.origin.x);
        let overlap_h = (f.origin.y + f.size.height).min(v.origin.y + v.size.height) - f.origin.y.max(v.origin.y);
        if overlap_w >= 160.0 && overlap_h >= 120.0 {
            return true;
        }
    }
    false
}

pub fn apply_appearance(mtm: MainThreadMarker, appearance: settings::Appearance) {
    let app = NSApplication::sharedApplication(mtm);
    match appearance {
        settings::Appearance::System => app.setAppearance(None),
        settings::Appearance::Light => {
            if let Some(a) = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }) {
                app.setAppearance(Some(&a));
            }
        }
        settings::Appearance::Dark => {
            if let Some(a) = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }) {
                app.setAppearance(Some(&a));
            }
        }
    }
}

pub fn on_app_launched() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    let window = with_state(|s| s.window.clone());
    window.makeKeyAndOrderFront(None);
    window.orderFrontRegardless();
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    handle_layout();
    flush_pending_urls();
}

fn maybe_focus_address_on_first_key() {
    let action = with_state_mut(|s| {
        if s.initial_focus_done {
            return None;
        }
        s.initial_focus_done = true;
        if s.address_focused {
            return None;
        }
        // AppKit may already have given the editable address field the field
        // editor when the window became key. In that case just sync our state;
        // re-focusing here would end the editing session.
        let already_editing = s.address_field.currentEditor().is_some();
        Some(already_editing)
    });
    match action {
        Some(true) => {
            util::debug_log("initial focus: field already editing, syncing state");
            with_state_mut(|s| {
                s.address_focused = true;
                s.pill_ring.set_focused(true);
                let url = s.tabs.get(s.active).map(|t| t.url.clone()).unwrap_or_default();
                apply_icon(s, icon_name_for_url(&url));
            });
        }
        Some(false) => focus_address_bar(),
        None => {}
    }
}

pub fn reopen_window() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let window = with_state(|s| s.window.clone());
    window.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
}

pub fn handle_layout() {
    with_state_mut(|s| layout(s));
}

pub fn is_address_focused() -> bool {
    with_state(|s| s.address_focused)
}

/// Play the address pill's press response (clicks in the pill or text field).
pub fn pulse_pill() {
    with_state(|s| s.chrome.pulse_pill());
}

// ---------------------------------------------------------------------------
// Header/window drag + zoom and tab drag reorder
// ---------------------------------------------------------------------------

/// Called from empty header, tab-row and sidebar surfaces. A double click
/// performs the native window Zoom; a drag runs AppKit's window drag loop
/// (works even when the window is inactive and over pages like YouTube).
pub fn chrome_drag_or_zoom(event: &NSEvent) {
    let window = with_state(|s| s.window.clone());
    if event.clickCount() >= 2 {
        window.performZoom(None);
        return;
    }
    if !window.isKeyWindow() {
        window.makeKeyAndOrderFront(None);
    }
    window.performWindowDragWithEvent(event);
}

fn tab_drag_point(event: &NSEvent) -> (NSPoint, NSSize) {
    with_state(|s| {
        let point = s.tab_strip.convertPoint_fromView(event.locationInWindow(), None);
        (point, s.tab_strip.bounds().size)
    })
}

pub fn tab_drag_began(index: usize, event: &NSEvent) {
    let (point, _) = tab_drag_point(event);
    with_state_mut(|s| {
        if s.tabs.len() < 2 || index >= s.tab_items.len() || s.active != index {
            s.tab_drag = None;
            return;
        }
        let frame = s.tab_items[index].frame();
        s.tab_drag = Some(TabDrag {
            start: point,
            offset: NSPoint::new(point.x - frame.origin.x, point.y - frame.origin.y),
            current_index: index,
            started: false,
        });
    });
}

pub fn tab_drag_moved(event: &NSEvent) {
    let (point, strip_size) = tab_drag_point(event);
    with_state_mut(|s| {
        let Some(mut drag) = s.tab_drag else { return };
        if !drag.started {
            let dx = point.x - drag.start.x;
            let dy = point.y - drag.start.y;
            if dx * dx + dy * dy < 9.0 {
                return;
            }
            drag.started = true;
        }
        let vertical = s.settings.tab_layout.is_vertical();
        let Some(mut frame) = s.tab_items.get(s.active).map(|item| item.frame()) else {
            return;
        };
        if vertical {
            let max_y = (strip_size.height - frame.size.height).max(0.0);
            frame.origin.y = (point.y - drag.offset.y).clamp(0.0, max_y);
        } else {
            let max_x = (strip_size.width - frame.size.width).max(0.0);
            frame.origin.x = (point.x - drag.offset.x).clamp(0.0, max_x);
        }
        s.tab_strip.drag_active_glass(frame);

        // Reorder once the dragged chip's center crosses the midpoint between
        // two slot centers. Comparing against the neighboring slot center
        // itself would require dragging almost a full tab width to swap.
        let center = if vertical {
            frame.origin.y + frame.size.height / 2.0
        } else {
            frame.origin.x + frame.size.width / 2.0
        };
        let slot_center = |item: &Retained<TabItemView>| {
            // Use each chip's settled slot frame so thresholds stay stable
            // while neighboring chips are still easing from a previous swap.
            let f = item.target_frame();
            if vertical {
                f.origin.y + f.size.height / 2.0
            } else {
                f.origin.x + f.size.width / 2.0
            }
        };
        let mut target = 0usize;
        for pair in s.tab_items.windows(2) {
            let midpoint = (slot_center(&pair[0]) + slot_center(&pair[1])) / 2.0;
            if center > midpoint {
                target += 1;
            } else {
                break;
            }
        }
        target = target.min(s.tabs.len().saturating_sub(1));
        if target != drag.current_index && target < s.tabs.len() {
            let rep = TabDrag { current_index: target, ..drag };
            if let Some(new_active) =
                session::move_item(&mut s.tabs, drag.current_index, target, s.active)
            {
                let _ = session::move_item(
                    &mut s.tab_items,
                    drag.current_index,
                    target,
                    s.active,
                );
                s.active = new_active;
                for (i, item) in s.tab_items.iter().enumerate() {
                    item.set_index(i);
                    item.set_active(i == s.active);
                }
                drag = rep;
                // Re-place the tab chips in their new slots, keeping the dragged
                // glass under the pointer. Neighbor chips ease across; the glass
                // stays pinned to the pointer until release.
                relayout_tab_strip(s, TabLayoutMode::DragReorder);
                s.tab_strip.drag_active_glass(frame);
            }
        }
        s.tab_drag = Some(drag);
        if !util::reduce_motion() && !tab_motion_settled(s) {
            ensure_motion_timer(s);
        }
    });
}

pub fn tab_drag_ended(_event: &NSEvent) {
    let mut moved = false;
    with_state_mut(|s| {
        if let Some(drag) = s.tab_drag.take() {
            moved = drag.started;
            if moved {
                relayout_tab_strip(s, TabLayoutMode::DragSettle);
                if !util::reduce_motion() && !tab_motion_settled(s) {
                    ensure_motion_timer(s);
                }
                save_session_now(s);
            }
        }
    });
    if moved {
        refresh_chrome(false);
    }
}

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

fn position_traffic_lights(window: &NSWindow) {
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return;
    }
    // AppKit hosts the traffic lights in the titlebar container (32 px tall,
    // anchored to the top of the full-size content view). Center the buttons
    // vertically inside the top bar; in Left vertical mode that bar lives at
    // the top of the sidebar, and in Right mode at the top-left of the content
    // column.
    let center_from_top = config::TAB_BAR_HEIGHT / 2.0;
    for kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = window.standardWindowButton(kind) {
            let mut frame = button.frame();
            let container_height = unsafe {
                button
                    .superview()
                    .map(|view| view.bounds().size.height)
                    .unwrap_or(config::TAB_BAR_HEIGHT)
            };
            let center_from_bottom = container_height - center_from_top;
            frame.origin.y = (center_from_bottom - frame.size.height / 2.0).round();
            button.setFrame(frame);
        }
    }
}

struct ChromeGeometry {
    vertical: bool,
    left_sidebar: bool,
    col_x: f64,
    col_w: f64,
    header_h: f64,
    sidebar_x: f64,
    sidebar_w: f64,
}

fn chrome_geometry(s: &AppState, width: f64) -> ChromeGeometry {
    let vertical = s.settings.tab_layout.is_vertical();
    if !vertical {
        return ChromeGeometry {
            vertical: false,
            left_sidebar: false,
            col_x: 0.0,
            col_w: width,
            header_h: config::HEADER_HEIGHT,
            sidebar_x: 0.0,
            sidebar_w: 0.0,
        };
    }
    let left_sidebar = matches!(s.settings.tab_layout, TabLayout::Left);
    let sidebar_w = config::SIDEBAR_WIDTH.min((width - 240.0).max(160.0));
    let col_w = (width - sidebar_w).max(1.0);
    let (col_x, sidebar_x) = if left_sidebar {
        (sidebar_w, 0.0)
    } else {
        (0.0, width - sidebar_w)
    };
    ChromeGeometry {
        vertical: true,
        left_sidebar,
        col_x,
        col_w,
        header_h: config::NAV_BAR_HEIGHT,
        sidebar_x,
        sidebar_w,
    }
}

pub fn current_header_height() -> f64 {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| {
                if s.settings.tab_layout.is_vertical() {
                    config::NAV_BAR_HEIGHT
                } else {
                    config::HEADER_HEIGHT
                }
            })
            .unwrap_or(config::HEADER_HEIGHT)
    })
}

fn horizontal_tab_left(s: &AppState) -> f64 {
    let fullscreen = s.window.styleMask().contains(NSWindowStyleMask::FullScreen);
    if fullscreen {
        12.0
    } else {
        config::TRAFFIC_LIGHTS_WIDTH
    }
}

fn place_tab_chip(item: &TabItemView, frame: NSRect, mode: TabLayoutMode) {
    match mode {
        TabLayoutMode::Snap => item.snap_to_frame(frame),
        TabLayoutMode::DragReorder | TabLayoutMode::DragSettle => {
            if util::reduce_motion() {
                item.snap_to_frame(frame);
            } else {
                item.animate_to_frame(frame);
            }
        }
    }
}

fn apply_active_glass_for_mode(s: &AppState, mode: TabLayoutMode) {
    let active_frame = s.tab_items.get(s.active).map(|item| item.target_frame());
    match mode {
        TabLayoutMode::Snap => match active_frame {
            Some(frame) => s.tab_strip.layout_active_glass(frame),
            None => s.tab_strip.hide_active_glass(),
        },
        TabLayoutMode::DragReorder => {
            // The dragged glass is positioned directly under the pointer.
        }
        TabLayoutMode::DragSettle => match active_frame {
            Some(frame) => s.tab_strip.animate_active_glass(frame),
            None => s.tab_strip.hide_active_glass(),
        },
    }
}

fn layout_tab_strip_horizontal(s: &mut AppState, width: f64, left: f64, mode: TabLayoutMode) {
    let width = if width > 0.0 { width } else { s.tab_strip.bounds().size.width };
    let left = if left >= 0.0 { left } else { 0.0 };
    let count = s.tab_items.len();
    let plus_size = 28.0;
    let right_padding = 14.0;
    let reserved_right = right_padding + plus_size + 8.0;
    let gap = 4.0;
    let avail = (width - left - reserved_right).max(120.0);
    let count_f = count.max(1) as f64;
    let ideal = ((avail - gap * (count_f - 1.0).max(0.0)) / count_f).max(40.0);
    let item_w = ideal.min(230.0);
    let tab_h = 30.0;
    let tab_y = ((config::TAB_BAR_HEIGHT - tab_h) / 2.0).floor();

    for (i, item) in s.tab_items.iter().enumerate() {
        let x = left + i as f64 * (item_w + gap);
        place_tab_chip(item, NSRect::new(NSPoint::new(x, tab_y), NSSize::new(item_w, tab_h)), mode);
    }

    apply_active_glass_for_mode(s, mode);

    let total = if count == 0 {
        0.0
    } else {
        item_w * count_f + gap * (count_f - 1.0)
    };
    let after_tabs = if count == 0 { 0.0 } else { 7.0 };
    let plus_x = (left + total + after_tabs)
        .min(width - right_padding - plus_size)
        .max(left);
    let plus_y = ((config::TAB_BAR_HEIGHT - plus_size) / 2.0).floor();
    let plus_frame = NSRect::new(
        NSPoint::new(plus_x, plus_y),
        NSSize::new(plus_size, plus_size),
    );
    s.set_plus_target(plus_frame);
}

fn layout_tab_strip_vertical(s: &mut AppState, width: f64, height: f64, mode: TabLayoutMode) {
    let width = if width > 0.0 { width } else { s.tab_strip.bounds().size.width };
    let height = if height > 0.0 { height } else { s.tab_strip.bounds().size.height };
    let count = s.tab_items.len();
    let side_pad = 10.0;
    let top_inset = 44.0;
    let gap = 4.0;
    let bottom_pad = 10.0;
    let count_f = count.max(1) as f64;
    let avail_h = (height - top_inset - bottom_pad).max(40.0);
    let pitch = if count == 0 {
        36.0
    } else {
        (avail_h / count_f).clamp(22.0, 36.0)
    };
    let tab_h = if count == 0 {
        30.0
    } else {
        (pitch - gap).clamp(18.0, 32.0)
    };
    let tab_w = (width - side_pad * 2.0).max(80.0);

    for (i, item) in s.tab_items.iter().enumerate() {
        let y = top_inset + i as f64 * pitch;
        place_tab_chip(item, NSRect::new(NSPoint::new(side_pad, y), NSSize::new(tab_w, tab_h)), mode);
    }

    apply_active_glass_for_mode(s, mode);

    let plus_size = 28.0;
    let plus_frame = NSRect::new(
        NSPoint::new((width - side_pad - plus_size).max(0.0), 6.0),
        NSSize::new(plus_size, plus_size),
    );
    s.set_plus_target(plus_frame);
}

fn relayout_tab_strip(s: &mut AppState, mode: TabLayoutMode) {
    if s.settings.tab_layout.is_vertical() {
        let size = s.tab_strip.bounds().size;
        layout_tab_strip_vertical(s, size.width, size.height, mode);
    } else {
        let size = s.tab_strip.bounds().size;
        let left = horizontal_tab_left(s);
        layout_tab_strip_horizontal(s, size.width, left, mode);
    }
}

// ---------------------------------------------------------------------------
// Spring-driven chrome motion (`+` button and address pill)
// ---------------------------------------------------------------------------

impl AppState {
    fn apply_plus_frame(&self) {
        let frame = self.plus_motion.rect();
        self.tab_plus_glass.setFrame(frame);
        self.tab_strip_plus
            .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
    }

    fn set_plus_target(&mut self, target: NSRect) {
        if !self.plus_motion_primed || util::reduce_motion() {
            self.plus_motion.snap_to(target);
        } else {
            self.plus_motion.set_target(target);
        }
        self.plus_motion_primed = true;
        self.apply_plus_frame();
    }

    fn apply_pill_frame(&self) {
        let rect = self.pill_motion.rect();
        self.chrome.set_pill(rect);
        self.pill_glass.setFrame(rect);
        let local = NSRect::new(NSPoint::new(0.0, 0.0), rect.size);
        self.pill_host.setFrame(local);
        self.pill_fx.setFrame(local);
        self.pill_ring.setFrame(local);
        self.pill_hit.setFrame(local);

        let icon_size = 15.0;
        self.address_icon.setFrame(NSRect::new(
            NSPoint::new(14.0, ((rect.size.height - icon_size) / 2.0).floor()),
            NSSize::new(icon_size, icon_size),
        ));
        let trailing = config::PILL_BUTTON;
        let trailing_y = ((rect.size.height - trailing) / 2.0).floor();
        let bookmark_x = (rect.size.width - 6.0 - trailing).max(38.0);
        let shield_x = (bookmark_x - 2.0 - trailing).max(38.0);
        self.bookmark_btn.setFrame(NSRect::new(
            NSPoint::new(bookmark_x, trailing_y),
            NSSize::new(trailing, trailing),
        ));
        self.shield_btn.setFrame(NSRect::new(
            NSPoint::new(shield_x, trailing_y),
            NSSize::new(trailing, trailing),
        ));
        let field_w = (shield_x - 4.0 - 38.0).max(36.0);
        self.address_field.setFrame(util::optical_field_frame(
            38.0,
            field_w,
            rect.size.height,
            &self.address_font,
        ));
    }

    fn set_pill_target(&mut self, target: NSRect) {
        if !self.pill_motion_primed || util::reduce_motion() {
            self.pill_motion.snap_to(target);
        } else {
            self.pill_motion.set_target(target);
        }
        self.pill_motion_primed = true;
        self.apply_pill_frame();
    }
}

fn tab_motion_settled(s: &AppState) -> bool {
    s.tab_strip.motion_is_settled()
        && s.tab_items.iter().all(|item| item.motion_is_settled())
}

fn ensure_motion_timer(s: &mut AppState) {
    if s.motion_timer.is_some() {
        return;
    }
    let target = util::any_ref(&*s.controller);
    let timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
            1.0 / 60.0,
            target,
            sel!(motionTick:),
            None,
            true,
        )
    };
    let run_loop = NSRunLoop::mainRunLoop();
    unsafe {
        run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
    s.motion_timer = Some(timer);
}

fn stop_motion_timer(s: &mut AppState) {
    if let Some(timer) = s.motion_timer.take() {
        timer.invalidate();
    }
}

/// Jump every chrome spring (plus, pill, tab chips, active glass) to its target
/// and stop the shared timer.
fn finish_motion(s: &mut AppState) {
    s.plus_motion.snap_to_target();
    s.pill_motion.snap_to_target();
    if s.plus_motion_primed {
        s.apply_plus_frame();
    }
    if s.pill_motion_primed {
        s.apply_pill_frame();
    }
    for item in s.tab_items.iter() {
        item.finish_motion();
    }
    s.tab_strip.finish_animation();
    stop_motion_timer(s);
}

pub fn on_motion_tick() {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        let hidden = NSApplication::sharedApplication(mtm).isHidden()
            || s.window.isMiniaturized()
            || !s.window.isVisible();
        if hidden || util::reduce_motion() {
            finish_motion(s);
            return;
        }
        let dt = 1.0 / 60.0;
        s.plus_motion.step(dt);
        s.pill_motion.step(dt);
        s.apply_plus_frame();
        s.apply_pill_frame();
        for item in s.tab_items.iter() {
            item.step_motion(dt);
        }
        s.tab_strip.step_motion(dt);
        if s.plus_motion.is_settled() && s.pill_motion.is_settled() && tab_motion_settled(s) {
            stop_motion_timer(s);
        }
    });
}

/// Finish every in-flight chrome animation immediately (used when the window
/// is minimized or the app is hidden, so no transient timer keeps running).
pub fn finish_dynamic_effects() {
    with_state_mut(|s| {
        finish_motion(s);
        s.tab_strip.finish_animation();
        s.pill_ring.finish_animation();
        s.pill_fx.finish_animation();
        if let Some(timer) = s.zoom_hud_timer.take() {
            timer.invalidate();
        }
        s.zoom_hud.setHidden(true);
        for button in [
            &s.back_btn,
            &s.forward_btn,
            &s.reload_btn,
            &s.downloads_btn,
            &s.shield_btn,
            &s.bookmark_btn,
            &s.tab_strip_plus,
        ] {
            if let Some(liquid) = button.downcast_ref::<crate::fx::LiquidButton>() {
                liquid.finish_animation();
            }
        }
    });
}

fn apply_webview_insets_top(webview: &WKWebView, top: f64) {
    let desired = NSEdgeInsets {
        top,
        left: 0.0,
        bottom: 0.0,
        right: 0.0,
    };
    unsafe {
        let current = webview.obscuredContentInsets();
        if current.top != desired.top
            || current.left != desired.left
            || current.bottom != desired.bottom
            || current.right != desired.right
        {
            webview.setObscuredContentInsets(desired);
        }
    }
}

fn apply_webview_insets(webview: &WKWebView) {
    apply_webview_insets_top(webview, current_header_height());
}

fn layout(s: &mut AppState) {
    let bounds = s.content.bounds();
    let w = bounds.size.width.max(1.0);
    let h = bounds.size.height.max(1.0);
    let geo = chrome_geometry(s, w);
    let fullscreen = s.window.styleMask().contains(NSWindowStyleMask::FullScreen);

    // A vertical sidebar spans the full window height; the header spans only
    // the content column. Horizontal mode keeps the single full-width header.
    s.sidebar_backdrop.setHidden(!geo.vertical);
    if geo.vertical {
        s.sidebar_backdrop.set_left(geo.left_sidebar);
        s.sidebar_backdrop.setFrame(NSRect::new(
            NSPoint::new(geo.sidebar_x, 0.0),
            NSSize::new(geo.sidebar_w, h),
        ));
    }

    let column_rect = NSRect::new(
        NSPoint::new(geo.col_x, 0.0),
        NSSize::new(geo.col_w, h),
    );
    s.web_container.setFrame(column_rect);
    s.start_page.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(geo.col_w, h),
    ));
    s.start_page.set_header_height(geo.header_h);
    s.start_page.arrange(geo.col_w, h);
    let web_rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(geo.col_w, h));
    for tab in s.tabs.iter() {
        if let Some(wv) = &tab.webview {
            // While an element is in WebKit's fullscreen window, leave the
            // web view under WebKit's control and restore its frame on exit.
            if !webview_is_fullscreen(wv) {
                // Pass the geometry's header height directly: `layout` runs
                // under a mutable state borrow, so it must not re-enter
                // `current_header_height()`.
                apply_webview_insets_top(wv, geo.header_h);
                wv.setFrame(web_rect);
            }
        }
    }

    // Header container sits at the top of the content column, above pages.
    let header_y = h - geo.header_h;
    let header_rect = NSRect::new(
        NSPoint::new(geo.col_x, header_y),
        NSSize::new(geo.col_w, geo.header_h),
    );
    s.header_backdrop.setFrame(header_rect);
    s.chrome.setFrame(header_rect);
    s.header_content.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(geo.col_w, geo.header_h),
    ));

    // Reparent the tab strip between the header (horizontal) and the window
    // content view (full-height vertical sidebar) without touching web views.
    if geo.vertical && !s.tab_strip_detached {
        s.tab_strip.removeFromSuperview();
        s.content.addSubview_positioned_relativeTo(
            &s.tab_strip,
            objc2_app_kit::NSWindowOrderingMode::Below,
            Some(&s.header_backdrop),
        );
        s.tab_strip_detached = true;
    } else if !geo.vertical && s.tab_strip_detached {
        s.tab_strip.removeFromSuperview();
        s.header_content.addSubview(&s.tab_strip);
        s.tab_strip_detached = false;
    }

    let tab_left = horizontal_tab_left(s);
    if geo.vertical {
        s.tab_strip.setFrame(NSRect::new(
            NSPoint::new(geo.sidebar_x, 0.0),
            NSSize::new(geo.sidebar_w, h),
        ));
        layout_tab_strip_vertical(s, geo.sidebar_w, h, TabLayoutMode::Snap);
    } else {
        s.tab_strip.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(geo.col_w, config::TAB_BAR_HEIGHT),
        ));
        layout_tab_strip_horizontal(s, geo.col_w, tab_left, TabLayoutMode::Snap);
    }

    // Navigation row: compact controls on the left, a centered width-capped
    // address pill with visible gaps, and the small Downloads button trailing.
    let nav_top = if geo.vertical { 0.0 } else { config::TAB_BAR_HEIGHT };
    let nav_size = if geo.vertical { 26.0 } else { 28.0 };
    let nav_step = if geo.vertical { 26.0 } else { 30.0 };
    let nav_left = if !geo.vertical {
        12.0
    } else if geo.left_sidebar {
        6.0
    } else if fullscreen {
        6.0
    } else {
        config::TRAFFIC_LIGHTS_WIDTH
    };
    let nav_y = nav_top + ((config::NAV_BAR_HEIGHT - nav_size) / 2.0).floor();
    s.back_btn.setFrame(NSRect::new(
        NSPoint::new(nav_left, nav_y),
        NSSize::new(nav_size, nav_size),
    ));
    s.forward_btn.setFrame(NSRect::new(
        NSPoint::new(nav_left + nav_step, nav_y),
        NSSize::new(nav_size, nav_size),
    ));
    let reload_x = nav_left + nav_step * 2.0;
    s.reload_btn.setFrame(NSRect::new(
        NSPoint::new(reload_x, nav_y),
        NSSize::new(nav_size, nav_size),
    ));
    let left_end = reload_x + nav_size;

    let downloads_size = 26.0;
    let downloads_x = (geo.col_w - 6.0 - downloads_size).max(0.0);
    let downloads_y =
        nav_top + ((config::NAV_BAR_HEIGHT - downloads_size) / 2.0).floor();
    s.downloads_btn.setFrame(NSRect::new(
        NSPoint::new(downloads_x, downloads_y),
        NSSize::new(downloads_size, downloads_size),
    ));

    let pill_h = config::PILL_HEIGHT;
    let pill_y = nav_top + ((config::NAV_BAR_HEIGHT - pill_h) / 2.0).floor();
    let preferred = (geo.col_w * config::PILL_WIDTH_RATIO).min(config::PILL_MAX_WIDTH);
    let min_x = left_end + 8.0;
    let max_x = downloads_x - 8.0;
    let avail = (max_x - min_x).max(96.0);
    let mut pill_w = preferred.min(avail).max(96.0_f64.min(avail));
    let mut pill_x = ((geo.col_w - pill_w) / 2.0).floor();
    if pill_x < min_x {
        pill_x = min_x;
    }
    if pill_x + pill_w > max_x {
        pill_x = (max_x - pill_w).max(min_x);
        pill_w = (max_x - pill_x).max(80.0);
    }
    let pill = NSRect::new(NSPoint::new(pill_x, pill_y), NSSize::new(pill_w, pill_h));
    s.set_pill_target(pill);

    position_traffic_lights(&s.window);

    // Overlays anchored to the content column.
    if s.find_visible {
        let bar_w = 340.0;
        let bar_h = 36.0;
        let bar_x = (geo.col_x + geo.col_w - bar_w - 12.0).max(geo.col_x + 8.0);
        let bar_y = (h - geo.header_h - bar_h - 8.0).max(8.0);
        s.find_bar.setFrame(NSRect::new(
            NSPoint::new(bar_x, bar_y),
            NSSize::new(bar_w, bar_h),
        ));
        let local = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(bar_w, bar_h));
        s.find_host.setFrame(local);
        let field_font = NSFont::systemFontOfSize_weight(13.0, util::w_regular());
        s.find_field.setFrame(util::optical_field_frame(10.0, 184.0, bar_h, &field_font));
        let label_font = NSFont::systemFontOfSize_weight(11.5, util::w_regular());
        s.find_label.setFrame(util::optical_field_frame(198.0, 56.0, bar_h, &label_font));
        let btn_size = 24.0;
        let btn_y = ((bar_h - btn_size) / 2.0).floor();
        s.find_prev.setFrame(NSRect::new(NSPoint::new(258.0, btn_y), NSSize::new(btn_size, btn_size)));
        s.find_next.setFrame(NSRect::new(NSPoint::new(282.0, btn_y), NSSize::new(btn_size, btn_size)));
        s.find_close.setFrame(NSRect::new(NSPoint::new(308.0, btn_y), NSSize::new(btn_size, btn_size)));
    }

    let hud_w = 84.0;
    let hud_h = 32.0;
    let hud_x = geo.col_x + ((geo.col_w - hud_w) / 2.0).floor();
    let hud_rect = NSRect::new(NSPoint::new(hud_x, 48.0), NSSize::new(hud_w, hud_h));
    s.zoom_hud.setFrame(hud_rect);
    s.zoom_hud_host
        .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(hud_w, hud_h)));
    let hud_font = NSFont::systemFontOfSize_weight(13.0, util::w_semibold());
    s.zoom_hud_label
        .setFrame(util::optical_field_frame(0.0, hud_w, hud_h, &hud_font));

    if s.overview_visible {
        s.overview
            .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
        s.overview.arrange(w, h);
    }

    lay_out_suggestions(s);

    // Keep the shared motion timer alive only while a spring is in flight.
    let settled =
        s.plus_motion.is_settled() && s.pill_motion.is_settled() && tab_motion_settled(s);
    if settled {
        if s.motion_timer.is_some() {
            finish_motion(s);
        }
    } else if util::reduce_motion() {
        finish_motion(s);
    } else {
        ensure_motion_timer(s);
    }
}

// ---------------------------------------------------------------------------
// Visibility / tab strip / chrome refresh
// ---------------------------------------------------------------------------

fn update_visibility(s: &mut AppState) {
    let active = s.active;
    let active_has_webview = s
        .tabs
        .get(active)
        .map(|tab| tab.webview.is_some())
        .unwrap_or(false);
    for (i, tab) in s.tabs.iter().enumerate() {
        if let Some(wv) = &tab.webview {
            if webview_is_fullscreen(wv) {
                continue;
            }
            wv.setHidden(!(i == active && active_has_webview));
        }
    }
    s.start_page.setHidden(active_has_webview);
}

fn sync_tab_items(s: &mut AppState, mtm: MainThreadMarker) {
    let desired = s.tabs.len();
    while s.tab_items.len() > desired {
        if let Some(item) = s.tab_items.pop() {
            item.removeFromSuperview();
        }
    }
    while s.tab_items.len() < desired {
        let index = s.tab_items.len();
        let title = s.tabs[index].display_title();
        let item = TabItemView::new(
            mtm,
            index,
            &title,
            util::any_ref(&*s.controller),
        );
        s.tab_strip.addSubview(&item);
        s.tab_items.push(item);
    }
    let active = s.active;
    for (i, item) in s.tab_items.iter().enumerate() {
        item.set_index(i);
        item.set_active(i == active);
        if let Some(tab) = s.tabs.get(i) {
            item.set_title(&tab.display_title());
        }
    }
    if let Some(tab) = s.tabs.get(active) {
        s.tab_strip.set_active_tab(active, &tab.display_title());
    }
    // New chips are appended above the glass; keep the active glass topmost.
    s.tab_strip.raise_active_glass();
}

fn apply_icon(s: &mut AppState, name: &str) {
    if s.last_icon == name {
        return;
    }
    if let Some(image) = util::symbol_image(name, 13.0, util::w_semibold()) {
        s.address_icon.setImage(Some(&image));
    }
    s.address_icon
        .setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    s.last_icon.clear();
    s.last_icon.push_str(name);
}

fn icon_name_for_url(url: &str) -> &'static str {
    if url.is_empty() {
        "magnifyingglass"
    } else if address::is_https(url) {
        "lock.fill"
    } else {
        "globe"
    }
}

fn icon_name_for_input(input: &str, engine: settings::SearchEngine) -> &'static str {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return "magnifyingglass";
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return "lock.fill";
    }
    if lower.starts_with("http://") || lower.starts_with("file://") || lower.starts_with("about:") {
        return "globe";
    }
    match address::resolve_input_with_engine(trimmed, engine) {
        Some(target) if engine.is_search_url(&target) => "magnifyingglass",
        Some(target) if target.starts_with("https://") => "lock.fill",
        Some(_) => "globe",
        None => "magnifyingglass",
    }
}

fn window_title(tab: &Tab) -> String {
    if !tab.title.is_empty() {
        format!("{} — {}", tab.title, config::APP_NAME)
    } else if !tab.url.is_empty() {
        format!("{} — {}", address::pretty_url(&tab.url), config::APP_NAME)
    } else {
        config::APP_NAME.to_string()
    }
}

fn active_host(s: &AppState) -> String {
    s.tabs
        .get(s.active)
        .map(|tab| history::host_of(&tab.url))
        .unwrap_or_default()
}

fn refresh_shield_state(s: &mut AppState) {
    let host = active_host(s);
    let has_site = !host.is_empty()
        && (s.tabs.get(s.active).map(|t| t.url.starts_with("http://") || t.url.starts_with("https://")).unwrap_or(false));
    let state: u8 = if !s.settings.blocker_enabled || !blocker::blocker_enabled() {
        2
    } else if !has_site {
        3
    } else if s.settings.is_site_exception(&host) {
        1
    } else {
        0
    };
    if s.last_shield_state == state {
        return;
    }
    let (symbol, tint, tooltip) = match state {
        0 => (
            "shield.fill",
            NSColor::controlAccentColor(),
            "Content blocker on — click to allow on this site",
        ),
        1 => (
            "shield.slash",
            NSColor::secondaryLabelColor(),
            "Content blocker off for this site — click to block",
        ),
        2 => (
            "shield",
            NSColor::secondaryLabelColor(),
            "Content blocker off",
        ),
        _ => ("shield", NSColor::secondaryLabelColor(), "Content blocker"),
    };
    if let Some(image) = util::symbol_image(symbol, 12.0, util::w_medium()) {
        s.shield_btn.setImage(Some(&image));
    }
    s.shield_btn.setContentTintColor(Some(&tint));
    s.shield_btn.setToolTip(Some(&nsstr(tooltip)));
    s.shield_btn.setAccessibilityLabel(Some(&nsstr(tooltip)));
    s.last_shield_state = state;
}

fn refresh_bookmark_state(s: &mut AppState) {
    let (url, title) = s
        .tabs
        .get(s.active)
        .map(|t| (t.url.clone(), t.display_title()))
        .unwrap_or_default();
    let eligible = url.starts_with("http://") || url.starts_with("https://");
    let marked = eligible && bookmarks::contains(&s.bookmarks, &url);
    let state: u8 = if marked { 1 } else { 0 };
    s.bookmark_btn.setEnabled(eligible);
    if s.last_bookmark_state == state {
        return;
    }
    let (symbol, tint, tooltip) = if marked {
        (
            "star.fill",
            NSColor::controlAccentColor(),
            format!("Remove Bookmark — {title}"),
        )
    } else {
        (
            "star",
            NSColor::secondaryLabelColor(),
            "Bookmark this Page".to_string(),
        )
    };
    if let Some(image) = util::symbol_image(symbol, 12.0, util::w_medium()) {
        s.bookmark_btn.setImage(Some(&image));
    }
    s.bookmark_btn.setContentTintColor(Some(&tint));
    s.bookmark_btn.setToolTip(Some(&nsstr(&tooltip)));
    s.bookmark_btn
        .setAccessibilityLabel(Some(&nsstr(&tooltip)));
    s.last_bookmark_state = state;
}

/// Mirror cached favicons into tab chips and the active glass. Cheap (LRU
/// lookups only), so it runs on every chrome refresh.
fn apply_favicons_inner(s: &mut AppState) {
    let active = s.active;
    for (i, tab) in s.tabs.iter().enumerate() {
        let host = history::host_of(&tab.url);
        let icon = s.favicon_cache.peek(&host);
        if let Some(item) = s.tab_items.get(i) {
            item.set_favicon(icon.as_ref());
        }
        if i == active {
            s.tab_strip.set_active_favicon(icon.as_ref());
        }
    }
}

fn refresh_chrome_inner(s: &mut AppState, force_address: bool) {
    if s.tabs.is_empty() {
        return;
    }
    let header_tint = header_tint_for_tab(&s.tabs[s.active]);
    s.header_backdrop.set_page_tint(header_tint);
    let (back_enabled, forward_enabled, loading, progress, tab_url, title) = {
        let tab = &s.tabs[s.active];
        (
            tab.can_go_back,
            tab.can_go_forward,
            tab.loading,
            tab.progress,
            tab.url.clone(),
            window_title(tab),
        )
    };

    if s.last_back_enabled != back_enabled {
        s.back_btn.setEnabled(back_enabled);
        s.last_back_enabled = back_enabled;
    }
    if s.last_forward_enabled != forward_enabled {
        s.forward_btn.setEnabled(forward_enabled);
        s.last_forward_enabled = forward_enabled;
    }

    if s.last_loading_icon != loading {
        let (symbol, tooltip) = if loading {
            ("xmark", "Stop")
        } else {
            ("arrow.clockwise", "Reload")
        };
        if let Some(image) = util::symbol_image(symbol, 14.0, util::w_medium()) {
            s.reload_btn.setImage(Some(&image));
        }
        s.reload_btn.setToolTip(Some(&nsstr(tooltip)));
        s.reload_btn
            .setAccessibilityLabel(Some(&nsstr(tooltip)));
        s.last_loading_icon = loading;
    }

    let bar_loading = loading;
    let bar_progress = if loading { progress } else { 0.0 };
    s.header_backdrop.set_progress(bar_loading, bar_progress);

    if !s.address_focused {
        let display = address::pretty_url(&tab_url);
        if force_address || s.last_display_text != display {
            s.address_field.setStringValue(&nsstr(&display));
            s.last_display_text = display;
        }
        let icon = icon_name_for_url(&tab_url);
        apply_icon(s, icon);
    }

    if s.last_window_title != title {
        s.window.setTitle(&nsstr(&title));
        s.last_window_title = title;
    }

    refresh_shield_state(s);
    refresh_bookmark_state(s);
    apply_favicons_inner(s);

    let active = s.active;
    for (i, item) in s.tab_items.iter().enumerate() {
        if let Some(tab) = s.tabs.get(i) {
            item.set_index(i);
            item.set_active(i == active);
            item.set_title(&tab.display_title());
        }
    }
    if let Some(tab) = s.tabs.get(active) {
        s.tab_strip.set_active_tab(active, &tab.display_title());
    }
}

pub fn refresh_chrome(force_address: bool) {
    with_state_mut(|s| refresh_chrome_inner(s, force_address));
}

fn after_tabs_changed(s: &mut AppState, mtm: MainThreadMarker) {
    sync_tab_items(s, mtm);
    update_visibility(s);
    layout(s);
}


// ---------------------------------------------------------------------------
// Web view creation and navigation
// ---------------------------------------------------------------------------

fn inactive_tab_policy() -> WKInactiveSchedulingPolicy {
    // Diagnostic/benchmark switch: RUSTI_TAB_POLICY=none|throttle|suspend.
    // Defaults to none until a hidden-tab policy has been verified on this OS.
    match std::env::var("RUSTI_TAB_POLICY")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "suspend" => WKInactiveSchedulingPolicy::Suspend,
        "throttle" => WKInactiveSchedulingPolicy::Throttle,
        _ => WKInactiveSchedulingPolicy::None,
    }
}

fn apply_standard_preferences(configuration: &WKWebViewConfiguration) {
    let preferences = unsafe { configuration.preferences() };
    webview::configure_preferences(&preferences);
    unsafe {
        preferences.setJavaScriptCanOpenWindowsAutomatically(true);
        preferences.setInactiveSchedulingPolicy(inactive_tab_policy());
    }
}

fn make_standard_config(mtm: MainThreadMarker) -> Retained<WKWebViewConfiguration> {
    let cfg = unsafe { WKWebViewConfiguration::new(mtm) };
    let content_controller = with_state(|s| s.content_controller.clone());
    unsafe {
        let store = WKWebsiteDataStore::defaultDataStore(mtm);
        cfg.setWebsiteDataStore(&store);
        cfg.setUserContentController(&content_controller);
        cfg.setApplicationNameForUserAgent(Some(&nsstr(config::USER_AGENT_SUFFIX)));
    }
    apply_standard_preferences(&cfg);
    cfg
}

fn fullscreen_state(web_view: &WKWebView) -> WKFullscreenState {
    unsafe { web_view.fullscreenState() }
}

fn webview_is_fullscreen(web_view: &WKWebView) -> bool {
    fullscreen_state(web_view) != WKFullscreenState::NotInFullscreen
}

fn active_webview_is_fullscreen(s: &AppState) -> bool {
    s.tabs
        .get(s.active)
        .and_then(|tab| tab.webview.as_ref())
        .map(|wv| webview_is_fullscreen(wv))
        .unwrap_or(false)
}

fn create_webview(mtm: MainThreadMarker, cfg: &WKWebViewConfiguration) -> Retained<RustiWebView> {
    let (container, delegate, observer) = with_state(|s| {
        (
            s.web_container.clone(),
            s.web_delegate.clone(),
            s.web_observer.clone(),
        )
    });
    let frame = container.bounds();
    let webview = RustiWebView::new(mtm, frame, cfg);
    unsafe {
        webview.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        webview.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        webview.setAllowsBackForwardNavigationGestures(false);
        webview.setAllowsMagnification(true);
        webview.setUnderPageBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    }
    apply_webview_insets(&webview);
    observer.attach(&webview);
    container.addSubview(&webview);
    webview
}

fn navigate_active(url: String) {
    util::debug_log(format!("navigate_active url={url}"));
    let mtm = MainThreadMarker::new().expect("main thread");
    let (existing, valid) = with_state(|s| {
        (
            s.tabs.get(s.active).and_then(|t| t.webview.clone()),
            s.active < s.tabs.len(),
        )
    });
    if !valid || url.is_empty() {
        util::debug_log("navigate_active aborted: invalid tab or empty url");
        return;
    }

    let webview = match existing {
        Some(wv) => wv,
        None => {
            let cfg = make_standard_config(mtm);
            let wv = create_webview(mtm, &cfg);
            with_state_mut(|s| {
                let active = s.active;
                let zoom = if let Some(tab) = s.tabs.get_mut(active) {
                    tab.webview = Some(wv.clone());
                    if tab.tint.seed.is_none() {
                        tab.tint.seed = Some(pagetint::START_PAGE_TINT);
                    }
                    tab.zoom
                } else {
                    1.0
                };
                if (zoom - 1.0).abs() > 0.0001 {
                    unsafe {
                        wv.setPageZoom(zoom);
                    }
                }
                update_visibility(s);
            });
            wv
        }
    };

    let can_back = unsafe { webview.canGoBack() };
    let can_forward = unsafe { webview.canGoForward() };
    with_state_mut(|s| {
        let active = s.active;
        if let Some(tab) = s.tabs.get_mut(active) {
            tab.url = url.clone();
            tab.title.clear();
            tab.loading = true;
            tab.progress = 0.08;
            tab.error_page = false;
            tab.can_go_back = can_back;
            tab.can_go_forward = can_forward;
            tab.pending_url = Some(url.clone());
        }
        sync_tab_items(s, mtm);
        update_visibility(s);
        layout(s);
    });

    match NSURL::URLWithString(&nsstr(&url)) {
        Some(nsurl) => {
            if nsurl.isFileURL() {
                util::debug_log(format!("loadFileURL {url}"));
                let access = nsurl
                    .URLByDeletingLastPathComponent()
                    .unwrap_or_else(|| nsurl.clone());
                let result = unsafe {
                    webview.loadFileURL_allowingReadAccessToURL(&nsurl, &access)
                };
                util::debug_log(format!("loadFileURL returned {}", result.is_some()));
            } else {
                util::debug_log(format!("loadRequest {url}"));
                let request = NSURLRequest::requestWithURL(&nsurl);
                let result = unsafe { webview.loadRequest(&request) };
                util::debug_log(format!("loadRequest returned {}", result.is_some()));
            }
        }
        None => {
            util::debug_log("NSURL::URLWithString returned None");
            // Malformed URL: show the friendly error page rather than nothing.
            show_error_page_on_active(&url, "The address is not valid.");
        }
    }
    refresh_chrome(false);
}

fn show_error_page_on_active(url: &str, detail: &str) {
    let mut html_load: Option<(Retained<RustiWebView>, String)> = None;
    with_state_mut(|s| {
        let active = s.active;
        if let Some(tab) = s.tabs.get_mut(active) {
            tab.error_page = true;
            tab.loading = false;
            tab.progress = 0.0;
            tab.pending_url = None;
            tab.title.clear();
            tab.tint.reset_neutral();
            tab.can_go_back = tab
                .webview
                .as_ref()
                .map(|wv| unsafe { wv.canGoBack() })
                .unwrap_or(false);
            tab.can_go_forward = tab
                .webview
                .as_ref()
                .map(|wv| unsafe { wv.canGoForward() })
                .unwrap_or(false);
            if let Some(wv) = tab.webview.clone() {
                html_load = Some((wv, pages::error_page(url, detail)));
            }
        }
    });
    if let Some((wv, html)) = html_load {
        unsafe {
            wv.loadHTMLString_baseURL(&nsstr(&html), None);
        }
    }
    refresh_chrome(false);
}

fn reload_active() {
    let info = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| (t.url.clone(), t.webview.clone(), t.error_page))
    });
    let Some((url, webview, error_page)) = info else {
        return;
    };

    if error_page {
        if !url.is_empty() {
            navigate_active(url);
        }
        return;
    }

    let Some(webview) = webview else {
        if !url.is_empty() {
            navigate_active(url);
        }
        return;
    };

    with_state_mut(|s| {
        let active = s.active;
        if let Some(tab) = s.tabs.get_mut(active) {
            tab.loading = true;
            tab.progress = 0.08;
            tab.error_page = false;
        }
    });
    let _ = unsafe { webview.reload() };
    refresh_chrome(false);
}

fn force_reload_active() {
    let info = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| (t.url.clone(), t.webview.clone(), t.error_page))
    });
    let Some((url, webview, error_page)) = info else {
        return;
    };

    if error_page {
        if !url.is_empty() {
            navigate_active(url);
        }
        return;
    }

    let Some(webview) = webview else {
        if !url.is_empty() {
            navigate_active(url);
        }
        return;
    };

    with_state_mut(|s| {
        let active = s.active;
        if let Some(tab) = s.tabs.get_mut(active) {
            tab.loading = true;
            tab.progress = 0.08;
            tab.error_page = false;
        }
    });
    if url.starts_with("http://") || url.starts_with("https://") {
        let _ = unsafe { webview.reloadFromOrigin() };
    } else {
        let _ = unsafe { webview.reload() };
    }
    refresh_chrome(false);
}

fn open_file_dialog() {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        return;
    }
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(true);
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let urls: Vec<String> = panel
        .URLs()
        .iter()
        .filter_map(|url| url.absoluteString().map(|s| s.to_string()))
        .collect();
    for url in urls {
        open_external_url(url);
    }
}

fn open_help_link(url: &str) {
    if let Some(nsurl) = NSURL::URLWithString(&nsstr(url)) {
        let _ = NSWorkspace::sharedWorkspace().openURL(&nsurl);
    }
}

fn stop_loading() {
    let info = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| (t.webview.clone(), t.loading))
    });
    let Some((webview, was_loading)) = info else {
        return;
    };
    let webview_loading = webview
        .as_ref()
        .map(|wv| unsafe { wv.isLoading() })
        .unwrap_or(false);
    if let Some(webview) = &webview {
        if was_loading || webview_loading {
            unsafe {
                webview.stopLoading();
            }
        }
    }
    if was_loading {
        with_state_mut(|s| {
            let active = s.active;
            if let Some(tab) = s.tabs.get_mut(active) {
                if !tab.error_page {
                    tab.loading = false;
                    tab.progress = 0.0;
                    tab.pending_url = None;
                }
            }
        });
        refresh_chrome(false);
    }
}

fn reload_or_stop() {
    let loading = with_state(|s| s.tabs.get(s.active).map(|t| t.loading).unwrap_or(false));
    if loading {
        stop_loading();
    } else {
        reload_active();
    }
}

fn go_back() {
    let info = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| (t.webview.clone(), t.error_page))
    });
    let Some((Some(webview), error_page)) = info else {
        return;
    };
    if error_page {
        if unsafe { webview.canGoBack() } {
            with_state_mut(|s| {
                let active = s.active;
                if let Some(tab) = s.tabs.get_mut(active) {
                    tab.error_page = false;
                    tab.loading = true;
                    tab.progress = 0.08;
                    tab.pending_url = None;
                }
            });
            let _ = unsafe { webview.goBack() };
            refresh_chrome(false);
        }
    } else {
        let _ = unsafe { webview.goBack() };
    }
}

fn go_forward() {
    let info = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| (t.webview.clone(), t.error_page))
    });
    let Some((Some(webview), error_page)) = info else {
        return;
    };
    if error_page {
        if unsafe { webview.canGoForward() } {
            with_state_mut(|s| {
                let active = s.active;
                if let Some(tab) = s.tabs.get_mut(active) {
                    tab.error_page = false;
                    tab.loading = true;
                    tab.progress = 0.08;
                    tab.pending_url = None;
                }
            });
            let _ = unsafe { webview.goForward() };
            refresh_chrome(false);
        }
    } else {
        let _ = unsafe { webview.goForward() };
    }
}

fn zoom_step(delta: f64) {
    let (webview, zoom) = with_state_mut(|s| {
        let active = s.active;
        let Some(tab) = s.tabs.get_mut(active) else {
            return (None, 1.0);
        };
        let next = (((tab.zoom + delta) * 10.0).round() / 10.0)
            .clamp(config::MIN_ZOOM, config::MAX_ZOOM);
        tab.zoom = next;
        (tab.webview.clone(), next)
    });
    util::debug_log(format!("zoom_step delta={delta} zoom={zoom}"));
    if let Some(webview) = webview {
        unsafe {
            webview.setPageZoom(zoom);
        }
    }
    show_zoom_hud(zoom);
    with_state_mut(|s| save_session_now(s));
}

fn zoom_reset() {
    let (webview, zoom) = with_state_mut(|s| {
        let active = s.active;
        let Some(tab) = s.tabs.get_mut(active) else {
            return (None, 1.0);
        };
        tab.zoom = 1.0;
        (tab.webview.clone(), 1.0)
    });
    if let Some(webview) = webview {
        unsafe {
            webview.setPageZoom(zoom);
        }
    }
    show_zoom_hud(zoom);
    with_state_mut(|s| save_session_now(s));
}

fn show_zoom_hud(zoom: f64) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        if let Some(timer) = s.zoom_hud_timer.take() {
            timer.invalidate();
        }
        let percent = (zoom * 100.0).round() as i64;
        let text = format!("{percent}%");
        s.zoom_hud_label.setStringValue(&nsstr(&text));
        s.zoom_hud.setHidden(false);
        let bounds = s.content.bounds();
        let w = bounds.size.width.max(1.0);
        let geo = chrome_geometry(s, w);
        let hud_w = 84.0;
        let hud_h = 32.0;
        let hud_x = geo.col_x + ((geo.col_w - hud_w) / 2.0).floor();
        s.zoom_hud
            .setFrame(NSRect::new(NSPoint::new(hud_x, 48.0), NSSize::new(hud_w, hud_h)));
        let target = util::any_ref(&*s.controller);
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                1.2,
                target,
                sel!(zoomHudTick:),
                None,
                false,
            )
        };
        unsafe {
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
        s.zoom_hud_timer = Some(timer);
    });
    let _ = mtm;
}

pub fn hide_zoom_hud() {
    with_state_mut(|s| {
        if let Some(timer) = s.zoom_hud_timer.take() {
            timer.invalidate();
        }
        s.zoom_hud.setHidden(true);
    });
}

// ---------------------------------------------------------------------------
// Tab management
// ---------------------------------------------------------------------------

fn new_tab(focus_address: bool) {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        util::debug_log("new_tab ignored while an element is fullscreen");
        return;
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    with_state_mut(|s| {
        s.tabs.push(Tab::blank());
        s.active = s.tabs.len() - 1;
        after_tabs_changed(s, mtm);
        save_session_now(s);
    });
    refresh_chrome(true);
    prefetch_favorite_favicons();
    if focus_address {
        focus_address_bar();
    }
}

pub fn activate_tab(index: usize, focus_content: bool) {
    util::debug_log(format!("activate_tab index={index} focus_content={focus_content}"));
    let (valid, blocked_by_fullscreen) = with_state(|s| {
        (
            index < s.tabs.len(),
            index != s.active && active_webview_is_fullscreen(s),
        )
    });
    if !valid || blocked_by_fullscreen {
        if blocked_by_fullscreen {
            util::debug_log("activate_tab ignored while an element is fullscreen");
        }
        return;
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let deferred_url = with_state_mut(|s| {
        s.active = index;
        let active = s.active;
        for (i, item) in s.tab_items.iter().enumerate() {
            item.set_active(i == active);
        }
        let deferred_url = if let Some(tab) = s.tabs.get_mut(active) {
            let url = if tab.deferred && !tab.url.is_empty() && tab.webview.is_none() {
                Some(tab.url.clone())
            } else {
                None
            };
            tab.deferred = false;
            url
        } else {
            None
        };
        update_visibility(s);
        layout(s);
        deferred_url
    });
    if let Some(url) = deferred_url {
        // Lazily instantiate a restored tab's web view the first time it is
        // activated, then load its saved URL.
        navigate_active(url);
    } else {
        refresh_chrome(true);
    }
    request_page_tint_for_active_tab();
    if focus_content {
        focus_active_webview();
    } else {
        let window = with_state(|s| s.window.clone());
        window.makeFirstResponder(None);
    }
}

fn close_tab(index: usize) {
    close_tab_impl(index, true);
}

fn close_tab_impl(index: usize, snapshot_previous: bool) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let (count, active, address_focused, observer) = with_state(|s| {
        (
            s.tabs.len(),
            s.active,
            s.address_focused,
            s.web_observer.clone(),
        )
    });
    if index >= count {
        return;
    }
    // If the tab being closed owns an element in fullscreen, ask the page to
    // leave fullscreen before WebKit tears the web view down.
    if let Some(wv) = with_state(|s| s.tabs.get(index).and_then(|t| t.webview.clone())) {
        if webview_is_fullscreen(&wv) {
            let js = nsstr(
                "document.fullscreenElement && document.exitFullscreen \
                 ? document.exitFullscreen().catch(function () {}) : undefined",
            );
            unsafe {
                wv.evaluateJavaScript_completionHandler(&js, None);
            }
        }
    }
    if index == active && address_focused {
        finish_address_editing(false);
    }

    let mut deferred_drop: Vec<Tab> = Vec::new();
    let mut reset_to_blank = false;

    with_state_mut(|s| {
        if snapshot_previous {
            if let Some(prev) = current_session(s) {
                s.last_session = Some(prev);
            }
        }
        if let Some(tab) = s.tabs.get(index) {
            if !tab.url.is_empty() && tab.url != "about:blank" {
                s.closed_tabs.push(ClosedTab {
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    zoom: tab.zoom,
                    index,
                });
            }
        }
        if s.tabs.len() == 1 {
            let old = std::mem::replace(&mut s.tabs[0], Tab::blank());
            if let Some(wv) = &old.webview {
                observer.detach(wv);
                unsafe {
                    wv.setNavigationDelegate(None);
                    wv.setUIDelegate(None);
                }
                wv.removeFromSuperview();
            }
            deferred_drop.push(old);
            s.active = 0;
            reset_to_blank = true;
        } else {
            let removed = s.tabs.remove(index);
            if let Some(wv) = &removed.webview {
                observer.detach(wv);
                unsafe {
                    wv.setNavigationDelegate(None);
                    wv.setUIDelegate(None);
                }
                wv.removeFromSuperview();
            }
            deferred_drop.push(removed);

            if index < s.active {
                s.active -= 1;
            } else if index == s.active {
                s.active = index.min(s.tabs.len() - 1);
            }
        }
        after_tabs_changed(s, mtm);
        save_session_now(s);
    });

    refresh_chrome(true);
    if reset_to_blank {
        focus_address_bar();
    } else if index == active {
        // The newly active tab may be a blank tab (no web view): focus the
        // address bar so typing works immediately instead of dropping focus.
        focus_active_webview();
    }
    // Let WebKit unwind its call stack before tearing down the old web view.
    drop(deferred_drop);
}

/// Entry points used by `RustiWebView` for Control-Tab / Control-Shift-Tab.
pub fn next_tab_shortcut() {
    next_tab();
}

pub fn previous_tab_shortcut() {
    previous_tab();
}

fn next_tab() {
    let (len, active) = with_state(|s| (s.tabs.len(), s.active));
    util::debug_log(format!("next_tab len={len} active={active}"));
    if len > 1 {
        activate_tab((active + 1) % len, true);
    }
}

fn previous_tab() {
    let (len, active) = with_state(|s| (s.tabs.len(), s.active));
    util::debug_log(format!("previous_tab len={len} active={active}"));
    if len > 1 {
        activate_tab((active + len - 1) % len, true);
    }
}

fn focus_active_webview() {
    let (window, webview) = with_state(|s| {
        (
            s.window.clone(),
            s.tabs.get(s.active).and_then(|t| t.webview.clone()),
        )
    });
    if let Some(webview) = webview {
        window.makeFirstResponder(Some(as_responder(&webview)));
    } else {
        // Blank tabs have no web view; keyboard input belongs in the address bar.
        focus_address_bar();
    }
}

// ---------------------------------------------------------------------------
// Address field
// ---------------------------------------------------------------------------

pub fn focus_address_bar() {
    util::debug_log("focus_address_bar");
    let (field, window, url, already_focused) = with_state(|s| {
        (
            s.address_field.clone(),
            s.window.clone(),
            s.tabs.get(s.active).map(|t| t.url.clone()).unwrap_or_default(),
            s.address_focused,
        )
    });

    let select_all = |editor: &objc2_app_kit::NSText| {
        editor.setSelectedRange(NSRange::new(0, editor.string().length()));
    };

    // Already editing: never tear down and restart the field editor (that
    // fires spurious end-editing callbacks). Just show the full URL and select.
    if already_focused {
        if let Some(editor) = field.currentEditor() {
            editor.setString(&nsstr(&url));
            select_all(&editor);
            return;
        }
    }

    if let Some(editor) = field.currentEditor() {
        editor.setString(&nsstr(&url));
    } else {
        field.setStringValue(&nsstr(&url));
    }
    with_state_mut(|s| {
        s.address_focused = true;
        s.pill_ring.set_focused(true);
        apply_icon(s, icon_name_for_url(&url));
    });

    if field.currentEditor().is_none() {
        let responder: &NSResponder = &field;
        let made = window.makeFirstResponder(Some(responder));
        util::debug_log(format!("focus_address_bar makeFirstResponder={made}"));
    }
    if let Some(editor) = field.currentEditor() {
        select_all(&editor);
    } else {
        // Extremely defensive fallback: ask AppKit to select the cell text.
        unsafe {
            field.selectText(None);
        }
        if let Some(editor) = field.currentEditor() {
            select_all(&editor);
        }
    }
}

fn finish_address_editing(focus_webview: bool) {
    util::debug_log(format!("finish_address_editing focus_webview={focus_webview}"));
    let (was_focused, target, window) = with_state(|s| {
        let target = if focus_webview {
            s.tabs.get(s.active).and_then(|t| t.webview.clone())
        } else {
            None
        };
        (s.address_focused, target, s.window.clone())
    });
    if was_focused {
        with_state_mut(|s| {
            s.address_focused = false;
            s.pill_ring.set_focused(false);
            clear_suggestions(s);
        });
        let responder = target.as_ref().map(|wv| as_responder(wv));
        window.makeFirstResponder(responder);
    }
    refresh_chrome(true);
}

pub fn cancel_address_editing() {
    if with_state(|s| s.address_focused) {
        finish_address_editing(true);
    }
}

fn clear_suggestions(s: &mut AppState) {
    if s.suggestions_items.is_empty() && s.suggestion_index.is_none() {
        s.suggestions.setHidden(true);
        return;
    }
    s.suggestions_items.clear();
    s.suggestion_index = None;
    s.suggestions.set_items(&[]);
    s.suggestions.setHidden(true);
}

fn lay_out_suggestions(s: &mut AppState) {
    let count = s.suggestions_items.len();
    let visible = s.address_focused && count > 0;
    s.suggestions.setHidden(!visible);
    if !visible {
        return;
    }
    let bounds = s.content.bounds();
    let w = bounds.size.width.max(1.0);
    let h = bounds.size.height.max(1.0);
    let geo = chrome_geometry(s, w);
    let pill = s.pill_glass.frame();
    let x = (geo.col_x + pill.origin.x).max(geo.col_x + 8.0);
    let width = pill.size.width.max(220.0);
    let height = SuggestionsView::preferred_height(count);
    let y = (h - geo.header_h - 6.0 - height).max(8.0);
    s.suggestions.setFrame(NSRect::new(
        NSPoint::new(x, y),
        NSSize::new(width, height),
    ));
}

fn build_suggestions(
    s: &AppState,
    input: &str,
    engine: settings::SearchEngine,
) -> Vec<Suggestion> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Suggestion> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |item: Suggestion| {
        if out.len() >= 8 || item.url.is_empty() || !seen.insert(item.url.clone()) {
            return;
        }
        out.push(item);
    };

    if let Some(target) = address::resolve_input_with_engine(trimmed, engine) {
        if engine.is_search_url(&target) {
            push(Suggestion {
                kind: SuggestionKind::Search,
                title: format!("Search for “{trimmed}”"),
                detail: engine.display_name().to_string(),
                url: target,
            });
        } else {
            push(Suggestion {
                kind: SuggestionKind::Url,
                title: trimmed.to_string(),
                detail: address::pretty_url(&target),
                url: target,
            });
        }
    }

    for entry in history::search(&s.history, trimmed, 5) {
        let display = if entry.title.trim().is_empty() {
            address::pretty_url(&entry.url)
        } else {
            entry.title.clone()
        };
        push(Suggestion {
            kind: SuggestionKind::History,
            title: display,
            detail: address::pretty_url(&entry.url),
            url: entry.url,
        });
    }

    for bm in bookmarks::filter(&s.bookmarks, trimmed, 4) {
        let display = if bm.title.trim().is_empty() {
            address::pretty_url(&bm.url)
        } else {
            bm.title.clone()
        };
        push(Suggestion {
            kind: SuggestionKind::Bookmark,
            title: display,
            detail: address::pretty_url(&bm.url),
            url: bm.url,
        });
    }
    out
}

/// While the field is being edited its live contents live in the shared field
/// editor (`currentEditor`), not in `stringValue` of the cell.
fn live_address_text(field: &AddressField) -> String {
    if let Some(editor) = field.currentEditor() {
        editor.string().to_string()
    } else {
        field.stringValue().to_string()
    }
}

/// While the address bar is empty on a blank tab with favorites, Tab steps
/// into the favorites list (Shift-Tab starts at the last favorite). Any typed
/// text or active suggestion overlay keeps the field's normal Tab behavior.
fn enter_start_page_favorites(forward: bool) -> bool {
    let (available, start_page) = with_state(|s| {
        let available = live_address_text(&s.address_field).is_empty()
            && s.suggestions_items.is_empty()
            && !s.start_page.isHidden()
            && s.start_page.favorite_count() > 0;
        (available, s.start_page.clone())
    });
    if !available {
        return false;
    }
    // Focus outside the state borrow: changing first responder synchronously
    // notifies the field delegate, which updates browser state.
    start_page.focus_initial(forward)
}

fn submit_address() {
    let (input, engine) = with_state(|s| {
        (live_address_text(&s.address_field), s.settings.search_engine)
    });
    util::debug_log(format!("submit_address input={input:?}"));
    finish_address_editing(false);
    if let Some(url) = address::resolve_input_with_engine(&input, engine) {
        util::debug_log(format!("submit_address resolved={url}"));
        navigate_active(url);
        focus_active_webview();
    } else {
        util::debug_log("submit_address resolved=None");
        refresh_chrome(true);
    }
}

fn on_address_editing_began() {
    util::debug_log(format!(
        "controlTextDidBeginEditing (state focused={})",
        with_state(|s| s.address_focused)
    ));
    with_state_mut(|s| {
        if !s.address_focused {
            s.address_focused = true;
            s.pill_ring.set_focused(true);
            let current = live_address_text(&s.address_field);
            let engine = s.settings.search_engine;
            apply_icon(s, icon_name_for_input(&current, engine));
        }
    });
}

fn on_address_editing_ended() {
    util::debug_log("controlTextDidEndEditing");
    let was_focused = with_state(|s| s.address_focused);
    if was_focused {
        with_state_mut(|s| {
            s.address_focused = false;
            s.pill_ring.set_focused(false);
            clear_suggestions(s);
        });
        refresh_chrome(true);
    }
}

fn on_address_text_changed() {
    let info = with_state(|s| {
        if s.address_focused {
            Some((live_address_text(&s.address_field), s.settings.search_engine))
        } else {
            None
        }
    });
    let Some((input, engine)) = info else { return };
    with_state_mut(|s| {
        apply_icon(s, icon_name_for_input(&input, engine));
        let items = build_suggestions(s, &input, engine);
        s.suggestions_items = items;
        s.suggestion_index = None;
        let snapshot = s.suggestions_items.clone();
        s.suggestions.set_items(&snapshot);
        lay_out_suggestions(s);
    });
}

pub fn selected_suggestion_index() -> Option<usize> {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|s| s.suggestion_index)
    })
}

fn move_suggestion_selection(delta: isize) {
    with_state_mut(|s| {
        let len = s.suggestions_items.len();
        if len == 0 {
            s.suggestion_index = None;
            return;
        }
        let current = s.suggestion_index;
        let next = match (current, delta >= 0) {
            (None, true) => Some(0),
            (None, false) => Some(len - 1),
            (Some(i), true) => Some((i + 1).min(len - 1)),
            (Some(i), false) => Some(i.saturating_sub(1)),
        };
        s.suggestion_index = next;
        s.suggestions.setNeedsDisplay(true);
    });
}

pub fn choose_suggestion(index: usize) {
    let item = with_state(|s| s.suggestions_items.get(index).cloned());
    let Some(item) = item else { return };
    with_state_mut(|s| {
        clear_suggestions(s);
    });
    finish_address_editing(false);
    navigate_active(item.url);
    focus_active_webview();
}

fn choose_current_suggestion() -> bool {
    let index = with_state(|s| s.suggestion_index);
    match index {
        Some(i) if with_state(|s| i < s.suggestions_items.len()) => {
            choose_suggestion(i);
            true
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// WebKit callbacks (invoked from webview.rs and blocker.rs)
// ---------------------------------------------------------------------------

fn detach_blocker_lists(s: &mut AppState) {
    if s.blocker_exceptions_attached {
        if let Some(ex) = s.blocker_exceptions_rules.as_ref() {
            unsafe { s.content_controller.removeContentRuleList(ex); }
        }
        s.blocker_exceptions_attached = false;
    }
    if s.blocker_attached {
        if let Some(rules) = s.blocker_rules.as_ref() {
            unsafe { s.content_controller.removeContentRuleList(rules); }
        }
        s.blocker_attached = false;
    }
}

/// Attach/detach the compiled content blocker lists to match the current
/// global switch. The exception list is always attached *after* the main
/// blocker so its `ignore-previous-rules` actions can override blocking.
fn sync_blocker_attachments(s: &mut AppState) {
    let want_blocker =
        s.settings.blocker_enabled && blocker::blocker_enabled() && s.blocker_rules.is_some();
    if want_blocker && !s.blocker_attached {
        if let Some(rules) = s.blocker_rules.as_ref() {
            unsafe { s.content_controller.addContentRuleList(rules); }
            s.blocker_attached = true;
        }
        // Re-add exceptions after the main list to preserve rule order.
        if s.blocker_exceptions_attached {
            if let Some(ex) = s.blocker_exceptions_rules.as_ref() {
                unsafe { s.content_controller.removeContentRuleList(ex); }
            }
            s.blocker_exceptions_attached = false;
        }
    } else if !want_blocker && s.blocker_attached {
        detach_blocker_lists(s);
    }

    let want_exceptions = want_blocker && s.blocker_exceptions_rules.is_some();
    if want_exceptions && !s.blocker_exceptions_attached {
        if let Some(ex) = s.blocker_exceptions_rules.as_ref() {
            unsafe { s.content_controller.addContentRuleList(ex); }
            s.blocker_exceptions_attached = true;
        }
    } else if !want_exceptions && s.blocker_exceptions_attached {
        if let Some(ex) = s.blocker_exceptions_rules.as_ref() {
            unsafe { s.content_controller.removeContentRuleList(ex); }
        }
        s.blocker_exceptions_attached = false;
    }
}

/// Reload the loaded HTTP(S) tabs selected by the queued blocker change.
fn run_pending_blocker_reload() {
    let mut webviews: Vec<Retained<RustiWebView>> = Vec::new();
    let mut refresh_active = false;
    with_state_mut(|s| {
        let Some(pending) = s.blocker_reload_pending.take() else {
            return;
        };
        let can_apply = !s.settings.blocker_enabled
            || (blocker::blocker_enabled() && s.blocker_rules.is_some());
        if !can_apply {
            return;
        }
        match &pending {
            BlockerReload::AllLoaded => {}
            BlockerReload::Hosts(hosts) => {
                if hosts.is_empty() {
                    return;
                }
            }
        }
        let mut was_active_hit = false;
        for (i, tab) in s.tabs.iter_mut().enumerate() {
            if tab.error_page {
                continue;
            }
            if !(tab.url.starts_with("http://") || tab.url.starts_with("https://")) {
                continue;
            }
            let affected = match &pending {
                BlockerReload::AllLoaded => true,
                BlockerReload::Hosts(hosts) => {
                    let host = history::host_of(&tab.url);
                    hosts.iter().any(|h| {
                        host == *h || host.ends_with(&format!(".{h}"))
                    })
                }
            };
            if !affected {
                continue;
            }
            let Some(wv) = tab.webview.as_ref() else {
                continue;
            };
            tab.loading = true;
            tab.progress = 0.08;
            webviews.push(wv.clone());
            if i == s.active {
                was_active_hit = true;
            }
        }
        refresh_active = was_active_hit;
    });
    for wv in webviews {
        let _ = unsafe { wv.reload() };
    }
    if refresh_active {
        refresh_chrome(false);
    }
}

pub fn on_blocker_compiled(list: *mut WKContentRuleList) {
    let rules: Option<Retained<WKContentRuleList>> = unsafe { Retained::retain(list) };
    with_state_mut(|s| {
        detach_blocker_lists(s);
        if rules.is_some() {
            util::debug_log("content blocker compiled");
        } else {
            util::debug_log("content blocker unavailable");
        }
        s.blocker_rules = rules;
        sync_blocker_attachments(s);
    });
    run_pending_blocker_reload();
}

pub fn on_blocker_exceptions_compiled(list: *mut WKContentRuleList) {
    let rules: Option<Retained<WKContentRuleList>> = unsafe { Retained::retain(list) };
    with_state_mut(|s| {
        if s.blocker_exceptions_attached {
            if let Some(old) = s.blocker_exceptions_rules.as_ref() {
                unsafe { s.content_controller.removeContentRuleList(old); }
            }
            s.blocker_exceptions_attached = false;
        }
        s.blocker_exceptions_rules = rules;
        sync_blocker_attachments(s);
    });
    run_pending_blocker_reload();
}

pub fn on_nav_start(web_view: &WKWebView) {
    util::debug_log(format!("on_nav_start url={:?}", unsafe { web_view.URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string())));
    let mut active = false;
    with_state_mut(|s| {
        let Some(index) = find_tab_index(s, web_view) else {
            return;
        };
        let tab = &mut s.tabs[index];
        if tab.error_page {
            return;
        }
        tab.loading = true;
        if tab.progress < 0.08 {
            tab.progress = 0.08;
        }
        tab.tint.invalidate();
        active = index == s.active;
    });
    if active {
        refresh_chrome(false);
    }
}

pub fn on_nav_commit(web_view: &WKWebView) {
    let url = unsafe { web_view.URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string())
        .unwrap_or_default();
    util::debug_log(format!("on_nav_commit url={url}"));
    let mut active = false;
    with_state_mut(|s| {
        let Some(index) = find_tab_index(s, web_view) else {
            return;
        };
        let committed_url;
        let tab_title;
        {
            let tab = &mut s.tabs[index];
            if tab.error_page {
                return;
            }
            if !url.is_empty() && url != "about:blank" {
                tab.url = url.clone();
            }
            tab.pending_url = None;
            tab.loading = true;
            if tab.progress < 0.08 {
                tab.progress = 0.08;
            }
            committed_url = tab.url.clone();
            tab_title = tab.title.clone();
            active = index == s.active;
        }
        if !committed_url.is_empty() && committed_url.starts_with("http") {
            history::record(&mut s.history, &committed_url, &tab_title);
            history::save(&s.history);
            save_session_now(s);
        }
    });
    if active {
        refresh_chrome(false);
    }
}

pub fn on_nav_finish(web_view: &WKWebView) {
    util::debug_log("on_nav_finish");
    let title = unsafe { web_view.title() }
        .map(|s| s.to_string())
        .unwrap_or_default();
    let url = unsafe { web_view.URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let can_back = unsafe { web_view.canGoBack() };
    let can_forward = unsafe { web_view.canGoForward() };

    let mut favicon_request: Option<(String, String)> = None;
    let mut changed_active = false;
    with_state_mut(|s| {
        let Some(index) = find_tab_index(s, web_view) else {
            return;
        };
        let tab_title;
        let tab_url;
        {
            let tab = &mut s.tabs[index];
            if tab.error_page {
                return;
            }
            tab.loading = false;
            tab.progress = 1.0;
            tab.pending_url = None;
            if !title.is_empty() && title != "about:blank" {
                tab.title = title.clone();
            }
            if !url.is_empty() && url != "about:blank" {
                tab.url = url.clone();
            }
            tab.can_go_back = can_back;
            tab.can_go_forward = can_forward;
            tab_title = tab.title.clone();
            tab_url = tab.url.clone();
            changed_active = index == s.active;
        }
        if tab_url.starts_with("http://") || tab_url.starts_with("https://") {
            // Record/refresh history and any matching bookmark title.
            history::record(&mut s.history, &tab_url, &tab_title);
            history::save(&s.history);
            if bookmarks::contains(&s.bookmarks, &tab_url) {
                if bookmarks::update_title(&mut s.bookmarks, &tab_url, &tab_title) {
                    bookmarks::save(&s.bookmarks);
                    update_start_page_favorites(s);
                }
            }
            save_session_now(s);
            let host = history::host_of(&tab_url);
            if !host.is_empty() {
                favicon_request = Some((tab_url.clone(), host));
            }
        }
    });
    refresh_chrome(false);
    let active_tint_url = with_state(|s| {
        find_tab_index(s, web_view)
            .filter(|&index| index == s.active)
            .map(|index| s.tabs[index].url.clone())
    });
    if let Some(url) = active_tint_url {
        request_page_tint(web_view, &url);
    }
    if let Some((page_url, host)) = favicon_request {
        if with_state(|s| s.favicon_cache.peek(&host).is_none()) {
            request_favicon_for_page(web_view, &page_url, &host);
        }
    }
    let _ = changed_active;
}

pub fn on_nav_fail(web_view: &WKWebView, error: &objc2_foundation::NSError) {
    util::debug_log(format!(
        "on_nav_fail domain={} code={} desc={}",
        error.domain(),
        error.code(),
        error.localizedDescription()
    ));
    if error.code() == NSURLErrorCancelled {
        return;
    }
    // A navigation that WebKit converted into a download (WKDownload) ends
    // with WebKitErrorFrameLoadInterruptedByPolicyChange (102). Keep the
    // committed page and restore its chrome state instead of replacing the
    // tab with an error page.
    if error.domain().to_string() == "WebKitErrorDomain" && error.code() == 102 {
        let mut restored_tint_url: Option<String> = None;
        with_state_mut(|s| {
            let Some(index) = find_tab_index(s, web_view) else {
                return;
            };
            let committed_url = unsafe { web_view.URL() }
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let committed_title = unsafe { web_view.title() }
                .map(|s| s.to_string())
                .unwrap_or_default();
            let tab = &mut s.tabs[index];
            tab.loading = false;
            tab.progress = 0.0;
            tab.pending_url = None;
            tab.error_page = false;
            if committed_url.is_empty() || committed_url == "about:blank" {
                tab.url.clear();
                tab.title.clear();
            } else {
                tab.url = committed_url;
                if !committed_title.is_empty() {
                    tab.title = committed_title;
                }
            }
            tab.can_go_back = unsafe { web_view.canGoBack() };
            tab.can_go_forward = unsafe { web_view.canGoForward() };
            if index == s.active && !tab.url.is_empty() {
                restored_tint_url = Some(tab.url.clone());
            }
        });
        refresh_chrome(false);
        if let Some(url) = restored_tint_url {
            request_page_tint(web_view, &url);
        }
        return;
    }
    let detail = error.localizedDescription().to_string();
    util::debug_log(format!(
        "on_nav_fail state url={:?} webview_url={:?} detail={detail}",
        with_state(|s| s.tabs.get(s.active).map(|t| (t.url.clone(), t.pending_url.clone(), t.loading))),
        unsafe { web_view.URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string())
    ));
    let mut html_load: Option<(Retained<RustiWebView>, String)> = None;

    with_state_mut(|s| {
        let Some(index) = find_tab_index(s, web_view) else {
            return;
        };
        let tab = &mut s.tabs[index];
        if tab.error_page {
            return;
        }
        let failed_url = if !tab.url.is_empty() {
            tab.url.clone()
        } else {
            unsafe { web_view.URL() }
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        tab.error_page = true;
        tab.loading = false;
        tab.progress = 0.0;
        tab.pending_url = None;
        tab.title.clear();
        tab.tint.reset_neutral();
        tab.can_go_back = unsafe { web_view.canGoBack() };
        tab.can_go_forward = unsafe { web_view.canGoForward() };
        if let Some(wv) = tab.webview.clone() {
            html_load = Some((wv, pages::error_page(&failed_url, &detail)));
        }
    });

    if let Some((wv, html)) = html_load {
        unsafe {
            wv.loadHTMLString_baseURL(&nsstr(&html), None);
        }
    }
    refresh_chrome(false);
}

pub fn on_web_process_terminated(web_view: &WKWebView) {
    let mut should_reload = false;
    with_state_mut(|s| {
        let Some(index) = find_tab_index(s, web_view) else {
            return;
        };
        let tab = &mut s.tabs[index];
        if !tab.error_page {
            tab.loading = true;
            tab.progress = 0.08;
            should_reload = true;
        }
    });
    if should_reload {
        let _ = unsafe { web_view.reload() };
    }
    refresh_chrome(false);
}

pub fn on_create_webview(
    configuration: &WKWebViewConfiguration,
    navigation_action: &WKNavigationAction,
) -> Option<Retained<WKWebView>> {
    let mtm = MainThreadMarker::new()?;
    let url = unsafe { navigation_action.request().URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string())
        .unwrap_or_default();

    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }

    // `target=_blank` and `window.open` inherit the opener's configuration,
    // but apply Rusti's preferences explicitly so every web view gets the
    // Fullscreen API, background-tab policy and identical feature set.
    apply_standard_preferences(configuration);
    let (container, delegate, observer) = with_state(|s| {
        (
            s.web_container.clone(),
            s.web_delegate.clone(),
            s.web_observer.clone(),
        )
    });
    let frame = container.bounds();
    let webview = RustiWebView::new(mtm, frame, configuration);
    unsafe {
        webview.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        webview.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        webview.setAllowsBackForwardNavigationGestures(false);
        webview.setAllowsMagnification(true);
        webview.setUnderPageBackgroundColor(Some(&NSColor::windowBackgroundColor()));
    }
    apply_webview_insets(&webview);
    observer.attach(&webview);
    container.addSubview(&webview);

    let mut tab = Tab::blank();
    tab.webview = Some(webview.clone());
    tab.tint.seed = Some(pagetint::START_PAGE_TINT);
    tab.url = url.clone();
    tab.pending_url = if url.is_empty() {
        None
    } else {
        Some(url)
    };
    tab.loading = true;
    tab.progress = 0.08;

    with_state_mut(|s| {
        let insert_at = (s.active + 1).min(s.tabs.len());
        s.tabs.insert(insert_at, tab);
        s.active = insert_at;
        after_tabs_changed(s, mtm);
        save_session_now(s);
    });
    refresh_chrome(true);
    focus_active_webview();
    Some(webview.into_super())
}

pub fn on_webview_close(web_view: &WKWebView) {
    let index = with_state(|s| find_tab_index(s, web_view));
    if let Some(index) = index {
        close_tab(index);
    }
}

// ---------------------------------------------------------------------------
// Web view KVO (title / URL / loading / progress / back-forward / fullscreen)
// ---------------------------------------------------------------------------

fn on_webview_fullscreen_changed(web_view: &WKWebView) {
    let fullscreen = fullscreen_state(web_view);
    let info = with_state(|s| find_tab_index(s, web_view).map(|index| (index, s.active)));
    let Some((index, active)) = info else {
        return;
    };
    util::debug_log(format!(
        "fullscreenState changed tab={index} active={active} state={fullscreen:?}"
    ));
    if index != active {
        return;
    }
    match fullscreen {
        WKFullscreenState::NotInFullscreen => {
            // WebKit has moved the web view back into our hierarchy.
            with_state_mut(|s| {
                if s.active == index {
                    update_visibility(s);
                    layout(s);
                }
            });
            refresh_chrome(true);
            focus_active_webview();
        }
        WKFullscreenState::EnteringFullscreen | WKFullscreenState::InFullscreen => {
            // layout() skips frame updates for a fullscreen web view.
            with_state_mut(layout);
        }
        WKFullscreenState::ExitingFullscreen => {
            // Wait for NotInFullscreen before restoring the frame/focus.
        }
        _ => {}
    }
}

pub fn on_webview_kvo(web_view: &WKWebView, key_path: &str) {
    if key_path == "fullscreenState" {
        on_webview_fullscreen_changed(web_view);
        return;
    }
    util::debug_log(format!("kvo {key_path}"));

    let title = unsafe { web_view.title() }
        .map(|s| s.to_string())
        .unwrap_or_default();
    let url = unsafe { web_view.URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let loading = unsafe { web_view.isLoading() };
    let progress = unsafe { web_view.estimatedProgress() }.clamp(0.0, 1.0);
    let can_back = unsafe { web_view.canGoBack() };
    let can_forward = unsafe { web_view.canGoForward() };

    let mut favicon_request: Option<(String, String)> = None;
    let outcome = with_state_mut(|s| {
        let index = find_tab_index(s, web_view)?;
        let active = index == s.active;
        let mut title_updated_url: Option<String> = None;
        let mut navigation_changed = false;
        let mut changed = false;
        let tab = &mut s.tabs[index];
        if tab.error_page {
            return Some((active, false, false));
        }
        if !title.is_empty() && title != "about:blank" && tab.title != title {
            tab.title = title.clone();
            title_updated_url = Some(tab.url.clone());
            changed = true;
        }
        // While a navigation target is pending, WebKit may still report the
        // previous page's URL (including on provisional failure, after the
        // loading flag flips false). Never let that stale URL overwrite the
        // target the user is navigating to.
        let url_is_stale_target = tab.pending_url.is_some();
        if !url_is_stale_target
            && !url.is_empty()
            && url != "about:blank"
            && tab.url != url
        {
            tab.url = url.clone();
            changed = true;
            navigation_changed = true;
        }
        if tab.loading != loading {
            tab.loading = loading;
            changed = true;
        }
        if (tab.progress - progress).abs() > 0.0005 {
            tab.progress = progress;
            changed = true;
        }
        if tab.can_go_back != can_back {
            tab.can_go_back = can_back;
            changed = true;
        }
        if tab.can_go_forward != can_forward {
            tab.can_go_forward = can_forward;
            changed = true;
        }
        let tab_url = tab.url.clone();
        let tab_title = tab.title.clone();
        if title_updated_url.is_some() || navigation_changed {
            if tab_url.starts_with("http://") || tab_url.starts_with("https://") {
                if history::update_title(&mut s.history, &tab_url, &tab_title) {
                    history::save(&s.history);
                }
                if bookmarks::contains(&s.bookmarks, &tab_url)
                    && bookmarks::update_title(&mut s.bookmarks, &tab_url, &tab_title)
                {
                    bookmarks::save(&s.bookmarks);
                    update_start_page_favorites(s);
                }
            }
            save_session_now(s);
        }
        if navigation_changed && !tab_url.is_empty() {
            let host = history::host_of(&tab_url);
            if !host.is_empty() {
                favicon_request = Some((tab_url.clone(), host));
            }
        }
        Some((active, changed, navigation_changed))
    });

    if let Some((true, changed, navigation_changed)) = outcome {
        if changed {
            refresh_chrome(false);
        }
        // A same-document route change (pushState/replaceState) is the only
        // tint trigger reported here; full loads are sampled on finish, and
        // transient URL/progress KVO changes must not capture a half-born page.
        if navigation_changed {
            let active_url = with_state(|s| {
                s.tabs
                    .get(s.active)
                    .map(|tab| tab.url.clone())
                    .unwrap_or_default()
            });
            if !active_url.is_empty() {
                request_page_tint(web_view, &active_url);
            }
        }
    }
    if let Some((page_url, host)) = favicon_request {
        if with_state(|s| s.favicon_cache.peek(&host).is_none()) {
            request_favicon_for_page(web_view, &page_url, &host);
        }
    }
}


// ---------------------------------------------------------------------------
// Adaptive header tint sampling
// ---------------------------------------------------------------------------

/// Sample the active tab's visible page if its current URL has not been
/// sampled yet. Used when switching to a tab that finished loading in the
/// background.
fn request_page_tint_for_active_tab() {
    let info = with_state(|s| {
        let tab = s.tabs.get(s.active)?;
        if tab.error_page || tab.loading || !tab.tint.needs_sample(&tab.url) {
            return None;
        }
        let webview = tab.webview.clone()?;
        Some((webview, tab.url.clone()))
    });
    if let Some((webview, url)) = info {
        request_page_tint(&webview, &url);
    }
}

fn apply_page_tint_result(web_view: &WKWebView, seq: u64, seed: Option<TintSeed>) {
    let updated_active: Option<bool> = with_state_mut(|s| {
        let index = find_tab_index(s, web_view)?;
        let tab = &mut s.tabs[index];
        if tab.error_page {
            return None;
        }
        if !tab.tint.finish(seq, seed) {
            return None;
        }
        util::debug_log(format!(
            "page_tint url={} hue={:?} saturation={:?}",
            tab.url,
            seed.map(|seed| seed.hue),
            seed.map(|seed| seed.saturation),
        ));
        Some(index == s.active)
    });
    if updated_active == Some(true) {
        refresh_chrome(false);
    }
}

/// Fallback when the visible page snapshot has no chromatic pixels: read the
/// site's declared theme color and computed root/body background colors.
fn request_page_tint_from_dom(webview: Retained<RustiWebView>, seq: u64) {
    let webview_for_result = webview.clone();
    let handler: RcBlock<dyn Fn(*mut AnyObject, *mut NSError)> =
        RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
            let raw = if result.is_null() {
                String::new()
            } else {
                unsafe { &*result }
                    .downcast_ref::<NSString>()
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            };
            let seed = pagetint::tint_from_css_list(&raw);
            apply_page_tint_result(&webview_for_result, seq, seed);
        });
    unsafe {
        webview.evaluateJavaScript_completionHandler(
            &nsstr(pagetint::PAGE_COLOR_PROBE_JS),
            Some(&handler),
        );
    }
}

/// Start an async tint sample for the active, loaded tab. The snapshot covers
/// the upper portion of the visible page; when it has no usable color, a
/// short DOM probe runs before settling on the neutral header.
fn request_page_tint(web_view: &WKWebView, url: &str) {
    let request = with_state_mut(|s| {
        let index = find_tab_index(s, web_view)?;
        if index != s.active {
            return None;
        }
        let tab = &mut s.tabs[index];
        if tab.error_page || tab.loading {
            return None;
        }
        let seq = tab.tint.begin(url)?;
        let webview = tab.webview.clone()?;
        Some((webview, seq))
    });
    let Some((webview, seq)) = request else {
        return;
    };

    let bounds = web_view.bounds();
    if bounds.size.width <= 1.0 || bounds.size.height <= 1.0 {
        request_page_tint_from_dom(webview, seq);
        return;
    }

    let mtm = MainThreadMarker::new().expect("main thread");
    let sample_height = (bounds.size.height * 0.58).clamp(1.0, bounds.size.height);
    let sample_y = if web_view.isFlipped() {
        bounds.origin.y
    } else {
        bounds.origin.y + bounds.size.height - sample_height
    };
    let config = unsafe { WKSnapshotConfiguration::new(mtm) };
    unsafe {
        config.setRect(NSRect::new(
            NSPoint::new(bounds.origin.x, sample_y),
            NSSize::new(bounds.size.width, sample_height),
        ));
        let snapshot_width = NSNumber::new_f64(160.0);
        config.setSnapshotWidth(Some(&snapshot_width));
    }
    let handler: RcBlock<dyn Fn(*mut NSImage, *mut NSError)> =
        RcBlock::new(move |image: *mut NSImage, _error: *mut NSError| {
            let seed = if image.is_null() {
                None
            } else {
                unsafe { pagetint::tint_from_nsimage(&*image) }
            };
            if let Some(seed) = seed {
                apply_page_tint_result(&webview, seq, Some(seed));
            } else {
                util::debug_log("page_tint snapshot had no usable color; probing DOM");
                request_page_tint_from_dom(webview.clone(), seq);
            }
        });
    unsafe {
        web_view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &handler);
    }
}


// ---------------------------------------------------------------------------
// Session persistence, settings and external URLs
// ---------------------------------------------------------------------------

fn current_session(s: &AppState) -> Option<Session> {
    let mut tabs: Vec<SessionTab> = Vec::new();
    let mut active: usize = 0;
    for (i, tab) in s.tabs.iter().enumerate() {
        if tab.url.is_empty() || tab.url == "about:blank" {
            continue;
        }
        if i == s.active {
            active = tabs.len();
        }
        tabs.push(SessionTab {
            url: tab.url.clone(),
            title: tab.title.clone(),
            zoom: tab.zoom,
        });
    }
    if tabs.is_empty() {
        None
    } else {
        let last = tabs.len() - 1;
        Some(Session {
            tabs,
            active: active.min(last),
        })
    }
}

fn save_session_now(s: &mut AppState) {
    if !s.settings.restore_session {
        return;
    }
    match current_session(s) {
        Some(sess) => session::save_session(&sess),
        None => session::clear_session(),
    }
}

pub fn has_state() -> bool {
    STATE.with(|cell| cell.borrow().is_some())
}

pub fn settings_snapshot() -> Settings {
    with_state(|s| s.settings.clone())
}

pub fn settings_controller() -> Retained<AppController> {
    with_state(|s| s.controller.clone())
}

fn parse_exception_hosts(raw: &str) -> Vec<String> {
    let mut hosts: Vec<String> = raw
        .lines()
        .map(settings::normalize_host)
        .filter(|h| !h.is_empty())
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

fn open_settings_window() {
    let mtm = MainThreadMarker::new().expect("main thread");
    crate::settings_window::show(mtm);
}

fn set_search_engine(engine: settings::SearchEngine) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        s.settings.search_engine = engine;
        s.settings.save();
        if s.address_focused {
            let live = s
                .address_field
                .currentEditor()
                .map(|editor| editor.string().to_string())
                .unwrap_or_else(|| s.address_field.stringValue().to_string());
            apply_icon(s, icon_name_for_input(&live, engine));
            let items = build_suggestions(s, &live, engine);
            s.suggestions_items = items;
            s.suggestion_index = None;
            let snapshot = s.suggestions_items.clone();
            s.suggestions.set_items(&snapshot);
            lay_out_suggestions(s);
        }
    });
    crate::settings_window::sync(mtm);
}

fn set_appearance(appearance: settings::Appearance) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        s.settings.appearance = appearance;
        s.settings.save();
    });
    apply_appearance(mtm, appearance);
    refresh_chrome(false);
    crate::settings_window::sync(mtm);
}

fn set_tab_layout(new_layout: TabLayout) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        s.settings.tab_layout = new_layout;
        s.settings.save();
        s.last_tab_layout = Some(new_layout);
        s.tab_drag = None;
        layout(s);
    });
    refresh_chrome(false);
    crate::settings_window::sync(mtm);
}

fn set_restore_session(enabled: bool) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        s.settings.restore_session = enabled;
        s.settings.save();
        if enabled {
            save_session_now(s);
        } else {
            session::clear_session();
        }
    });
    crate::settings_window::sync(mtm);
}

fn set_blocker_enabled(enabled: bool) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_state_mut(|s| {
        s.settings.blocker_enabled = enabled;
        s.settings.save();
        s.blocker_reload_pending = Some(BlockerReload::AllLoaded);
        s.last_shield_state = 255;
        sync_blocker_attachments(s);
    });
    run_pending_blocker_reload();
    refresh_chrome(false);
    crate::settings_window::sync(mtm);
}

fn toggle_blocker_for_active_site() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let host: Option<String> = with_state(|s| {
        if !s.settings.blocker_enabled {
            return None;
        }
        let tab = s.tabs.get(s.active)?;
        if !(tab.url.starts_with("http://") || tab.url.starts_with("https://")) {
            return None;
        }
        let host = history::host_of(&tab.url);
        if host.is_empty() { None } else { Some(host) }
    });
    let Some(host) = host else { return };
    let exceptions = with_state_mut(|s| {
        let was = s.settings.is_site_exception(&host);
        s.settings.set_site_exception(&host, !was);
        s.settings.save();
        s.blocker_reload_pending = Some(BlockerReload::Hosts(vec![host.clone()]));
        s.settings.site_exceptions.clone()
    });
    blocker::compile_exceptions(mtm, &exceptions);
    refresh_chrome(false);
    crate::settings_window::sync(mtm);
    let status = if exceptions.iter().any(|h| h == &host) {
        format!("Content blocker paused for {host}")
    } else {
        format!("Content blocker resumed for {host}")
    };
    crate::settings_window::set_status(&status);
}

fn apply_exceptions_from_settings_window() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let raw = crate::settings_window::current_exceptions_text();
    let hosts = parse_exception_hosts(&raw);
    let (old, exceptions, changed) = with_state_mut(|s| {
        let old = s.settings.site_exceptions.clone();
        s.settings.site_exceptions = hosts;
        s.settings.save();
        let exceptions = s.settings.site_exceptions.clone();
        let mut changed: Vec<String> = old
            .iter()
            .filter(|h| !exceptions.contains(h))
            .cloned()
            .collect();
        for host in &exceptions {
            if !old.contains(host) {
                changed.push(host.clone());
            }
        }
        changed.sort();
        changed.dedup();
        s.blocker_reload_pending = Some(BlockerReload::Hosts(changed.clone()));
        s.last_shield_state = 255;
        (old, exceptions, changed)
    });
    let _ = old;
    blocker::compile_exceptions(mtm, &exceptions);
    refresh_chrome(false);
    crate::settings_window::force_sync(mtm);
    if changed.is_empty() {
        crate::settings_window::set_status("Exceptions saved");
    } else {
        crate::settings_window::set_status("Exceptions saved — affected pages reloaded");
    }
}

fn open_url_in_active_or_new(url: String) {
    let has_blank = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| t.webview.is_none() && t.url.is_empty())
            .unwrap_or(true)
    });
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    if !has_blank {
        new_tab(false);
    }
    navigate_active(url);
    focus_active_webview();
}

pub fn open_favorite(index: usize) {
    let url = with_state(|s| s.bookmarks.get(index).map(|b| b.url.clone()));
    if let Some(url) = url {
        open_url_in_active_or_new(url);
    }
}

fn toggle_bookmark_active() {
    let url = with_state(|s| s.tabs.get(s.active).map(|t| (t.url.clone(), t.display_title())));
    let Some((url, title)) = url else { return };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    let added = with_state_mut(|s| {
        let added = bookmarks::toggle(&mut s.bookmarks, &url, &title);
        bookmarks::save(&s.bookmarks);
        update_start_page_favorites(s);
        added
    });
    refresh_chrome(false);
    prefetch_favorite_favicons();
    let _ = added;
}

pub fn history_menu_entries() -> Vec<(String, String)> {
    with_state(|s| {
        s.history
            .iter()
            .take(25)
            .map(|entry| {
                let title = if entry.title.trim().is_empty() {
                    address::pretty_url(&entry.url)
                } else {
                    entry.title.clone()
                };
                (title, entry.url.clone())
            })
            .collect()
    })
}

pub fn bookmarks_menu_entries() -> Vec<(String, String)> {
    with_state(|s| {
        s.bookmarks
            .iter()
            .take(50)
            .map(|b| {
                let title = if b.title.trim().is_empty() {
                    address::pretty_url(&b.url)
                } else {
                    b.title.clone()
                };
                (title, b.url.clone())
            })
            .collect()
    })
}

fn bf_item_title(item: &WKBackForwardListItem) -> String {
    let title = unsafe { item.title() }
        .map(|s| s.to_string())
        .unwrap_or_default();
    if !title.trim().is_empty() {
        return title;
    }
    let url = unsafe { item.URL() }
        .absoluteString()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let pretty = address::pretty_url(&url);
    if pretty.is_empty() {
        "Untitled".to_string()
    } else {
        pretty
    }
}

pub fn forward_menu_entries() -> Vec<(String, isize)> {
    with_state(|s| {
        let Some(wv) = s.tabs.get(s.active).and_then(|t| t.webview.as_ref()) else {
            return Vec::new();
        };
        let list = unsafe { wv.backForwardList() };
        let forward = unsafe { list.forwardList() };
        let count = forward.count();
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            if let Some(item) = forward.iter().nth(i) {
                out.push((bf_item_title(&item), (i + 1) as isize));
            }
        }
        out
    })
}

pub fn back_menu_entries() -> Vec<(String, isize)> {
    with_state(|s| {
        let Some(wv) = s.tabs.get(s.active).and_then(|t| t.webview.as_ref()) else {
            return Vec::new();
        };
        let list = unsafe { wv.backForwardList() };
        let back = unsafe { list.backList() };
        let count = back.count();
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let idx = count - 1 - i;
            if let Some(item) = back.iter().nth(idx) {
                out.push((bf_item_title(&item), -((i + 1) as isize)));
            }
        }
        out
    })
}

fn open_back_forward_step(step: isize) {
    if step == 0 {
        return;
    }
    let target: Option<Retained<WKBackForwardListItem>> = with_state(|s| {
        let wv = s.tabs.get(s.active)?.webview.as_ref()?;
        let list = unsafe { wv.backForwardList() };
        if step > 0 {
            let forward = unsafe { list.forwardList() };
            let idx = (step - 1) as usize;
            if idx >= forward.count() {
                return None;
            }
            let item = forward.iter().nth(idx)?;
            Some(item)
        } else {
            let back = unsafe { list.backList() };
            let count = back.count();
            let steps = (-step) as usize;
            if steps > count {
                return None;
            }
            let item = back.iter().nth(count - steps)?;
            Some(item)
        }
    });
    let Some(target) = target else { return };
    let webview = with_state(|s| s.tabs.get(s.active).and_then(|t| t.webview.clone()));
    let Some(webview) = webview else { return };
    with_state_mut(|s| {
        if let Some(tab) = s.tabs.get_mut(s.active) {
            tab.error_page = false;
            tab.loading = true;
            tab.progress = 0.08;
            tab.pending_url = None;
        }
    });
    unsafe {
        let _ = webview.goToBackForwardListItem(&target);
    }
    refresh_chrome(false);
}

fn open_represented_url(sender: Option<&AnyObject>, new_tab_flag: bool) {
    let url = sender
        .and_then(|obj| obj.downcast_ref::<NSMenuItem>())
        .and_then(|item| item.representedObject())
        .and_then(|obj| obj.downcast_ref::<NSString>().map(|s| s.to_string()));
    let Some(url) = url else { return };
    if new_tab_flag {
        new_tab(false);
        navigate_active(url);
        focus_active_webview();
    } else {
        open_url_in_active_or_new(url);
    }
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

fn sync_downloads_list(s: &mut AppState) {
    let displayed: Vec<DownloadItem> = s.downloads.iter().rev().take(8).cloned().collect();
    s.downloads_list.set_items(&displayed);
    let size = DownloadsListView::preferred_size(s.downloads.len());
    s.downloads_list
        .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
    if let Some(popover) = &s.downloads_popover {
        popover.setContentSize(size);
    }
}

fn show_downloads_popover(s: &mut AppState) {
    sync_downloads_list(s);
    if let Some(popover) = &s.downloads_popover {
        popover.showRelativeToRect_ofView_preferredEdge(
            s.downloads_btn.bounds(),
            &s.downloads_btn,
            NSRectEdge::MinY,
        );
    }
}

fn toggle_downloads_popover() {
    with_state_mut(|s| {
        let Some(popover) = s.downloads_popover.clone() else {
            return;
        };
        if popover.isShown() {
            popover.close();
        } else {
            show_downloads_popover(s);
        }
    });
}

fn find_download_index(s: &AppState, download: &WKDownload) -> Option<usize> {
    let target = download as *const WKDownload;
    s.downloads.iter().position(|item| {
        item.download
            .as_ref()
            .map(|d| &**d as *const WKDownload == target)
            .unwrap_or(false)
    })
}

pub fn on_download_started(download: &WKDownload) {
    let host = unsafe { download.originalRequest() }
        .and_then(|req| req.URL())
        .and_then(|url| url.host())
        .map(|h| h.to_string())
        .unwrap_or_default();
    let retained = unsafe { Retained::retain(download as *const WKDownload as *mut WKDownload) };
    let Some(retained) = retained else { return };
    with_state_mut(|s| {
        unsafe {
            download.setDelegate(Some(ProtocolObject::from_ref(&*s.download_delegate)));
        }
        s.downloads.push(DownloadItem {
            filename: "Download".to_string(),
            host,
            state: DownloadState::InProgress,
            path: None,
            download: Some(retained),
        });
        sync_downloads_list(s);
        let should_show = s
            .downloads_popover
            .as_ref()
            .map(|p| !p.isShown())
            .unwrap_or(false);
        if should_show {
            show_downloads_popover(s);
        }
    });
}

pub fn on_download_destination(download: &WKDownload, path: &str, name: &str) {
    with_state_mut(|s| {
        let Some(index) = find_download_index(s, download) else { return };
        if let Some(item) = s.downloads.get_mut(index) {
            item.filename = name.to_string();
            item.path = Some(path.to_string());
        }
        sync_downloads_list(s);
    });
}

pub fn on_download_finished(download: &WKDownload) {
    with_state_mut(|s| {
        let Some(index) = find_download_index(s, download) else { return };
        if let Some(item) = s.downloads.get_mut(index) {
            item.state = DownloadState::Finished;
            item.download = None;
        }
        sync_downloads_list(s);
    });
}

pub fn on_download_failed(download: &WKDownload, reason: &str) {
    let partial_path = with_state_mut(|s| {
        let Some(index) = find_download_index(s, download) else { return None };
        let mut partial = None;
        if let Some(item) = s.downloads.get_mut(index) {
            if matches!(item.state, DownloadState::InProgress) {
                partial = item.path.clone();
            }
            item.state = DownloadState::Failed(reason.to_string());
            item.download = None;
        }
        sync_downloads_list(s);
        partial
    });
    // WebKit can leave a partially written file behind after a failed
    // download; remove the stub so ~/Downloads stays clean.
    if let Some(path) = partial_path {
        let _ = std::fs::remove_file(path);
    }
}

pub fn download_action(index: usize) {
    let actual = with_state(|s| {
        if index >= s.downloads.len() {
            None
        } else {
            Some(s.downloads.len() - 1 - index)
        }
    });
    let Some(actual) = actual else { return };
    let mut cancel_handle: Option<Retained<WKDownload>> = None;
    let mut cancel_path: Option<String> = None;
    let mut reveal_path: Option<String> = None;
    let mut close_popover = false;
    with_state_mut(|s| {
        let Some(item) = s.downloads.get_mut(actual) else { return };
        match item.state.clone() {
            DownloadState::InProgress => {
                item.state = DownloadState::Failed("Cancelled".to_string());
                cancel_handle = item.download.take();
                cancel_path = item.path.clone();
            }
            DownloadState::Finished => {
                reveal_path = item.path.clone();
                close_popover = true;
            }
            DownloadState::Failed(_) => {
                s.downloads.remove(actual);
            }
        }
        sync_downloads_list(s);
    });
    if let Some(download) = cancel_handle {
        unsafe {
            download.cancel(None);
        }
    }
    if let Some(path) = cancel_path {
        // WKDownloadCancel does not delete the partial file itself.
        let _ = std::fs::remove_file(path);
    }
    if let Some(path) = reveal_path {
        let url = NSURL::fileURLWithPath(&nsstr(&path));
        let urls = NSArray::from_retained_slice(&[url]);
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
        if close_popover {
            with_state(|s| {
                if let Some(popover) = &s.downloads_popover {
                    popover.close();
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Favicons and start-page favorites
// ---------------------------------------------------------------------------

fn update_start_page_favorites(s: &mut AppState) {
    let favicons: Vec<Option<Retained<NSImage>>> = s
        .bookmarks
        .iter()
        .take(8)
        .map(|b| {
            let host = history::host_of(&b.url);
            if host.is_empty() {
                None
            } else {
                s.favicon_cache.peek(&host)
            }
        })
        .collect();
    s.start_page.set_favorites(&s.bookmarks, &favicons);
}

fn rebuild_overview_cards(s: &mut AppState) {
    let cards: Vec<OverviewCard> = s
        .tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            let host = history::host_of(&tab.url);
            OverviewCard {
                tab_index: i,
                title: tab.display_title(),
                url: tab.url.clone(),
                favicon: if host.is_empty() {
                    None
                } else {
                    s.favicon_cache.peek(&host)
                },
                active: i == s.active,
            }
        })
        .collect();
    let query = s.overview_query.clone();
    s.overview.set_cards(&cards, &query);
}

fn update_favicons(s: &mut AppState) {
    apply_favicons_inner(s);
    update_start_page_favorites(s);
    if s.overview_visible {
        rebuild_overview_cards(s);
    }
}

struct PendingPageFavicon {
    page_url: String,
    webview: Retained<RustiWebView>,
}

#[derive(Clone, Copy)]
enum FaviconFetchKind {
    /// Discovery triggered by loading a page, which has inspected its icon link.
    Page,
    /// Background fetch for a start-page favorite before the site is visited.
    Prefetch,
}

const PREFETCH_HTML_LIMIT: usize = 512 * 1024;
const PREFETCH_ICON_CANDIDATE_LIMIT: usize = 4;

fn record_favicon_image(host: &str, image: Retained<NSImage>) {
    with_state_mut(|s| {
        s.favicon_cache.insert(host, image);
        s.favicon_inflight.remove(host);
        s.favicon_attempted.remove(host);
        s.favicon_prefetch_attempted.remove(host);
        s.favicon_pending_page.remove(host);
        update_favicons(s);
    });
    refresh_chrome(false);
}

fn finish_favicon_failure(
    host: &str,
    fallback_url: &str,
    failed_url: &str,
    tried_fallback: bool,
    kind: FaviconFetchKind,
) {
    if !tried_fallback && !fallback_url.is_empty() && failed_url != fallback_url {
        fetch_favicon_url(host, fallback_url, true, fallback_url, kind);
        return;
    }
    finish_favicon_without_icon(host, kind);
}

fn finish_favicon_without_icon(host: &str, kind: FaviconFetchKind) {
    let pending = with_state_mut(|s| {
        s.favicon_inflight.remove(host);
        let pending = s.favicon_pending_page.remove(host);
        if s.favicon_cache.peek(host).is_none()
            && matches!(kind, FaviconFetchKind::Page)
            && pending.is_none()
        {
            // A failed prefetch stays eligible for page-based discovery when
            // the user eventually opens the site.
            s.favicon_attempted.insert(host.to_string());
        }
        pending
    });
    if let Some(pending) = pending {
        // A real page loaded while a prefetch was running; now that the fetch
        // lock is clear, let the page's own DOM discovery run.
        request_favicon_for_page(&pending.webview, &pending.page_url, host);
    }
}

/// Download and decode a single image URL on a background session task, then
/// deliver the result on the main queue.
fn fetch_favicon_image(url_string: &str, completion: Rc<dyn Fn(Option<Retained<NSImage>>)>) {
    let Some(url) = NSURL::URLWithString(&nsstr(url_string)) else {
        completion(None);
        return;
    };
    let request = NSURLRequest::requestWithURL_cachePolicy_timeoutInterval(
        &url,
        NSURLRequestCachePolicy::UseProtocolCachePolicy,
        10.0,
    );
    let handler: RcBlock<dyn Fn(*mut NSData, *mut NSURLResponse, *mut NSError)> =
        RcBlock::new(move |data: *mut NSData, _response: *mut NSURLResponse, error: *mut NSError| {
            let bytes: Option<Vec<u8>> = if error.is_null() && !data.is_null() {
                let data = unsafe { &*data };
                let len = data.length();
                if len > 0 && len < 4_000_000 {
                    Some(data.to_vec())
                } else {
                    None
                }
            } else {
                None
            };
            let completion = Rc::clone(&completion);
            let main_block: RcBlock<dyn Fn()> = RcBlock::new(move || {
                let image = bytes.as_ref().and_then(|bytes| {
                    let data = NSData::with_bytes(bytes);
                    NSImage::initWithData(NSImage::alloc(), &data)
                });
                completion(image);
            });
            unsafe {
                NSOperationQueue::mainQueue().addOperationWithBlock(&main_block);
            }
        });
    unsafe {
        let task = NSURLSession::sharedSession().dataTaskWithRequest_completionHandler(&request, &handler);
        task.resume();
    }
}

/// Fetch an HTML document for background icon discovery. The body is capped
/// to the head-sized prefix needed for `<link>` tags.
fn fetch_html_document(url_string: &str, completion: Rc<dyn Fn(Option<(String, String)>)>) {
    let Some(url) = NSURL::URLWithString(&nsstr(url_string)) else {
        completion(None);
        return;
    };
    let request = NSURLRequest::requestWithURL_cachePolicy_timeoutInterval(
        &url,
        NSURLRequestCachePolicy::UseProtocolCachePolicy,
        8.0,
    );
    let requested_url = url_string.to_string();
    let handler: RcBlock<dyn Fn(*mut NSData, *mut NSURLResponse, *mut NSError)> =
        RcBlock::new(move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
            let mut html: Option<String> = None;
            if error.is_null() && !data.is_null() {
                let data = unsafe { &*data };
                let len = data.length();
                if len > 0 && len <= 2_000_000 {
                    let bytes = data.to_vec();
                    let prefix = &bytes[..bytes.len().min(PREFETCH_HTML_LIMIT)];
                    html = Some(String::from_utf8_lossy(prefix).into_owned());
                }
            }
            let mut base_url = requested_url.clone();
            if !response.is_null() {
                if let Some(final_url) = unsafe { &*response }.URL() {
                    if let Some(final_string) = final_url.absoluteString() {
                        base_url = final_string.to_string();
                    }
                }
            }
            let completion = Rc::clone(&completion);
            let main_block: RcBlock<dyn Fn()> = RcBlock::new(move || {
                let result = html.as_ref().map(|html| (html.clone(), base_url.clone()));
                completion(result);
            });
            unsafe {
                NSOperationQueue::mainQueue().addOperationWithBlock(&main_block);
            }
        });
    unsafe {
        let task = NSURLSession::sharedSession().dataTaskWithRequest_completionHandler(&request, &handler);
        task.resume();
    }
}

fn fetch_favicon_url(
    host: &str,
    url_string: &str,
    tried_fallback: bool,
    fallback_url: &str,
    kind: FaviconFetchKind,
) {
    let host_owned = host.to_string();
    let url_owned = url_string.to_string();
    let fallback_owned = fallback_url.to_string();
    fetch_favicon_image(
        url_string,
        Rc::new(move |image| {
            if let Some(image) = image {
                record_favicon_image(&host_owned, image);
                return;
            }
            finish_favicon_failure(
                &host_owned,
                &fallback_owned,
                &url_owned,
                tried_fallback,
                kind,
            );
        }),
    );
}

fn request_favicon_for_page(web_view: &WKWebView, page_url: &str, host: &str) {
    if host.is_empty() {
        return;
    }
    enum PageAction {
        Fetch,
        Wait,
        Skip,
    }
    let action = with_state(|s| {
        if s.favicon_cache.peek(host).is_some() || s.favicon_attempted.contains(host) {
            PageAction::Skip
        } else if s.favicon_inflight.contains(host) {
            PageAction::Wait
        } else {
            PageAction::Fetch
        }
    });
    match action {
        PageAction::Skip => return,
        PageAction::Wait => {
            // A start-page prefetch or an earlier navigation currently owns
            // the host's fetch lock. Remember this real page load so its DOM
            // icon lookup is not dropped if the other fetch finds nothing.
            let pending_webview = with_state(|s| {
                find_tab_index(s, web_view).and_then(|index| s.tabs[index].webview.clone())
            });
            if let Some(webview) = pending_webview {
                with_state_mut(|s| {
                    s.favicon_pending_page.insert(
                        host.to_string(),
                        PendingPageFavicon {
                            page_url: page_url.to_string(),
                            webview,
                        },
                    );
                });
            }
            return;
        }
        PageAction::Fetch => {}
    }
    with_state_mut(|s| {
        s.favicon_inflight.insert(host.to_string());
    });
    let host_owned = host.to_string();
    let page_owned = page_url.to_string();
    let handler: RcBlock<dyn Fn(*mut AnyObject, *mut NSError)> =
        RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
            let href = if result.is_null() {
                String::new()
            } else {
                unsafe { &*result }
                    .downcast_ref::<NSString>()
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            };
            let fallback = favicon::site_icon_url(&page_owned)
                .unwrap_or_else(|| favicon::fallback_icon_url(&host_owned));
            let resolved = favicon::resolve_icon_url(&page_owned, &href).unwrap_or_else(|| fallback.clone());
            fetch_favicon_url(
                &host_owned,
                &resolved,
                false,
                &fallback,
                FaviconFetchKind::Page,
            );
        });
    let js = "(()=>{const l=document.querySelector('link[rel~=\"icon\" i],link[rel=\"apple-touch-icon\" i],link[rel=\"apple-touch-icon-precomposed\" i]');return l&&l.href?l.href:'';})()";
    unsafe {
        web_view.evaluateJavaScript_completionHandler(&nsstr(js), Some(&handler));
    }
}

fn try_prefetch_icon_candidates(host: String, candidates: Rc<Vec<String>>, index: usize) {
    let Some(icon_url) = candidates.get(index).cloned() else {
        finish_favicon_without_icon(&host, FaviconFetchKind::Prefetch);
        return;
    };
    let host_for_done = host.clone();
    let candidates_for_done = Rc::clone(&candidates);
    fetch_favicon_image(
        &icon_url,
        Rc::new(move |image| {
            if let Some(image) = image {
                record_favicon_image(&host_for_done, image);
            } else {
                try_prefetch_icon_candidates(host_for_done.clone(), Rc::clone(&candidates_for_done), index + 1);
            }
        }),
    );
}

fn discover_favicon_for_bookmark(host: String, page_url: String) {
    let Some(root_url) = favicon::site_root_url(&page_url) else {
        finish_favicon_without_icon(&host, FaviconFetchKind::Prefetch);
        return;
    };
    let host_for_done = host.clone();
    fetch_html_document(
        &root_url,
        Rc::new(move |document| {
            let Some((html, base_url)) = document else {
                finish_favicon_without_icon(&host_for_done, FaviconFetchKind::Prefetch);
                return;
            };
            let mut candidates = favicon::parse_icon_links(&html, &base_url);
            candidates.truncate(PREFETCH_ICON_CANDIDATE_LIMIT);
            if candidates.is_empty() {
                finish_favicon_without_icon(&host_for_done, FaviconFetchKind::Prefetch);
                return;
            }
            try_prefetch_icon_candidates(host_for_done.clone(), Rc::new(candidates), 0);
        }),
    );
}

/// Fetch a bookmark's favicon in the background so favorites render with real
/// icons on the start page before any site is opened. Tries the conventional
/// origin `/favicon.ico` first, then inspects the site's HTML for declared
/// `<link rel="icon">` assets when the default is missing.
fn request_favicon_for_bookmark(page_url: &str) {
    if !(page_url.starts_with("http://") || page_url.starts_with("https://")) {
        return;
    }
    let host = history::host_of(page_url);
    if host.is_empty() {
        return;
    }
    let should_request = with_state(|s| {
        s.favicon_cache.peek(&host).is_none()
            && !s.favicon_inflight.contains(&host)
            && !s.favicon_attempted.contains(&host)
            && !s.favicon_prefetch_attempted.contains(&host)
    });
    if !should_request {
        return;
    }
    with_state_mut(|s| {
        s.favicon_inflight.insert(host.clone());
        s.favicon_prefetch_attempted.insert(host.clone());
    });
    let fallback = favicon::fallback_icon_url(&host);
    let icon_url = favicon::site_icon_url(page_url).unwrap_or_else(|| fallback.clone());
    let host_for_ico = host.clone();
    let page_for_ico = page_url.to_string();
    fetch_favicon_image(
        &icon_url,
        Rc::new(move |image| {
            if let Some(image) = image {
                record_favicon_image(&host_for_ico, image);
            } else {
                discover_favicon_for_bookmark(host_for_ico.clone(), page_for_ico.clone());
            }
        }),
    );
}

fn prefetch_favorite_favicons() {
    let urls: Vec<String> = with_state(|s| {
        s.bookmarks
            .iter()
            .take(8)
            .map(|b| b.url.clone())
            .collect()
    });
    for url in urls {
        request_favicon_for_bookmark(&url);
    }
}

// ---------------------------------------------------------------------------
// Find bar, tab overview, printing, retry and swipe navigation
// ---------------------------------------------------------------------------

fn live_search_text(field: &NSSearchField) -> String {
    if let Some(editor) = field.currentEditor() {
        editor.string().to_string()
    } else {
        field.stringValue().to_string()
    }
}

fn show_find_bar() {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| s.overview_visible) {
        hide_overview();
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let (window, field) = with_state_mut(|s| {
        s.find_visible = true;
        s.find_bar.setHidden(false);
        layout(s);
        (s.window.clone(), s.find_field.clone())
    });
    // Focus outside the state borrow: makeFirstResponder synchronously sends
    // text-editing delegate notifications whose target checks read AppState.
    window.makeFirstResponder(Some(&field));
    if let Some(editor) = field.currentEditor() {
        editor.setSelectedRange(NSRange::new(0, editor.string().length()));
    }
    let has_text = with_state(|s| !live_search_text(&s.find_field).trim().is_empty());
    if has_text {
        find_step(false);
    }
    let _ = mtm;
}

fn on_find_text_changed() {
    let text = with_state(|s| live_search_text(&s.find_field));
    with_state_mut(|s| {
        s.find_text = text.clone();
        if text.trim().is_empty() {
            s.find_label.setStringValue(ns_string!(""));
        }
    });
    if !text.trim().is_empty() {
        find_step(false);
    }
}

fn find_step(previous: bool) {
    let visible = with_state(|s| s.find_visible);
    if !visible {
        show_find_bar();
    }
    let (text, webview) = with_state(|s| {
        let field_text = live_search_text(&s.find_field);
        let text = if field_text.trim().is_empty() {
            s.find_text.clone()
        } else {
            field_text
        };
        let webview = s.tabs.get(s.active).and_then(|t| t.webview.clone());
        (text, webview)
    });
    if text.trim().is_empty() {
        return;
    }
    with_state_mut(|s| {
        s.find_text = text.clone();
    });
    let Some(webview) = webview else {
        with_state_mut(|s| s.find_label.setStringValue(&nsstr("Not found")));
        return;
    };
    let mtm = MainThreadMarker::new().expect("main thread");
    let config = unsafe { WKFindConfiguration::new(mtm) };
    unsafe {
        config.setBackwards(previous);
        config.setWraps(true);
    }
    let handler: RcBlock<dyn Fn(NonNull<WKFindResult>)> =
        RcBlock::new(move |result: NonNull<WKFindResult>| {
            let found = unsafe { result.as_ref().matchFound() };
            let update: RcBlock<dyn Fn()> = RcBlock::new(move || {
                with_state_mut(|s| {
                    if s.find_visible {
                        s.find_label
                            .setStringValue(&nsstr(if found { "Found" } else { "Not found" }));
                    }
                });
            });
            unsafe {
                NSOperationQueue::mainQueue().addOperationWithBlock(&update);
            }
        });
    let ns_text = nsstr(&text);
    unsafe {
        webview.findString_withConfiguration_completionHandler(
            &ns_text,
            Some(&config),
            &handler,
        );
    }
}

fn close_find_bar() {
    let was_visible = with_state(|s| s.find_visible);
    if !was_visible {
        return;
    }
    // Hide the view outside the state borrow: hiding an ancestor of the
    // first-responder search field synchronously sends text-editing delegate
    // callbacks that read AppState.
    let find_bar = with_state(|s| s.find_bar.clone());
    find_bar.setHidden(true);
    with_state_mut(|s| {
        s.find_visible = false;
        s.find_label.setStringValue(ns_string!(""));
    });
    focus_active_webview();
}

fn toggle_overview() {
    if with_state(|s| s.overview_visible) {
        hide_overview();
        return;
    }
    if with_state(|s| s.find_visible) {
        // Dismiss the find bar (and end its field editing) before the
        // overview's state mutation, since view hiding sends delegate
        // callbacks synchronously.
        close_find_bar();
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let overview = with_state_mut(|s| {
        s.overview_visible = true;
        s.overview_query.clear();
        s.overview.clear_search();
        s.overview.setHidden(false);
        rebuild_overview_cards(s);
        layout(s);
        s.overview.clone()
    });
    // Focus after releasing the state borrow (see show_find_bar).
    overview.layout_search_focus();
}

fn hide_overview() {
    let was_visible = with_state(|s| s.overview_visible);
    if !was_visible {
        return;
    }
    // Same ordering rule as `close_find_bar`: hide first (which resigns the
    // focused search field), then update state without re-entrant borrows.
    let overview = with_state(|s| s.overview.clone());
    overview.setHidden(true);
    overview.clear_search();
    with_state_mut(|s| {
        s.overview_visible = false;
        s.overview_query.clear();
    });
    focus_active_webview();
}

fn update_overview_query() {
    let query = with_state(|s| live_search_text(&s.overview.search_field()));
    with_state_mut(|s| {
        s.overview_query = query.clone();
        s.overview.apply_filter(&query);
    });
}

pub fn activate_overview_tab(index: usize) {
    hide_overview();
    activate_tab(index, true);
}

fn activate_first_overview_result() {
    let pick = with_state(|s| {
        let pairs: Vec<(String, String)> = s
            .tabs
            .iter()
            .map(|t| (t.display_title(), t.url.clone()))
            .collect();
        session::filter_tabs(&pairs, &s.overview_query).first().copied()
    });
    if let Some(index) = pick {
        activate_overview_tab(index);
    }
}

fn print_active_page() {
    let webview = with_state(|s| s.tabs.get(s.active).and_then(|t| t.webview.clone()));
    let Some(webview) = webview else { return };
    unsafe {
        let info = NSPrintInfo::sharedPrintInfo();
        let operation = webview.printOperationWithPrintInfo(&info);
        operation.setShowsPrintPanel(true);
        operation.setShowsProgressPanel(true);
        let _ = operation.runOperation();
    }
}

pub fn on_retry_link(web_view: &WKWebView, raw: &str) {
    let Some(target) = pages::decode_retry_target(raw) else { return };
    let info = with_state(|s| find_tab_index(s, web_view).map(|index| (index, s.active)));
    let Some((index, active)) = info else { return };
    if index == active {
        with_state_mut(|s| {
            if let Some(tab) = s.tabs.get_mut(index) {
                tab.error_page = false;
                tab.loading = true;
                tab.progress = 0.08;
                tab.title.clear();
                tab.url = target.clone();
                tab.pending_url = Some(target.clone());
            }
        });
        navigate_active(target);
        return;
    }
    let webview = with_state(|s| s.tabs.get(index).and_then(|t| t.webview.clone()));
    let Some(webview) = webview else { return };
    with_state_mut(|s| {
        if let Some(tab) = s.tabs.get_mut(index) {
            tab.error_page = false;
            tab.loading = true;
            tab.progress = 0.08;
            tab.title.clear();
            tab.url = target.clone();
            tab.pending_url = Some(target.clone());
        }
    });
    if let Some(url) = NSURL::URLWithString(&nsstr(&target)) {
        let request = NSURLRequest::requestWithURL(&url);
        unsafe {
            let _ = webview.loadRequest(&request);
        }
    }
}

pub fn swipe_navigate(web_view: &RustiWebView, forward: bool) {
    let active = with_state(|s| {
        find_tab_index(s, web_view).map(|index| index == s.active).unwrap_or(false)
    });
    if !active {
        return;
    }
    if forward {
        go_forward();
    } else {
        go_back();
    }
}

fn make_default_browser() {
    let bundle_url = NSBundle::mainBundle().bundleURL();
    let workspace = NSWorkspace::sharedWorkspace();
    for scheme in ["http", "https"] {
        let handler: RcBlock<dyn Fn(*mut objc2_foundation::NSError)> =
            RcBlock::new(move |error: *mut objc2_foundation::NSError| {
                if error.is_null() {
                    crate::settings_window::set_general_status(
                        "Flint is now the default browser",
                    );
                } else {
                    let message = unsafe { &*error }.localizedDescription().to_string();
                    crate::settings_window::set_general_status(&format!(
                        "Could not set default browser: {message}"
                    ));
                }
            });
        workspace.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
            &bundle_url,
            &nsstr(scheme),
            Some(&handler),
        );
    }
}

// ---------------------------------------------------------------------------
// External URLs (application:openURLs:)
// ---------------------------------------------------------------------------

fn open_external_url(url: String) {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        return;
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let reuse = with_state(|s| {
        s.tabs
            .get(s.active)
            .map(|t| t.url.is_empty() && t.webview.is_none())
            .unwrap_or(false)
    });
    if !reuse {
        with_state_mut(|s| {
            s.tabs.push(Tab::blank());
            s.active = s.tabs.len() - 1;
            after_tabs_changed(s, mtm);
            save_session_now(s);
        });
    }
    navigate_active(url);
    focus_active_webview();
}

pub fn flush_pending_urls() {
    let pending: Vec<String> = PENDING_URLS.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    for url in pending {
        open_external_url(url);
    }
}

fn handle_open_urls(urls: &NSArray<NSURL>) {
    let mut accepted: Vec<String> = Vec::new();
    for url in urls.iter() {
        if let Some(raw) = url.absoluteString() {
            let raw = raw.to_string();
            let lower = raw.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://") {
                accepted.push(raw);
            }
        }
    }
    if accepted.is_empty() {
        return;
    }
    let ready = STATE.with(|cell| cell.borrow().is_some());
    if !ready {
        PENDING_URLS.with(|queue| queue.borrow_mut().extend(accepted));
        return;
    }
    for url in accepted {
        open_external_url(url);
    }
}

fn reopen_closed_tab() {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        return;
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let closed = with_state_mut(|s| s.closed_tabs.pop());
    if let Some(closed) = closed {
        with_state_mut(|s| {
            let mut tab = Tab::blank();
            tab.url = closed.url.clone();
            tab.title = closed.title.clone();
            tab.zoom = closed.zoom;
            tab.loading = true;
            tab.progress = 0.08;
            tab.pending_url = Some(closed.url.clone());
            let insert_at = closed.index.min(s.tabs.len());
            s.tabs.insert(insert_at, tab);
            s.active = insert_at;
            after_tabs_changed(s, mtm);
            save_session_now(s);
        });
        navigate_active(closed.url);
        focus_active_webview();
        return;
    }
    let session_to_restore = with_state_mut(|s| s.last_session.take());
    let Some(sess) = session_to_restore else { return };
    if sess.tabs.is_empty() {
        return;
    }
    let observer = with_state(|s| s.web_observer.clone());
    let mut deferred_drop: Vec<Tab> = Vec::new();
    let active_url = with_state_mut(|s| {
        let new_tabs: Vec<Tab> = sess.tabs.iter().map(Tab::from_session).collect();
        let mut old_tabs = std::mem::replace(&mut s.tabs, new_tabs);
        for old in old_tabs.iter_mut() {
            if let Some(wv) = old.webview.take() {
                observer.detach(&wv);
                unsafe {
                    wv.setNavigationDelegate(None);
                    wv.setUIDelegate(None);
                    wv.stopLoading();
                }
                wv.removeFromSuperview();
            }
        }
        deferred_drop = old_tabs;
        s.active = sess.active.min(s.tabs.len().saturating_sub(1));
        after_tabs_changed(s, mtm);
        let active = s.active;
        if let Some(tab) = s.tabs.get_mut(active) {
            tab.deferred = false;
        }
        s.tabs.get(active).map(|t| t.url.clone()).unwrap_or_default()
    });
    drop(deferred_drop);
    if !active_url.is_empty() {
        navigate_active(active_url);
    } else {
        refresh_chrome(true);
    }
    with_state_mut(|s| save_session_now(s));
    focus_active_webview();
}

// ---------------------------------------------------------------------------
// History / site-data clearing and confirmation alerts
// ---------------------------------------------------------------------------

fn confirm_clear(title: &str, body: &str, confirm_label: &str) -> bool {
    let mtm = MainThreadMarker::new().expect("main thread");
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&nsstr(title));
    alert.setInformativeText(&nsstr(body));
    alert.addButtonWithTitle(&nsstr(confirm_label));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    alert.runModal() == NSAlertFirstButtonReturn
}

fn confirm_clear_history() {
    let confirmed = confirm_clear(
        "Clear History?",
        "This removes all browsing history. Your bookmarks and open tabs are kept.",
        "Clear History",
    );
    if !confirmed {
        return;
    }
    with_state_mut(|s| {
        s.history.clear();
        history::save(&s.history);
        clear_suggestions(s);
    });
    crate::settings_window::set_data_status("History cleared");
}

fn reload_after_site_data_clear(message: &str) {
    let webviews: Vec<Retained<RustiWebView>> = with_state_mut(|s| {
        let mut out = Vec::new();
        for tab in s.tabs.iter_mut() {
            if tab.error_page {
                continue;
            }
            if !(tab.url.starts_with("http://") || tab.url.starts_with("https://")) {
                continue;
            }
            let Some(wv) = tab.webview.as_ref() else { continue };
            tab.loading = true;
            tab.progress = 0.08;
            out.push(wv.clone());
        }
        out
    });
    for wv in webviews {
        let _ = unsafe { wv.reload() };
    }
    refresh_chrome(false);
    crate::settings_window::set_data_status(message);
}

fn clear_site_data(message: &'static str) {
    let mtm = MainThreadMarker::new().expect("main thread");
    unsafe {
        let store = WKWebsiteDataStore::defaultDataStore(mtm);
        let types = WKWebsiteDataStore::allWebsiteDataTypes(mtm);
        let handler: RcBlock<dyn Fn()> = RcBlock::new(move || {
            let update: RcBlock<dyn Fn()> = RcBlock::new(move || {
                reload_after_site_data_clear(message);
            });
            NSOperationQueue::mainQueue().addOperationWithBlock(&update);
        });
        store.removeDataOfTypes_modifiedSince_completionHandler(&types, &NSDate::distantPast(), &handler);
    }
}

fn confirm_clear_cookies() {
    let confirmed = confirm_clear(
        "Clear Cookies & Site Data?",
        "This signs you out of websites and removes their local storage. Open pages will reload.",
        "Clear Cookies & Site Data",
    );
    if !confirmed {
        return;
    }
    clear_site_data("Cookies & site data cleared");
}

fn confirm_clear_all() {
    let confirmed = confirm_clear(
        "Clear All Browsing Data?",
        "This clears history, cookies, site data, favicons, and the saved session. Bookmarks are kept.",
        "Clear All",
    );
    if !confirmed {
        return;
    }
    with_state_mut(|s| {
        s.history.clear();
        history::save(&s.history);
        s.closed_tabs = ClosedStack::default();
        s.last_session = None;
        s.favicon_cache = FaviconCache::new();
        s.favicon_inflight.clear();
        s.favicon_attempted.clear();
        s.favicon_prefetch_attempted.clear();
        s.favicon_pending_page.clear();
        clear_suggestions(s);
        update_start_page_favorites(s);
        update_favicons(s);
    });
    prefetch_favorite_favicons();
    session::clear_session();
    clear_site_data("All browsing data cleared");
}

// ---------------------------------------------------------------------------
// Tab context menu and actions
// ---------------------------------------------------------------------------

fn context_tab_index(sender: Option<&AnyObject>) -> Option<usize> {
    let sender = sender?;
    let tag = if let Some(item) = sender.downcast_ref::<NSMenuItem>() {
        item.tag()
    } else if let Some(button) = sender.downcast_ref::<NSButton>() {
        button.tag()
    } else {
        return None;
    };
    if tag < 0 {
        None
    } else {
        Some(tag as usize)
    }
}

fn context_menu_item(
    mtm: MainThreadMarker,
    target: &AnyObject,
    title: &str,
    action: Sel,
    index: usize,
    enabled: bool,
) -> Retained<NSMenuItem> {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &nsstr(title),
            Some(action),
            &nsstr(""),
        )
    };
    item.setTag(index as isize);
    item.setEnabled(enabled);
    unsafe {
        item.setTarget(Some(target));
    }
    item
}

pub fn tab_context_menu(index: usize, _event: &NSEvent) -> Option<Retained<NSMenu>> {
    let mtm = MainThreadMarker::new()?;
    with_state(|s| {
        if index >= s.tabs.len() {
            return None;
        }
        let count = s.tabs.len();
        let target = util::any_ref(&*s.controller);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &nsstr("Tab"));
        menu.setAutoenablesItems(false);
        menu.addItem(&context_menu_item(mtm, target, "New Tab", sel!(tabContextNewTab:), index, true));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&context_menu_item(mtm, target, "Reload", sel!(tabContextReload:), index, true));
        menu.addItem(&context_menu_item(mtm, target, "Duplicate", sel!(tabContextDuplicate:), index, true));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&context_menu_item(mtm, target, "Close Tab", sel!(tabContextClose:), index, true));
        menu.addItem(&context_menu_item(
            mtm,
            target,
            "Close Other Tabs",
            sel!(tabContextCloseOthers:),
            index,
            count > 1,
        ));
        menu.addItem(&context_menu_item(
            mtm,
            target,
            "Close Tabs to Right",
            sel!(tabContextCloseRight:),
            index,
            index + 1 < count,
        ));
        Some(menu)
    })
}

fn duplicate_tab(index: usize) {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        return;
    }
    let info = with_state(|s| {
        s.tabs
            .get(index)
            .map(|t| (t.url.clone(), t.title.clone(), t.zoom))
    });
    let Some((url, title, zoom)) = info else { return };
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    with_state_mut(|s| {
        let mut tab = Tab::blank();
        tab.url = url.clone();
        tab.title = title;
        tab.zoom = zoom;
        tab.pending_url = if url.is_empty() { None } else { Some(url.clone()) };
        let at = (index + 1).min(s.tabs.len());
        s.tabs.insert(at, tab);
        s.active = at;
        after_tabs_changed(s, mtm);
        save_session_now(s);
    });
    if url.is_empty() {
        refresh_chrome(true);
        focus_address_bar();
    } else {
        navigate_active(url);
        focus_active_webview();
    }
}

fn close_other_tabs(index: usize) {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        return;
    }
    let valid = with_state(|s| index < s.tabs.len() && s.tabs.len() > 1);
    if !valid {
        return;
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let observer = with_state(|s| s.web_observer.clone());
    let mut deferred_drop: Vec<Tab> = Vec::new();
    with_state_mut(|s| {
        if let Some(sess) = current_session(s) {
            s.last_session = Some(sess);
        }
        let old_tabs = std::mem::take(&mut s.tabs);
        let mut kept: Option<Tab> = None;
        for (i, mut tab) in old_tabs.into_iter().enumerate() {
            if i == index {
                kept = Some(tab);
                continue;
            }
            if !tab.url.is_empty() && tab.url != "about:blank" {
                s.closed_tabs.push(ClosedTab {
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    zoom: tab.zoom,
                    index: i,
                });
            }
            if let Some(wv) = tab.webview.take() {
                observer.detach(&wv);
                unsafe {
                    wv.setNavigationDelegate(None);
                    wv.setUIDelegate(None);
                }
                wv.removeFromSuperview();
            }
            deferred_drop.push(tab);
        }
        if let Some(tab) = kept {
            s.tabs = vec![tab];
        }
        s.active = 0;
        after_tabs_changed(s, mtm);
        save_session_now(s);
    });
    drop(deferred_drop);
    refresh_chrome(true);
    focus_active_webview();
}

fn close_tabs_to_right(index: usize) {
    let mtm = MainThreadMarker::new().expect("main thread");
    if with_state(|s| active_webview_is_fullscreen(s)) {
        return;
    }
    let has_right = with_state(|s| index + 1 < s.tabs.len());
    if !has_right {
        return;
    }
    if with_state(|s| s.address_focused) {
        finish_address_editing(false);
    }
    let observer = with_state(|s| s.web_observer.clone());
    let mut deferred_drop: Vec<Tab> = Vec::new();
    with_state_mut(|s| {
        if let Some(sess) = current_session(s) {
            s.last_session = Some(sess);
        }
        let removed = s.tabs.split_off(index + 1);
        for (offset, mut tab) in removed.into_iter().enumerate() {
            let original_index = index + 1 + offset;
            if !tab.url.is_empty() && tab.url != "about:blank" {
                s.closed_tabs.push(ClosedTab {
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    zoom: tab.zoom,
                    index: original_index,
                });
            }
            if let Some(wv) = tab.webview.take() {
                observer.detach(&wv);
                unsafe {
                    wv.setNavigationDelegate(None);
                    wv.setUIDelegate(None);
                }
                wv.removeFromSuperview();
            }
            deferred_drop.push(tab);
        }
        if s.active > index {
            s.active = index;
        }
        after_tabs_changed(s, mtm);
        save_session_now(s);
    });
    drop(deferred_drop);
    refresh_chrome(true);
    focus_active_webview();
}
