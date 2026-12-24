//! Pointer-reactive Liquid Glass effects.
//!
//! Every effect is driven by an [`FxState`]: it eases hover in and out, lets a
//! radial specular highlight trail the pointer across the surface, adds an
//! interactive rim/glint while hovered, and compresses the shape briefly on
//! press. Native glass keeps its own resting edge; no static outline is drawn
//! over it. `LiquidFxView` renders that state as a click-transparent overlay above a
//! native `NSGlassEffectView` (the address pill and tab chips), while
//! `LiquidButton` draws it behind an SF Symbol button's image so the toolbar
//! icons gain hover backplates and press feedback without losing native button
//! behavior or accessibility.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSTrackingArea, NSTrackingAreaOptions, NSBezierPath, NSButton, NSCellImagePosition, NSColor,
    NSEvent, NSGradient, NSGradientDrawingOptions, NSGraphicsContext, NSImage, NSView, NSWindow,
};
use objc2_foundation::{
    NSRunLoop, NSRunLoopCommonModes, NSPoint, NSRect, NSSize, NSTimer,
};

use crate::util;

/// Visual parameters for a pointer-reactive overlay.
#[derive(Clone, Copy, Debug)]
pub struct FxStyle {
    /// Neutral hover fill (uses `labelColor`, so it adapts to light/dark).
    pub fill_alpha: f64,
    /// White rim stroke on hover/press.
    pub rim_alpha: f64,
    /// Strength of the pointer-following specular highlight.
    pub sheen_alpha: f64,
    /// Radius of the pointer highlight in points.
    pub sheen_radius: f64,
    /// Extra top-edge specular highlight on hover/press.
    pub top_alpha: f64,
    /// White wash drawn while the surface is pressed.
    pub press_fill_alpha: f64,
    /// How far the glass compresses inward while pressed.
    pub press_inset: f64,
    /// Fixed corner radius for the drawn shape; `0.0` uses a full capsule.
    pub corner_radius: f64,
}

impl FxStyle {
    /// Native glass surface: active tab chip, `+` button, address pill.
    /// The system material owns the resting edge; the overlay adds only
    /// interactive light (pointer sheen, hover lift, press wash/compression)
    /// while hovered or pressed, and draws nothing at rest.
    pub const fn glass(sheen_radius: f64) -> Self {
        Self {
            fill_alpha: 0.0,
            rim_alpha: 0.26,
            sheen_alpha: 0.26,
            sheen_radius,
            top_alpha: 0.26,
            press_fill_alpha: 0.10,
            press_inset: 1.0,
            corner_radius: 0.0,
        }
    }

    /// Override the corner radius used to clip and draw this effect.
    pub const fn corner(mut self, radius: f64) -> Self {
        self.corner_radius = radius;
        self
    }

    /// Quiet plate behind an inactive tab on hover.
    pub const fn subtle() -> Self {
        Self {
            fill_alpha: 0.07,
            rim_alpha: 0.16,
            sheen_alpha: 0.16,
            sheen_radius: 64.0,
            top_alpha: 0.16,
            press_fill_alpha: 0.05,
            press_inset: 1.2,
            corner_radius: 0.0,
        }
    }

    /// Round hover backplate for the toolbar icon buttons.
    pub const fn icon() -> Self {
        Self {
            fill_alpha: 0.075,
            rim_alpha: 0.22,
            sheen_alpha: 0.24,
            sheen_radius: 44.0,
            top_alpha: 0.22,
            press_fill_alpha: 0.10,
            press_inset: 2.0,
            corner_radius: 0.0,
        }
    }

