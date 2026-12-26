//! Custom-drawn native views that make up Rusti's Liquid Glass chrome:
//! the adaptive ambient glass bed and progress line, the glass container hosting
//! the floating controls, the focus ring around the glass address pill, the
//! tab strip with glass tab chips, and the native start page shown for empty
//! tabs.

use std::cell::{Cell, RefCell};

use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibilityButtonRole, NSAccessibilityElement, NSAccessibilityGroupRole,
    NSAccessibilityRadioButtonRole, NSAccessibilityRole, NSBezierPath, NSColor,
    NSCompositingOperation, NSControl, NSCursor, NSEvent, NSEventModifierFlags, NSFont,
    NSGraphicsContext, NSGlassEffectContainerView, NSGlassEffectView, NSGlassEffectViewStyle,
    NSGradient, NSGradientDrawingOptions, NSImage, NSImageInterpolation, NSImageView,
    NSLineBreakMode, NSResponder, NSSearchField, NSShadow, NSTextAlignment, NSTextField,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindingRule, NSWindow,
};
use objc2_foundation::{
    ns_string, NSArray, NSNumber, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer,
};

use crate::bookmarks::Bookmark;
use crate::fx::{
    FxStyle, LiquidButton, LiquidFxView, Spring, SpringRect, MOTION_OMEGA, MOTION_ZETA,
};
use crate::pagetint::{self, TintSeed};
use crate::util;

// ---------------------------------------------------------------------------
// Geometry helpers
// ---------------------------------------------------------------------------

pub fn inset_rect(r: NSRect, dx: f64, dy: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(r.origin.x + dx, r.origin.y + dy),
        NSSize::new(
            (r.size.width - 2.0 * dx).max(0.0),
            (r.size.height - 2.0 * dy).max(0.0),
        ),
    )
}

fn stroke_rounded(rect: NSRect, radius: f64, color: &NSColor, width: f64) {
    if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
        return;
    }
    color.setStroke();
    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius);
    path.setLineWidth(width);
    path.stroke();
}

// ---------------------------------------------------------------------------
// SidebarBackdropView: opaque ambient plate behind a vertical tab sidebar.
// Keeps the sidebar readable over arbitrary pages and paints the hairline on
// the edge facing the web content column.
// ---------------------------------------------------------------------------

pub struct SidebarBackdropIvars {
    left: Cell<bool>,
}

impl Default for SidebarBackdropIvars {
    fn default() -> Self {
        Self { left: Cell::new(true) }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SidebarBackdropIvars]
    pub struct SidebarBackdropView;

    impl SidebarBackdropView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::app::chrome_drag_or_zoom(event);
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_backdrop();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for SidebarBackdropView {}
);

impl SidebarBackdropView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SidebarBackdropIvars::default());
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(216.0, 600.0))
            ]
        }
    }

    pub fn set_left(&self, left: bool) {
        if self.ivars().left.get() != left {
            self.ivars().left.set(left);
            self.setNeedsDisplay(true);
        }
    }

    fn draw_backdrop(&self) {
        let bounds = self.bounds();
        let w = bounds.size.width;
        let h = bounds.size.height;
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        NSColor::windowBackgroundColor().setFill();
        NSBezierPath::bezierPathWithRect(bounds).fill();
        if !util::reduce_transparency() {
            // Quiet vertical tint that echoes the header's ambient color fields.
            let top = NSColor::controlAccentColor().colorWithAlphaComponent(0.06);
            let bottom = NSColor::controlAccentColor().colorWithAlphaComponent(0.0);
            if let Some(g) =
                NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &top, &bottom)
            {
                g.drawFromPoint_toPoint_options(
                    NSPoint::new(bounds.origin.x, bounds.origin.y),
                    NSPoint::new(bounds.origin.x, bounds.origin.y + h * 0.6),
                    NSGradientDrawingOptions(0),
                );
            }
        }
        // Hairline on the edge facing the content column.
        let line_x = if self.ivars().left.get() { w - 0.5 } else { 0.0 };
        NSColor::separatorColor().colorWithAlphaComponent(0.55).setFill();
        NSBezierPath::bezierPathWithRect(NSRect::new(
            NSPoint::new(bounds.origin.x + line_x, bounds.origin.y),
            NSSize::new(0.5, h),
        ))
        .fill();
    }
}

// ---------------------------------------------------------------------------
// HeaderBackdropView: plain (non-blur) view behind the glass container that
// paints the adaptive header scrim and the loading progress line. It must be a
// regular NSView: NSGlassEffectContainerView manages its own layer and does
// not call a subclass drawRect:.
// ---------------------------------------------------------------------------

pub struct HeaderBackdropIvars {
    progress: Cell<f64>,
    loading: Cell<bool>,
    /// Representative tint of the active page; `None` paints the neutral bed
    /// used for grayscale/unknown pages and error pages.
    page_tint: Cell<Option<TintSeed>>,
}

impl Default for HeaderBackdropIvars {
    fn default() -> Self {
        Self {
            progress: Cell::new(0.0),
            loading: Cell::new(false),
            page_tint: Cell::new(None),
        }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = HeaderBackdropIvars]
    pub struct HeaderBackdropView;

    impl HeaderBackdropView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_scrim();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for HeaderBackdropView {}
);

impl HeaderBackdropView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HeaderBackdropIvars::default());
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 88.0))
            ]
        }
    }

    /// Update the loading progress line. Redraws only when the bar changes.
    pub fn set_progress(&self, loading: bool, progress: f64) {
        let iv = self.ivars();
        let progress = if loading { progress.clamp(0.0, 1.0) } else { 0.0 };
        if iv.loading.get() != loading || (iv.progress.get() - progress).abs() > 0.0005 {
            iv.loading.set(loading);
            iv.progress.set(progress);
            self.setNeedsDisplay(true);
        }
    }

    /// Point the ambient header gradient at the active page's representative
    /// color. `None` selects the quiet neutral sheen.
    pub fn set_page_tint(&self, tint: Option<TintSeed>) {
        let iv = self.ivars();
        if iv.page_tint.get() != tint {
            iv.page_tint.set(tint);
            self.setNeedsDisplay(true);
        }
    }

    fn draw_scrim(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return;
        }

        // Layer-backed siblings do not guarantee AppKit clipping here, and the
        // radial glass lobes extend well past the short header. Clip explicitly
        // so the ambient tint stays under the header instead of bleeding down
        // into page content.
        NSGraphicsContext::saveGraphicsState_class();
        NSBezierPath::bezierPathWithRect(bounds).addClip();

        let bg = NSColor::windowBackgroundColor();
        let dark = util::is_dark_appearance(self);
        let reduce_transparency = util::reduce_transparency();

        if reduce_transparency {
            // Solid fallback: the page must not show through, and glass falls
            // back to a static material above this opaque header plate.
            bg.setFill();
            NSBezierPath::bezierPathWithRect(bounds).fill();
        } else {
            // Ambient glass bed: a light adaptive wash plus broad, low-alpha
            // color fields seeded by the active page. Native glass samples this
            // bed (and live page pixels when content scrolls underneath), so
            // surfaces show real transparency and refraction even at scroll-top
            // over a flat page. The wash stays strong enough to keep traffic
            // lights and toolbar symbols legible; the color fields are
            // deliberately diffuse so they tint the glass rather than reading
            // as a decorative bar.
            let w = bounds.size.width;
            let h = bounds.size.height;
            // The wash stays strong enough over arbitrary content (a white
            // page under dark chrome, a vivid rainbow under light chrome) that
            // labelColor/secondaryLabel text keeps readable contrast, while
            // the remaining transparency, ambient lobes and live page underlap
            // give the native glass surfaces color and refraction to sample.
            let (top_alpha, bottom_alpha) = if dark {
                (0.82, 0.80)
            } else {
                (0.62, 0.56)
            };
            let top = bg.colorWithAlphaComponent(top_alpha);
            let bottom = bg.colorWithAlphaComponent(bottom_alpha);
            if let Some(wash) =
                NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &top, &bottom)
            {
                wash.drawFromPoint_toPoint_options(
                    NSPoint::new(bounds.origin.x, bounds.origin.y),
                    NSPoint::new(bounds.origin.x, bounds.origin.y + h),
                    NSGradientDrawingOptions(0),
                );
            }

            let reach = w.max(360.0);
            let geometry = [
                (0.14, 0.02, 0.44),
                (0.52, 0.18, 0.40),
                (0.84, 0.06, 0.38),
                (0.99, 0.52, 0.26),
            ];
            let palette = pagetint::header_palette(iv.page_tint.get(), dark);
            for (lobe, (fx, fy, radius_factor)) in palette.into_iter().zip(geometry) {
                let color = NSColor::colorWithSRGBRed_green_blue_alpha(
                    lobe.r, lobe.g, lobe.b, lobe.alpha,
                );
                let end = color.colorWithAlphaComponent(0.0);
                if let Some(g) =
                    NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &color, &end)
                {
                    let center = NSPoint::new(bounds.origin.x + w * fx, bounds.origin.y + h * fy);
                    g.drawFromCenter_radius_toCenter_radius_options(
                        center,
                        0.0,
                        center,
                        reach * radius_factor,
                        NSGradientDrawingOptions(0),
                    );
                }
            }
        }

        NSGraphicsContext::restoreGraphicsState_class();

        // Loading progress line along the bottom edge of the header, drawn on
        // top of everything so the accent stays crisp.
        let loading = iv.loading.get();
        let progress = iv.progress.get();
        if loading && progress > 0.001 {
            let h = 2.5;
            let w = (bounds.size.width * progress.clamp(0.0, 1.0)).max(0.0);
            let rect = NSRect::new(
                NSPoint::new(0.0, bounds.size.height - h),
                NSSize::new(w, h),
            );
            NSColor::controlAccentColor().setFill();
            NSBezierPath::bezierPathWithRect(rect).fill();
        }
    }
}

// ---------------------------------------------------------------------------
// ChromeViewIvars + tab strip geometry live below. ChromeView is the Liquid
// Glass container spanning the header; the scrim/progress backdrop is a
// separate HeaderBackdropView sibling behind it.
// ---------------------------------------------------------------------------

pub struct ChromeViewIvars {
    pub pill: Cell<NSRect>,
    pub pill_fx: RefCell<Option<Retained<LiquidFxView>>>,
}

impl Default for ChromeViewIvars {
    fn default() -> Self {
        Self {
            pill: Cell::new(NSRect::default()),
            pill_fx: RefCell::new(None),
        }
    }
}

// ---------------------------------------------------------------------------
// HeaderContentView: flipped content view inside the glass container. Holds
// the floating glass chips, `+` control, nav buttons and address pill. Empty
// header space drags the window; interactive controls sit above it.
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = NoIvars]
    pub struct HeaderContentView;

    impl HeaderContentView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::app::chrome_drag_or_zoom(event);
        }
    }

    unsafe impl NSObjectProtocol for HeaderContentView {}
);

impl HeaderContentView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(NoIvars);
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 88.0))
            ]
        }
    }
}

// ---------------------------------------------------------------------------
// HostContentView: generic flipped host embedded as an NSGlassEffectView's
// `contentView`. Persistent content hosted here renders above the glass
// material (unlike sibling views, which the glass layer washes out) and the
// host never drags the window.
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = NoIvars]
    pub struct HostContentView;

    impl HostContentView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }
    }

    unsafe impl NSObjectProtocol for HostContentView {}
);

impl HostContentView {
    pub fn new(mtm: MainThreadMarker, size: NSSize) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(NoIvars);
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), size)
            ]
        }
    }
}

// ---------------------------------------------------------------------------
// ChromeView: the Liquid Glass container spanning the header. The glass
// chips, `+`, nav pill and controls live in its content view, inside the
// container, so nearby glass surfaces are batched and share their sampling
// pass. It also tracks pointer hover for the pill's sheen.
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSGlassEffectContainerView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ChromeViewIvars]
    pub struct ChromeView;

    impl ChromeView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::app::chrome_drag_or_zoom(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.update_pill_hover(event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.update_pill_hover(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if let Some(fx) = self.ivars().pill_fx.borrow().as_ref() {
                fx.set_hovered(false);
            }
        }
    }

    unsafe impl NSObjectProtocol for ChromeView {}
);

impl ChromeView {
    fn point_in_pill(&self, point: NSPoint) -> bool {
        let pill = self.ivars().pill.get();
        pill.size.width > 0.0
            && point.x >= pill.origin.x
            && point.x <= pill.origin.x + pill.size.width
            && point.y >= pill.origin.y
            && point.y <= pill.origin.y + pill.size.height
    }
}

