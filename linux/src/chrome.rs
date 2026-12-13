//! The overlay: a caption above; a toolbar and the filmstrip below; an X in
//! the corner; and the zoom badge that follows the pointer.
//!
//! A port of `ChromeView`, `FilmstripView` and `ZoomBadge`. Everything is
//! drawn as vectors, so it is crisp at any scale, and sized from one control
//! size the way Casa derives its metrics from the system text size.

use std::collections::HashMap;
use std::path::PathBuf;

use femtovg::renderer::OpenGl;
use femtovg::{Align, Baseline, Canvas, Color, FontId, ImageId, LineCap, LineJoin, Paint, Path, Solidity};

use crate::anim::{self, Curve, Deadline, Tween};
use crate::geometry::Rect;

pub type Cv = Canvas<OpenGl>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    ZoomOut,
    ZoomIn,
    ToggleActual,
    Previous,
    Next,
    Slideshow,
    RotateLeft,
    RotateRight,
    Reveal,
    Close,
    Select(usize),
}

pub struct Fonts {
    pub regular: FontId,
    pub medium: FontId,
    pub semibold: FontId,
}

impl Fonts {
    pub fn load(canvas: &mut Cv) -> Result<Fonts, String> {
        let find = |names: &[&str], family: &str| -> Option<String> {
            let dirs = ["/usr/share/fonts/truetype/noto", "/usr/share/fonts/noto", "/usr/share/fonts/google-noto"];
            for d in dirs {
                for n in names {
                    let p = format!("{d}/{n}");
                    if std::path::Path::new(&p).exists() {
                        return Some(p);
                    }
                }
            }
            let out = std::process::Command::new("fc-match").args(["-f", "%{file}", family]).output().ok()?;
            let s = String::from_utf8_lossy(&out.stdout).to_string();
            (!s.is_empty()).then_some(s)
        };
        let regular = find(&["NotoSans-Regular.ttf"], "sans-serif").ok_or("no sans-serif font")?;
        let medium = find(&["NotoSans-Medium.ttf"], "sans-serif:weight=100").unwrap_or(regular.clone());
        let semibold = find(&["NotoSans-SemiBold.ttf", "NotoSans-Bold.ttf"], "sans-serif:bold").unwrap_or(regular.clone());
        let load = |c: &mut Cv, p: &str| c.add_font(p).map_err(|e| format!("{p}: {e:?}"));
        let regular_id = load(canvas, &regular)?;
        let fonts = Fonts {
            regular: regular_id,
            medium: load(canvas, &medium).unwrap_or(regular_id),
            semibold: load(canvas, &semibold).unwrap_or(regular_id),
        };
        // Wide coverage for filenames in any script.
        for extra in ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"] {
            let _ = canvas.add_font(extra);
        }
        Ok(fonts)
    }
}

/// Every size in the chrome, from one unit: the control text size.
#[derive(Clone, Copy)]
pub struct Metrics {
    pub u: f32,
}

impl Metrics {
    pub fn title(&self) -> f32 { (16.0 * self.u).round() }
    pub fn caption(&self) -> f32 { (13.0 * self.u).round() }
    pub fn unit(&self) -> f32 { (5.0 * self.u).round() }
    pub fn margin(&self) -> f32 { self.unit() * 3.0 }
    pub fn hit(&self) -> f32 { (37.0 * self.u).round() }
    pub fn hero(&self) -> f32 { (self.hit() * 1.12).round() }
    pub fn cell(&self) -> f32 { (67.0 * self.u).round() }
    pub fn current_cell(&self) -> f32 { (self.cell() * 1.22).round() }
    pub fn gap(&self) -> f32 { (self.unit() * 0.75).round().max(2.0) }
    pub fn step(&self) -> f32 { self.cell() + self.gap() }
    pub fn lift_offset(&self) -> f32 { ((self.current_cell() - self.cell()) / 2.0).round() + self.gap() / 2.0 }
    pub fn strip_height(&self) -> f32 { self.current_cell() + self.unit() * 3.0 }
    pub fn capsule(&self) -> f32 { self.hit() + self.unit() * 1.5 }
    pub fn hero_capsule(&self) -> f32 { self.hero() + self.unit() * 1.5 }
    pub fn badge(&self) -> f32 { (58.0 * self.u).max(16.0 * 3.8 * self.u).round() }