    /// Small round highlight for close buttons.
    pub const fn close() -> Self {
        Self {
            fill_alpha: 0.14,
            rim_alpha: 0.14,
            sheen_alpha: 0.12,
            sheen_radius: 20.0,
            top_alpha: 0.12,
            press_fill_alpha: 0.14,
            press_inset: 1.5,
            corner_radius: 0.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Analytic damped spring used for spring-based chrome motion.
// ---------------------------------------------------------------------------

/// Default chrome-motion spring: a quick, calm response that settles in
/// roughly a third of a second with minimal overshoot.
pub const MOTION_OMEGA: f64 = 26.0;
pub const MOTION_ZETA: f64 = 0.84;

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    value: f64,
    velocity: f64,
    target: f64,
    omega: f64,
    zeta: f64,
    eps_value: f64,
    eps_velocity: f64,
}

impl Spring {
    /// Layout spring with point-scale settling tolerances.
    pub fn new(value: f64, omega: f64, zeta: f64) -> Self {
        Self::with_tolerance(value, omega, zeta, 0.25, 2.0)
    }

    pub fn with_tolerance(
        value: f64,
        omega: f64,
        zeta: f64,
        eps_value: f64,
        eps_velocity: f64,
    ) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            omega: omega.max(0.001),
            zeta: zeta.max(0.0),
            eps_value: eps_value.max(0.0),
            eps_velocity: eps_velocity.max(0.0),
        }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    #[cfg(test)]
    pub fn velocity(&self) -> f64 {
        self.velocity
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() <= self.eps_value
            && self.velocity.abs() <= self.eps_velocity
    }

    /// Retarget without disturbing the current value or velocity, so
    /// mid-flight retargets blend smoothly instead of snapping.
    pub fn set_target(&mut self, target: f64) {
        self.target = target;
    }

    pub fn snap_to(&mut self, value: f64) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn snap_to_target(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }

    /// Advance by `dt` seconds with the closed-form damped-oscillator
    /// solution, so the motion is frame-rate independent and never unstable.
    pub fn step(&mut self, dt: f64) {
        if self.is_settled() {
            self.snap_to_target();
            return;
        }
        if dt <= 0.0 {
            return;
        }
        // The analytic solution is exact for any positive step; cap extreme
        // gaps only to keep the arithmetic well conditioned.
        let dt = dt.min(0.1);
        let w = self.omega;
        let z = self.zeta;
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        let (x, v) = if (z - 1.0).abs() < 1e-4 {
            let e = (-w * dt).exp();
            let c = v0 + w * x0;
            ((x0 + c * dt) * e, (v0 - c * w * dt) * e)
        } else if z < 1.0 {
            let wd = w * (1.0 - z * z).sqrt();
            let e = (-z * w * dt).exp();
            let a = x0;
            let b = (v0 + z * w * x0) / wd;
            let cos = (wd * dt).cos();
            let sin = (wd * dt).sin();
            (
                e * (a * cos + b * sin),
                e * ((b * wd - z * w * a) * cos - (a * wd + z * w * b) * sin),
            )
        } else {
            let s = (z * z - 1.0).sqrt();
            let r1 = -w * (z - s);
            let r2 = -w * (z + s);
            let c1 = (v0 - r2 * x0) / (r1 - r2);
            let c2 = x0 - c1;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };
        self.value = self.target + x;
        self.velocity = v;
        if self.is_settled() {
            self.snap_to_target();
        }
    }
}

/// Four independent springs for animating a rectangle's frame.
#[derive(Clone, Copy, Debug)]
pub struct SpringRect {
    x: Spring,
    y: Spring,
    width: Spring,
    height: Spring,
}

impl SpringRect {
    pub fn new(rect: NSRect, omega: f64, zeta: f64) -> Self {
        Self {
            x: Spring::new(rect.origin.x, omega, zeta),
            y: Spring::new(rect.origin.y, omega, zeta),
            width: Spring::new(rect.size.width, omega, zeta),
            height: Spring::new(rect.size.height, omega, zeta),
        }
    }

    pub fn rect(&self) -> NSRect {
        NSRect::new(
            NSPoint::new(self.x.value(), self.y.value()),
            NSSize::new(
                self.width.value().max(0.0),
                self.height.value().max(0.0),
            ),
        )
    }

    pub fn is_settled(&self) -> bool {
        self.x.is_settled()
            && self.y.is_settled()
            && self.width.is_settled()
            && self.height.is_settled()
    }

    pub fn set_target(&mut self, rect: NSRect) {
        self.x.set_target(rect.origin.x);
        self.y.set_target(rect.origin.y);
        self.width.set_target(rect.size.width);
        self.height.set_target(rect.size.height);
    }

    pub fn target_rect(&self) -> NSRect {
        NSRect::new(
            NSPoint::new(self.x.target(), self.y.target()),
            NSSize::new(
                self.width.target().max(0.0),
                self.height.target().max(0.0),
            ),
        )
    }

