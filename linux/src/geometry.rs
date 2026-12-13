//! Where the photograph sits on screen, and how it moves.
//!
//! A port of `ImageCanvasView`'s geometry. Everything is in physical pixels;
//! `scale` is screen pixels per image pixel, so 1.0 is "actual size".
//!
//! The model (`scale`, `center`, `turns`) is always the final answer. What is
//! drawn is `presented()`, which eases toward the model, so a click that
//! starts a zoom in the middle of an animation reads correctly: the animation
//! simply stops being the thing on screen.

use crate::anim::{self, Curve, Tween};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w - 2.0 * dx, self.h - 2.0 * dy)
    }
    pub fn mid(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// What is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Presented {
    pub scale: f32,
    pub cx: f32,
    pub cy: f32,
    /// Radians; may run past 2π, so a turn always animates the short way.
    pub angle: f32,
}

pub struct View {
    pub bounds: (f32, f32),
    pub insets: Insets,
    /// Native pixel size of the photograph, upright (EXIF orientation applied).
    image: (f32, f32),
    /// Quarter turns the user has applied, cumulative so animation knows the
    /// direction; `turns()` is the normalised value.
    turns_total: i32,
    pub scale: f32,
    pub center: (f32, f32),
    pub fitted: bool,
    /// Fit never enlarges past one image pixel per logical pixel.
    pub max_fit_scale: f32,

    // Smooth wheel zoom: the wheel moves `target`, each frame walks toward it.
    target_scale: f32,
    zoom_anchor: (f32, f32),
    smoothing: bool,

    // Presentation.
    from: Presented,
    to: Presented,
    blend: Tween,
}

pub const MIN_SCALE: f32 = 0.02;
pub const MAX_SCALE: f32 = 32.0;

/// Share of the photograph that must stay on screen when dragged aside.
const KEPT_ON_SCREEN: f32 = 0.30;

impl View {
    pub fn new() -> Self {
        let p = Presented { scale: 1.0, cx: 0.0, cy: 0.0, angle: 0.0 };
        View {
            bounds: (0.0, 0.0),
            insets: Insets::default(),
            image: (0.0, 0.0),
            turns_total: 0,
            scale: 1.0,
            center: (0.0, 0.0),
            fitted: true,
            max_fit_scale: 1.0,
            target_scale: 1.0,
            zoom_anchor: (0.0, 0.0),
            smoothing: false,
            from: p,
            to: p,
            blend: Tween::fixed(1.0),
        }
    }

    pub fn has_image(&self) -> bool {
        self.image.0 > 0.0 && self.image.1 > 0.0
    }

    pub fn image_size(&self) -> (f32, f32) {
        self.image
    }

    pub fn turns(&self) -> i32 {
        self.turns_total.rem_euclid(4)
    }

    /// Size as you look at it: swapped while turned on its side.
    pub fn rotated_size(&self) -> (f32, f32) {
        if self.turns() % 2 == 0 { self.image } else { (self.image.1, self.image.0) }
    }

    pub fn displayed_size(&self) -> (f32, f32) {
        let (w, h) = self.rotated_size();
        (w * self.scale, h * self.scale)
    }

    pub fn displayed_rect(&self) -> Rect {
        let (w, h) = self.displayed_size();
        Rect::new(self.center.0 - w / 2.0, self.center.1 - h / 2.0, w, h)
    }

    pub fn content_rect(&self) -> Rect {
        let i = self.insets;
        Rect::new(
            i.left,
            i.top,
            (self.bounds.0 - i.left - i.right).max(1.0),
            (self.bounds.1 - i.top - i.bottom).max(1.0),
        )
    }

    pub fn fit_scale(&self) -> f32 {
        if !self.has_image() {
            return 1.0;
        }
        let avail = self.content_rect();
        let (w, h) = self.rotated_size();
        (avail.w / w).min(avail.h / h).min(self.max_fit_scale)
    }

    pub fn is_actual_size(&self) -> bool {
        self.has_image() && (self.scale - 1.0).abs() < 0.005
    }

    /// Shows a new photograph. `keep_zoom` holds the scale and centre when
    /// a sharper copy of the *same* photograph replaces the preview.
    pub fn set_image(&mut self, width: f32, height: f32, keep_zoom: bool) {
        let same = (self.image.0 - width).abs() < 0.5 && (self.image.1 - height).abs() < 0.5;
        self.image = (width, height);
        if keep_zoom && same {
            return;
        }
        self.end_smooth_zoom();
        self.turns_total = 0;
        self.fit(false);
    }

    pub fn clear_image(&mut self) {
        self.image = (0.0, 0.0);
        self.turns_total = 0;
    }

    pub fn set_turns(&mut self, turns: i32) {
        self.turns_total = turns;
        if self.fitted { self.fit(false) } else { self.apply(false) }
    }

    /// Re-lays-out after a resize or an inset change.
    pub fn relayout(&mut self) {
        if self.fitted { self.fit(false) } else { self.apply(false) }
    }