impl ChromeView {
    pub fn new(mtm: MainThreadMarker, content: &HeaderContentView) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ChromeViewIvars::default());
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 88.0))
            ]
        };
        view.setContentView(Some(content));
        // Batch related glass into one shared sampling pass without fusing
        // the active tab and `+` when they happen to sit within a few points.
        view.setSpacing(0.0);
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                options,
                Some(util::any_ref(&*view)),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }
}

// ---------------------------------------------------------------------------
// PillHitView: transparent click surface over the address pill. It sits above
// the glass, effect overlay, focus ring and leading icon, but below the
// address field itself. Clicks on any non-text part of the pill focus the
// address bar and play the press response without ever dragging the window.
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = NoIvars]
    pub struct PillHitView;

    impl PillHitView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            crate::app::pulse_pill();
            crate::app::focus_address_bar();
        }
    }

    unsafe impl NSObjectProtocol for PillHitView {}
);

impl PillHitView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(NoIvars);
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(600.0, 36.0))
            ]
        }
    }
}

impl ChromeView {
    /// Attach the pointer-reactive overlay that lives above the glass pill.
    pub fn set_pill_fx(&self, fx: Retained<LiquidFxView>) {
        let pill = self.ivars().pill.get();
        if pill.size.width > 0.0 {
            fx.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), pill.size));
        }
        *self.ivars().pill_fx.borrow_mut() = Some(fx);
    }

    /// Play the glass press response (used by pill clicks and the address field).
    pub fn pulse_pill(&self) {
        if let Some(fx) = self.ivars().pill_fx.borrow().as_ref() {
            fx.pulse_press();
        }
    }

    fn update_pill_hover(&self, event: &NSEvent) {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let pill = self.ivars().pill.get();
        let Some(fx) = self.ivars().pill_fx.borrow().clone() else {
            return;
        };
        if self.point_in_pill(point) {
            fx.set_pointer(NSPoint::new(point.x - pill.origin.x, point.y - pill.origin.y));
            fx.set_hovered(true);
        } else {
            fx.set_hovered(false);
        }
    }

    /// Update the address pill rectangle (in flipped ChromeView coordinates).
    pub fn set_pill(&self, pill: NSRect) {
        if self.ivars().pill.get() != pill {
            self.ivars().pill.set(pill);
            if let Some(fx) = self.ivars().pill_fx.borrow().as_ref() {
                fx.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), pill.size));
            }
        }
    }

}

// ---------------------------------------------------------------------------
// PillRingView: translucent overlay on the glass address pill. Unfocused it
// adds a quiet rim; focused it draws a Liquid Glass accent halo. It is click
// transparent so pill clicks still reach ChromeView / the address field.
// ---------------------------------------------------------------------------

pub struct PillRingIvars {
    focused: Cell<bool>,
    spring: RefCell<Spring>,
    timer: RefCell<Option<Retained<NSTimer>>>,
}

impl Default for PillRingIvars {
    fn default() -> Self {
        Self {
            focused: Cell::new(false),
            spring: RefCell::new(Spring::with_tolerance(0.0, 24.0, 0.82, 0.002, 0.02)),
            timer: RefCell::new(None),
        }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PillRingIvars]
    pub struct PillRingView;

    impl PillRingView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_ring();
        }

        #[unsafe(method(viewWillMoveToWindow:))]
        fn view_will_move_to_window(&self, new_window: Option<&NSWindow>) {
            let _: () = unsafe { msg_send![super(self), viewWillMoveToWindow: new_window] };
            if new_window.is_none() {
                self.stop_timer();
            }
        }

        #[unsafe(method(ringTick:))]
        fn ring_tick(&self, _timer: &NSTimer) {
            self.tick();
        }
    }

    unsafe impl NSObjectProtocol for PillRingView {}
);

impl PillRingView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PillRingIvars::default());
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(600.0, 36.0))
            ]
        }
    }

    pub fn set_focused(&self, focused: bool) {
        let iv = self.ivars();
        if iv.focused.get() == focused {
            return;
        }
        iv.focused.set(focused);
        let target = if focused { 1.0 } else { 0.0 };
        if util::reduce_motion() {
            iv.spring.borrow_mut().snap_to(target);
            self.setNeedsDisplay(true);
            self.stop_timer();
        } else {
            iv.spring.borrow_mut().set_target(target);
            self.ensure_timer();
            self.setNeedsDisplay(true);
        }
    }

    /// Jump straight to the focused/unfocused resting value.
    pub fn finish_animation(&self) {
        let target = if self.ivars().focused.get() { 1.0 } else { 0.0 };
        self.ivars().spring.borrow_mut().snap_to(target);
        self.setNeedsDisplay(true);
        self.stop_timer();
    }

    fn ensure_timer(&self) {
        if self.ivars().timer.borrow().is_some() {
            return;
        }
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                1.0 / 60.0,
                util::any_ref(self),
                sel!(ringTick:),
                None,
                true,
            )
        };
        let run_loop = NSRunLoop::mainRunLoop();
        unsafe {
            run_loop.addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
        *self.ivars().timer.borrow_mut() = Some(timer);
    }

    fn stop_timer(&self) {
        if let Some(timer) = self.ivars().timer.borrow_mut().take() {
            timer.invalidate();
        }
    }

    /// Spring the focus halo in and out instead of snapping between states.
    fn tick(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        if util::effects_should_finish(self, mtm) {
            self.finish_animation();
            return;
        }
        let target = if self.ivars().focused.get() { 1.0 } else { 0.0 };
        let settled = {
            let mut spring = self.ivars().spring.borrow_mut();
            if spring.target() != target {
                spring.set_target(target);
            }
            spring.step(1.0 / 60.0);
            spring.is_settled()
        };
        self.setNeedsDisplay(true);
        if settled {
            self.stop_timer();
        }
    }

    fn draw_ring(&self) {
        let bounds = self.bounds();
        if bounds.size.width <= 2.0 || bounds.size.height <= 2.0 {
            return;
        }
        let radius = bounds.size.height / 2.0;
        let focus = self.ivars().spring.borrow().value().clamp(0.0, 1.0);

        // Quiet resting rim; it dims as the accent halo takes over.
        let rim = NSColor::separatorColor().colorWithAlphaComponent(0.30 * (1.0 - 0.72 * focus));
        stroke_rounded(inset_rect(bounds, 0.5, 0.5), radius - 0.5, &rim, 1.0);

        if focus > 0.002 {
            let accent = NSColor::controlAccentColor();
            // Soft halo around the pill edge, then a crisp accent ring and a
            // thin specular highlight just inside it.
            stroke_rounded(
                inset_rect(bounds, -1.5, -1.5),
                radius + 1.5,
                &accent.colorWithAlphaComponent(0.14 * focus),
                5.0,
            );
            stroke_rounded(
                inset_rect(bounds, 1.25, 1.25),
                radius - 1.25,
                &accent.colorWithAlphaComponent(0.95 * focus),
                2.2,
            );
            stroke_rounded(
                inset_rect(bounds, 3.0, 3.0),
                radius - 3.0,
                &NSColor::whiteColor().colorWithAlphaComponent(0.32 * focus),
                0.9,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// AddressField: NSTextField that turns a click on the unfocused pill into a
// "focus the address bar and select the full URL" action.
// ---------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    #[ivars = NoIvars]
    pub struct AddressField;

    impl AddressField {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::app::pulse_pill();
            if crate::app::is_address_focused() {
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            } else {
                crate::app::focus_address_bar();
            }
        }
    }

    unsafe impl NSObjectProtocol for AddressField {}
);

impl AddressField {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(NoIvars);
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(300.0, 22.0))
            ]
        }
    }
}

#[derive(Debug, Default)]
pub struct NoIvars;

// ---------------------------------------------------------------------------
// TabGlassView: the single floating Liquid Glass surface for the active tab.
// It sits above the tab chips, hosts the active label/fx/close in its
// contentView, and lets every pointer event except the close button fall
// through to the chip underneath.
// ---------------------------------------------------------------------------

pub struct TabGlassIvars {
    close: Retained<LiquidButton>,
}

define_class!(
    #[unsafe(super(NSGlassEffectView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TabGlassIvars]
    pub struct TabGlassView;

    impl TabGlassView {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            let iv = self.ivars();
            let hit = if self.isHidden() || iv.close.isHidden() {
                None
            } else {
                // `point` is in the superview (tab strip) coordinate system; the
                // glass frame origin is in that same flipped space, and the hosted
                // close button uses top-left host coordinates.
                let frame = self.frame();
                let local = NSPoint::new(point.x - frame.origin.x, point.y - frame.origin.y);
                let close = iv.close.frame();
                let over_close = local.x >= close.origin.x
                    && local.x <= close.origin.x + close.size.width
                    && local.y >= close.origin.y
                    && local.y <= close.origin.y + close.size.height;
                if over_close {
                    // LiquidButton is an NSButton/NSControl/NSView subclass.
                    Some(unsafe { Retained::cast_unchecked::<NSView>(iv.close.clone()) })
                } else {
                    None
                }
            };
            hit
        }
    }

    unsafe impl NSObjectProtocol for TabGlassView {}
);

impl TabGlassView {
    fn new(mtm: MainThreadMarker, close: Retained<LiquidButton>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TabGlassIvars { close });
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(230.0, 30.0))
            ]
        }
    }
}

// ---------------------------------------------------------------------------
// TabStripView: hosts the tab chips, the `+` glass button and the single
// floating active-tab glass. The active glass springs between chip frames.
// ---------------------------------------------------------------------------

pub struct TabStripIvars {
    glass: Retained<TabGlassView>,
    host: Retained<HostContentView>,
    fx: Retained<LiquidFxView>,
    label: Retained<TabLabelView>,
    close: Retained<LiquidButton>,
    /// Optional slide of the active glass back to its slot after a drag.
    glass_motion: RefCell<Option<SpringRect>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TabStripIvars]
    pub struct TabStripView;

    impl TabStripView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::app::chrome_drag_or_zoom(event);
        }

    }

    unsafe impl NSObjectProtocol for TabStripView {}
);