    pub fn snap_to(&mut self, rect: NSRect) {
        self.x.snap_to(rect.origin.x);
        self.y.snap_to(rect.origin.y);
        self.width.snap_to(rect.size.width);
        self.height.snap_to(rect.size.height);
    }

    pub fn snap_to_target(&mut self) {
        self.x.snap_to_target();
        self.y.snap_to_target();
        self.width.snap_to_target();
        self.height.snap_to_target();
    }

    pub fn step(&mut self, dt: f64) -> NSRect {
        self.x.step(dt);
        self.y.step(dt);
        self.width.step(dt);
        self.height.step(dt);
        self.rect()
    }
}

fn inset_rect(rect: NSRect, dx: f64, dy: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x + dx, rect.origin.y + dy),
        NSSize::new(
            (rect.size.width - 2.0 * dx).max(0.0),
            (rect.size.height - 2.0 * dy).max(0.0),
        ),
    )
}

// ---------------------------------------------------------------------------
// FxState: the animation + drawing shared by overlays and icon buttons.
// ---------------------------------------------------------------------------

pub struct FxState {
    style: FxStyle,
    hover_target: bool,
    hover: f64,
    press_held: bool,
    /// True while a click pulse is still building toward its peak. Once the
    /// pulse crosses the peak it clears, so the surface eases back to rest.
    press_pulsing: bool,
    press: f64,
    pointer: NSPoint,
    pointer_target: NSPoint,
    pointer_valid: bool,
}

impl FxState {
    fn new(style: FxStyle) -> Self {
        Self {
            style,
            hover_target: false,
            hover: 0.0,
            press_held: false,
            press_pulsing: false,
            press: 0.0,
            pointer: NSPoint::new(0.0, 0.0),
            pointer_target: NSPoint::new(0.0, 0.0),
            pointer_valid: false,
        }
    }

    fn set_style(&mut self, style: FxStyle) {
        self.style = style;
    }

    fn set_hovered(&mut self, hovered: bool, bounds: NSRect) {
        if self.hover_target == hovered {
            return;
        }
        self.hover_target = hovered;
        util::debug_log(if hovered {
            "fx: hover enter"
        } else {
            "fx: hover exit"
        });
        if hovered && !self.pointer_valid {
            let center = NSPoint::new(bounds.size.width / 2.0, bounds.size.height / 2.0);
            self.pointer = center;
            self.pointer_target = center;
            self.pointer_valid = true;
        }
    }

    fn set_pointer(&mut self, point: NSPoint) {
        if !self.pointer_valid {
            self.pointer = point;
            self.pointer_valid = true;
        }
        self.pointer_target = point;
    }

    fn set_pressed(&mut self, pressed: bool) {
        self.press_held = pressed;
        if pressed {
            self.press_pulsing = false;
        }
    }

    /// A quick press-and-release pulse for clicks that aren't NSButton mouse
    /// tracking (tabs, the address pill, and the address text field).
    fn pulse_press(&mut self) {
        self.press_pulsing = true;
    }

    fn press_goal(&self) -> f64 {
        if self.press_held || self.press_pulsing {
            1.0
        } else {
            0.0
        }
    }

    fn needs_timer(&self) -> bool {
        let hover_goal = if self.hover_target { 1.0 } else { 0.0 };
        let pointer_moving = self.hover > 0.0
            && self.pointer_valid
            && (self.pointer.x - self.pointer_target.x).abs()
                + (self.pointer.y - self.pointer_target.y).abs()
                > 0.0001;
        self.hover != hover_goal || self.press != self.press_goal() || pointer_moving
    }

    /// Jump straight to the resting state for the current targets. Used when
    /// Reduce Motion is on or the view is being dismissed from its window.
    fn finish(&mut self) {
        self.hover = if self.hover_target { 1.0 } else { 0.0 };
        self.press = if self.press_held { 1.0 } else { 0.0 };
        self.press_pulsing = false;
        if self.pointer_valid {
            self.pointer = self.pointer_target;
        }
    }

    /// Drop any hover/press state when the window is hidden or minimized so
    /// nothing stays visually stuck and no timer keeps running.
    fn reset(&mut self) {
        self.hover_target = false;
        self.hover = 0.0;
        self.press_held = false;
        self.press_pulsing = false;
        self.press = 0.0;
        self.pointer_target = self.pointer;
    }