    /// Where the caption ends: the photograph fits below it.
    pub fn top_inset(&self) -> f32 {
        self.margin() + self.title() * 1.3 + self.unit() * 0.5 + self.caption() * 1.3 + self.unit() * 2.0
    }

    pub fn bottom_inset(&self, filmstrip: bool) -> f32 {
        let below = if filmstrip { self.strip_height() + self.unit() * 0.5 } else { self.margin() };
        below + self.hero_capsule() + self.unit() * 2.0
    }
}

pub struct Thumb {
    pub image: ImageId,
    pub w: u32,
    pub h: u32,
}

pub struct Frame<'a> {
    pub size: (f32, f32),
    pub filename: &'a str,
    pub detail: &'a str,
    pub note: Option<&'a str>,
    pub count: usize,
    pub index: usize,
    pub files: &'a [PathBuf],
    pub thumbs: &'a HashMap<PathBuf, Thumb>,
    pub slideshow: bool,
    pub actual: bool,
    pub windowed: bool,
    pub has_image: bool,
    /// Bottom pixels a panel covers; the toolbar and filmstrip sit above it.
    pub safe_bottom: f32,
}

pub struct Chrome {
    pub metrics: Metrics,
    pub show_filmstrip: bool,
    alpha: Tween,
    visible: bool,
    idle: Deadline,
    pointer: (f32, f32),
    hover: Option<Action>,
    pressed: Option<Action>,
    targets: Vec<(Rect, Action, bool)>,
    strip_rect: Rect,
    strip_pos: Tween,
    strip_index: usize,
    /// Indices the filmstrip drew last frame, nearest the current first.
    pub visible_cells: Vec<usize>,
    badge: Badge,
}

struct Badge {
    alpha: Tween,
    percent: i32,
    pointer: (f32, f32),
    hide: Deadline,
}

const IDLE: f32 = 2.4;