impl TabStripView {
    pub fn new(mtm: MainThreadMarker, controller: &objc2::runtime::AnyObject) -> Retained<Self> {
        let close = util::symbol_button_passive_with_fx(
            mtm,
            "xmark",
            8.5,
            util::w_bold(),
            "Close tab",
            controller,
            sel!(closeTabClicked:),
            FxStyle::close(),
        );
        close.setContentTintColor(Some(&NSColor::secondaryLabelColor()));

        let host = HostContentView::new(mtm, NSSize::new(230.0, 30.0));
        let glass = TabGlassView::new(mtm, close.clone());
        // Active state gets a restrained accent tint; the native material
        // supplies the luminous edge so the tab reads as glass, not an outline.
        let active_tint = NSColor::controlAccentColor().colorWithAlphaComponent(0.10);
        util::configure_glass_with_tint(
            &glass,
            11.0,
            NSGlassEffectViewStyle::Regular,
            true,
            Some(&active_tint),
        );
        glass.setContentView(Some(&host));
        glass.setHidden(true);

        let fx = LiquidFxView::new(mtm, FxStyle::glass(90.0).corner(11.0));
        let label = TabLabelView::new(mtm, "");
        label.set_active(true);
        host.addSubview(&fx);
        host.addSubview(&label);
        host.addSubview(&close);

        let ivars = TabStripIvars {
            glass,
            host,
            fx,
            label,
            close,
            glass_motion: RefCell::new(None),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 40.0))
            ]
        };
        view.addSubview(&view.ivars().glass);
        view.layout_active_content(NSSize::new(230.0, 30.0));
        view
    }

    /// Keep the active glass above every chip and the `+` button.
    pub fn raise_active_glass(&self) {
        let iv = self.ivars();
        self.addSubview_positioned_relativeTo(
            &iv.glass,
            objc2_app_kit::NSWindowOrderingMode::Above,
            None,
        );
    }

    /// Sync the shared active label, close target and close visibility to the
    /// active tab. Called whenever tab titles or indices change.
    pub fn set_active_tab(&self, index: usize, title: &str) {
        let iv = self.ivars();
        iv.label.set_title(title);
        iv.label.set_active(true);
        iv.close.setTag(index as isize);
        iv.close.setHidden(false);
    }

    pub fn set_active_hovered(&self, hovered: bool) {
        let iv = self.ivars();
        iv.fx.set_hovered(hovered);
        if !hovered {
            iv.close.fx_hover_end();
        }
    }

    pub fn set_active_favicon(&self, favicon: Option<&Retained<NSImage>>) {
        self.ivars().label.set_favicon(favicon);
    }

    pub fn pulse_active_press(&self) {
        self.ivars().fx.pulse_press();
    }

    /// Forward the pointer (in tab-strip coordinates) to the active glass
    /// sheen and the hosted close button.
    pub fn active_pointer_at(&self, point_in_strip: NSPoint) {
        let iv = self.ivars();
        let frame = iv.glass.frame();
        let local = NSPoint::new(
            point_in_strip.x - frame.origin.x,
            point_in_strip.y - frame.origin.y,
        );
        iv.fx.set_pointer(local);
        let close = iv.close.frame();
        let over_close = !iv.close.isHidden()
            && local.x >= close.origin.x
            && local.x <= close.origin.x + close.size.width
            && local.y >= close.origin.y
            && local.y <= close.origin.y + close.size.height;
        if over_close {
            iv.close.fx_hover_at(NSPoint::new(
                local.x - close.origin.x,
                local.y - close.origin.y,
            ));
        } else {
            iv.close.fx_hover_end();
        }
    }

    fn layout_active_content(&self, size: NSSize) {
        let iv = self.ivars();
        let local = NSRect::new(NSPoint::new(0.0, 0.0), size);
        iv.host.setFrame(local);
        iv.fx.setFrame(local);

        let close_size = 18.0;
        let close_frame = NSRect::new(
            NSPoint::new(
                size.width - close_size - 6.0,
                ((size.height - close_size) / 2.0).floor(),
            ),
            NSSize::new(close_size, close_size),
        );
        iv.close.setFrame(close_frame);

        let label_right = if iv.close.isHidden() {
            size.width - 4.0
        } else {
            close_frame.origin.x - 2.0
        };
        iv.label.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(label_right.max(24.0), size.height),
        ));
        iv.label.layout_icon();
    }

    fn apply_glass_state(&self) {
        let iv = self.ivars();
        let rect = iv.glass.frame();
        self.layout_active_content(rect.size);
    }

    /// Snap the floating active-tab glass to the active chip's frame (in
    /// tab-strip coordinates). Ordinary switches never slide between tabs.
    pub fn layout_active_glass(&self, target: NSRect) {
        let iv = self.ivars();
        *iv.glass_motion.borrow_mut() = None;
        iv.glass.setHidden(false);
        iv.glass.setFrame(target);
        self.apply_glass_state();
    }

    /// Move the glass under the pointer during an actual tab-drag reorder.
    pub fn drag_active_glass(&self, frame: NSRect) {
        let iv = self.ivars();
        *iv.glass_motion.borrow_mut() = None;
        iv.glass.setHidden(false);
        iv.glass.setFrame(frame);
        self.apply_glass_state();
    }

    /// Ease the glass from its released drag position back into its slot.
    pub fn animate_active_glass(&self, target: NSRect) {
        if util::reduce_motion() {
            self.layout_active_glass(target);
            return;
        }
        let iv = self.ivars();
        let current = iv.glass.frame();
        let size_matches = (current.size.width - target.size.width).abs() <= 0.25
            && (current.size.height - target.size.height).abs() <= 0.25;
        let origin_matches = (current.origin.x - target.origin.x).abs() <= 0.25
            && (current.origin.y - target.origin.y).abs() <= 0.25;
        if size_matches && origin_matches {
            self.layout_active_glass(target);
            return;
        }
        iv.glass.setHidden(false);
        let mut motion = iv.glass_motion.borrow_mut();
        if let Some(spring) = motion.as_mut() {
            spring.set_target(target);
        } else {
            let mut spring = SpringRect::new(current, MOTION_OMEGA, MOTION_ZETA);
            spring.set_target(target);
            *motion = Some(spring);
        }
    }

    pub fn motion_is_settled(&self) -> bool {
        self.ivars().glass_motion.borrow().is_none()
    }

    /// Advance the drop-settle spring; returns true once it is at rest.
    pub fn step_motion(&self, dt: f64) -> bool {
        let rect = {
            let iv = self.ivars();
            let mut motion = iv.glass_motion.borrow_mut();
            let Some(spring) = motion.as_mut() else {
                return true;
            };
            let rect = spring.step(dt);
            if spring.is_settled() {
                *motion = None;
            }
            rect
        };
        let iv = self.ivars();
        iv.glass.setFrame(rect);
        self.apply_glass_state();
        iv.glass_motion.borrow().is_none()
    }

    pub fn hide_active_glass(&self) {
        let iv = self.ivars();
        *iv.glass_motion.borrow_mut() = None;
        iv.glass.setHidden(true);
    }

    pub fn finish_animation(&self) {
        let iv = self.ivars();
        let settled = {
            let mut motion = iv.glass_motion.borrow_mut();
            motion.take().map(|mut spring| {
                spring.snap_to_target();
                spring.rect()
            })
        };
        if let Some(rect) = settled {
            iv.glass.setFrame(rect);
        }
        self.apply_glass_state();
    }
}

// ---------------------------------------------------------------------------
// TabLabelView: draws the favicon glyph and title inside a tab chip. It is
// click transparent so the enclosing TabItemView receives the click.
// ---------------------------------------------------------------------------

pub struct TabLabelIvars {
    title: RefCell<String>,
    active: Cell<bool>,
    icon: Retained<NSImageView>,
    favicon: RefCell<Option<Retained<NSImage>>>,
    active_font: Retained<NSFont>,
    inactive_font: Retained<NSFont>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TabLabelIvars]
    pub struct TabLabelView;

    impl TabLabelView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_label();
        }
    }

    unsafe impl NSObjectProtocol for TabLabelView {}
);

impl TabLabelView {
    pub fn new(mtm: MainThreadMarker, title: &str) -> Retained<Self> {
        let icon_image = util::symbol_image("globe", 12.0, util::w_medium())
            .expect("globe SF Symbol must exist");
        let icon = NSImageView::imageViewWithImage(&icon_image, mtm);
        icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));

        let ivars = TabLabelIvars {
            title: RefCell::new(title.to_string()),
            active: Cell::new(false),
            icon,
            favicon: RefCell::new(None),
            active_font: NSFont::systemFontOfSize_weight(12.5, util::w_medium()),
            inactive_font: NSFont::systemFontOfSize_weight(12.5, util::w_regular()),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(160.0, 30.0))
            ]
        };
        view.addSubview(&view.ivars().icon);
        view.layout_icon();
        view
    }

    pub fn set_title(&self, title: &str) {
        let changed = {
            let mut current = self.ivars().title.borrow_mut();
            let changed = *current != title;
            if changed {
                *current = title.to_string();
            }
            changed
        };
        if changed {
            self.setNeedsDisplay(true);
        }
    }

    pub fn title(&self) -> String {
        self.ivars().title.borrow().clone()
    }

    pub fn set_active(&self, active: bool) {
        let iv = self.ivars();
        if iv.active.get() != active {
            iv.active.set(active);
            let tint = if active {
                NSColor::textColor()
            } else {
                NSColor::secondaryLabelColor()
            };
            iv.icon.setContentTintColor(Some(&tint));
            self.setNeedsDisplay(true);
        }
    }

    pub fn set_favicon(&self, favicon: Option<&Retained<NSImage>>) {
        let iv = self.ivars();
        let changed = match (iv.favicon.borrow().as_ref(), favicon) {
            (None, None) => false,
            (Some(a), Some(b)) => !std::ptr::eq(&**a as *const NSImage, &**b as *const NSImage),
            _ => true,
        };
        if changed {
            *iv.favicon.borrow_mut() = favicon.cloned();
            iv.icon.setHidden(favicon.is_some());
            self.setNeedsDisplay(true);
        }
    }

    pub fn layout_icon(&self) {
        let bounds = self.bounds();
        let icon_size = 13.0;
        self.ivars().icon.setFrame(NSRect::new(
            NSPoint::new(12.0, ((bounds.size.height - icon_size) / 2.0).floor()),
            NSSize::new(icon_size, icon_size),
        ));
    }

    fn draw_label(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        let active = iv.active.get();
        if let Some(image) = iv.favicon.borrow().as_ref() {
            let icon_size = 14.0;
            let rect = NSRect::new(
                NSPoint::new(11.5, ((bounds.size.height - icon_size) / 2.0).floor()),
                NSSize::new(icon_size, icon_size),
            );
            image.drawInRect_fromRect_operation_fraction(
                rect,
                NSRect::default(),
                NSCompositingOperation::SourceOver,
                1.0,
            );
        }
        // Opaque semantic text colors keep tab titles >= 4.5:1 over the
        // ambient bed and under the glass; active state reads through weight,
        // the tinted glass plate and the close affordance.
        let color = if active {
            NSColor::textColor()
        } else {
            NSColor::labelColor()
        };
        let font = if active {
            &iv.active_font
        } else {
            &iv.inactive_font
        };
        let text_rect = util::optical_text_rect(
            30.0,
            (bounds.size.width - 30.0 - 8.0).max(0.0),
            bounds.size.height,
            font,
        );
        let title = iv.title.borrow();
        util::draw_text(
            &title,
            text_rect,
            font,
            &color,
            NSTextAlignment::Left,
            NSLineBreakMode::ByTruncatingTail,
        );
    }
}

// ---------------------------------------------------------------------------
// TabItemView: one chip in the tab row. Inactive chips are quiet and show a
// soft fill and close button on hover. The active chip hides its own content:
// the floating active-tab glass in TabStripView draws it instead, using the
// same label/fx/close views so its content stays above every chip.
// ---------------------------------------------------------------------------

pub struct TabItemIvars {
    pub index: Cell<usize>,
    pub active: Cell<bool>,
    pub hovered: Cell<bool>,
    fx: Retained<LiquidFxView>,
    label: Retained<TabLabelView>,
    close: Retained<LiquidButton>,
    /// Last pointer position in item-local coordinates, used to seed the
    /// active glass when this chip becomes active under a resting pointer.
    pointer: Cell<NSPoint>,
    /// Animated frame used when a drag reorder slides this chip to a new slot.
    motion: RefCell<SpringRect>,
}

define_class!(
    // NSControl (not NSView) keeps AppKit from treating a press inside the
    // window's top titlebar drag band as a window drag; NSView subclasses in
    // that band slide the whole window even when they handle mouse events.
    #[unsafe(super(NSControl))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TabItemIvars]
    pub struct TabItemView;

    impl TabItemView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let index = self.ivars().index.get();
            crate::app::activate_tab(index, true);
            crate::app::tab_drag_began(index, event);
            let iv = self.ivars();
            if iv.active.get() {
                self.with_strip(|strip| strip.pulse_active_press());
            } else {
                iv.fx.pulse_press();
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            crate::app::tab_drag_moved(event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            crate::app::tab_drag_ended(event);
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, event: &NSEvent) -> Option<Retained<objc2_app_kit::NSMenu>> {
            crate::app::tab_context_menu(self.ivars().index.get(), event)
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            let iv = self.ivars();
            iv.hovered.set(true);
            self.refresh_own_visibility();
            if iv.active.get() {
                self.with_strip(|strip| strip.set_active_hovered(true));
            }
            self.update_pointer(self.convertPoint_fromView(event.locationInWindow(), None));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let iv = self.ivars();
            if !iv.hovered.get() {
                iv.hovered.set(true);
                self.refresh_own_visibility();
                if iv.active.get() {
                    self.with_strip(|strip| strip.set_active_hovered(true));
                }
            }
            self.update_pointer(point);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            let iv = self.ivars();
            iv.hovered.set(false);
            iv.close.fx_hover_end();
            self.refresh_own_visibility();
            if iv.active.get() {
                self.with_strip(|strip| strip.set_active_hovered(false));
            }
        }

        // Accessibility: expose each tab to VoiceOver (and UI tests) as a
        // radio button that can be pressed to switch tabs.
        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn accessibility_role(&self) -> Option<Retained<NSAccessibilityRole>> {
            unsafe {
                Retained::retain(NSAccessibilityRadioButtonRole as *const NSString as *mut NSString)
            }
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            Some(util::nsstr(&self.ivars().label.title()))
        }

        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Option<Retained<NSNumber>> {
            Some(NSNumber::numberWithBool(self.ivars().active.get()))
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            crate::app::activate_tab(self.ivars().index.get(), true);
            true
        }
    }

    unsafe impl NSObjectProtocol for TabItemView {}
);

