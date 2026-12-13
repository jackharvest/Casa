//! Timing: easing curves, tweens, and the system's animation speed.
//!
//! Every duration in the app goes through [`dur`], so KDE's global animation
//! speed slider (System Settings › Animation speed) scales Casa along with
//! everything else, and "Instant" switches the motion off entirely, which is
//! how Casa on macOS honours Reduce Motion.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// KDE's `AnimationDurationFactor` from `kdeglobals`: 1.0 is normal, 0 is
/// instant. Read once, because it costs a file read and almost never changes.
pub fn speed_factor() -> f32 {
    static FACTOR: OnceLock<f32> = OnceLock::new();
    *FACTOR.get_or_init(|| {
        if let Ok(v) = std::env::var("CASA_ANIMATION_FACTOR") {
            if let Ok(f) = v.parse::<f32>() {
                return f.max(0.0);
            }
        }
        let path = crate::platform::config_home().join("kdeglobals");
        let Ok(text) = std::fs::read_to_string(path) else { return 1.0 };
        let mut in_kde = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_kde = line == "[KDE]";
                continue;
            }
            if in_kde {
                if let Some(v) = line.strip_prefix("AnimationDurationFactor=") {
                    return v.trim().parse::<f32>().unwrap_or(1.0).max(0.0);
                }
            }
        }
        1.0
    })
}

pub fn reduce_motion() -> bool {
    speed_factor() == 0.0
}

/// A duration in seconds, scaled by the system animation speed.
pub fn dur(seconds: f32) -> f32 {
    seconds * speed_factor()
}

/// A CSS/Core Animation style cubic Bézier timing function.
#[derive(Clone, Copy, Debug)]
pub struct Curve(pub f32, pub f32, pub f32, pub f32);

impl Curve {
    pub const LINEAR: Curve = Curve(0.0, 0.0, 1.0, 1.0);
    pub const EASE_OUT: Curve = Curve(0.0, 0.0, 0.58, 1.0);
    pub const EASE_IN_OUT: Curve = Curve(0.42, 0.0, 0.58, 1.0);

    pub fn eval(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 || t == 1.0 {
            return t;
        }
        let Curve(x1, y1, x2, y2) = *self;
        let bez = |a: f32, b: f32, s: f32| {
            let u = 1.0 - s;
            3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
        };
        let dbez = |a: f32, b: f32, s: f32| {
            let u = 1.0 - s;
            3.0 * u * u * a + 6.0 * u * s * (b - a) + 3.0 * s * s * (1.0 - b)
        };
        // Newton first, bisection if the slope is too flat to trust.
        let mut s = t;
        for _ in 0..8 {
            let x = bez(x1, x2, s) - t;
            if x.abs() < 1e-5 {
                return bez(y1, y2, s);
            }
            let d = dbez(x1, x2, s);
            if d.abs() < 1e-6 {
                break;
            }
            s -= x / d;
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        s = t;
        for _ in 0..30 {
            let x = bez(x1, x2, s);
            if (x - t).abs() < 1e-5 {
                break;
            }
            if x < t { lo = s } else { hi = s }
            s = (lo + hi) / 2.0;
        }
        bez(y1, y2, s)
    }
}

/// A value easing from one number to another over a fixed time.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    duration: f32,
    curve: Curve,
}

impl Tween {
    pub fn fixed(value: f32) -> Self {
        Tween { from: value, to: value, start: Instant::now(), duration: 0.0, curve: Curve::LINEAR }
    }

    /// Starts from wherever the value is *now*, so retargeting mid-flight
    /// never jumps.
    pub fn retarget(&mut self, to: f32, duration: f32, curve: Curve) {
        let now = self.value();
        if (to - self.to).abs() < f32::EPSILON && !self.is_running() {
            return;
        }
        *self = Tween { from: now, to, start: Instant::now(), duration, curve };
    }

    pub fn set(&mut self, value: f32) {
        *self = Tween::fixed(value);
    }

    pub fn progress(&self) -> f32 {
        if self.duration <= 0.0 {
            return 1.0;
        }
        (self.start.elapsed().as_secs_f32() / self.duration).min(1.0)
    }

    pub fn value(&self) -> f32 {
        let p = self.curve.eval(self.progress());
        self.from + (self.to - self.from) * p
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn is_running(&self) -> bool {
        self.progress() < 1.0
    }
}

/// A one-shot timer the event loop can wait on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Deadline(Option<Instant>);

impl Deadline {
    pub fn after(seconds: f32) -> Self {
        Deadline(Some(Instant::now() + Duration::from_secs_f32(seconds.max(0.0))))
    }
    pub fn none() -> Self {
        Deadline(None)
    }
    pub fn is_set(&self) -> bool {
        self.0.is_some()
    }
    pub fn instant(&self) -> Option<Instant> {
        self.0
    }
    /// True exactly once, when the deadline has passed.
    pub fn fire(&mut self) -> bool {
        match self.0 {
            Some(t) if Instant::now() >= t => {
                self.0 = None;
                true
            }
            _ => false,
        }
    }
    pub fn cancel(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_endpoints_and_monotonic() {
        let c = Curve(0.25, 0.6, 0.3, 1.0);
        assert_eq!(c.eval(0.0), 0.0);
        assert_eq!(c.eval(1.0), 1.0);
        let mut last = 0.0;
        for i in 1..=100 {
            let v = c.eval(i as f32 / 100.0);
            assert!(v >= last - 1e-4, "not monotonic at {i}");
            last = v;
        }
        assert!((Curve::LINEAR.eval(0.3) - 0.3).abs() < 1e-3);
    }
}