    fn tick(&mut self) {
        let hover_goal = if self.hover_target { 1.0 } else { 0.0 };
        self.hover += (hover_goal - self.hover) * if hover_goal > self.hover { 0.28 } else { 0.20 };
        if (hover_goal - self.hover).abs() < 0.003 {
            self.hover = hover_goal;
        }

        let press_goal = self.press_goal();
        self.press += (press_goal - self.press) * if press_goal > self.press { 0.45 } else { 0.22 };
        if (press_goal - self.press).abs() < 0.003 {
            self.press = press_goal;
        }
        // End a click pulse once it reaches its peak so the next frames ease
        // the surface back down, even when a fresh click interrupts the decay.
        if self.press_pulsing && !self.press_held && self.press >= 0.72 {
            self.press_pulsing = false;
        }

        if self.pointer_valid {
            let target = self.pointer_target;
            let dx = target.x - self.pointer.x;
            let dy = target.y - self.pointer.y;
            if dx.abs() + dy.abs() > 0.2 {
                self.pointer.x += dx * 0.32;
                self.pointer.y += dy * 0.32;
            } else {
                self.pointer = target;
            }
        }
    }

    /// Draw the current effect into `bounds`. `flipped` selects whether the top
    /// edge is at `minY` (flipped views) or `maxY` (NSButton).
    fn draw(&self, bounds: NSRect, flipped: bool) {
        let style = self.style;
        let hover = self.hover.clamp(0.0, 1.0);
        let press = self.press.clamp(0.0, 1.0);
        if hover <= 0.002 && press <= 0.002 {
            return;
        }

        let w = bounds.size.width;
        let h = bounds.size.height;
        if w <= 2.0 || h <= 2.0 {
            return;
        }

        // Pressed glass compresses slightly inward.
        let inset = style.press_inset * press;
        let rect = inset_rect(bounds, inset, inset);
        let radius = if style.corner_radius > 0.0 {
            style
                .corner_radius
                .min(rect.size.height / 2.0)
                .min(rect.size.width / 2.0)
        } else {
            rect.size.height.min(rect.size.width) / 2.0
        };
        let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius);
        let hover_eff = hover * (1.0 - 0.28 * press);

        // Neutral hover fill (adaptive through labelColor).
        let neutral = style.fill_alpha * hover_eff;
        if neutral > 0.001 {
            NSColor::labelColor().colorWithAlphaComponent(neutral).setFill();
            path.fill();
        }

        // White wash while pressed.
        let wash = style.press_fill_alpha * press;
        if wash > 0.001 {
            NSColor::whiteColor().colorWithAlphaComponent(wash).setFill();
            path.fill();
        }

        // Visual upper half, accounting for the view's coordinate system so
        // overlays and NSButton-based buttons highlight the same edge.
        let upper = if flipped {
            NSRect::new(bounds.origin, NSSize::new(w, h * 0.52))
        } else {
            NSRect::new(
                NSPoint::new(bounds.origin.x, bounds.origin.y + h * 0.48),
                NSSize::new(w, h * 0.52),
            )
        };