impl TabItemView {
    pub fn new(
        mtm: MainThreadMarker,
        index: usize,
        title: &str,
        controller: &objc2::runtime::AnyObject,
    ) -> Retained<Self> {
        // The close button is passive: its hover highlight is forwarded from
        // the tab's own tracking so showing it under a stationary pointer can
        // never steal hover and hide it again.
        let close = util::symbol_button_passive_with_fx(
            mtm,
            "xmark",
            8.5,
            util::w_bold(),
            "Close tab",
            controller,
            sel!(closeTabClicked:),
            FxStyle::close(),
        );
        close.setTag(index as isize);
        close.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        close.setHidden(true);

        let fx = LiquidFxView::new(mtm, FxStyle::subtle().corner(11.0));
        let label = TabLabelView::new(mtm, title);

        let ivars = TabItemIvars {
            index: Cell::new(index),
            active: Cell::new(false),
            hovered: Cell::new(false),
            fx,
            label,
            close,
            pointer: Cell::new(NSPoint::new(0.0, 0.0)),
            motion: RefCell::new(SpringRect::new(
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(230.0, 30.0)),
                MOTION_OMEGA,
                MOTION_ZETA,
            )),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(230.0, 30.0))
            ]
        };
        view.addSubview(&view.ivars().fx);
        view.addSubview(&view.ivars().label);
        view.addSubview(&view.ivars().close);

        let opts = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                opts,
                Some(util::any_ref(&*view)),
                None,
            )
        };
        view.addTrackingArea(&area);
        view.layout_item();
        view
    }

    fn with_strip<R>(&self, f: impl FnOnce(&TabStripView) -> R) -> Option<R> {
        let superview = unsafe { self.superview() }?;
        let strip = superview.downcast_ref::<TabStripView>()?;
        Some(f(strip))
    }

    pub fn set_active(&self, active: bool) {
        let iv = self.ivars();
        if iv.active.get() == active {
            return;
        }
        iv.active.set(active);
        iv.fx.set_style(if active {
            FxStyle::glass(90.0).corner(11.0)
        } else {
            FxStyle::subtle().corner(11.0)
        });
        iv.label.set_active(active);
        self.refresh_own_visibility();
        if active {
            let hovered = iv.hovered.get();
            let point = iv.pointer.get();
            let origin = self.frame().origin;
            let strip_point = NSPoint::new(point.x + origin.x, point.y + origin.y);
            self.with_strip(|strip| {
                strip.set_active_hovered(hovered);
                if hovered {
                    strip.active_pointer_at(strip_point);
                }
            });
        }
    }

    /// Own label/fx/close are only drawn while the chip is inactive; the
    /// active chip's chrome lives in the floating glass.
    fn refresh_own_visibility(&self) {
        let iv = self.ivars();
        let active = iv.active.get();
        let hovered = iv.hovered.get();
        iv.label.setHidden(active);
        iv.fx.setHidden(active);
        iv.close.setHidden(active || !hovered);
        if active || !hovered {
            iv.close.fx_hover_end();
        }
        if !active {
            iv.fx.set_hovered(hovered);
        }
        self.layout_item();
    }

    pub fn set_index(&self, index: usize) {
        self.ivars().index.set(index);
        self.ivars().close.setTag(index as isize);
    }

    pub fn set_title(&self, title: &str) {
        self.ivars().label.set_title(title);
    }

    pub fn set_favicon(&self, favicon: Option<&Retained<NSImage>>) {
        self.ivars().label.set_favicon(favicon);
    }

    /// Forward the pointer to the tab's own effect overlay (inactive) or the
    /// floating active glass (active).
    fn update_pointer(&self, point: NSPoint) {
        let iv = self.ivars();
        iv.pointer.set(point);
        if iv.active.get() {
            let origin = self.frame().origin;
            let strip_point = NSPoint::new(point.x + origin.x, point.y + origin.y);
            self.with_strip(|strip| strip.active_pointer_at(strip_point));
            return;
        }
        iv.fx.set_pointer(point);
        let close = iv.close.frame();
        let over_close = !iv.close.isHidden()
            && point.x >= close.origin.x
            && point.x <= close.origin.x + close.size.width
            && point.y >= close.origin.y
            && point.y <= close.origin.y + close.size.height;
        if over_close {
            iv.close.fx_hover_at(NSPoint::new(
                point.x - close.origin.x,
                point.y - close.origin.y,
            ));
        } else {
            iv.close.fx_hover_end();
        }
    }

    /// Position the inactive chip's effect overlay, label and close button.
    pub fn layout_item(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        iv.fx.setFrame(bounds);

        let close_size = 18.0;
        let close_frame = NSRect::new(
            NSPoint::new(
                bounds.size.width - close_size - 6.0,
                ((bounds.size.height - close_size) / 2.0).floor(),
            ),
            NSSize::new(close_size, close_size),
        );
        iv.close.setFrame(close_frame);

        let label_right = if iv.close.isHidden() {
            bounds.size.width - 4.0
        } else {
            close_frame.origin.x - 2.0
        };
        iv.label.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(label_right.max(24.0), bounds.size.height),
        ));
        iv.label.layout_icon();
    }

    /// Jump this chip to a slot immediately, resetting any in-flight slide.
    pub fn snap_to_frame(&self, rect: NSRect) {
        self.ivars().motion.borrow_mut().snap_to(rect);
        self.setFrame(rect);
        self.layout_item();
    }

    /// Ease this chip toward a new slot without disturbing current velocity,
    /// so rapid reorder swaps retarget smoothly.
    pub fn animate_to_frame(&self, rect: NSRect) {
        let mut motion = self.ivars().motion.borrow_mut();
        if motion.is_settled() {
            motion.snap_to(self.frame());
        }
        motion.set_target(rect);
    }

    pub fn target_frame(&self) -> NSRect {
        self.ivars().motion.borrow().target_rect()
    }

    pub fn motion_is_settled(&self) -> bool {
        self.ivars().motion.borrow().is_settled()
    }

    /// Advance this chip's slot transition; returns true once at rest.
    pub fn step_motion(&self, dt: f64) -> bool {
        let (rect, settled) = {
            let iv = self.ivars();
            let mut motion = iv.motion.borrow_mut();
            if motion.is_settled() {
                return true;
            }
            let rect = motion.step(dt);
            (rect, motion.is_settled())
        };
        let old_size = self.bounds().size;
        self.setFrame(rect);
        if (old_size.width - rect.size.width).abs() > 0.01
            || (old_size.height - rect.size.height).abs() > 0.01
        {
            self.layout_item();
        }
        settled
    }

    pub fn finish_motion(&self) {
        if self.motion_is_settled() {
            return;
        }
        let rect = {
            let mut motion = self.ivars().motion.borrow_mut();
            motion.snap_to_target();
            motion.rect()
        };
        self.setFrame(rect);
        self.layout_item();
    }
}

// ---------------------------------------------------------------------------
// StartPageView: native empty-tab page with a narrow, centered favorites list
// drawn from bookmarks. No web view is needed for a blank tab.
// ---------------------------------------------------------------------------

const FAVORITE_MAX_COUNT: usize = 8;

const START_COLUMN_MAX_W: f64 = 512.0;
const START_COLUMN_MARGIN: f64 = 24.0;
const START_COLUMN_NARROW_MARGIN: f64 = 16.0;
const START_COLUMN_INSET: f64 = 5.0;
const START_BRAND_H: f64 = 24.0;
const START_FAVORITES_OFFSET: f64 = 54.0;
const START_LIST_TOP_OFFSET: f64 = 79.0;
const START_ROWS_TOP_OFFSET: f64 = 80.0;
const START_ROW_H: f64 = 52.0;
const START_ROW_MIN_H: f64 = 28.0;
const START_ROW_BOTTOM_MARGIN: f64 = 16.0;
const START_ROW_PLATE_INSET_Y: f64 = 3.0;
const START_ROW_RADIUS: f64 = 8.0;
const START_ICON_SIZE: f64 = 16.0;
const START_ICON_RADIUS: f64 = 4.5;
const START_TITLE_OFFSET: f64 = 31.0;
const START_DOMAIN_GAP: f64 = 16.0;
const START_EMPTY_ROW_H: f64 = 24.0;
const START_TOP_PAD_MAX: f64 = 58.0;
const START_TOP_PAD_MIN: f64 = 16.0;
const START_TOP_PAD_RATIO: f64 = 58.0 / 818.0;
const START_SPARK_SIZE: f64 = 15.0;
// Flat canvas tones sampled from the approved light/dark swatches (Display P3).
const START_CANVAS_LIGHT_P3: (f64, f64, f64) = (245.0, 246.0, 248.0);
const START_CANVAS_DARK_P3: (f64, f64, f64) = (21.0, 24.0, 31.0);