    pub fn fit(&mut self, animated: bool) {
        self.end_smooth_zoom();
        self.fitted = true;
        self.scale = self.fit_scale();
        self.target_scale = self.scale;
        self.center = self.content_rect().mid();
        self.apply(animated);
    }

    pub fn actual_size(&mut self, animated: bool) {
        self.end_smooth_zoom();
        self.fitted = false;
        let mid = (self.bounds.0 / 2.0, self.bounds.1 / 2.0);
        self.set_scale(1.0, mid, animated);
        self.target_scale = self.scale;
    }

    /// The image point under `anchor` stays under `anchor`. That is the whole
    /// difference between zoom that feels intentional and zoom that fights you.
    fn set_scale(&mut self, target: f32, anchor: (f32, f32), animated: bool) {
        if !self.has_image() {
            return;
        }
        let clamped = target.clamp(MIN_SCALE, MAX_SCALE);
        if clamped == self.scale {
            return;
        }
        let factor = clamped / self.scale;
        self.center = (
            anchor.0 + (self.center.0 - anchor.0) * factor,
            anchor.1 + (self.center.1 - anchor.1) * factor,
        );
        self.scale = clamped;
        self.apply(animated);
    }

    /// Stepped zoom for keys and buttons.
    pub fn zoom_by(&mut self, factor: f32, anchor: (f32, f32)) {
        self.end_smooth_zoom();
        self.fitted = false;
        let target = self.scale * factor;
        self.set_scale(target, anchor, true);
        self.target_scale = self.scale;
    }

    /// Fit ⇄ 1:1, anchored where you clicked, so double-clicking a face zooms
    /// to that face.
    pub fn toggle_zoom(&mut self, anchor: (f32, f32)) {
        if self.fitted {
            self.end_smooth_zoom();
            self.fitted = false;
            self.set_scale(1.0, anchor, true);
            self.target_scale = self.scale;
        } else {
            self.fit(true);
        }
    }

    pub fn rotate(&mut self, turns: i32) {
        if !self.has_image() {
            return;
        }
        self.turns_total += turns;
        if self.fitted { self.fit(true) } else { self.apply(true) }
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.end_smooth_zoom();
        self.fitted = false;
        self.center.0 += dx;
        self.center.1 += dy;
        self.apply(false);
    }

