//! WebKit delegate object and RustiWebView subclass. All callbacks are
//! forwarded to `crate::app`, which owns the browser state.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSEvent, NSEventPhase, NSTextField};
use objc2_foundation::{
    ns_string, NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSNumber, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSPoint, NSRect, NSSize, NSString,
};
use objc2_web_kit::{
    WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy, WKPreferences, WKUIDelegate, WKWebView,
    WKWebViewConfiguration, WKWindowFeatures,
};

/// Global injected before page scripts: tracks whether the latest horizontal
/// trackpad scroll was consumed by a page-level horizontal scroller (carousel,
/// `<pre>`, wide table…). `RustiWebView.scrollWheel:` consults this before
/// turning a horizontal swipe into Back/Forward so page scrollers keep working.
pub const SWIPE_USER_SCRIPT: &str = r#"
(function () {
  if (window.__flintSwipeTrackerInstalled) return;
  window.__flintSwipeTrackerInstalled = true;
  window.__flintSwipeConsumed = false;
  function horizontallyScrollable(el, dirRight) {
    if (!el || el.nodeType !== 1) return false;
    var style = getComputedStyle(el);
    if (style.overflowX !== 'auto' && style.overflowX !== 'scroll') return false;
    var max = el.scrollWidth - el.clientWidth;
    if (max <= 1) return false;
    return dirRight ? el.scrollLeft < max - 1 : el.scrollLeft > 1;
  }
  window.addEventListener('wheel', function (event) {
    if (Math.abs(event.deltaX) <= Math.abs(event.deltaY)) return;
    var dirRight = event.deltaX > 0;
    var el = event.target;
    var consumed = false;
    while (el && el.nodeType === 1) {
      if (el === document.body || el === document.documentElement) break;
      if (horizontallyScrollable(el, dirRight)) { consumed = true; break; }
      el = el.parentElement;
    }
    if (!consumed) {
      var doc = document.scrollingElement || document.documentElement;
      if (doc && doc.scrollWidth > doc.clientWidth + 1) {
        var max = doc.scrollWidth - doc.clientWidth;
        if (dirRight ? doc.scrollLeft < max - 1 : doc.scrollLeft > 1) consumed = true;
      }
    }
    window.__flintSwipeConsumed = consumed;
  }, { capture: true, passive: true });
})();
"#;