struct FavoriteTile {
    title: String,
    detail: String,
    favicon: Option<Retained<NSImage>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FavoriteDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct StartPageLayout {
    column_x: f64,
    column_w: f64,
    brand_top: f64,
    favorites_top: f64,
    list_top: f64,
    rows_top: f64,
    row_h: f64,
    empty_top: f64,
}

/// Center a single readable column, stepping down the side margins on narrow
/// content columns (for example with the vertical tab sidebar open).
fn start_page_column(width: f64) -> (f64, f64) {
    let margin = if width < 600.0 {
        START_COLUMN_NARROW_MARGIN
    } else {
        START_COLUMN_MARGIN
    };
    let column_w = (width - margin * 2.0).clamp(1.0, START_COLUMN_MAX_W);
    let column_x = ((width - column_w) / 2.0).floor().max(0.0);
    (column_x, column_w)
}

/// Anchor the favorites header in the upper third of the open canvas and
/// compress rows only when a short window cannot fit comfortable 52pt rows.
fn start_page_layout(header: f64, width: f64, height: f64, count: usize) -> StartPageLayout {
    let header = if header > 0.0 { header } else { crate::config::HEADER_HEIGHT };
    let (column_x, column_w) = start_page_column(width.max(1.0));
    let available = (height - header).max(1.0);
    let top_pad = (available * START_TOP_PAD_RATIO).clamp(START_TOP_PAD_MIN, START_TOP_PAD_MAX);
    let mut content_top = (header + top_pad).floor();
    let mut row_h = START_ROW_H;
    if count > 0 {
        let room = height - content_top - START_ROWS_TOP_OFFSET - START_ROW_BOTTOM_MARGIN;
        row_h = (room / count as f64).clamp(START_ROW_MIN_H, START_ROW_H);
        let needed = content_top
            + START_ROWS_TOP_OFFSET
            + count as f64 * row_h
            + START_ROW_BOTTOM_MARGIN;
        if needed > height {
            content_top = (content_top - (needed - height)).max(header + 8.0);
        }
        let still_over = content_top
            + START_ROWS_TOP_OFFSET
            + count as f64 * row_h
            + START_ROW_BOTTOM_MARGIN
            - height;
        if still_over > 0.0 {
            let room =
                (height - content_top - START_ROWS_TOP_OFFSET - START_ROW_BOTTOM_MARGIN)
                    .max(count as f64 * 16.0);
            row_h = (room / count as f64).max(16.0);
        }
    }
    let brand_top = content_top;
    let rows_top = brand_top + START_ROWS_TOP_OFFSET;
    StartPageLayout {
        column_x,
        column_w,
        brand_top,
        favorites_top: brand_top + START_FAVORITES_OFFSET,
        list_top: brand_top + START_LIST_TOP_OFFSET,
        rows_top,
        row_h,
        empty_top: rows_top + ((START_ROW_H - START_EMPTY_ROW_H) / 2.0).floor(),
    }
}

fn favorite_row_rects(count: usize, layout: &StartPageLayout) -> Vec<NSRect> {
    (0..count)
        .map(|i| {
            NSRect::new(
                NSPoint::new(
                    layout.column_x,
                    layout.rows_top + i as f64 * layout.row_h,
                ),
                NSSize::new(layout.column_w, layout.row_h),
            )
        })
        .collect()
}

/// Width reserved for the right-aligned domain detail, capped so narrow
/// columns still leave room for the title.
fn favorite_detail_limit(column_w: f64) -> f64 {
    let inner_w = (column_w - START_COLUMN_INSET * 2.0).max(1.0);
    (inner_w * 0.5).floor().max(1.0)
}

fn favorite_detail_width(column_w: f64, detail: &str, font: &NSFont) -> f64 {
    let natural = util::text_width(detail, font);
    natural.min(favorite_detail_limit(column_w)).max(0.0)
}

fn favorite_title_width(column_w: f64, detail_w: f64) -> f64 {
    let inner_w = (column_w - START_COLUMN_INSET * 2.0).max(1.0);
    (inner_w - START_TITLE_OFFSET - detail_w - START_DOMAIN_GAP).max(1.0)
}

/// Up and down move through the list; left and right mirror them so every
/// arrow key has a predictable row target.
fn favorite_direction_target(count: usize, current: usize, direction: FavoriteDirection) -> usize {
    if count == 0 {
        return current;
    }
    let current = current.min(count - 1);
    match direction {
        FavoriteDirection::Up | FavoriteDirection::Left => current.saturating_sub(1),
        FavoriteDirection::Right | FavoriteDirection::Down => (current + 1).min(count - 1),
    }
}

/// The standalone Flint spark, drawn from the same tensioned 4-point contour
/// with a hollow core as `assets/flint_icon.svg`, scaled to `size` points.
fn flint_spark_path(origin: NSPoint, size: f64) -> Retained<NSBezierPath> {
    let scale = size / 576.0;
    let point = |x: f64, y: f64| {
        NSPoint::new(
            origin.x + (x - 224.0) * scale,
            origin.y + (y - 224.0) * scale,
        )
    };
    let path = NSBezierPath::bezierPath();
    path.moveToPoint(point(512.0, 224.0));
    path.curveToPoint_controlPoint1_controlPoint2(
        point(800.0, 512.0),
        point(538.0, 396.0),
        point(628.0, 486.0),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(512.0, 800.0),
        point(628.0, 538.0),
        point(538.0, 628.0),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(224.0, 512.0),
        point(486.0, 628.0),
        point(396.0, 538.0),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(512.0, 224.0),
        point(396.0, 486.0),
        point(486.0, 396.0),
    );
    path.closePath();
    path.moveToPoint(point(512.0, 388.0));
    path.curveToPoint_controlPoint1_controlPoint2(
        point(388.0, 512.0),
        point(499.0, 462.0),
        point(462.0, 499.0),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(512.0, 636.0),
        point(462.0, 525.0),
        point(499.0, 562.0),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(636.0, 512.0),
        point(525.0, 562.0),
        point(562.0, 525.0),
    );
    path.curveToPoint_controlPoint1_controlPoint2(
        point(512.0, 388.0),
        point(562.0, 499.0),
        point(525.0, 462.0),
    );
    path.closePath();
    path.setWindingRule(NSWindingRule::EvenOdd);
    path
}

/// Palette calibrated in Display P3 against the approved reference comp so
/// the dark canvas, type, and hairlines match at native gamut; the light
/// appearance falls back to semantic system colors.
fn start_primary_color(dark: bool) -> Retained<NSColor> {
    if dark {
        NSColor::colorWithDisplayP3Red_green_blue_alpha(
            224.0 / 255.0,
            226.0 / 255.0,
            236.0 / 255.0,
            1.0,
        )
    } else {
        NSColor::labelColor()
    }
}

fn start_secondary_color(dark: bool) -> Retained<NSColor> {
    if dark {
        NSColor::colorWithDisplayP3Red_green_blue_alpha(
            140.0 / 255.0,
            145.0 / 255.0,
            159.0 / 255.0,
            1.0,
        )
    } else {
        NSColor::secondaryLabelColor()
    }
}

fn start_separator_color(dark: bool) -> Retained<NSColor> {
    if dark {
        NSColor::colorWithDisplayP3Red_green_blue_alpha(
            43.0 / 255.0,
            47.0 / 255.0,
            56.0 / 255.0,
            1.0,
        )
    } else {
        NSColor::separatorColor().colorWithAlphaComponent(0.6)
    }
}

struct FavoriteA11yIvars {
    parent: Weak<StartPageView>,
    index: Cell<usize>,
    title: RefCell<String>,
}

define_class!(
    #[unsafe(super(NSAccessibilityElement))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FavoriteA11yIvars]
    struct FavoriteAccessibilityElement;

    impl FavoriteAccessibilityElement {
        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn accessibility_role(&self) -> Option<Retained<NSAccessibilityRole>> {
            unsafe {
                Retained::retain(NSAccessibilityButtonRole as *const NSString as *mut NSString)
            }
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            let title = self.ivars().title.borrow();
            Some(util::nsstr(title.as_str()))
        }

        #[unsafe(method(accessibilityFrame))]
        fn accessibility_frame(&self) -> NSRect {
            let iv = self.ivars();
            let Some(parent) = iv.parent.load() else {
                return NSRect::default();
            };
            let rect = parent
                .ivars()
                .tile_rects
                .borrow()
                .get(iv.index.get())
                .copied();
            let Some(rect) = rect else {
                return NSRect::default();
            };
            let in_window = parent.convertRect_toView(rect, None);
            parent
                .window()
                .map(|window| window.convertRectToScreen(in_window))
                .unwrap_or_default()
        }

        #[unsafe(method_id(accessibilityParent))]
        fn accessibility_parent(&self) -> Option<Retained<AnyObject>> {
            match self.ivars().parent.load() {
                Some(parent) => {
                    Some(unsafe { Retained::cast_unchecked::<AnyObject>(parent) })
                }
                None => None,
            }
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            crate::app::open_favorite(self.ivars().index.get());
            true
        }
    }

    unsafe impl NSObjectProtocol for FavoriteAccessibilityElement {}
);

impl FavoriteAccessibilityElement {
    fn new(
        parent: Weak<StartPageView>,
        index: usize,
        title: &str,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let ivars = FavoriteA11yIvars {
            parent,
            index: Cell::new(index),
            title: RefCell::new(title.to_string()),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        unsafe { msg_send![super(this), init] }
    }
}

pub struct StartPageIvars {
    tiles: RefCell<Vec<FavoriteTile>>,
    tile_rects: RefCell<Vec<NSRect>>,
    a11y_tiles: RefCell<Vec<Retained<FavoriteAccessibilityElement>>>,
    size: Cell<NSSize>,
    header_height: Cell<f64>,
    hovered: Cell<Option<usize>>,
    pressed: Cell<Option<usize>>,
    press_origin: Cell<Option<usize>>,
    focused: Cell<Option<usize>>,
    keyboard_focus: Cell<bool>,
    accepting_focus: Cell<bool>,
    brand_font: Retained<NSFont>,
    label_font: Retained<NSFont>,
    tile_font: Retained<NSFont>,
    domain_font: Retained<NSFont>,
    fallback_font: Retained<NSFont>,
    hint_font: Retained<NSFont>,
    keycap_font: Retained<NSFont>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = StartPageIvars]
    pub struct StartPageView;