    /// Picasa's zoom was continuous: each wheel notch nudges a target and the
    /// view eases toward it every frame.
    pub fn zoom_smoothly(&mut self, factor: f32, anchor: (f32, f32)) {
        if !self.has_image() {
            return;
        }
        if !self.smoothing {
            self.target_scale = self.scale;
        }
        self.target_scale = (self.target_scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        self.zoom_anchor = anchor;
        self.fitted = false;
        if anim::reduce_motion() {
            let t = self.target_scale;
            self.set_scale(t, anchor, false);
            return;
        }
        self.smoothing = true;
    }

    /// Advances smooth zoom by `dt` seconds. Returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.smoothing {
            return false;
        }
        let remaining = self.target_scale - self.scale;
        if remaining.abs() <= self.scale * 0.002 {
            let (t, a) = (self.target_scale, self.zoom_anchor);
            self.set_scale(t, a, false);
            self.end_smooth_zoom();
            return false;
        }
        // Casa moves 30 % of the way per 60 Hz frame; the same feel at any
        // refresh rate.
        let k = 1.0 - (0.70f32).powf((dt * 60.0).clamp(0.0, 6.0));
        let (s, a) = (self.scale + remaining * k, self.zoom_anchor);
        self.set_scale(s, a, false);
        true
    }

    pub fn is_smoothing(&self) -> bool {
        self.smoothing
    }

    pub fn end_smooth_zoom(&mut self) {
        self.smoothing = false;
    }

    /// Keeps the photograph from being dragged off screen. The permitted range
    /// is the *union* of "still covers the view" and "a fair share is still
    /// visible"; taken separately they disagree violently at the moment the
    /// image grows past the viewport.
    fn constrained_center(&self) -> (f32, f32) {
        let (w, h) = self.displayed_size();
        let clamp = |value: f32, size: f32, viewport: f32| {
            let half = size / 2.0;
            let keep = size * KEPT_ON_SCREEN;
            let lower = (viewport - half).min(keep - half);
            let upper = half.max(viewport - keep + half);
            value.clamp(lower.min(upper), upper.max(lower))
        };
        (clamp(self.center.0, w, self.bounds.0), clamp(self.center.1, h, self.bounds.1))
    }

    fn model(&self) -> Presented {
        Presented {
            scale: self.scale,
            cx: self.center.0,
            cy: self.center.1,
            angle: self.turns_total as f32 * std::f32::consts::FRAC_PI_2,
        }
    }

    fn apply(&mut self, animated: bool) {
        if !self.has_image() {
            return;
        }
        self.center = self.constrained_center();
        let to = self.model();
        if animated && !anim::reduce_motion() {
            self.from = self.presented();
            self.to = to;
            self.blend = Tween::fixed(0.0);
            self.blend.retarget(1.0, anim::dur(0.18), Curve::EASE_OUT);
        } else {
            self.from = to;
            self.to = to;
            self.blend = Tween::fixed(1.0);
        }
    }

    pub fn presented(&self) -> Presented {
        let t = self.blend.value();
        if t >= 1.0 {
            return self.to;
        }
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        // Scale eases geometrically, so a big zoom does not race through the
        // small end and crawl at the large end.
        let scale = (self.from.scale.ln() + (self.to.scale.ln() - self.from.scale.ln()) * t).exp();
        Presented {
            scale,
            cx: lerp(self.from.cx, self.to.cx),
            cy: lerp(self.from.cy, self.to.cy),
            angle: lerp(self.from.angle, self.to.angle),
        }
    }

    pub fn is_animating(&self) -> bool {
        self.blend.is_running() || self.smoothing
    }

    /// A click on the ground beside the photograph — not on it, and not in
    /// the bands the chrome occupies.
    pub fn is_in_surround(&self, x: f32, y: f32) -> bool {
        if !self.has_image() {
            return false;
        }
        if self.displayed_rect().inset(-2.0, -2.0).contains(x, y) {
            return false;
        }
        y > self.insets.top && y < self.bounds.1 - self.insets.bottom
    }

    pub fn overflows(&self) -> bool {
        let r = self.displayed_rect();
        r.w > self.bounds.0 + 0.5 || r.h > self.bounds.1 + 0.5
    }

    pub fn contains_photo(&self, x: f32, y: f32) -> bool {
        self.has_image() && self.displayed_rect().contains(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(w: f32, h: f32) -> View {
        let mut v = View::new();
        v.bounds = (1000.0, 800.0);
        v.set_image(w, h, false);
        v
    }

    #[test]
    fn fit_never_upscales() {
        let v = view(200.0, 100.0);
        assert_eq!(v.scale, 1.0);
        assert_eq!(v.center, (500.0, 400.0));
    }

    #[test]
    fn fit_shrinks_large_photos() {
        let v = view(4000.0, 2000.0);
        assert!((v.scale - 0.25).abs() < 1e-6);
    }

    #[test]
    fn fit_respects_insets_and_rotation() {
        let mut v = view(4000.0, 2000.0);
        v.insets = Insets { top: 100.0, bottom: 100.0, left: 0.0, right: 0.0 };
        v.relayout();
        assert!((v.scale - 0.25).abs() < 1e-6);
        v.rotate(1);
        // Portrait now: 2000 wide x 4000 tall into 1000 x 600.
        assert!((v.scale - 0.15).abs() < 1e-6, "{}", v.scale);
        assert_eq!(v.turns(), 1);
        v.rotate(-2);
        assert_eq!(v.turns(), 3);
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let mut v = view(4000.0, 2000.0);
        let anchor = (700.0, 300.0);
        let r0 = v.displayed_rect();
        let ix = (anchor.0 - r0.x) / v.scale;
        let iy = (anchor.1 - r0.y) / v.scale;
        v.zoom_by(2.0, anchor);
        let r1 = v.displayed_rect();
        let ix1 = (anchor.0 - r1.x) / v.scale;
        let iy1 = (anchor.1 - r1.y) / v.scale;
        assert!((ix - ix1).abs() < 0.01 && (iy - iy1).abs() < 0.01);
        assert!(!v.fitted);
    }

    #[test]
    fn toggle_goes_to_one_to_one_and_back() {
        let mut v = view(4000.0, 2000.0);
        v.toggle_zoom((500.0, 400.0));
        assert!(v.is_actual_size());
        v.toggle_zoom((500.0, 400.0));
        assert!(v.fitted);
        assert!((v.scale - 0.25).abs() < 1e-6);
    }

    #[test]
    fn panning_is_limited_but_free_to_one_side() {
        let mut v = view(400.0, 200.0);
        v.pan(10_000.0, 0.0);
        let r = v.displayed_rect();
        // At least 30 % of the photo stays on screen.
        assert!(r.x <= 1000.0 - 400.0 * 0.3 + 0.01, "{:?}", r);
        // A fitted photo dragged aside stays aside.
        assert!(r.x > 300.0);
    }

    #[test]
    fn smooth_zoom_converges() {
        let mut v = view(4000.0, 2000.0);
        v.zoom_smoothly(2.0, (500.0, 400.0));
        let mut frames = 0;
        while v.step(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 200);
        }
        assert!((v.scale - 0.5).abs() < 1e-3, "{}", v.scale);
    }

    #[test]
    fn surround_excludes_photo_and_bands() {
        let mut v = view(400.0, 200.0);
        v.insets = Insets { top: 50.0, bottom: 150.0, left: 0.0, right: 0.0 };
        v.relayout();
        let (cx, cy) = v.center;
        assert!(!v.is_in_surround(cx, cy));
        assert!(v.is_in_surround(10.0, cy));
        assert!(!v.is_in_surround(10.0, 20.0));
        assert!(!v.is_in_surround(10.0, 790.0));
    }
}