#[derive(Debug, Default)]
pub struct WebDelegateIvars;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WebDelegateIvars]
    pub struct WebDelegate;

    unsafe impl NSObjectProtocol for WebDelegate {}

    unsafe impl WKNavigationDelegate for WebDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            web_view: &WKWebView,
            navigation_action: &WKNavigationAction,
            decision_handler: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { navigation_action.request().URL() };
            let mut policy = WKNavigationActionPolicy::Allow;
            if let Some(url) = url {
                let absolute = url
                    .absoluteString()
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let scheme = url
                    .scheme()
                    .map(|s| s.to_string().to_ascii_lowercase())
                    .unwrap_or_default();
                if scheme == "flint-retry" {
                    // Local error page's "Try Again" link: never navigates;
                    // the app re-issues the failed navigation.
                    crate::app::on_retry_link(web_view, &absolute);
                    policy = WKNavigationActionPolicy::Cancel;
                } else if unsafe { navigation_action.shouldPerformDownload() } {
                    policy = WKNavigationActionPolicy::Download;
                } else {
                    let allowed = matches!(
                        scheme.as_str(),
                        "http" | "https" | "file" | "about" | "data" | "blob" | "javascript"
                    );
                    if !allowed {
                        // Hand mailto:, tel:, etc. to the system.
                        policy = WKNavigationActionPolicy::Cancel;
                        if !scheme.is_empty() {
                            let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
                            workspace.openURL(&url);
                        }
                    }
                }
            }
            decision_handler.call((policy,));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_policy_response(
            &self,
            _web_view: &WKWebView,
            navigation_response: &WKNavigationResponse,
            decision_handler: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let policy = if unsafe { !navigation_response.canShowMIMEType() } {
                WKNavigationResponsePolicy::Download
            } else {
                WKNavigationResponsePolicy::Allow
            };
            decision_handler.call((policy,));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn navigation_action_became_download(
            &self,
            _web_view: &WKWebView,
            _navigation_action: &WKNavigationAction,
            download: &objc2_web_kit::WKDownload,
        ) {
            crate::app::on_download_started(download);
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn navigation_response_became_download(
            &self,
            _web_view: &WKWebView,
            _navigation_response: &WKNavigationResponse,
            download: &objc2_web_kit::WKDownload,
        ) {
            crate::app::on_download_started(download);
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start(
            &self,
            web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
        ) {
            crate::app::on_nav_start(web_view);
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(
            &self,
            web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
        ) {
            crate::app::on_nav_commit(web_view);
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(
            &self,
            web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
        ) {
            crate::app::on_nav_finish(web_view);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(
            &self,
            web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &objc2_foundation::NSError,
        ) {
            crate::app::on_nav_fail(web_view, error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(
            &self,
            web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &objc2_foundation::NSError,
        ) {
            crate::app::on_nav_fail(web_view, error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn web_process_terminated(&self, web_view: &WKWebView) {
            crate::app::on_web_process_terminated(web_view);
        }
    }

    unsafe impl WKUIDelegate for WebDelegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web_view: &WKWebView,
            configuration: &WKWebViewConfiguration,
            navigation_action: &WKNavigationAction,
            _window_features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            crate::app::on_create_webview(configuration, navigation_action)
        }

        #[unsafe(method(webViewDidClose:))]
        fn web_view_did_close(&self, web_view: &WKWebView) {
            crate::app::on_webview_close(web_view);
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_alert(
            &self,
            web_view: &WKWebView,
            message: &NSString,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn()>,
        ) {
            let mtm = self.mtm();
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&host_label(web_view));
            alert.setInformativeText(message);
            alert.addButtonWithTitle(ns_string!("OK"));
            alert.runModal();
            completion_handler.call(());
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn js_confirm(
            &self,
            web_view: &WKWebView,
            message: &NSString,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn(Bool)>,
        ) {
            let mtm = self.mtm();
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&host_label(web_view));
            alert.setInformativeText(message);
            alert.addButtonWithTitle(ns_string!("OK"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            let response = alert.runModal();
            let ok = response == objc2_app_kit::NSAlertFirstButtonReturn;
            completion_handler.call((Bool::new(ok),));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn js_prompt(
            &self,
            web_view: &WKWebView,
            prompt: &NSString,
            default_text: Option<&NSString>,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            let mtm = self.mtm();
            let alert = NSAlert::new(mtm);
            alert.setMessageText(prompt);
            alert.setInformativeText(&host_label(web_view));
            alert.addButtonWithTitle(ns_string!("OK"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            let input = NSTextField::textFieldWithString(default_text.unwrap_or(ns_string!("")), mtm);
            input.setFrame(NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(260.0, 24.0),
            ));
            alert.setAccessoryView(Some(&input));
            let response = alert.runModal();
            if response == objc2_app_kit::NSAlertFirstButtonReturn {
                let value = input.stringValue();
                let ptr = Retained::autorelease_return(value);
                completion_handler.call((ptr,));
            } else {
                completion_handler.call((ptr::null_mut(),));
            }
        }
    }
);

fn host_label(web_view: &WKWebView) -> Retained<NSString> {
    if let Some(url) = unsafe { web_view.URL() } {
        if let Some(host) = url.host() {
            return host;
        }
    }
    crate::util::nsstr("This page says")
}

impl WebDelegate {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WebDelegateIvars);
        unsafe { msg_send![super(this), init] }
    }
}

// ---------------------------------------------------------------------------
// WebObserver: receives KVO notifications for every web view's title, URL,
// loading state, progress, back/forward availability and element-fullscreen
// state. This replaces the old 10 Hz active-tab polling timer.
// ---------------------------------------------------------------------------

/// KVO key paths observed on every web view. These are KVO-compliant public
/// WKWebView properties (see WKWebView.h).
pub const OBSERVED_KEY_PATHS: [&str; 7] = [
    "title",
    "URL",
    "canGoBack",
    "canGoForward",
    "estimatedProgress",
    "loading",
    "fullscreenState",
];

#[derive(Debug, Default)]
pub struct WebObserverIvars;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WebObserverIvars]
    pub struct WebObserver;

    impl WebObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            key_path: Option<&NSString>,
            object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            let (Some(key_path), Some(object)) = (key_path, object) else {
                return;
            };
            if let Some(web_view) = object.downcast_ref::<WKWebView>() {
                crate::app::on_webview_kvo(web_view, &key_path.to_string());
            }
        }
    }

    unsafe impl NSObjectProtocol for WebObserver {}
);

impl WebObserver {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(WebObserverIvars);
        unsafe { msg_send![super(this), init] }
    }

    /// Start observing all KVO-compliant browser-state properties of `web_view`.
    pub fn attach(&self, web_view: &WKWebView) {
        for key in OBSERVED_KEY_PATHS {
            let key_path = crate::util::nsstr(key);
            unsafe {
                web_view.addObserver_forKeyPath_options_context(
                    self,
                    &key_path,
                    NSKeyValueObservingOptions::New,
                    ptr::null_mut(),
                );
            }
        }
    }

    /// Stop observing `web_view` before it is torn down.
    pub fn detach(&self, web_view: &WKWebView) {
        for key in OBSERVED_KEY_PATHS {
            let key_path = crate::util::nsstr(key);
            unsafe {
                web_view.removeObserver_forKeyPath(self, &key_path);
            }
        }
    }
}

/// Apply the shared WKPreferences used by every Rusti web view (first-party
/// and `target=_blank` / `window.open` views alike).
pub fn configure_preferences(preferences: &WKPreferences) {
    unsafe {
        // WKWebView leaves the Fullscreen API disabled by default, which makes
        // sites such as YouTube report "Your browser doesn't support full
        // screen". Enable standard Element Fullscreen on macOS 12.3+.
        preferences.setElementFullscreenEnabled(true);
    }
}

// ---------------------------------------------------------------------------
// RustiWebView: WKWebView swallows Control-Tab / Control-Shift-Tab for AppKit's
// key-view loop before the menu can match them. Overriding the two key-view
// selectors keeps the browser tab-switching shortcut working everywhere.
//
// Back/forward navigation gestures are handled here instead of WebKit's
// `allowsBackForwardNavigationGestures`: a horizontal two-finger scroll becomes
// exactly one Back or Forward navigation unless a page-level horizontal
// scroller consumed it. Momentum is swallowed after a navigation.
// ---------------------------------------------------------------------------

pub struct RustiWebViewIvars {
    /// Horizontal-dominant gesture currently being tracked.
    swipe_active: Cell<bool>,
    /// Gesture already evaluated (one navigation per gesture).
    swipe_decided: Cell<bool>,
    swipe_accum_x: Cell<f64>,
    swipe_accum_y: Cell<f64>,
    /// +1 = forward, -1 = back.
    swipe_direction: Cell<i8>,
    /// Drop inertial momentum after this view navigated.
    swipe_suppress_momentum: Cell<bool>,
}

impl Default for RustiWebViewIvars {
    fn default() -> Self {
        Self {
            swipe_active: Cell::new(false),
            swipe_decided: Cell::new(false),
            swipe_accum_x: Cell::new(0.0),
            swipe_accum_y: Cell::new(0.0),
            swipe_direction: Cell::new(0),
            swipe_suppress_momentum: Cell::new(false),
        }
    }
}

define_class!(
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RustiWebViewIvars]
    pub struct RustiWebView;

    impl RustiWebView {
        #[unsafe(method(selectNextKeyView:))]
        fn select_next_key_view(&self, _sender: Option<&AnyObject>) {
            crate::app::next_tab_shortcut();
        }

        #[unsafe(method(selectPreviousKeyView:))]
        fn select_previous_key_view(&self, _sender: Option<&AnyObject>) {
            crate::app::previous_tab_shortcut();
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let iv = self.ivars();
            let momentum = event.momentumPhase();
            if !momentum.is_empty() {
                if iv.swipe_suppress_momentum.get() {
                    if momentum.contains(NSEventPhase::Ended)
                        || momentum.contains(NSEventPhase::Cancelled)
                    {
                        iv.swipe_suppress_momentum.set(false);
                    }
                    return;
                }
                let _: () = unsafe { msg_send![super(self), scrollWheel: event] };
                return;
            }

            let phase = event.phase();
            if phase.contains(NSEventPhase::Began) {
                iv.swipe_active.set(false);
                iv.swipe_decided.set(false);
                iv.swipe_accum_x.set(0.0);
                iv.swipe_accum_y.set(0.0);
                iv.swipe_direction.set(0);
                iv.swipe_suppress_momentum.set(false);
            }
            if phase.contains(NSEventPhase::MayBegin) || phase.contains(NSEventPhase::Stationary) {
                let _: () = unsafe { msg_send![super(self), scrollWheel: event] };
                return;
            }

            // Normalize scroll direction so positive means fingers moved
            // right (Back), independent of the user's natural-scrolling
            // preference. AppKit reports raw device direction when natural
            // scrolling is off and inverts the delta when it is on.
            let device_sign = if event.isDirectionInvertedFromDevice() { 1.0 } else { -1.0 };
            let dx = event.scrollingDeltaX() * device_sign;
            let dy = event.scrollingDeltaY();
            if !iv.swipe_decided.get() {
                let ax = iv.swipe_accum_x.get() + dx;
                let ay = iv.swipe_accum_y.get() + dy;
                iv.swipe_accum_x.set(ax);
                iv.swipe_accum_y.set(ay);
                if !iv.swipe_active.get()
                    && event.hasPreciseScrollingDeltas()
                    && ax.abs() > 12.0
                    && ax.abs() > ay.abs() * 1.5
                {
                    iv.swipe_active.set(true);
                }
            }

            // Always let WebKit handle the scroll too: vertical scrolling,
            // pinch zoom and page horizontal scrollers keep working. A page
            // that scrolls horizontally sets `__flintSwipeConsumed`.
            let _: () = unsafe { msg_send![super(self), scrollWheel: event] };

            let ended = phase.contains(NSEventPhase::Ended);
            let cancelled = phase.contains(NSEventPhase::Cancelled);
            if (ended || cancelled) && iv.swipe_active.get() && !iv.swipe_decided.get() {
                iv.swipe_active.set(false);
                iv.swipe_decided.set(true);
                if cancelled {
                    return;
                }
                let accum = iv.swipe_accum_x.get();
                // Swipe right reveals the previous page (Back); swipe left
                // goes Forward. The stored value is +1 for forward, -1 back.
                let direction: i8 = if accum < 0.0 {
                    1
                } else if accum > 0.0 {
                    -1
                } else {
                    0
                };
                iv.swipe_direction.set(direction);
                if direction == 0 {
                    return;
                }
                let this: Option<Retained<RustiWebView>> = unsafe {
                    Retained::retain(self as *const Self as *mut Self)
                };
                let handler = RcBlock::new(
                    move |result: *mut AnyObject, error: *mut objc2_foundation::NSError| {
                        let consumed = if !error.is_null() || result.is_null() {
                            false
                        } else {
                            let obj = unsafe { &*result };
                            obj.downcast_ref::<NSNumber>()
                                .map(|n| n.intValue() == 1)
                                .unwrap_or_else(|| {
                                    obj.downcast_ref::<NSString>()
                                        .map(|s| s.to_string() == "1")
                                        .unwrap_or(false)
                                })
                        };
                        let Some(this) = this.as_ref() else {
                            return;
                        };
                        let dir = this.ivars().swipe_direction.get();
                        if consumed || dir == 0 {
                            return;
                        }
                        this.ivars().swipe_suppress_momentum.set(true);
                        crate::app::swipe_navigate(this, dir > 0);
                    },
                );
                unsafe {
                    self.evaluateJavaScript_completionHandler(
                        ns_string!("window.__flintSwipeConsumed ? 1 : 0"),
                        Some(&handler),
                    );
                }
            }
        }
    }

    unsafe impl NSObjectProtocol for RustiWebView {}
);

impl RustiWebView {
    pub fn new(
        mtm: MainThreadMarker,
        frame: NSRect,
        configuration: &WKWebViewConfiguration,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RustiWebViewIvars::default());
        unsafe {
            msg_send![
                super(this),
                initWithFrame: frame,
                configuration: configuration
            ]
        }
    }
}