impl Chrome {
    pub fn new(u: f32) -> Self {
        Chrome {
            metrics: Metrics { u },
            show_filmstrip: true,
            alpha: Tween::fixed(1.0),
            visible: true,
            idle: Deadline::after(IDLE),
            pointer: (-1.0, -1.0),
            hover: None,
            pressed: None,
            targets: Vec::new(),
            strip_rect: Rect::default(),
            strip_pos: Tween::fixed(0.0),
            strip_index: 0,
            visible_cells: Vec::new(),
            badge: Badge { alpha: Tween::fixed(0.0), percent: 100, pointer: (0.0, 0.0), hide: Deadline::none() },
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Shows the chrome and restarts the idle clock.
    pub fn flash(&mut self) {
        self.idle = Deadline::after(IDLE);
        if !self.visible {
            self.visible = true;
            // In faster than out: controls should be there the moment you
            // reach for them.
            self.alpha.retarget(1.0, anim::dur(0.18), Curve::EASE_OUT);
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.hover = None;
            self.alpha.retarget(0.0, anim::dur(0.45), Curve::EASE_IN_OUT);
        }
    }

    /// Returns true when the chrome just went idle and hid.
    pub fn tick(&mut self) -> bool {
        if self.badge.hide.fire() {
            self.badge.alpha.retarget(0.0, anim::dur(0.25), Curve::EASE_OUT);
        }
        if self.idle.fire() {
            // Not while you are pointing at a control.
            if self.hover.is_some() || self.pressed.is_some() {
                self.idle = Deadline::after(IDLE);
                return false;
            }
            self.hide();
            return true;
        }
        false
    }

    pub fn deadlines(&self) -> Vec<Deadline> {
        vec![self.idle, self.badge.hide]
    }

    pub fn is_animating(&self) -> bool {
        self.alpha.is_running() || self.strip_pos.is_running() || self.badge.alpha.is_running()
    }

    pub fn set_index(&mut self, index: usize, animated: bool) {
        if index == self.strip_index && !animated {
            self.strip_pos.set(index as f32);
            return;
        }
        self.strip_index = index;
        if animated && !anim::reduce_motion() {
            self.strip_pos.retarget(index as f32, anim::dur(0.22), Curve::EASE_OUT);
        } else {
            self.strip_pos.set(index as f32);
        }
    }

    pub fn show_badge(&mut self, scale: f32, pointer: (f32, f32)) {
        self.badge.percent = ((scale * 100.0).round() as i32).max(1);
        self.badge.pointer = pointer;
        if self.badge.alpha.target() < 1.0 {
            self.badge.alpha.retarget(1.0, anim::dur(0.09), Curve::EASE_OUT);
        }
        self.badge.hide = Deadline::after(0.85);
    }

    pub fn hide_badge(&mut self) {
        self.badge.alpha.set(0.0);
        self.badge.hide.cancel();
    }

    // --- Pointer -----------------------------------------------------------

    pub fn pointer_moved(&mut self, p: (f32, f32)) {
        self.pointer = p;
        self.hover = if self.visible { self.target_at(p) } else { None };
    }

    fn target_at(&self, p: (f32, f32)) -> Option<Action> {
        if !self.visible {
            return None;
        }
        self.targets.iter().find(|(r, _, enabled)| *enabled && r.contains(p.0, p.1)).map(|(_, a, _)| *a)
    }

    pub fn is_over_strip(&self, p: (f32, f32)) -> bool {
        self.visible && self.show_filmstrip && self.strip_rect.contains(p.0, p.1)
    }

    /// Whether the pointer is over anything clickable in the chrome.
    pub fn is_over_control(&self, p: (f32, f32)) -> bool {
        self.target_at(p).is_some()
    }

    pub fn press(&mut self, p: (f32, f32)) -> bool {
        self.pressed = self.target_at(p);
        self.pressed.is_some()
    }

    /// The action a click completed, if the release landed on what was pressed.
    pub fn release(&mut self, p: (f32, f32)) -> Option<Action> {
        let pressed = self.pressed.take()?;
        (self.target_at(p) == Some(pressed)).then_some(pressed)
    }

    // --- Drawing -----------------------------------------------------------

    pub fn draw(&mut self, c: &mut Cv, fonts: &Fonts, f: &Frame, window_alpha: f32) {
        let m = self.metrics;
        let (w, h) = f.size;
        self.targets.clear();
        let a = self.alpha.value() * window_alpha;

        // Layout first, so hit-testing works even while faded out.
        let filmstrip = self.show_filmstrip && f.count > 1;
        let hb = h - f.safe_bottom;
        let strip_top = if filmstrip { hb - m.strip_height() } else { hb };
        self.strip_rect = if filmstrip { Rect::new(0.0, strip_top, w, m.strip_height()) } else { Rect::default() };
        let bar_bottom = if filmstrip { strip_top - m.unit() * 0.5 } else { hb - m.margin() };
        let bar_mid = bar_bottom - m.hero_capsule() / 2.0;

        if a > 0.001 && !f.windowed {
            self.draw_scrims(c, m, w, h, f.safe_bottom, filmstrip, a);
        } else if a > 0.001 {
            self.draw_scrims(c, m, w, h, f.safe_bottom, filmstrip, a * 0.8);
        }

        c.save();
        c.set_global_alpha(a);
        self.draw_caption(c, fonts, f, m, w);
        self.draw_close(c, m, w);
        self.draw_toolbar(c, fonts, f, m, w, bar_mid, a);
        c.restore();

        if filmstrip {
            self.draw_filmstrip(c, f, m, w, strip_top, a);
        } else {
            self.visible_cells.clear();
        }

        let ba = self.badge.alpha.value() * window_alpha;
        if ba > 0.001 {
            self.draw_badge(c, fonts, m, w, h, ba);
        }
    }

    fn draw_scrims(&self, c: &mut Cv, m: Metrics, w: f32, h: f32, safe: f32, filmstrip: bool, a: f32) {
        // An eased gradient rather than a linear one: a two-stop gradient has
        // a visible edge where it stops, a long straight line across the photo.
        let stops = |reverse: bool| {
            (0..=8)
                .map(|i| {
                    let t = i as f32 / 8.0;
                    let eased = 1.0 - t * t * (3.0 - 2.0 * t);
                    let alpha = 0.55 * eased * a;
                    let pos = if reverse { 1.0 - t } else { t };
                    (pos, Color::rgbaf(0.0, 0.0, 0.0, alpha))
                })
                .collect::<Vec<_>>()
        };
        let top_h = m.top_inset() + m.margin();
        let mut p = Path::new();
        p.rect(0.0, 0.0, w, top_h);
        c.fill_path(&p, &Paint::linear_gradient_stops(0.0, 0.0, 0.0, top_h, stops(false)));
        let bottom_h = m.bottom_inset(filmstrip) + m.margin() * 2.0 + safe;
        let mut p = Path::new();
        p.rect(0.0, h - bottom_h, w, bottom_h);
        let mut s = stops(true);
        s.reverse();
        c.fill_path(&p, &Paint::linear_gradient_stops(0.0, h - bottom_h, 0.0, h, s));
    }

    fn draw_caption(&self, c: &mut Cv, fonts: &Fonts, f: &Frame, m: Metrics, w: f32) {
        let max_w = w * 0.6;
        let title = Paint::color(Color::white())
            .with_font(&[fonts.semibold])
            .with_font_size(m.title())
            .with_text_align(Align::Center)
            .with_text_baseline(Baseline::Top);
        let name = truncate_middle(c, f.filename, &title, max_w);
        let y = m.margin();
        c.save();
        // A wide, faint shadow under the type, for white text over a white sky.
        c.set_shadow_color(Color::rgbaf(0.0, 0.0, 0.0, 0.55));
        c.set_shadow_blur(6.0 * m.u);
        let _ = c.fill_text(w / 2.0, y, &name, &title);
        let (text, color) = match f.note {
            Some(n) => (n, Color::rgbf(1.0, 0.76, 0.62)),
            None => (f.detail, Color::rgbaf(1.0, 1.0, 1.0, 0.66)),
        };
        let detail = Paint::color(color)
            .with_font(&[fonts.medium])
            .with_font_size(m.caption())
            .with_text_align(Align::Center)
            .with_text_baseline(Baseline::Top);
        let text = truncate_middle(c, text, &detail, max_w);
        let _ = c.fill_text(w / 2.0, y + m.title() * 1.3 + m.unit() * 0.5, &text, &detail);
        c.restore();
    }

    fn draw_close(&mut self, c: &mut Cv, m: Metrics, w: f32) {
        let d = m.hit();
        let r = Rect::new(w - m.margin() - d, m.margin(), d, d);
        glass(c, r, d / 2.0, 0.35);
        let (cx, cy) = r.mid();
        self.hover_disc(c, Action::Close, cx, cy, d * 0.5);
        let s = d * 0.15;
        let mut p = Path::new();
        p.move_to(cx - s, cy - s);
        p.line_to(cx + s, cy + s);
        p.move_to(cx + s, cy - s);
        p.line_to(cx - s, cy + s);
        c.stroke_path(&p, &icon_paint(m, 1.0));
        self.targets.push((r, Action::Close, true));
    }

    fn hover_disc(&self, c: &mut Cv, action: Action, cx: f32, cy: f32, r: f32) {
        let level = if self.pressed == Some(action) && self.hover == Some(action) {
            0.26
        } else if self.hover == Some(action) {
            0.14
        } else {
            return;
        };
        let mut p = Path::new();
        p.circle(cx, cy, r);
        c.fill_path(&p, &Paint::color(Color::rgbaf(1.0, 1.0, 1.0, level)));
    }

    fn draw_toolbar(&mut self, c: &mut Cv, fonts: &Fonts, f: &Frame, m: Metrics, w: f32, mid: f32, a: f32) {
        use Action::*;
        let enabled_prev = f.index > 0;
        let enabled_next = f.index + 1 < f.count;
        let groups: [&[(Action, bool)]; 3] = [
            &[(ZoomOut, f.has_image), (ZoomIn, f.has_image), (ToggleActual, f.has_image)],
            &[(Previous, enabled_prev), (Slideshow, f.count > 1), (Next, enabled_next)],
            &[(RotateLeft, f.has_image), (RotateRight, f.has_image), (Reveal, f.count > 0)],
        ];
        let hit = m.hit();
        let spacing = (m.unit() * 0.5).round();
        let pad = m.unit();
        let width_of = |g: &[(Action, bool)]| {
            g.iter().map(|(a, _)| if *a == Slideshow { m.hero() } else { hit }).sum::<f32>()
                + spacing * (g.len() as f32 - 1.0)
                + pad * 2.0
        };
        let gap = m.unit() * 2.5;
        let centre_w = width_of(groups[1]);
        let side_w = width_of(groups[0]).max(width_of(groups[2]));
        // In a narrow window the outer capsules stand down rather than clip.
        let show_sides = centre_w + 2.0 * (side_w + gap) + m.margin() * 2.0 <= w;
        let centre_x = (w / 2.0 - centre_w / 2.0).round();
        let mut place = |c: &mut Cv, g: &[(Action, bool)], x0: f32, hero: bool| {
            let gw = width_of(g);
            let gh = if hero { m.hero_capsule() } else { m.capsule() };
            let r = Rect::new(x0, (mid - gh / 2.0).round(), gw, gh);
            glass(c, r, gh / 2.0, 0.5);
            let mut x = x0 + pad;
            for &(action, enabled) in g {
                let bw = if action == Slideshow { m.hero() } else { hit };
                let br = Rect::new(x, mid - bw / 2.0, bw, bw);
                let (cx, cy) = br.mid();
                if action != Slideshow {
                    self.hover_disc(c, action, cx, cy, bw * 0.43);
                }
                c.save();
                c.set_global_alpha(a * if enabled { 1.0 } else { 0.32 });
                draw_icon(c, fonts, m, action, cx, cy, f, self.hover == Some(action), self.pressed == Some(action));
                c.restore();
                self.targets.push((br, action, enabled));
                x += bw + spacing;
            }
        };
        place(c, groups[1], centre_x, true);
        if show_sides {
            place(c, groups[0], centre_x - gap - width_of(groups[0]), false);
            place(c, groups[2], centre_x + centre_w + gap, false);
        }
    }

    fn draw_filmstrip(&mut self, c: &mut Cv, f: &Frame, m: Metrics, w: f32, top: f32, a: f32) {
        let pos = self.strip_pos.value();
        let step = m.step();
        let cell = m.cell();
        let lifted = m.current_cell();
        let cy = top + m.strip_height() / 2.0;
        let cx = w / 2.0;
        let half_span = (w / 2.0 / step).ceil() as isize + 2;
        let centre = pos.round() as isize;
        let first = (centre - half_span).max(0);
        let last = (centre + half_span).min(f.count as isize - 1);
        self.visible_cells.clear();
        if first > last {
            return;
        }
        let mut order: Vec<usize> = (first as usize..=last as usize).collect();
        order.sort_by_key(|&i| (i as isize - f.index as isize).unsigned_abs());
        self.visible_cells = order.clone();
        // Draw the current cell last, so it sits on top of its neighbours.
        for &i in order.iter().rev() {
            let d = i as f32 - pos;
            let near = (1.0 - d.abs()).clamp(0.0, 1.0);
            let edge = cell + (lifted - cell) * near;
            let shift = m.lift_offset() * d.signum() * d.abs().min(1.0);
            let x = cx + d * step + shift;
            let r = Rect::new((x - edge / 2.0).round(), (cy - edge / 2.0).round(), edge.round(), edge.round());
            if r.x > w || r.x + r.w < 0.0 {
                continue;
            }
            let radius = (edge * 0.12).round();
            let opacity = 0.6 + 0.4 * near;
            c.save();
            c.set_global_alpha(a * opacity);
            let mut p = Path::new();
            p.rounded_rect(r.x, r.y, r.w, r.h, radius);
            match f.files.get(i).and_then(|path| f.thumbs.get(path)) {
                Some(t) => {
                    // Aspect-fill, like the original's contentsGravity.
                    let k = (r.w / t.w as f32).max(r.h / t.h as f32);
                    let (tw, th) = (t.w as f32 * k, t.h as f32 * k);
                    let paint = Paint::image(t.image, r.x + (r.w - tw) / 2.0, r.y + (r.h - th) / 2.0, tw, th, 0.0, 1.0);
                    c.fill_path(&p, &paint);
                }
                None => c.fill_path(&p, &Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.1))),
            }
            if i == f.index {
                let ring = (lifted * 0.03).round().max(2.0);
                let mut p = Path::new();
                p.rounded_rect(r.x + ring / 2.0, r.y + ring / 2.0, r.w - ring, r.h - ring, (radius - ring / 2.0).max(0.0));
                let mut paint = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.95 * near.max(0.4)));
                paint.set_line_width(ring);
                c.stroke_path(&p, &paint);
            }
            c.restore();
            // The slot, not the drawn cell, so the gaps do not swallow clicks.
            let slot = Rect::new(x - step / 2.0, top, step, m.strip_height());
            self.targets.push((slot, Action::Select(i), f.count > 1));
        }
    }

    fn draw_badge(&self, c: &mut Cv, fonts: &Fonts, m: Metrics, w: f32, h: f32, a: f32) {
        let edge = m.badge();
        let (px, py) = self.badge.pointer;
        // Up and to the right of the pointer, flipping at the screen edges,
        // so it is never clipped and never under the cursor.
        let reach = edge * 0.78;
        let mut cx = px + reach;
        let mut cy = py - reach;
        if cx + edge / 2.0 > w { cx = px - reach; }
        if cy - edge / 2.0 < 0.0 { cy = py + reach; }
        cx = cx.clamp(edge / 2.0, (w - edge / 2.0).max(edge / 2.0));
        cy = cy.clamp(edge / 2.0, (h - edge / 2.0).max(edge / 2.0));

        let inset = edge * 0.09;
        let radius = edge / 2.0 - inset;
        let line = (edge * 0.055).max(2.0);
        c.save();
        c.set_global_alpha(a);
        let mut disc = Path::new();
        disc.circle(cx, cy, radius + line / 2.0);
        c.fill_path(&disc, &Paint::color(Color::rgbaf(0.08, 0.08, 0.08, 0.62)));
        // Four fifths of a circle, the missing fifth pointing at the pointer.
        let gap_angle = (py - cy).atan2(px - cx);
        let span = std::f32::consts::TAU * 0.20;
        let mut arc = Path::new();
        arc.arc(cx, cy, radius, gap_angle + span / 2.0, gap_angle - span / 2.0 + std::f32::consts::TAU, Solidity::Hole);
        let mut paint = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.92));
        paint.set_line_width(line);
        paint.set_line_cap(LineCap::Round);
        c.stroke_path(&arc, &paint);
        let text = format!("{}%", self.badge.percent);
        let mut size = edge * 0.25;
        let mut paint = Paint::color(Color::white())
            .with_font(&[fonts.semibold])
            .with_font_size(size)
            .with_text_align(Align::Center)
            .with_text_baseline(Baseline::Middle);
        // Shrink to fit rather than spill past the ring.
        if let Ok(tm) = c.measure_text(0.0, 0.0, &text, &paint) {
            let room = edge * 0.62;
            if tm.width() > room {
                size *= room / tm.width();
                paint.set_font_size(size);
            }
        }
        let _ = c.fill_text(cx, cy, &text, &paint);
        c.restore();
    }
}