    impl StartPageView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            // Only accept first responder while the app explicitly moves
            // keyboard focus into the list. Returning true unconditionally
            // would also insert the page into the window's automatic key-view
            // loop, stealing Tab from the address bar when text is present.
            self.ivars().accepting_focus.get()
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_backdrop();
            self.draw_content();
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            let cursor = NSCursor::pointingHandCursor();
            let rects = self.ivars().tile_rects.borrow();
            for rect in rects.iter() {
                self.addCursorRect_cursor(*rect, &cursor);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let index = self.row_index_at(point);
            let iv = self.ivars();
            // A click makes this view first responder, but the focus ring is
            // reserved for keyboard navigation. Mouse presses show the quieter
            // pressed state instead and stay on whichever row was clicked.
            iv.keyboard_focus.set(false);
            iv.focused.set(index);
            iv.press_origin.set(index);
            iv.pressed.set(index);
            iv.hovered.set(index);
            self.sync_tooltip();
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hit = self.row_index_at(point);
            let iv = self.ivars();
            let pressed = match (iv.press_origin.get(), hit) {
                (Some(origin), Some(hover)) if origin == hover => Some(origin),
                _ => None,
            };
            iv.pressed.set(pressed);
            iv.hovered.set(hit);
            self.sync_tooltip();
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hit = self.row_index_at(point);
            let iv = self.ivars();
            let origin = iv.press_origin.take();
            let pressed = iv.pressed.take();
            iv.hovered.set(hit);
            self.sync_tooltip();
            self.setNeedsDisplay(true);
            if let (Some(origin), Some(pressed), Some(hit)) = (origin, pressed, hit) {
                if origin == pressed && pressed == hit {
                    crate::app::open_favorite(origin);
                }
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            self.update_hover_at(point);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            self.update_hover_at(point);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            let iv = self.ivars();
            let was_hovered = iv.hovered.take().is_some();
            let was_pressed = iv.pressed.take().is_some();
            self.sync_tooltip();
            if was_hovered || was_pressed {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.handle_key(event) {
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // Focus can come from a mouse click as well as the keyboard. The
            // focus ring is only shown once keyboard navigation actually
            // begins, so becoming first responder does not change visuals.
            let result: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            result
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let result: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if result {
                let iv = self.ivars();
                iv.keyboard_focus.set(false);
                iv.focused.set(None);
                iv.pressed.set(None);
                iv.press_origin.set(None);
                self.setNeedsDisplay(true);
            }
            result
        }

        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn accessibility_role(&self) -> Option<Retained<NSAccessibilityRole>> {
            unsafe {
                Retained::retain(NSAccessibilityGroupRole as *const NSString as *mut NSString)
            }
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            let label = if self.ivars().tiles.borrow().is_empty() {
                "Start page"
            } else {
                "Favorites"
            };
            Some(util::nsstr(label))
        }

        #[unsafe(method_id(accessibilityHelp))]
        fn accessibility_help(&self) -> Option<Retained<NSString>> {
            let help = if self.ivars().tiles.borrow().is_empty() {
                "Bookmark a page to see it here. Press Command-D to bookmark a page."
            } else {
                "Use the Up and Down arrow keys to move between favorites and Return to open one. Press Escape to return to the address bar."
            };
            Some(util::nsstr(help))
        }

        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray>> {
            let elems = self.ivars().a11y_tiles.borrow();
            let objects: Vec<Retained<AnyObject>> = elems
                .iter()
                .map(|element| unsafe {
                    Retained::cast_unchecked::<AnyObject>(element.clone())
                })
                .collect();
            Some(NSArray::from_retained_slice(&objects))
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn view_did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            self.update_tracking();
            self.invalidate_cursor_rects();
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for StartPageView {}
);

fn point_in_rect(point: NSPoint, rect: NSRect) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}

impl StartPageView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let ivars = StartPageIvars {
            tiles: RefCell::new(Vec::new()),
            tile_rects: RefCell::new(Vec::new()),
            a11y_tiles: RefCell::new(Vec::new()),
            size: Cell::new(NSSize::new(800.0, 600.0)),
            header_height: Cell::new(crate::config::HEADER_HEIGHT),
            hovered: Cell::new(None),
            pressed: Cell::new(None),
            press_origin: Cell::new(None),
            focused: Cell::new(None),
            keyboard_focus: Cell::new(false),
            accepting_focus: Cell::new(false),
            brand_font: NSFont::systemFontOfSize_weight(17.0, util::w_semibold()),
            label_font: NSFont::systemFontOfSize_weight(12.0, util::w_regular()),
            tile_font: NSFont::systemFontOfSize_weight(13.5, util::w_medium()),
            domain_font: NSFont::monospacedSystemFontOfSize_weight(11.5, util::w_regular()),
            fallback_font: NSFont::systemFontOfSize_weight(10.0, util::w_semibold()),
            hint_font: NSFont::systemFontOfSize_weight(13.0, util::w_regular()),
            keycap_font: NSFont::systemFontOfSize_weight(12.5, util::w_medium()),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0))
            ]
        };
        view.update_tracking();
        view
    }

    pub fn favorite_count(&self) -> usize {
        self.ivars().tiles.borrow().len()
    }

    fn update_tracking(&self) {
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                options,
                Some(&*self),
                None,
            )
        };
        self.addTrackingArea(&area);
    }

    fn invalidate_cursor_rects(&self) {
        if let Some(window) = self.window() {
            window.invalidateCursorRectsForView(self);
        }
    }

    fn row_index_at(&self, point: NSPoint) -> Option<usize> {
        self.ivars()
            .tile_rects
            .borrow()
            .iter()
            .position(|rect| point_in_rect(point, *rect))
    }

    fn update_hover_at(&self, point: NSPoint) {
        let hit = self.row_index_at(point);
        let iv = self.ivars();
        if iv.hovered.get() != hit {
            iv.hovered.set(hit);
            self.sync_tooltip();
            self.setNeedsDisplay(true);
        }
    }

    /// Expose the full favorite title as a native tooltip when the left-hand
    /// caption is truncated, so long bookmark names stay readable on hover.
    fn sync_tooltip(&self) {
        let title = {
            let iv = self.ivars();
            iv.hovered.get().and_then(|index| {
                let tiles = iv.tiles.borrow();
                let tile = tiles.get(index)?;
                let size = iv.size.get();
                let metrics = start_page_layout(
                    iv.header_height.get(),
                    size.width,
                    size.height,
                    tiles.len(),
                );
                let detail_w =
                    favorite_detail_width(metrics.column_w, &tile.detail, &iv.domain_font);
                let title_w = favorite_title_width(metrics.column_w, detail_w);
                if util::text_width(&tile.title, &iv.tile_font) > title_w + 0.5 {
                    Some(tile.title.clone())
                } else {
                    None
                }
            })
        };
        match title {
            Some(title) => self.setToolTip(Some(&util::nsstr(&title))),
            None => self.setToolTip(None),
        }
    }

    fn set_focused_index(&self, index: Option<usize>) {
        let iv = self.ivars();
        if iv.focused.get() != index {
            iv.focused.set(index);
            self.setNeedsDisplay(true);
        }
    }

    /// Enter the favorites list from the address bar. Tab starts on the first
    /// favorite and Shift-Tab starts on the last; later Tab presses advance
    /// through the list and exit back to the address bar at the far edge.
    pub fn focus_initial(&self, forward: bool) -> bool {
        let count = self.ivars().tile_rects.borrow().len();
        if count == 0 {
            return false;
        }
        let index = if forward { 0 } else { count - 1 };
        let iv = self.ivars();
        iv.focused.set(Some(index));
        if let Some(window) = self.window() {
            let responder: &NSResponder =
                unsafe { &*(self as *const Self as *const NSResponder) };
            iv.accepting_focus.set(true);
            let made = window.makeFirstResponder(Some(responder));
            iv.accepting_focus.set(false);
            if made {
                iv.focused.set(Some(index));
                iv.keyboard_focus.set(true);
                self.setNeedsDisplay(true);
                return true;
            }
        }
        iv.focused.set(None);
        iv.keyboard_focus.set(false);
        false
    }

    fn move_focus(&self, direction: FavoriteDirection) {
        let count = self.ivars().tile_rects.borrow().len();
        if count == 0 {
            return;
        }
        let current = self
            .ivars()
            .focused
            .get()
            .unwrap_or(0)
            .min(count - 1);
        let target = favorite_direction_target(count, current, direction);
        self.set_focused_index(Some(target));
    }

    fn handle_key(&self, event: &NSEvent) -> bool {
        let modifiers = event.modifierFlags();
        // Let menu shortcuts and Control-Tab pass through to the responder chain.
        if modifiers.intersects(
            NSEventModifierFlags::Command
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option,
        ) {
            return false;
        }
        let count = self.ivars().tile_rects.borrow().len();
        if count == 0 {
            return false;
        }
        let iv = self.ivars();
        let was_keyboard = iv.keyboard_focus.get();
        let focused = iv.focused.get().map(|i| i.min(count - 1));
        match event.keyCode() {
            48 => {
                // Tab / Shift-Tab
                let forward = !modifiers.contains(NSEventModifierFlags::Shift);
                if let Some(current) = focused {
                    if !was_keyboard {
                        iv.keyboard_focus.set(true);
                    }
                    if forward {
                        if current + 1 < count {
                            self.set_focused_index(Some(current + 1));
                        } else {
                            crate::app::focus_address_bar();
                        }
                    } else if current > 0 {
                        self.set_focused_index(Some(current - 1));
                    } else {
                        crate::app::focus_address_bar();
                    }
                } else {
                    // No row is focused yet (for example after clicking the
                    // backdrop); Tab enters at the near edge.
                    iv.keyboard_focus.set(true);
                    self.set_focused_index(Some(if forward { 0 } else { count - 1 }));
                }
                true
            }
            53 => {
                // Escape returns to the address bar.
                crate::app::focus_address_bar();
                true
            }
            123 | 124 | 125 | 126 => {
                if !was_keyboard {
                    iv.keyboard_focus.set(true);
                    self.setNeedsDisplay(true);
                }
                if focused.is_none() {
                    self.set_focused_index(Some(0));
                    return true;
                }
                let direction = match event.keyCode() {
                    123 => FavoriteDirection::Left,
                    124 => FavoriteDirection::Right,
                    125 => FavoriteDirection::Down,
                    _ => FavoriteDirection::Up,
                };
                self.move_focus(direction);
                true
            }
            115 => {
                if !was_keyboard {
                    iv.keyboard_focus.set(true);
                    self.setNeedsDisplay(true);
                }
                self.set_focused_index(Some(0));
                true
            }
            119 => {
                if !was_keyboard {
                    iv.keyboard_focus.set(true);
                    self.setNeedsDisplay(true);
                }
                self.set_focused_index(Some(count - 1));
                true
            }
            36 | 49 | 76 => {
                // Return, Space, or keypad Enter opens the focused favorite.
                if let Some(current) = focused {
                    if current < self.ivars().tiles.borrow().len() {
                        crate::app::open_favorite(current);
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Update the favorites list (first 8 bookmarks).
    pub fn set_favorites(&self, bookmarks: &[Bookmark], favicons: &[Option<Retained<NSImage>>]) {
        let tiles: Vec<FavoriteTile> = bookmarks
            .iter()
            .take(FAVORITE_MAX_COUNT)
            .enumerate()
            .map(|(i, b)| FavoriteTile {
                title: if b.title.trim().is_empty() {
                    crate::address::pretty_url(&b.url)
                } else {
                    b.title.clone()
                },
                detail: crate::history::host_detail(&b.url),
                favicon: favicons.get(i).and_then(|f| f.clone()),
            })
            .collect();
        let mtm = MainThreadMarker::new().expect("main thread");
        let parent = Weak::new(self);
        let a11y_tiles: Vec<Retained<FavoriteAccessibilityElement>> = tiles
            .iter()
            .enumerate()
            .map(|(i, tile)| {
                FavoriteAccessibilityElement::new(parent.clone(), i, &tile.title, mtm)
            })
            .collect();
        {
            let iv = self.ivars();
            *iv.tiles.borrow_mut() = tiles;
            *iv.a11y_tiles.borrow_mut() = a11y_tiles;
            let count = iv.tiles.borrow().len();
            if let Some(focused) = iv.focused.get() {
                if count == 0 {
                    iv.focused.set(None);
                } else if focused >= count {
                    iv.focused.set(Some(count - 1));
                }
            }
        }
        let size = self.ivars().size.get();
        self.recompute_rows(size.width, size.height);
        self.sync_tooltip();
        self.setNeedsDisplay(true);
    }

    /// Record the active header height (88 horizontal / 48 vertical) before
    /// arranging so list metrics never re-enter application state.
    pub fn set_header_height(&self, height: f64) {
        let height = if height > 0.0 { height } else { crate::config::HEADER_HEIGHT };
        if (self.ivars().header_height.get() - height).abs() > 0.01 {
            self.ivars().header_height.set(height);
            let size = self.ivars().size.get();
            self.recompute_rows(size.width, size.height);
            self.setNeedsDisplay(true);
        }
    }

    fn layout_metrics(&self, width: f64, height: f64, count: usize) -> StartPageLayout {
        start_page_layout(self.ivars().header_height.get(), width, height, count)
    }

    fn recompute_rows(&self, width: f64, height: f64) {
        let rects = {
            let header = self.ivars().header_height.get();
            let n = self.ivars().tiles.borrow().len();
            if n == 0 || width <= 1.0 || height <= 1.0 {
                Vec::new()
            } else {
                let layout = start_page_layout(header, width, height, n);
                favorite_row_rects(n, &layout)
            }
        };
        *self.ivars().tile_rects.borrow_mut() = rects;
        self.invalidate_cursor_rects();
    }

    fn draw_backdrop(&self) {
        let bounds = self.bounds();
        if bounds.size.width <= 1.0 || bounds.size.height <= 1.0 {
            return;
        }
        let dark = util::is_dark_appearance(self);
        // Flat, quiet canvas so the favorites read like a native list, using
        // the approved light and dark tones in the native Display P3 gamut.
        let (r, g, b) = if dark {
            START_CANVAS_DARK_P3
        } else {
            START_CANVAS_LIGHT_P3
        };
        let base = NSColor::colorWithDisplayP3Red_green_blue_alpha(
            r / 255.0,
            g / 255.0,
            b / 255.0,
            1.0,
        );
        base.setFill();
        NSBezierPath::bezierPathWithRect(bounds).fill();
    }

    fn draw_content(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        let w = bounds.size.width;
        let h = bounds.size.height;
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        let tile_count = iv.tiles.borrow().len();
        let metrics = self.layout_metrics(w, h, tile_count);
        let tiles = iv.tiles.borrow();
        let rects = iv.tile_rects.borrow();
        let dark = util::is_dark_appearance(self);
        let primary = start_primary_color(dark);
        let secondary = start_secondary_color(dark);
        let separator = start_separator_color(dark);
        let inner_x = metrics.column_x + START_COLUMN_INSET;
        let inner_w = (metrics.column_w - START_COLUMN_INSET * 2.0).max(1.0);

        // Brand header: small spark mark + semibold Flint wordmark.
        let spark_rect = NSRect::new(
            NSPoint::new(inner_x + 3.0, metrics.brand_top + 4.0),
            NSSize::new(START_SPARK_SIZE, START_SPARK_SIZE),
        );
        primary.setFill();
        flint_spark_path(spark_rect.origin, START_SPARK_SIZE).fill();
        let brand_rect = util::optical_text_rect_y(
            inner_x + 29.0,
            metrics.brand_top,
            160.0,
            START_BRAND_H,
            &iv.brand_font,
        );
        util::draw_text(
            "Flint",
            brand_rect,
            &iv.brand_font,
            &primary,
            NSTextAlignment::Left,
            NSLineBreakMode::ByClipping,
        );

        // Secondary section label above the list.
        let label_rect = util::optical_text_rect_y(
            inner_x,
            metrics.favorites_top,
            120.0,
            18.0,
            &iv.label_font,
        );
        util::draw_text(
            "Favorites",
            label_rect,
            &iv.label_font,
            &secondary,
            NSTextAlignment::Left,
            NSLineBreakMode::ByClipping,
        );

        // Hairline separators: one above the first row and one under each row.
        separator.setFill();
        NSBezierPath::bezierPathWithRect(NSRect::new(
            NSPoint::new(inner_x, metrics.list_top),
            NSSize::new(inner_w, 1.0),
        ))
        .fill();
        for i in 0..tiles.len() {
            let line_y = metrics.rows_top + (i + 1) as f64 * metrics.row_h - 1.0;
            NSBezierPath::bezierPathWithRect(NSRect::new(
                NSPoint::new(inner_x, line_y),
                NSSize::new(inner_w, 1.0),
            ))
            .fill();
        }

        if tiles.is_empty() || rects.is_empty() {
            self.draw_empty_state(&metrics, &primary, &secondary, &separator, dark);
            return;
        }

        let keyboard_focus = iv.keyboard_focus.get();
        for (i, tile) in tiles.iter().enumerate() {
            let Some(rect) = rects.get(i) else { break };
            let hovered = iv.hovered.get() == Some(i);
            let pressed = iv.pressed.get() == Some(i);
            let focused = keyboard_focus && iv.focused.get() == Some(i);
            self.draw_favorite_row(
                *rect,
                tile,
                hovered,
                pressed,
                focused,
                inner_x,
                inner_w,
                &primary,
                &secondary,
                dark,
            );
        }
    }

    /// Quiet empty state: a native keycap for `⌘D` beside concise guidance,
    /// centered in the column where the first row would sit.
    fn draw_empty_state(
        &self,
        metrics: &StartPageLayout,
        primary: &NSColor,
        secondary: &NSColor,
        separator: &NSColor,
        dark: bool,
    ) {
        let iv = self.ivars();
        let copy = "Bookmark a page to see it here";
        let key = "⌘D";
        let inner_x = metrics.column_x + START_COLUMN_INSET;
        let inner_w = (metrics.column_w - START_COLUMN_INSET * 2.0).max(1.0);
        let cap_h = START_EMPTY_ROW_H;
        let cap_radius = 6.0;
        let key_w = (util::text_width(key, &iv.keycap_font) + 18.0)
            .max(38.0)
            .round();
        let copy_w = util::text_width(copy, &iv.hint_font).ceil().max(1.0);
        let gap = 9.0;
        let total = key_w + gap + copy_w;
        let x = inner_x + ((inner_w - total) / 2.0).floor().max(0.0);
        let top = metrics.empty_top;
        let cap_rect = NSRect::new(NSPoint::new(x, top), NSSize::new(key_w, cap_h));
        let cap_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
            cap_rect,
            cap_radius,
            cap_radius,
        );

        NSGraphicsContext::saveGraphicsState_class();
        let shadow = NSShadow::new();
        shadow.setShadowOffset(NSSize::new(0.0, -1.0));
        shadow.setShadowBlurRadius(2.0);
        shadow.setShadowColor(Some(
            &NSColor::blackColor().colorWithAlphaComponent(0.14),
        ));
        shadow.set();
        if dark {
            primary.colorWithAlphaComponent(0.08).setFill();
        } else {
            NSColor::controlBackgroundColor().setFill();
        }
        cap_path.fill();
        NSGraphicsContext::restoreGraphicsState_class();

        stroke_rounded(
            inset_rect(cap_rect, 0.5, 0.5),
            cap_radius - 0.5,
            separator,
            1.0,
        );

        let key_rect = util::optical_text_rect_y(x, top, key_w, cap_h, &iv.keycap_font);
        util::draw_text(
            key,
            key_rect,
            &iv.keycap_font,
            primary,
            NSTextAlignment::Center,
            NSLineBreakMode::ByClipping,
        );

        let copy_x = x + key_w + gap;
        let copy_rect = util::optical_text_rect_y(copy_x, top, copy_w, cap_h, &iv.hint_font);
        util::draw_text(
            copy,
            copy_rect,
            &iv.hint_font,
            secondary,
            NSTextAlignment::Left,
            NSLineBreakMode::ByClipping,
        );
    }

    /// Draw one favorite as a flat list row: small leading icon, medium title,
    /// and a right-aligned monospaced domain. Hover, press, and keyboard focus
    /// share a quiet rounded row plate, with an accent ring while focused.
    #[allow(clippy::too_many_arguments)]
    fn draw_favorite_row(
        &self,
        rect: NSRect,
        tile: &FavoriteTile,
        hovered: bool,
        pressed: bool,
        focused: bool,
        inner_x: f64,
        inner_w: f64,
        primary: &NSColor,
        secondary: &NSColor,
        dark: bool,
    ) {
        let iv = self.ivars();
        if hovered || pressed || focused {
            let plate = NSRect::new(
                NSPoint::new(rect.origin.x, rect.origin.y + START_ROW_PLATE_INSET_Y),
                NSSize::new(
                    rect.size.width,
                    (rect.size.height - START_ROW_PLATE_INSET_Y * 2.0).max(1.0),
                ),
            );
            let plate_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                plate,
                START_ROW_RADIUS,
                START_ROW_RADIUS,
            );
            if focused {
                NSColor::controlAccentColor()
                    .colorWithAlphaComponent(if dark { 0.15 } else { 0.11 })
                    .setFill();
            } else if pressed {
                primary
                    .colorWithAlphaComponent(if dark { 0.10 } else { 0.08 })
                    .setFill();
            } else {
                primary
                    .colorWithAlphaComponent(if dark { 0.055 } else { 0.045 })
                    .setFill();
            }
            plate_path.fill();
            if focused {
                stroke_rounded(
                    inset_rect(plate, 1.0, 1.0),
                    START_ROW_RADIUS - 1.0,
                    &NSColor::controlAccentColor().colorWithAlphaComponent(0.92),
                    2.0,
                );
            }
        }

        let center_y = rect.origin.y + rect.size.height / 2.0;
        let icon_rect = NSRect::new(
            NSPoint::new(inner_x, (center_y - START_ICON_SIZE / 2.0).floor()),
            NSSize::new(START_ICON_SIZE, START_ICON_SIZE),
        );
        self.draw_favorite_icon(icon_rect, tile, primary, secondary);

        let detail_w = favorite_detail_width(rect.size.width, &tile.detail, &iv.domain_font);
        if detail_w > 0.0 && !tile.detail.is_empty() {
            let domain_rect = util::optical_text_rect_y(
                inner_x + inner_w - detail_w,
                rect.origin.y,
                detail_w,
                rect.size.height,
                &iv.domain_font,
            );
            util::draw_text(
                &tile.detail,
                domain_rect,
                &iv.domain_font,
                secondary,
                NSTextAlignment::Right,
                NSLineBreakMode::ByTruncatingTail,
            );
        }

        let title_w = favorite_title_width(rect.size.width, detail_w);
        let title_rect = util::optical_text_rect_y(
            inner_x + START_TITLE_OFFSET,
            rect.origin.y,
            title_w,
            rect.size.height,
            &iv.tile_font,
        );
        util::draw_text(
            &tile.title,
            title_rect,
            &iv.tile_font,
            primary,
            NSTextAlignment::Left,
            NSLineBreakMode::ByTruncatingTail,
        );
    }

    fn draw_favorite_icon(
        &self,
        rect: NSRect,
        tile: &FavoriteTile,
        primary: &NSColor,
        secondary: &NSColor,
    ) {
        let iv = self.ivars();
        if let Some(favicon) = &tile.favicon {
            let natural = favicon.size();
            let fit = if natural.width > 0.0 && natural.height > 0.0 {
                let scale = (rect.size.width / natural.width)
                    .min(rect.size.height / natural.height);
                let w = natural.width * scale;
                let h = natural.height * scale;
                NSRect::new(
                    NSPoint::new(
                        rect.origin.x + (rect.size.width - w) / 2.0,
                        rect.origin.y + (rect.size.height - h) / 2.0,
                    ),
                    NSSize::new(w, h),
                )
            } else {
                rect
            };
            let interpolation = NSGraphicsContext::currentContext().map(|ctx| {
                let previous = ctx.imageInterpolation();
                ctx.setImageInterpolation(NSImageInterpolation::High);
                (ctx, previous)
            });
            favicon.drawInRect_fromRect_operation_fraction(
                fit,
                NSRect::default(),
                NSCompositingOperation::SourceOver,
                1.0,
            );
            if let Some((ctx, previous)) = interpolation {
                ctx.setImageInterpolation(previous);
            }
        } else {
            // Quiet monogram fallback for sites without a favicon: a subtle
            // neutral badge with the site's initial so it sits in the same
            // visual weight as the small line icons.
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                rect,
                START_ICON_RADIUS,
                START_ICON_RADIUS,
            );
            primary.colorWithAlphaComponent(0.08).setFill();
            path.fill();
            let letter = tile
                .title
                .chars()
                .find(|c| !c.is_whitespace())
                .map(|c| c.to_uppercase().collect::<String>())
                .unwrap_or_else(|| "?".to_string());
            let letter_rect = util::optical_text_rect_y(
                rect.origin.x,
                rect.origin.y,
                rect.size.width,
                rect.size.height,
                &iv.fallback_font,
            );
            util::draw_text(
                &letter,
                letter_rect,
                &iv.fallback_font,
                secondary,
                NSTextAlignment::Center,
                NSLineBreakMode::ByClipping,
            );
        }
    }

    pub fn arrange(&self, width: f64, height: f64) {
        let width = width.max(1.0);
        let height = height.max(1.0);
        let iv = self.ivars();
        if (iv.size.get().width - width).abs() > 0.25 || (iv.size.get().height - height).abs() > 0.25 {
            iv.size.set(NSSize::new(width, height));
            self.recompute_rows(width, height);
            self.sync_tooltip();
            self.setNeedsDisplay(true);
        }
    }
}

// ---------------------------------------------------------------------------
// Address-bar suggestions overlay
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    History,
    Bookmark,
    Search,
    Url,
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub title: String,
    pub detail: String,
    pub url: String,
}