        // Pointer-following specular highlight, clipped to the surface shape.
        let sheen = style.sheen_alpha * hover * (0.8 + 0.32 * press);
        if sheen > 0.002 {
            let center = if self.pointer_valid {
                let p = self.pointer;
                NSPoint::new(
                    p.x.clamp(rect.origin.x, rect.origin.x + rect.size.width),
                    p.y.clamp(rect.origin.y, rect.origin.y + rect.size.height),
                )
            } else {
                NSPoint::new(
                    rect.origin.x + rect.size.width / 2.0,
                    rect.origin.y + rect.size.height / 2.0,
                )
            };
            let start = NSColor::whiteColor().colorWithAlphaComponent(sheen.min(0.65));
            let end = NSColor::whiteColor().colorWithAlphaComponent(0.0);
            if let Some(gradient) =
                NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &start, &end)
            {
                NSGraphicsContext::saveGraphicsState_class();
                path.addClip();
                gradient.drawFromCenter_radius_toCenter_radius_options(
                    center,
                    0.0,
                    center,
                    style.sheen_radius.max(h * 0.85),
                    NSGradientDrawingOptions::DrawsAfterEndingLocation,
                );
                NSGraphicsContext::restoreGraphicsState_class();
            }
        }

        // Interactive rim: only while hovered or pressed; never at rest.
        let rim = style.rim_alpha * hover_eff + 0.14 * press;
        if rim > 0.002 && radius > 1.5 {
            let rim_rect = inset_rect(rect, 0.5, 0.5);
            let rim_radius = (radius - 0.5).max(0.0);
            let rim_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                rim_rect,
                rim_radius,
                rim_radius,
            );
            NSColor::whiteColor().colorWithAlphaComponent(rim.min(0.75)).setStroke();
            rim_path.setLineWidth(1.0);
            rim_path.stroke();
        }

        // Top-edge specular highlight, clipped to the visual upper half.
        let top = style.top_alpha * hover_eff + 0.08 * press;
        if top > 0.002 && radius > 2.0 {
            NSGraphicsContext::saveGraphicsState_class();
            NSBezierPath::bezierPathWithRect(upper).addClip();
            let top_rect = inset_rect(rect, 1.2, 1.2);
            let top_radius = (radius - 1.2).max(0.0);
            let top_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                top_rect, top_radius, top_radius,
            );
            NSColor::whiteColor().colorWithAlphaComponent(top.min(0.7)).setStroke();
            top_path.setLineWidth(1.25);
            top_path.stroke();
            NSGraphicsContext::restoreGraphicsState_class();
        }
    }
}

// ---------------------------------------------------------------------------
// LiquidFxView: click-transparent overlay for native glass surfaces.
// ---------------------------------------------------------------------------

pub struct LiquidFxIvars {
    state: RefCell<FxState>,
    timer: RefCell<Option<Retained<NSTimer>>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = LiquidFxIvars]
    pub struct LiquidFxView;

    impl LiquidFxView {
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
            self.ivars().state.borrow().draw(self.bounds(), true);
        }

        #[unsafe(method(viewWillMoveToWindow:))]
        fn view_will_move_to_window(&self, new_window: Option<&NSWindow>) {
            let _: () = unsafe { msg_send![super(self), viewWillMoveToWindow: new_window] };
            if new_window.is_none() {
                self.stop_timer();
            }
        }

        #[unsafe(method(fxTick:))]
        fn fx_tick(&self, _timer: &NSTimer) {
            self.tick();
        }
    }

    unsafe impl NSObjectProtocol for LiquidFxView {}
);

impl LiquidFxView {
    pub fn new(mtm: MainThreadMarker, style: FxStyle) -> Retained<Self> {
        let ivars = LiquidFxIvars {
            state: RefCell::new(FxState::new(style)),
            timer: RefCell::new(None),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(40.0, 40.0))
            ]
        }
    }

    pub fn set_style(&self, style: FxStyle) {
        self.ivars().state.borrow_mut().set_style(style);
        self.setNeedsDisplay(true);
    }

    pub fn set_hovered(&self, hovered: bool) {
        self.ivars()
            .state
            .borrow_mut()
            .set_hovered(hovered, self.bounds());
        self.setNeedsDisplay(true);
        self.resume_if_needed();
    }

    pub fn set_pointer(&self, point: NSPoint) {
        let mut state = self.ivars().state.borrow_mut();
        state.set_pointer(point);
        let active = state.hover_target && state.needs_timer();
        drop(state);
        if active {
            self.ensure_timer();
        }
    }

    /// Play a short press-and-release pulse.
    pub fn pulse_press(&self) {
        self.ivars().state.borrow_mut().pulse_press();
        self.resume_if_needed();
    }

    fn resume_if_needed(&self) {
        if self.ivars().state.borrow().needs_timer() {
            self.ensure_timer();
        }
    }

    fn ensure_timer(&self) {
        if self.ivars().timer.borrow().is_some() {
            return;
        }
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                1.0 / 60.0,
                util::any_ref(self),
                sel!(fxTick:),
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

    fn tick(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        if util::effects_should_finish(self, mtm) {
            {
                let mut state = self.ivars().state.borrow_mut();
                if util::reduce_motion() {
                    state.finish();
                } else {
                    state.reset();
                }
            }
            self.setNeedsDisplay(true);
            self.stop_timer();
            return;
        }
        {
            let mut state = self.ivars().state.borrow_mut();
            state.tick();
        }
        self.setNeedsDisplay(true);
        if !self.ivars().state.borrow().needs_timer() {
            self.stop_timer();
        }
    }

    /// Jump straight to the resting state and stop any running timer.
    pub fn finish_animation(&self) {
        self.ivars().state.borrow_mut().finish();
        self.setNeedsDisplay(true);
        self.stop_timer();
    }
}