/// A dark, translucent capsule: the stand-in for macOS glass.
fn glass(c: &mut Cv, r: Rect, radius: f32, tint: f32) {
    let mut p = Path::new();
    p.rounded_rect(r.x, r.y, r.w, r.h, radius);
    c.fill_path(&p, &Paint::color(Color::rgbaf(0.09, 0.09, 0.10, tint)));
    let mut edge = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.10));
    edge.set_line_width(1.0);
    let mut p = Path::new();
    p.rounded_rect(r.x + 0.5, r.y + 0.5, r.w - 1.0, r.h - 1.0, (radius - 0.5).max(0.0));
    c.stroke_path(&p, &edge);
}

fn icon_paint(m: Metrics, alpha: f32) -> Paint {
    let mut p = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.94 * alpha));
    p.set_line_width((1.7 * m.u).max(1.4));
    p.set_line_cap(LineCap::Round);
    p.set_line_join(LineJoin::Round);
    p
}

#[allow(clippy::too_many_arguments)]
fn draw_icon(c: &mut Cv, fonts: &Fonts, m: Metrics, action: Action, cx: f32, cy: f32, f: &Frame, hover: bool, pressed: bool) {
    let u = m.u;
    let stroke = icon_paint(m, 1.0);
    let mut p = Path::new();
    match action {
        Action::ZoomOut | Action::ZoomIn => {
            let r = 5.6 * u;
            let (gx, gy) = (cx - 1.4 * u, cy - 1.4 * u);
            p.circle(gx, gy, r);
            let k = std::f32::consts::FRAC_1_SQRT_2;
            p.move_to(gx + r * k, gy + r * k);
            p.line_to(cx + 6.4 * u, cy + 6.4 * u);
            let s = 2.8 * u;
            p.move_to(gx - s, gy);
            p.line_to(gx + s, gy);
            if action == Action::ZoomIn {
                p.move_to(gx, gy - s);
                p.line_to(gx, gy + s);
            }
            c.stroke_path(&p, &stroke);
        }
        Action::ToggleActual => {
            if f.actual {
                // Back to fit: four corners pointing out.
                let s = 7.0 * u;
                let k = 3.2 * u;
                for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    p.move_to(cx + sx * s, cy + sy * (s - k));
                    p.line_to(cx + sx * s, cy + sy * s);
                    p.line_to(cx + sx * (s - k), cy + sy * s);
                }
                c.stroke_path(&p, &stroke);
            } else {
                let paint = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.94))
                    .with_font(&[fonts.semibold])
                    .with_font_size((12.5 * u).round())
                    .with_text_align(Align::Center)
                    .with_text_baseline(Baseline::Middle);
                let _ = c.fill_text(cx, cy, "1:1", &paint);
            }
        }
        Action::Previous | Action::Next => {
            let dir = if action == Action::Next { 1.0 } else { -1.0 };
            let (hw, hh) = (3.4 * u, 6.6 * u);
            p.move_to(cx - dir * hw, cy - hh);
            p.line_to(cx + dir * hw, cy);
            p.line_to(cx - dir * hw, cy + hh);
            c.stroke_path(&p, &stroke);
        }
        Action::Slideshow => {
            // Picasa's centrepiece: a white disc with the play mark in it.
            let r = m.hero() * 0.42 * if pressed { 0.94 } else { 1.0 };
            let mut disc = Path::new();
            disc.circle(cx, cy, r);
            let shade = if hover { 0.86 } else { 0.96 };
            c.fill_path(&disc, &Paint::color(Color::rgbaf(shade, shade, shade, 1.0)));
            let ink = Paint::color(Color::rgbf(0.08, 0.08, 0.09));
            let mut mark = Path::new();
            if f.slideshow {
                let (bw, bh, gap) = (2.6 * u, 9.0 * u, 2.2 * u);
                mark.rounded_rect(cx - gap / 2.0 - bw, cy - bh / 2.0, bw, bh, 0.8 * u);
                mark.rounded_rect(cx + gap / 2.0, cy - bh / 2.0, bw, bh, 0.8 * u);
            } else {
                let s = r * 0.62;
                let (ox, oy) = (cx + s * 0.12, cy);
                mark.move_to(ox - s * 0.42, oy - s * 0.58);
                mark.line_to(ox + s * 0.62, oy);
                mark.line_to(ox - s * 0.42, oy + s * 0.58);
                mark.close();
            }
            c.fill_path(&mark, &ink);
        }
        Action::RotateLeft | Action::RotateRight => {
            let dir = if action == Action::RotateRight { 1.0 } else { -1.0 };
            // A small square being turned, and the arrow that turns it.
            let s = 7.0 * u;
            let mut sq = Path::new();
            sq.rounded_rect(cx - s / 2.0 - dir * 1.6 * u, cy - s / 2.0 + 2.2 * u, s, s, 1.2 * u);
            c.stroke_path(&sq, &stroke);
            let r = 6.2 * u;
            let (ax, ay) = (cx + dir * 1.2 * u, cy + 1.0 * u);
            let (a0, a1) = if dir > 0.0 {
                (-std::f32::consts::PI * 0.95, -std::f32::consts::PI * 0.15)
            } else {
                (-std::f32::consts::PI * 0.05, -std::f32::consts::PI * 0.85)
            };
            let mut arc = Path::new();
            arc.arc(ax, ay, r, a0, a1, if dir > 0.0 { Solidity::Hole } else { Solidity::Solid });
            c.stroke_path(&arc, &stroke);
            let (ex, ey) = (ax + r * a1.cos(), ay + r * a1.sin());
            let mut head = Path::new();
            let h = 2.6 * u;
            head.move_to(ex - dir * h, ey - h * 0.2);
            head.line_to(ex, ey);
            head.line_to(ex - dir * h * 0.15, ey - h * 1.05);
            c.stroke_path(&head, &stroke);
        }
        Action::Reveal => {
            let (w, h) = (15.0 * u, 11.0 * u);
            let (x, y) = (cx - w / 2.0, cy - h / 2.0 + 0.5 * u);
            let tab = 5.5 * u;
            p.move_to(x, y + 1.6 * u);
            p.line_to(x, y + h);
            p.line_to(x + w, y + h);
            p.line_to(x + w, y + 3.0 * u);
            p.line_to(x + tab + 1.6 * u, y + 3.0 * u);
            p.line_to(x + tab, y);
            p.line_to(x + 1.6 * u, y);
            p.close();
            p.move_to(x, y + 3.0 * u);
            p.line_to(x + w, y + 3.0 * u);
            c.stroke_path(&p, &stroke);
        }
        Action::Close | Action::Select(_) => {}
    }
}

/// Middle-truncates text to fit, keeping both ends: `IMG_20240…_final.jpg`.
fn truncate_middle(c: &Cv, text: &str, paint: &Paint, max_w: f32) -> String {
    let width = |s: &str| c.measure_text(0.0, 0.0, s, paint).map(|m| m.width()).unwrap_or(0.0);
    if width(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    let make = |keep: usize| {
        let head = keep.div_ceil(2);
        let tail = keep / 2;
        let mut s: String = chars[..head].iter().collect();
        s.push('…');
        s.extend(&chars[chars.len() - tail..]);
        s
    };
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&make(mid)) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    make(lo)
}