const SUGGESTION_ROW: f64 = 38.0;
const SUGGESTION_PAD: f64 = 6.0;

pub struct SuggestionsIvars {
    items: RefCell<Vec<Suggestion>>,
    hovered: Cell<Option<usize>>,
    title_font: Retained<NSFont>,
    detail_font: Retained<NSFont>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SuggestionsIvars]
    pub struct SuggestionsView;

    impl SuggestionsView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_panel();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            if point.y < SUGGESTION_PAD {
                return;
            }
            let row = ((point.y - SUGGESTION_PAD) / SUGGESTION_ROW).floor() as usize;
            if row < self.ivars().items.borrow().len() {
                crate::app::choose_suggestion(row);
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hovered = if point.y >= SUGGESTION_PAD {
                let row = ((point.y - SUGGESTION_PAD) / SUGGESTION_ROW).floor() as isize;
                if row >= 0 && (row as usize) < self.ivars().items.borrow().len() {
                    Some(row as usize)
                } else {
                    None
                }
            } else {
                None
            };
            if hovered != self.ivars().hovered.get() {
                self.ivars().hovered.set(hovered);
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if self.ivars().hovered.take().is_some() {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for SuggestionsView {}
);

impl SuggestionsView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let ivars = SuggestionsIvars {
            items: RefCell::new(Vec::new()),
            hovered: Cell::new(None),
            title_font: NSFont::systemFontOfSize_weight(13.0, util::w_medium()),
            detail_font: NSFont::systemFontOfSize_weight(11.0, util::w_regular()),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(360.0, 120.0))
            ]
        };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                options,
                Some(util::any_ref(&*view)),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }

    pub fn preferred_height(count: usize) -> f64 {
        if count == 0 {
            0.0
        } else {
            2.0 * SUGGESTION_PAD + count as f64 * SUGGESTION_ROW
        }
    }

    pub fn set_items(&self, items: &[Suggestion]) {
        let mut list = self.ivars().items.borrow_mut();
        list.clear();
        list.extend_from_slice(items);
        if let Some(h) = self.ivars().hovered.get() {
            if h >= list.len() {
                self.ivars().hovered.set(None);
            }
        }
        drop(list);
        self.setNeedsDisplay(true);
    }

    fn draw_panel(&self) {
        let iv = self.ivars();
        let items = iv.items.borrow();
        let bounds = self.bounds();
        let w = bounds.size.width;
        let h = bounds.size.height;
        if items.is_empty() || w <= 2.0 || h <= 2.0 {
            return;
        }
        let panel = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 12.0, 12.0);
        NSColor::windowBackgroundColor().setFill();
        panel.fill();
        NSColor::separatorColor().colorWithAlphaComponent(0.5).setStroke();
        panel.setLineWidth(1.0);
        panel.stroke();

        let selected = crate::app::selected_suggestion_index();
        for (i, item) in items.iter().enumerate() {
            let row_y = SUGGESTION_PAD + i as f64 * SUGGESTION_ROW;
            let row_rect = NSRect::new(
                NSPoint::new(6.0, row_y + 2.0),
                NSSize::new((w - 12.0).max(0.0), SUGGESTION_ROW - 4.0),
            );
            if selected == Some(i) || iv.hovered.get() == Some(i) {
                let highlight = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(row_rect, 8.0, 8.0);
                NSColor::controlAccentColor().colorWithAlphaComponent(0.18).setFill();
                highlight.fill();
            }
            // Kind dot.
            let dot_color = match item.kind {
                SuggestionKind::History => NSColor::secondaryLabelColor(),
                SuggestionKind::Bookmark => NSColor::systemOrangeColor(),
                SuggestionKind::Search => NSColor::controlAccentColor(),
                SuggestionKind::Url => NSColor::systemTealColor(),
            };
            dot_color.setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                NSRect::new(NSPoint::new(16.0, row_y + 15.0), NSSize::new(8.0, 8.0)),
                4.0,
                4.0,
            )
            .fill();

            let text_x = 34.0;
            let text_w = (w - text_x - 12.0).max(20.0);
            let title_rect = util::optical_text_rect_y(
                text_x,
                row_y + 3.0,
                text_w,
                17.0,
                &iv.title_font,
            );
            util::draw_text(
                &item.title,
                title_rect,
                &iv.title_font,
                &NSColor::labelColor(),
                NSTextAlignment::Left,
                NSLineBreakMode::ByTruncatingTail,
            );
            let detail_rect = util::optical_text_rect_y(
                text_x,
                row_y + 20.0,
                text_w,
                14.0,
                &iv.detail_font,
            );
            util::draw_text(
                &item.detail,
                detail_rect,
                &iv.detail_font,
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Left,
                NSLineBreakMode::ByTruncatingTail,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Tab overview (⇧⌘\\): full-window card grid with live search over open tabs.
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct OverviewCard {
    pub tab_index: usize,
    pub title: String,
    pub url: String,
    pub favicon: Option<Retained<NSImage>>,
    pub active: bool,
}

pub struct OverviewIvars {
    search: Retained<NSSearchField>,
    all: RefCell<Vec<OverviewCard>>,
    visible: RefCell<Vec<usize>>,
    card_rects: RefCell<Vec<(usize, NSRect)>>,
    hovered: Cell<Option<usize>>,
    heading_font: Retained<NSFont>,
    title_font: Retained<NSFont>,
    url_font: Retained<NSFont>,
    hint_font: Retained<NSFont>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = OverviewIvars]
    pub struct OverviewView;

    impl OverviewView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &NSEvent) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_overview();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hit = self
                .ivars()
                .card_rects
                .borrow()
                .iter()
                .find(|(_, r)| point_in_rect(point, *r))
                .map(|(tab, _)| *tab);
            if let Some(tab) = hit {
                crate::app::activate_overview_tab(tab);
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hovered = self
                .ivars()
                .card_rects
                .borrow()
                .iter()
                .find(|(_, r)| point_in_rect(point, *r))
                .map(|(tab, _)| *tab);
            if hovered != self.ivars().hovered.get() {
                self.ivars().hovered.set(hovered);
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            if self.ivars().hovered.take().is_some() {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for OverviewView {}
);

impl OverviewView {
    pub fn new(mtm: MainThreadMarker, target: &objc2::runtime::AnyObject) -> Retained<Self> {
        let search = NSSearchField::new(mtm);
        search.setPlaceholderString(Some(ns_string!("Search tabs")));
        search.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, util::w_regular())));
        search.setSendsWholeSearchString(false);
        search.setSendsSearchStringImmediately(true);
        unsafe {
            search.setTarget(Some(target));
            search.setAction(Some(sel!(overviewQueryChanged:)));
        }
        let ivars = OverviewIvars {
            search,
            all: RefCell::new(Vec::new()),
            visible: RefCell::new(Vec::new()),
            card_rects: RefCell::new(Vec::new()),
            hovered: Cell::new(None),
            heading_font: NSFont::systemFontOfSize_weight(20.0, util::w_semibold()),
            title_font: NSFont::systemFontOfSize_weight(13.0, util::w_medium()),
            url_font: NSFont::systemFontOfSize_weight(11.0, util::w_regular()),
            hint_font: NSFont::systemFontOfSize_weight(13.0, util::w_regular()),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1000.0, 700.0))
            ]
        };
        view.addSubview(&view.ivars().search);
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                options,
                Some(util::any_ref(&*view)),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }

    pub fn search_field(&self) -> Retained<NSSearchField> {
        self.ivars().search.clone()
    }

    pub fn set_cards(&self, cards: &[OverviewCard], query: &str) {
        *self.ivars().all.borrow_mut() = cards.to_vec();
        self.apply_filter(query);
    }

    pub fn apply_filter(&self, query: &str) {
        let all = self.ivars().all.borrow();
        let pairs: Vec<(String, String)> = all
            .iter()
            .map(|c| (c.title.clone(), c.url.clone()))
            .collect();
        let visible = crate::session::filter_tabs(&pairs, query);
        *self.ivars().visible.borrow_mut() = visible;
        let size = self.bounds().size;
        drop(all);
        self.arrange(size.width, size.height);
        self.setNeedsDisplay(true);
    }

    pub fn clear_search(&self) {
        self.ivars().search.setStringValue(ns_string!(""));
    }

    pub fn arrange(&self, width: f64, height: f64) {
        let iv = self.ivars();
        let field_w = 320.0_f64.min((width - 40.0).max(120.0));
        iv.search.setFrame(NSRect::new(
            NSPoint::new(((width - field_w) / 2.0).floor(), 26.0),
            NSSize::new(field_w, 28.0),
        ));

        let visible = iv.visible.borrow();
        let all = iv.all.borrow();
        let mut rects: Vec<(usize, NSRect)> = Vec::with_capacity(visible.len());
        let margin = 40.0;
        let gap = 16.0;
        let top = 96.0;
        let available = (width - 2.0 * margin + gap).max(160.0);
        let cols = ((available / 204.0).floor() as usize).clamp(1, 5);
        let card_w = ((width - 2.0 * margin - gap * (cols as f64 - 1.0)) / cols as f64)
            .floor()
            .max(120.0);
        let card_h = (card_w * 0.60).clamp(104.0, 168.0).floor();
        let grid_w = cols as f64 * card_w + (cols as f64 - 1.0) * gap;
        let grid_x = ((width - grid_w) / 2.0).floor().max(margin);
        let max_rows = (((height - top - 24.0) / (card_h + gap)).floor() as usize).max(1);
        for (pos, &idx) in visible.iter().enumerate() {
            if pos >= cols * max_rows {
                break;
            }
            let Some(card) = all.get(idx) else { continue };
            let row = pos / cols;
            let col = pos % cols;
            let rect = NSRect::new(
                NSPoint::new(grid_x + col as f64 * (card_w + gap), top + row as f64 * (card_h + gap)),
                NSSize::new(card_w, card_h),
            );
            rects.push((card.tab_index, rect));
        }
        *iv.card_rects.borrow_mut() = rects;
    }

    fn draw_overview(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        let w = bounds.size.width;
        let h = bounds.size.height;
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        NSColor::windowBackgroundColor().setFill();
        NSBezierPath::bezierPathWithRect(bounds).fill();
        if !util::reduce_transparency() {
            NSColor::controlAccentColor().colorWithAlphaComponent(0.05).setFill();
            NSBezierPath::bezierPathWithRect(bounds).fill();
        }

        let heading_rect = util::optical_text_rect_y(0.0, 20.0, w, 30.0, &iv.heading_font);
        let _ = heading_rect;

        let all = iv.all.borrow();
        let visible = iv.visible.borrow();
        let rects = iv.card_rects.borrow();
        if visible.is_empty() {
            let hint_rect = util::optical_text_rect_y(
                24.0,
                160.0,
                (w - 48.0).max(40.0),
                22.0,
                &iv.hint_font,
            );
            util::draw_text(
                if all.is_empty() { "No open tabs" } else { "No matching tabs" },
                hint_rect,
                &iv.hint_font,
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Center,
                NSLineBreakMode::ByTruncatingTail,
            );
            return;
        }
        for (pos, &idx) in visible.iter().enumerate() {
            let Some(card) = all.get(idx) else { continue };
            let Some((_, rect)) = rects.get(pos) else { break };
            let rect = *rect;
            let hovered = iv.hovered.get() == Some(card.tab_index);
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, 14.0, 14.0);
            if card.active {
                NSColor::controlAccentColor().colorWithAlphaComponent(0.16).setFill();
            } else if hovered {
                NSColor::controlBackgroundColor().colorWithAlphaComponent(0.9).setFill();
            } else {
                NSColor::controlBackgroundColor().colorWithAlphaComponent(0.62).setFill();
            }
            path.fill();
            if card.active {
                NSColor::controlAccentColor().colorWithAlphaComponent(0.8).setStroke();
            } else {
                NSColor::separatorColor().colorWithAlphaComponent(0.55).setStroke();
            }
            path.setLineWidth(if card.active { 2.0 } else { 1.0 });
            path.stroke();

            let icon_size = 20.0;
            let icon_rect = NSRect::new(
                NSPoint::new(rect.origin.x + 14.0, rect.origin.y + 14.0),
                NSSize::new(icon_size, icon_size),
            );
            if let Some(favicon) = &card.favicon {
                favicon.drawInRect_fromRect_operation_fraction(
                    icon_rect,
                    NSRect::default(),
                    NSCompositingOperation::SourceOver,
                    1.0,
                );
            } else {
                let badge = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(icon_rect, 6.0, 6.0);
                NSColor::secondaryLabelColor().colorWithAlphaComponent(0.22).setFill();
                badge.fill();
            }

            let title_x = rect.origin.x + 42.0;
            let title_w = (rect.size.width - 56.0).max(24.0);
            let title_rect = util::optical_text_rect_y(
                title_x,
                rect.origin.y + 13.0,
                title_w,
                22.0,
                &iv.title_font,
            );
            util::draw_text(
                &card.title,
                title_rect,
                &iv.title_font,
                &NSColor::labelColor(),
                NSTextAlignment::Left,
                NSLineBreakMode::ByTruncatingTail,
            );

            let url = crate::address::pretty_url(&card.url);
            let url_rect = util::optical_text_rect_y(
                rect.origin.x + 14.0,
                rect.origin.y + rect.size.height - 32.0,
                (rect.size.width - 28.0).max(24.0),
                18.0,
                &iv.url_font,
            );
            util::draw_text(
                if url.is_empty() { "New Tab" } else { &url },
                url_rect,
                &iv.url_font,
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Left,
                NSLineBreakMode::ByTruncatingTail,
            );
        }
    }

    pub fn layout_search_focus(&self) {
        if self.bounds().size.width > 1.0 {
            self.set_needs_layout();
        }
    }

    fn set_needs_layout(&self) {
        if let Some(window) = self.window() {
            window.makeFirstResponder(Some(&*self.ivars().search));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_page_column_centers_and_adapts_to_narrow_columns() {
        assert_eq!(start_page_column(1260.0), (374.0, 512.0));
        assert_eq!(start_page_column(720.0), (104.0, 512.0));
        assert_eq!(start_page_column(504.0), (16.0, 472.0));
    }

    #[test]
    fn start_page_layout_matches_reference_proportions() {
        let layout = start_page_layout(88.0, 1260.0, 906.0, 6);
        assert_eq!(layout.brand_top, 146.0);
        assert_eq!(layout.favorites_top, 200.0);
        assert_eq!(layout.list_top, 225.0);
        assert_eq!(layout.rows_top, 226.0);
        assert_eq!(layout.row_h, 52.0);
        let rects = favorite_row_rects(6, &layout);
        assert_eq!(rects.len(), 6);
        assert_eq!(rects[0].origin, NSPoint::new(374.0, 226.0));
        assert_eq!(rects[0].size, NSSize::new(512.0, 52.0));
        assert_eq!(rects[5].origin, NSPoint::new(374.0, 486.0));
        assert_eq!(rects[5].origin.y + rects[5].size.height, 538.0);
    }

    #[test]
    fn start_page_layout_compresses_rows_only_in_short_windows() {
        let tall = start_page_layout(88.0, 1200.0, 780.0, 8);
        assert_eq!(tall.row_h, 52.0);
        let short = start_page_layout(88.0, 720.0, 480.0, 8);
        assert!(short.row_h < 52.0);
        assert!(short.row_h >= 28.0);
        let bottom = short.rows_top + 8.0 * short.row_h;
        assert!(bottom <= 480.0 - 8.0);
        assert!(short.rows_top > short.brand_top);
        let few = start_page_layout(88.0, 720.0, 480.0, 2);
        assert_eq!(few.row_h, 52.0);
        assert!(few.rows_top + 2.0 * few.row_h <= 480.0);
        let sidebar = start_page_layout(48.0, 504.0, 480.0, 8);
        assert_eq!(sidebar.column_w, 472.0);
        assert!(sidebar.rows_top + 8.0 * sidebar.row_h <= 480.0);
    }

    #[test]
    fn favorite_row_rects_share_the_column_and_stack_evenly() {
        let layout = start_page_layout(48.0, 504.0, 480.0, 8);
        let rects = favorite_row_rects(8, &layout);
        assert_eq!(rects.len(), 8);
        for (i, rect) in rects.iter().enumerate() {
            assert_eq!(rect.origin.x, layout.column_x);
            assert_eq!(rect.size.width, layout.column_w);
            assert_eq!(rect.origin.y, layout.rows_top + i as f64 * layout.row_h);
        }
        let title_w = favorite_title_width(layout.column_w, 80.0);
        assert!(title_w > 200.0);
        assert_eq!(favorite_detail_limit(512.0), 251.0);
    }

    #[test]
    fn favorite_arrow_navigation_moves_between_rows() {
        for direction in [FavoriteDirection::Up, FavoriteDirection::Left] {
            assert_eq!(favorite_direction_target(6, 0, direction), 0);
            assert_eq!(favorite_direction_target(6, 3, direction), 2);
        }
        for direction in [FavoriteDirection::Down, FavoriteDirection::Right] {
            assert_eq!(favorite_direction_target(6, 5, direction), 5);
            assert_eq!(favorite_direction_target(6, 3, direction), 4);
        }
        assert_eq!(favorite_direction_target(0, 2, FavoriteDirection::Down), 2);
    }
}