// ---------------------------------------------------------------------------
// LiquidButton: NSButton that draws the effect behind its image.
// ---------------------------------------------------------------------------

pub struct LiquidButtonIvars {
    state: RefCell<FxState>,
    timer: RefCell<Option<Retained<NSTimer>>>,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = LiquidButtonIvars]
    pub struct LiquidButton;

    impl LiquidButton {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty_rect: NSRect) {
            // Draw the glass effect first, then let NSButton draw its image on
            // top so the sheen never washes out the symbol.
            self.ivars().state.borrow().draw(self.bounds(), false);
            let _: () = unsafe { msg_send![super(self), drawRect: dirty_rect] };
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            if !self.isEnabled() {
                return;
            }
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let mut state = self.ivars().state.borrow_mut();
            state.set_pointer(point);
            state.set_hovered(true, self.bounds());
            drop(state);
            self.resume_and_redraw();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().state.borrow_mut().set_hovered(false, self.bounds());
            self.resume_and_redraw();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if !self.isEnabled() {
                return;
            }
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let mut state = self.ivars().state.borrow_mut();
            state.set_pointer(point);
            // A button can become enabled while the pointer is already resting
            // on it (Back/Forward after a navigation); a small move should
            // pick the hover state back up without requiring an exit first.
            state.set_hovered(true, self.bounds());
            let active = state.hover_target && state.needs_timer();
            drop(state);
            self.mark_dirty();
            if active {
                self.ensure_timer();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if !self.isEnabled() {
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
                return;
            }
            self.ivars().state.borrow_mut().set_pressed(true);
            self.resume_and_redraw();
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            self.ivars().state.borrow_mut().set_pressed(false);
            self.resume_and_redraw();
        }

        #[unsafe(method(setEnabled:))]
        fn set_enabled(&self, enabled: bool) {
            let _: () = unsafe { msg_send![super(self), setEnabled: enabled] };
            if !enabled {
                let mut state = self.ivars().state.borrow_mut();
                state.set_pressed(false);
                state.set_hovered(false, self.bounds());
                drop(state);
                self.resume_and_redraw();
            }
        }

        #[unsafe(method(viewWillMoveToWindow:))]
        fn view_will_move_to_window(&self, new_window: Option<&NSWindow>) {
            let _: () = unsafe { msg_send![super(self), viewWillMoveToWindow: new_window] };
            if new_window.is_none() {
                self.stop_timer();
            }
        }

        #[unsafe(method(fxTick:))]
        fn fx_tick(&self, _timer: &NSTimer) {
            self.tick();
        }
    }

    unsafe impl NSObjectProtocol for LiquidButton {}
);

impl LiquidButton {
    /// Build a borderless image button that draws a pointer-reactive Liquid
    /// Glass effect behind its SF Symbol. The button tracks hover itself.
    pub fn new_with_image(
        mtm: MainThreadMarker,
        image: &NSImage,
        tooltip: &str,
        target: &AnyObject,
        action: Sel,
        style: FxStyle,
    ) -> Retained<Self> {
        Self::build(mtm, image, tooltip, target, action, style, true)
    }

    /// Build the same button without its own tracking area. The enclosing view
    /// drives hover through `fx_hover_at` / `fx_hover_end`, which avoids nested
    /// tracking areas when the button appears under a stationary pointer (for
    /// example a tab's close button revealed on hover).
    pub fn new_passive_with_image(
        mtm: MainThreadMarker,
        image: &NSImage,
        tooltip: &str,
        target: &AnyObject,
        action: Sel,
        style: FxStyle,
    ) -> Retained<Self> {
        Self::build(mtm, image, tooltip, target, action, style, false)
    }

    fn build(
        mtm: MainThreadMarker,
        image: &NSImage,
        tooltip: &str,
        target: &AnyObject,
        action: Sel,
        style: FxStyle,
        track_hover: bool,
    ) -> Retained<Self> {
        let ivars = LiquidButtonIvars {
            state: RefCell::new(FxState::new(style)),
            timer: RefCell::new(None),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let button: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(32.0, 32.0))
            ]
        };
        button.setBordered(false);
        button.setImagePosition(NSCellImagePosition::ImageOnly);
        button.setImage(Some(image));
        unsafe {
            button.setTarget(Some(target));
            button.setAction(Some(action));
        }
        button.setToolTip(Some(&util::nsstr(tooltip)));
        // Use the readable tooltip (for example "New Tab") as the VoiceOver
        // label instead of the SF Symbol's raw accessibility name.
        let label = util::nsstr(tooltip);
        let _: () = unsafe { msg_send![&*button, setAccessibilityLabel: &*label] };

        if track_hover {
            let options = NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::ActiveInKeyWindow
                | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSRect::default(),
                    options,
                    Some(util::any_ref(&*button)),
                    None,
                )
            };
            button.addTrackingArea(&area);
        }
        button
    }

    /// Drive the hover effect from an enclosing view (passive buttons).
    pub fn fx_hover_at(&self, point: NSPoint) {
        let mut state = self.ivars().state.borrow_mut();
        state.set_pointer(point);
        state.set_hovered(true, self.bounds());
        drop(state);
        self.resume_and_redraw();
    }

    /// End an externally driven hover (passive buttons).
    pub fn fx_hover_end(&self) {
        self.ivars().state.borrow_mut().set_hovered(false, self.bounds());
        self.resume_and_redraw();
    }

    fn mark_dirty(&self) {
        // NSControl declares a zero-argument deprecated `setNeedsDisplay`;
        // send NSView's `setNeedsDisplay:` directly to invalidate the button.
        let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
    }

    fn resume_and_redraw(&self) {
        self.mark_dirty();
        if self.ivars().state.borrow().needs_timer() {
            self.ensure_timer();
        }
    }

    fn ensure_timer(&self) {
        if self.ivars().timer.borrow().is_some() {
            return;
        }
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                1.0 / 60.0,
                util::any_ref(self),
                sel!(fxTick:),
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

    fn tick(&self) {
        let mtm = MainThreadMarker::new().expect("main thread");
        if util::effects_should_finish(self, mtm) {
            {
                let mut state = self.ivars().state.borrow_mut();
                if util::reduce_motion() {
                    state.finish();
                } else {
                    state.reset();
                }
            }
            self.mark_dirty();
            self.stop_timer();
            return;
        }
        {
            let mut state = self.ivars().state.borrow_mut();
            state.tick();
        }
        self.mark_dirty();
        if !self.ivars().state.borrow().needs_timer() {
            self.stop_timer();
        }
    }

    /// Jump straight to the resting state and stop any running timer.
    pub fn finish_animation(&self) {
        self.ivars().state.borrow_mut().finish();
        self.mark_dirty();
        self.stop_timer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(state: &mut FxState, limit: usize) -> usize {
        let mut ticks = 0;
        while state.needs_timer() && ticks < limit {
            state.tick();
            ticks += 1;
        }
        ticks
    }

    #[test]
    fn press_pulse_peaks_then_rests() {
        let mut state = FxState::new(FxStyle::glass(120.0));
        state.pulse_press();
        assert!(state.needs_timer());
        let mut peak = 0.0_f64;
        let mut ticks = 0;
        while state.needs_timer() && ticks < 200 {
            state.tick();
            peak = peak.max(state.press);
            ticks += 1;
        }
        assert!(!state.needs_timer(), "pulse should settle");
        assert!(peak >= 0.7 && peak <= 1.0, "peak={peak}");
        assert_eq!(state.press, 0.0);
    }

    #[test]
    fn repeated_pulses_settle() {
        let mut state = FxState::new(FxStyle::icon());
        state.pulse_press();
        for _ in 0..4 {
            state.tick();
        }
        assert!(state.press > 0.0);
        state.pulse_press(); // restart mid-pulse
        for _ in 0..30 {
            state.tick();
        }
        state.pulse_press(); // interrupt the decay
        assert!(settle(&mut state, 200) < 200, "repeated pulses should settle");
        assert_eq!(state.press, 0.0);
    }

    #[test]
    fn held_press_stays_until_released() {
        let mut state = FxState::new(FxStyle::icon());
        state.set_pressed(true);
        for _ in 0..40 {
            state.tick();
        }
        assert_eq!(state.press, 1.0);
        assert!(!state.needs_timer());
        state.set_pressed(false);
        settle(&mut state, 200);
        assert_eq!(state.press, 0.0);
        assert!(!state.needs_timer());
    }

    #[test]
    fn hover_fades_and_settles() {
        let bounds = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(230.0, 30.0));
        let mut state = FxState::new(FxStyle::subtle());
        state.set_pointer(NSPoint::new(50.0, 15.0));
        state.set_hovered(true, bounds);
        for _ in 0..20 {
            state.tick();
        }
        assert!(state.hover > 0.9);
        state.set_hovered(false, bounds);
        settle(&mut state, 200);
        assert_eq!(state.hover, 0.0);
        assert!(!state.needs_timer());
    }

    #[test]
    fn spring_converges_without_snap_and_is_stable() {
        // Fine tolerances so the test can observe convergence precisely.
        let mut s = Spring::with_tolerance(0.0, MOTION_OMEGA, MOTION_ZETA, 0.001, 0.01);
        s.set_target(230.0);
        assert!(!s.is_settled());
        let mut ticks = 0;
        let mut max = 0.0_f64;
        while !s.is_settled() && ticks < 240 {
            s.step(1.0 / 60.0);
            max = max.max(s.value());
            ticks += 1;
            assert!(s.value().is_finite());
        }
        assert!(ticks < 90, "spring took {ticks} ticks");
        assert!((s.value() - 230.0).abs() < 1e-9);
        assert_eq!(s.velocity(), 0.0);
        // A calm spring should not overshoot noticeably past the target.
        assert!(max < 236.0, "overshoot too large: max={max}");
        // Stepping a settled spring is a no-op.
        s.step(1.0 / 60.0);
        assert_eq!(s.value(), 230.0);
    }

    #[test]
    fn spring_retarget_mid_flight_keeps_velocity_and_settles() {
        let mut s = Spring::new(0.0, MOTION_OMEGA, MOTION_ZETA);
        s.set_target(300.0);
        for _ in 0..6 {
            s.step(1.0 / 60.0);
        }
        let before = s.value();
        assert!(before > 0.0 && before < 300.0);
        s.set_target(120.0);
        assert_eq!(s.value(), before, "retarget must not snap the value");
        let mut ticks = 0;
        while !s.is_settled() && ticks < 240 {
            s.step(1.0 / 60.0);
            ticks += 1;
        }
        assert!(s.is_settled());
        assert_eq!(s.value(), 120.0);
    }

    #[test]
    fn critically_damped_and_overdamped_springs_settle() {
        for zeta in [1.0_f64, 1.6] {
            let mut s = Spring::with_tolerance(0.0, 24.0, zeta, 0.001, 0.01);
            s.set_target(-40.0);
            let mut ticks = 0;
            while !s.is_settled() && ticks < 300 {
                s.step(1.0 / 60.0);
                ticks += 1;
            }
            assert!(s.is_settled(), "zeta={zeta} did not settle");
            assert_eq!(s.value(), -40.0);
            if zeta > 1.0 {
                // Overdamped springs never cross their target.
                assert!(s.value() >= -40.0);
            }
        }
    }

    #[test]
    fn spring_rect_interpolates_and_snaps() {
        let from = NSRect::new(NSPoint::new(10.0, 5.0), NSSize::new(100.0, 30.0));
        let to = NSRect::new(NSPoint::new(260.0, 5.0), NSSize::new(180.0, 30.0));
        let mut sr = SpringRect::new(from, MOTION_OMEGA, MOTION_ZETA);
        assert!(sr.is_settled());
        sr.set_target(to);
        let mut ticks = 0;
        while !sr.is_settled() && ticks < 240 {
            let r = sr.step(1.0 / 60.0);
            assert!(r.origin.x.is_finite() && r.size.width >= 0.0);
            ticks += 1;
        }
        assert!(sr.is_settled());
        let r = sr.rect();
        assert_eq!(r.origin.x, to.origin.x);
        assert_eq!(r.size.width, to.size.width);
        sr.snap_to(from);
        assert_eq!(sr.rect().origin.x, from.origin.x);
        sr.set_target(to);
        sr.snap_to_target();
        assert_eq!(sr.rect().size.width, to.size.width);
    }
}
