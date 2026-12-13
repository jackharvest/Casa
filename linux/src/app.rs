//! The viewer: one borderless, translucent window over the desktop.
//!
//! Port of `ViewerWindow` + `ViewerController`. The window is maximised
//! rather than full screen by default, so the panel stays usable, exactly as
//! Casa leaves the Dock alone; F11 takes the whole screen.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use femtovg::imgref::Img;
use femtovg::renderer::OpenGl;
use femtovg::rgb::FromSlice;
use femtovg::{Align, Baseline, Canvas, Color, ImageFlags, ImageId, ImageSource, Paint, Path as VPath};
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::DisplayBuilder;
use image::RgbaImage;
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Fullscreen, Window, WindowId};

use crate::anim::{self, Curve, Deadline, Tween};
use crate::chrome::{self, Action, Chrome, Fonts, Metrics, Thumb};
use crate::decode::Decoded;
use crate::folder;
use crate::geometry::{Insets, View};
use crate::pipeline::{Done, Key as JobKey, Kind, Pipeline};
use crate::platform;

pub enum UserEvent {
    Done(Done),
    Open(PathBuf),
    Panels(Vec<platform::Panel>),
}

struct Gfx {
    window: Window,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    canvas: Canvas<OpenGl>,
}

struct Picture {
    frames: Vec<(ImageId, Duration)>,
    tex: (u32, u32),
    native: (u32, u32),
    has_alpha: bool,
    total: Duration,
}

impl Picture {
    fn images(&self) -> impl Iterator<Item = ImageId> + '_ {
        self.frames.iter().map(|(id, _)| *id)
    }
}

#[derive(Default)]
struct Entry {
    display: Option<Picture>,
    full: Option<Picture>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Presentation {
    FullBleed,
    Windowed,
}

struct Flight {
    arriving: bool,
    tween: Tween,
}

pub struct Options {
    pub files: Vec<PathBuf>,
    pub start: usize,
    /// Scan this file's folder once the window is up.
    pub siblings_of: Option<PathBuf>,
    pub perform: Vec<String>,
}

const PRELOAD_RADIUS: usize = 2;
const KEEP_RADIUS: usize = 3;
const THUMB_LIMIT: usize = 400;
const SLIDESHOW: f32 = 3.5;

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    pipeline: Pipeline,
    gfx: Option<Gfx>,
    fonts: Option<Fonts>,
    checker: Option<ImageId>,
    pending: Vec<Done>,

    files: Vec<PathBuf>,
    positions: HashMap<PathBuf, usize>,
    index: usize,
    direction: isize,
    siblings_of: Option<PathBuf>,
    sort_order: folder::SortOrder,

    cache: HashMap<PathBuf, Entry>,
    full_wanted: Option<PathBuf>,
    thumbs: HashMap<PathBuf, Thumb>,
    thumb_order: VecDeque<PathBuf>,
    thumb_failed: HashSet<PathBuf>,
    last_low: Vec<PathBuf>,

    view: View,
    shown: Option<(PathBuf, bool)>,
    chrome: Chrome,

    window_alpha: Tween,
    flight: Option<Flight>,
    awaiting_reveal: bool,
    entered: bool,
    entered_logged: bool,
    /// The size a new window should hug, re-sent once the compositor has
    /// finished un-maximising (KWin restores its own size first).
    pending_hug: Option<(LogicalSize<f32>, u8)>,
    reveal_deadline: Deadline,
    exit_at: Option<Instant>,
    should_exit: bool,

    presentation: Presentation,
    fullscreen: bool,
    size: (f32, f32),
    scale_factor: f32,
    panels: Vec<platform::Panel>,
    /// Physical pixels at the bottom covered by a panel windows may sit under.
    safe_bottom: f32,

    pointer: (f32, f32),
    mods: ModifiersState,
    drag: Option<(f32, f32)>,
    last_click: Option<(Instant, (f32, f32))>,
    nav_accum: f32,
    scrub_accum: f32,
    wheel_last: Option<Instant>,
    cursor_hidden: bool,
    cursor: CursorIcon,

    slideshow: Deadline,
    escalate: Deadline,
    anim_clock: Instant,
    next_frame_at: Option<Instant>,
    turns: HashMap<PathBuf, i32>,
    undo: Vec<(platform::Trashed, usize)>,
    note: Option<(String, Deadline)>,
    last_frame: Instant,

    perform: VecDeque<String>,
    perform_at: Deadline,
}

impl App {
    pub fn new(options: Options, proxy: EventLoopProxy<UserEvent>) -> Self {
        let deliver = proxy.clone();
        let pipeline = Pipeline::new((3840, 2160), move |done| {
            let _ = deliver.send_event(UserEvent::Done(done));
        });
        let mut app = App {
            proxy,
            pipeline,
            gfx: None,
            fonts: None,
            checker: None,
            pending: Vec::new(),
            files: Vec::new(),
            positions: HashMap::new(),
            index: 0,
            direction: 1,
            siblings_of: options.siblings_of,
            sort_order: folder::SortOrder::default(),
            cache: HashMap::new(),
            full_wanted: None,
            thumbs: HashMap::new(),
            thumb_order: VecDeque::new(),
            thumb_failed: HashSet::new(),
            last_low: Vec::new(),
            view: View::new(),
            shown: None,
            chrome: Chrome::new(1.0),
            window_alpha: Tween::fixed(0.0),
            flight: None,
            awaiting_reveal: true,
            entered: false,
            entered_logged: false,
            pending_hug: None,
            reveal_deadline: Deadline::none(),
            exit_at: None,
            should_exit: false,
            presentation: Presentation::FullBleed,
            fullscreen: false,
            size: (1.0, 1.0),
            scale_factor: 1.0,
            panels: Vec::new(),
            safe_bottom: 0.0,
            pointer: (-1.0, -1.0),
            mods: ModifiersState::empty(),
            drag: None,
            last_click: None,
            nav_accum: 0.0,
            scrub_accum: 0.0,
            wheel_last: None,
            cursor_hidden: false,
            cursor: CursorIcon::Default,
            slideshow: Deadline::none(),
            escalate: Deadline::none(),
            anim_clock: Instant::now(),
            next_frame_at: None,
            turns: HashMap::new(),
            undo: Vec::new(),
            note: None,
            last_frame: Instant::now(),
            perform: options.perform.into_iter().collect(),
            perform_at: Deadline::none(),
        };
        app.set_files(options.files, options.start);
        app
    }

    fn current(&self) -> Option<&PathBuf> {
        self.files.get(self.index)
    }

    fn set_files(&mut self, files: Vec<PathBuf>, start: usize) {
        self.positions = files.iter().enumerate().map(|(i, p)| (p.clone(), i)).collect();
        self.files = files;
        self.index = start.min(self.files.len().saturating_sub(1));
    }

    // -----------------------------------------------------------------------
    // Window and GL

    fn create_window(&mut self, el: &ActiveEventLoop) -> Result<(), String> {
        let title = self.current().map(|p| display_name(p)).unwrap_or_else(|| "Casa".into());
        let mut attrs = Window::default_attributes()
            .with_title(title)
            .with_transparent(true)
            .with_decorations(false)
            .with_maximized(true)
            .with_min_inner_size(LogicalSize::new(420.0, 300.0));
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs = attrs.with_name("casa", "casa");
        }
        if let Some(m) = el.available_monitors().next() {
            attrs = attrs.with_inner_size(m.size());
        }
        let template = ConfigTemplateBuilder::new().with_alpha_size(8).with_transparency(true);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, template, |configs| {
                configs
                    .reduce(|best, c| {
                        let score = |c: &glutin::config::Config| {
                            (c.supports_transparency().unwrap_or(false) as i32) * 100 + (c.alpha_size() == 8) as i32 * 10
                                - c.num_samples() as i32
                        };
                        if score(&c) > score(&best) { c } else { best }
                    })
                    .expect("no GL config")
            })
            .map_err(|e| e.to_string())?;
        let window = window.ok_or("no window")?;
        let display = config.display();
        let handle = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let ctx_attrs = ContextAttributesBuilder::new().build(Some(handle));
        let not_current = unsafe { display.create_context(&config, &ctx_attrs) }.map_err(|e| e.to_string())?;
        let size = window.inner_size();
        let surf_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            handle,
            NonZeroU32::new(size.width.max(1)).unwrap(),
            NonZeroU32::new(size.height.max(1)).unwrap(),
        );
        let surface = unsafe { display.create_window_surface(&config, &surf_attrs) }.map_err(|e| e.to_string())?;
        let context = not_current.make_current(&surface).map_err(|e| e.to_string())?;
        // winit paces frames with Wayland frame callbacks; a blocking swap
        // interval would stall the whole loop while the window is hidden.
        let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);
        let renderer = unsafe { OpenGl::new_from_function_cstr(|s| display.get_proc_address(s).cast()) }.map_err(|e| format!("{e:?}"))?;
        let mut canvas = Canvas::new(renderer).map_err(|e| format!("{e:?}"))?;
        canvas.set_size(size.width, size.height, 1.0);
        self.fonts = Some(Fonts::load(&mut canvas)?);
        self.checker = make_checker(&mut canvas);
        self.scale_factor = window.scale_factor() as f32;
        self.size = (size.width as f32, size.height as f32);
        self.chrome.metrics = Metrics { u: self.scale_factor };
        self.gfx = Some(Gfx { window, surface, context, canvas });
        Ok(())
    }

    /// Size the screen-sized decodes from the monitor before the window
    /// exists, so the first decode can start before EGL has even loaded.
    fn budget_from_monitor(&self, el: &ActiveEventLoop) -> (u32, u32) {
        let Some(m) = el.available_monitors().max_by_key(|m| m.size().width * m.size().height) else {
            return (3840, 2160);
        };
        let size = m.size();
        let metrics = Metrics { u: m.scale_factor() as f32 };
        self.budget_for(&metrics, (size.width as f32, size.height as f32))
    }

    fn budget_for(&self, m: &Metrics, size: (f32, f32)) -> (u32, u32) {
        let w = size.0 - m.unit() * 4.0;
        let h = size.1 - m.top_inset() - m.bottom_inset(self.chrome.show_filmstrip);
        (w.max(256.0) as u32, h.max(256.0) as u32)
    }

    /// How much of the window's bottom edge a Plasma panel covers.
    fn compute_safe_bottom(&self) -> f32 {
        let Some(g) = &self.gfx else { return 0.0 };
        if self.fullscreen || self.presentation == Presentation::Windowed || self.panels.is_empty() {
            return 0.0;
        }
        let Some(m) = g.window.current_monitor() else { return 0.0 };
        let sf = m.scale_factor() as f32;
        let size = m.size();
        let (mw, mh) = (size.width as f32 / sf, size.height as f32 / sf);
        let pos = m.position();
        let near = |a: f32, b: f32| (a - b).abs() < 2.0;
        let on_screen: Vec<&platform::Panel> = self
            .panels
            .iter()
            .filter(|p| {
                let (x, _, w, h) = p.screen;
                near(w, mw) && near(h, mh) && (near(x, pos.x as f32) || near(x, pos.x as f32 / sf) || self.panels.len() == 1)
            })
            .collect();
        let win_h = self.size.1 / self.scale_factor.max(0.5);
        let reserved = (mh - win_h).max(0.0);
        let gap = |p: &platform::Panel| if p.floating { 8.0 } else { 0.0 };
        let top: f32 = on_screen.iter().filter(|p| p.location == "top").map(|p| p.thickness + gap(p)).sum();
        let bottom: f32 = on_screen.iter().filter(|p| p.location == "bottom").map(|p| p.thickness + gap(p)).sum();
        let bottom_reserved = (reserved - top).max(0.0);
        (bottom - bottom_reserved).max(0.0) * self.scale_factor
    }

    fn apply_insets(&mut self) {
        self.safe_bottom = self.compute_safe_bottom();
        let m = self.chrome.metrics;
        self.view.bounds = self.size;
        self.view.max_fit_scale = self.scale_factor.max(1.0);
        self.view.insets = match self.presentation {
            Presentation::Windowed => Insets::default(),
            Presentation::FullBleed => Insets {
                top: m.top_inset(),
                left: m.unit() * 2.0,
                bottom: m.bottom_inset(self.chrome.show_filmstrip && self.files.len() > 1) + self.safe_bottom,
                right: m.unit() * 2.0,
            },
        };
        self.view.relayout();
        if self.presentation == Presentation::FullBleed && !self.fullscreen {
            let r = self.view.content_rect();
            self.pipeline.set_budget((r.w.max(256.0) as u32, r.h.max(256.0) as u32));
        }
    }

    fn redraw(&self) {
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }

    // -----------------------------------------------------------------------
    // Decoding and the cache

    fn request_work(&mut self) {
        if self.files.is_empty() {
            return;
        }
        let i = self.index as isize;
        let d = self.direction;
        let mut order = vec![i];
        for k in 1..=PRELOAD_RADIUS as isize {
            order.push(i + d * k);
            order.push(i - d * k);
        }
        let mut keys = Vec::new();
        let current = self.files[self.index].clone();
        if self.full_wanted.as_ref() == Some(&current) {
            let e = self.cache.get(&current);
            if e.map(|e| e.full.is_none() && e.error.is_none()).unwrap_or(true) {
                let has_display = e.map(|e| e.display.is_some()).unwrap_or(false);
                let key = JobKey { path: current.clone(), kind: Kind::Full };
                if has_display { keys.push(key) } else { keys.insert(0, key) }
            }
        }
        for j in order {
            if j < 0 || j as usize >= self.files.len() {
                continue;
            }
            let path = &self.files[j as usize];
            let e = self.cache.get(path);
            let have = e.map(|e| e.display.is_some() || e.full.is_some() || e.error.is_some()).unwrap_or(false);
            if !have {
                keys.push(JobKey { path: path.clone(), kind: Kind::Display });
            }
        }
        self.pipeline.want_high(keys);
        self.evict();
    }

    fn evict(&mut self) {
        let lo = self.index.saturating_sub(KEEP_RADIUS);
        let hi = (self.index + KEEP_RADIUS).min(self.files.len().saturating_sub(1));
        let keep: HashSet<&PathBuf> = self.files[lo..=hi].iter().collect();
        let current = self.files.get(self.index).cloned();
        let mut dead: Vec<ImageId> = Vec::new();
        self.cache.retain(|path, entry| {
            if !keep.contains(path) {
                for p in [&entry.display, &entry.full].into_iter().flatten() {
                    dead.extend(p.images());
                }
                return false;
            }
            // Full-resolution copies only for the photo on screen.
            if Some(path) != current.as_ref() {
                if let Some(full) = entry.full.take() {
                    dead.extend(full.images());
                }
            }
            true
        });
        if let Some(g) = &mut self.gfx {
            for id in dead {
                g.canvas.delete_image(id);
            }
        }
        if self.full_wanted.as_ref() != current.as_ref() {
            self.full_wanted = None;
        }
    }

    fn handle_done(&mut self, done: Done) {
        if self.gfx.is_none() {
            self.pending.push(done);
            return;
        }
        match done {
            Done::Image { key, result } => {
                self.pipeline.ack(&key);
                let Some(&pos) = self.positions.get(&key.path) else { return };
                let near = pos.abs_diff(self.index) <= KEEP_RADIUS;
                let wanted = near && (key.kind == Kind::Display || pos == self.index);
                if !wanted {
                    return;
                }
                match result {
                    Ok(decoded) => {
                        let pic = self.upload(decoded);
                        let entry = self.cache.entry(key.path.clone()).or_default();
                        let old = match key.kind {
                            Kind::Full => entry.full.replace(pic),
                            _ => entry.display.replace(pic),
                        };
                        if let (Some(old), Some(g)) = (old, &mut self.gfx) {
                            for id in old.images() {
                                g.canvas.delete_image(id);
                            }
                        }
                    }
                    Err(e) => {
                        if key.kind == Kind::Display {
                            eprintln!("casa: {}: {e}", key.path.display());
                            self.cache.entry(key.path.clone()).or_default().error = Some(e);
                        }
                    }
                }
                if pos == self.index {
                    self.refresh_current();
                }
                self.redraw();
            }
            Done::Thumb { key, result } => {
                self.pipeline.ack(&key);
                match result {
                    Ok(img) => {
                        let Some(g) = &mut self.gfx else { return };
                        if let Some(id) = upload_rgba(&mut g.canvas, &img, ImageFlags::GENERATE_MIPMAPS) {
                            if let Some(old) = self.thumbs.insert(key.path.clone(), Thumb { image: id, w: img.width(), h: img.height() }) {
                                g.canvas.delete_image(old.image);
                            }
                            self.thumb_order.push_back(key.path);
                            self.trim_thumbs();
                        }
                    }
                    Err(_) => {
                        self.thumb_failed.insert(key.path);
                    }
                }
                self.redraw();
            }
        }
    }

    fn trim_thumbs(&mut self) {
        let visible: HashSet<usize> = self.chrome.visible_cells.iter().copied().collect();
        while self.thumbs.len() > THUMB_LIMIT {
            let Some(old) = self.thumb_order.pop_front() else { break };
            if self.positions.get(&old).map(|i| visible.contains(i)).unwrap_or(false) {
                self.thumb_order.push_back(old);
                continue;
            }
            if let (Some(t), Some(g)) = (self.thumbs.remove(&old), &mut self.gfx) {
                g.canvas.delete_image(t.image);
            }
        }
    }

    fn upload(&mut self, decoded: Decoded) -> Picture {
        let g = self.gfx.as_mut().expect("gfx");
        let tex = (decoded.frames[0].rgba.width(), decoded.frames[0].rgba.height());
        let mut frames = Vec::new();
        let mut total = Duration::ZERO;
        for f in &decoded.frames {
            if let Some(id) = upload_rgba(&mut g.canvas, &f.rgba, ImageFlags::GENERATE_MIPMAPS) {
                frames.push((id, f.delay));
                total += f.delay;
            }
        }
        Picture { frames, tex, native: decoded.native, has_alpha: decoded.has_alpha, total }
    }

    fn request_thumbs(&mut self) {
        if !self.chrome.show_filmstrip || self.files.len() < 2 {
            return;
        }
        let mut want: Vec<usize> = self.chrome.visible_cells.clone();
        // A little ahead each way, so scrubbing finds them already made.
        for k in 1..=12usize {
            for j in [self.index + k, self.index.wrapping_sub(k)] {
                if j < self.files.len() && !want.contains(&j) {
                    want.push(j);
                }
            }
        }
        let paths: Vec<PathBuf> = want
            .into_iter()
            .map(|i| self.files[i].clone())
            .filter(|p| !self.thumbs.contains_key(p) && !self.thumb_failed.contains(p))
            .collect();
        if paths != self.last_low {
            self.pipeline.want_low(paths.iter().map(|p| JobKey { path: p.clone(), kind: Kind::Thumb }).collect());
            self.last_low = paths;
        }
    }

    // -----------------------------------------------------------------------
    // What is on screen

    fn current_picture(&self) -> Option<(&Picture, bool)> {
        let e = self.cache.get(self.current()?)?;
        e.full.as_ref().map(|p| (p, true)).or(e.display.as_ref().map(|p| (p, false)))
    }

    fn refresh_current(&mut self) {
        let Some(path) = self.current().cloned() else {
            self.view.clear_image();
            self.shown = None;
            return;
        };
        let info = self.current_picture().map(|(p, full)| (p.native, full));
        match info {
            Some((native, full)) => {
                let same = self.shown.as_ref().map(|(p, _)| *p == path).unwrap_or(false);
                if !same || self.shown.as_ref().map(|s| s.1) != Some(full) {
                    self.view.set_image(native.0 as f32, native.1 as f32, same);
                    if !same {
                        let turns = self.turns.get(&path).copied().unwrap_or(0);
                        if turns != 0 {
                            self.view.set_turns(turns);
                        }
                        self.anim_clock = Instant::now();
                    }
                    self.shown = Some((path, full));
                    self.photo_arrived();
                }
            }
            None => {
                if self.shown.as_ref().map(|(p, _)| *p != path).unwrap_or(true) {
                    self.view.clear_image();
                    self.shown = None;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Opening and closing

    /// Picasa's opening: the screen dims and the photograph grows out of the
    /// middle, as one gesture. The window waits (briefly) for the first
    /// bitmap so the veil and the photo arrive together.
    fn photo_arrived(&mut self) {
        if self.exit_at.is_some() {
            return;
        }
        if !self.entered && self.view.has_image() && !anim::reduce_motion() {
            self.entered = true;
            let mut t = Tween::fixed(0.0);
            t.retarget(1.0, anim::dur(0.26), Curve(0.25, 0.6, 0.3, 1.0));
            self.flight = Some(Flight { arriving: true, tween: t });
        }
        self.reveal();
    }

    fn reveal(&mut self) {
        if !self.awaiting_reveal {
            return;
        }
        self.awaiting_reveal = false;
        self.reveal_deadline.cancel();
        if anim::reduce_motion() {
            self.window_alpha.set(1.0);
        } else {
            self.window_alpha.retarget(1.0, anim::dur(0.26 * 0.35), Curve::EASE_OUT);
        }
        if !self.perform.is_empty() {
            self.perform_at = Deadline::after(1.2);
        }
        self.redraw();
    }

    fn dismiss(&mut self) {
        if self.exit_at.is_some() {
            return;
        }
        if anim::reduce_motion() || self.presentation == Presentation::Windowed || self.window_alpha.value() <= 0.0 {
            self.should_exit = true;
            return;
        }
        let d = anim::dur(0.17);
        let mut t = Tween::fixed(0.0);
        t.retarget(1.0, d, Curve(0.55, 0.0, 0.9, 0.45));
        self.flight = Some(Flight { arriving: false, tween: t });
        self.window_alpha.retarget(0.0, d, Curve(0.6, 0.0, 1.0, 1.0));
        self.chrome.hide_badge();
        self.exit_at = Some(Instant::now() + Duration::from_secs_f32(d));
        self.redraw();
    }

    // -----------------------------------------------------------------------
    // Navigation

    fn go_to(&mut self, i: usize) {
        if self.files.is_empty() {
            return;
        }
        let i = i.min(self.files.len() - 1);
        if i == self.index && self.shown.is_some() {
            return;
        }
        self.direction = if i < self.index { -1 } else { 1 };
        self.index = i;
        self.after_navigation();
    }

    fn after_navigation(&mut self) {
        self.view.end_smooth_zoom();
        self.escalate.cancel();
        self.full_wanted = None;
        self.chrome.hide_badge();
        self.chrome.set_index(self.index, true);
        self.refresh_current();
        self.request_work();
        if let (Some(g), Some(p)) = (&self.gfx, self.files.get(self.index)) {
            g.window.set_title(&display_name(p));
        }
        if self.slideshow.is_set() {
            self.slideshow = Deadline::after(SLIDESHOW);
        }
        self.redraw();
    }

    /// Arrow keys clamp at both ends rather than wrapping: wrapping makes it
    /// impossible to tell you have reached the end of a folder.
    fn step(&mut self, by: isize) {
        if self.files.is_empty() {
            return;
        }
        let target = (self.index as isize + by).clamp(0, self.files.len() as isize - 1) as usize;
        self.go_to(target);
    }

    fn toggle_slideshow(&mut self) {
        if self.slideshow.is_set() {
            self.slideshow.cancel();
            self.chrome.flash();
        } else if self.files.len() > 1 {
            // At the end of the folder, a slideshow starts from the beginning.
            if self.index + 1 >= self.files.len() {
                self.go_to(0);
            }
            self.view.fit(true);
            self.slideshow = Deadline::after(SLIDESHOW);
            self.chrome.hide();
        }
        self.redraw();
    }

    fn open_path(&mut self, path: PathBuf) {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let scan = if path.is_dir() { folder::scan_dir(&path) } else { folder::scan_siblings(&path) };
        self.sort_order = scan.order;
        self.clear_cache();
        self.set_files(scan.files, scan.start);
        self.shown = None;
        self.chrome.set_index(self.index, false);
        self.apply_insets();
        self.after_navigation();
    }

    fn clear_cache(&mut self) {
        let mut dead = Vec::new();
        for (_, e) in self.cache.drain() {
            for p in [e.display, e.full].into_iter().flatten() {
                dead.extend(p.images());
            }
        }
        if let Some(g) = &mut self.gfx {
            for id in dead {
                g.canvas.delete_image(id);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Zoom

    fn after_zoom(&mut self, pointer: (f32, f32)) {
        // A zoom during a slideshow means you want to look.
        if self.slideshow.is_set() && !self.view.fitted {
            self.slideshow.cancel();
        }
        if !self.view.fitted || self.view.is_smoothing() {
            self.chrome.show_badge(self.view.scale, pointer);
        }
        self.check_escalation();
        self.redraw();
    }

    /// Past the point where the screen-sized copy visibly softens, decode
    /// every pixel, once the gesture has settled.
    fn check_escalation(&mut self) {
        let Some((pic, full)) = self.current_picture() else { return };
        if full || pic.tex.0 >= pic.native.0 {
            return;
        }
        let target = self.view.scale.max(self.view.presented().scale);
        if target * pic.native.0 as f32 > pic.tex.0 as f32 * 1.02 {
            self.escalate = Deadline::after(0.25);
        }
    }

    fn zoom_centre(&mut self, factor: f32) {
        let mid = (self.size.0 / 2.0, self.size.1 / 2.0);
        self.view.zoom_by(factor, mid);
        self.after_zoom(mid);
    }

    fn fit(&mut self) {
        self.view.fit(true);
        self.chrome.hide_badge();
        self.redraw();
    }

    fn actual(&mut self, toggle: bool) {
        if toggle && self.view.is_actual_size() {
            return self.fit();
        }
        self.view.actual_size(true);
        let mid = (self.size.0 / 2.0, self.size.1 / 2.0);
        self.after_zoom(mid);
    }

    fn rotate(&mut self, turns: i32) {
        let Some(path) = self.current().cloned() else { return };
        if !self.view.has_image() {
            return;
        }
        self.view.rotate(turns);
        self.turns.insert(path, self.view.turns());
        self.redraw();
    }

    // -----------------------------------------------------------------------
    // Presentation

    fn toggle_windowed(&mut self) {
        let Some(g) = &self.gfx else { return };
        match self.presentation {
            Presentation::FullBleed => {
                self.presentation = Presentation::Windowed;
                let monitor = g.window.current_monitor();
                if self.fullscreen {
                    g.window.set_fullscreen(None);
                }
                g.window.set_maximized(false);
                g.window.set_decorations(true);
                // Hug the photograph: one image pixel per logical pixel, capped.
                let sf = self.scale_factor.max(0.5);
                let (iw, ih) = self.view.rotated_size();
                let (mut w, mut h) = if iw > 0.0 { (iw / sf, ih / sf) } else { (960.0, 680.0) };
                let max = monitor
                    .map(|m| {
                        let s = m.size().to_logical::<f32>(m.scale_factor());
                        (s.width - 80.0, s.height - 120.0)
                    })
                    .unwrap_or((1600.0, 1000.0));
                let k = (max.0 / w).min(max.1 / h).min(1.0);
                w = (w * k).round().max(420.0);
                h = (h * k).round().max(300.0);
                let _ = g.window.request_inner_size(LogicalSize::new(w, h));
                self.pending_hug = Some((LogicalSize::new(w, h), 3));
            }
            Presentation::Windowed => {
                self.presentation = Presentation::FullBleed;
                self.pending_hug = None;
                g.window.set_decorations(false);
                if self.fullscreen {
                    g.window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                } else {
                    g.window.set_maximized(true);
                }
            }
        }
        self.apply_insets();
        self.redraw();
    }

    fn toggle_fullscreen(&mut self) {
        if self.presentation == Presentation::Windowed {
            self.toggle_windowed();
        }
        let Some(g) = &self.gfx else { return };
        self.fullscreen = !self.fullscreen;
        if self.fullscreen {
            g.window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else {
            g.window.set_fullscreen(None);
            g.window.set_maximized(true);
        }
    }

    fn toggle_filmstrip(&mut self) {
        self.chrome.show_filmstrip = !self.chrome.show_filmstrip;
        self.apply_insets();
        self.chrome.flash();
        self.redraw();
    }

    fn set_note(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Deadline::after(3.0)));
        self.chrome.flash();
        self.redraw();
    }

    // -----------------------------------------------------------------------
    // Files

    fn trash_current(&mut self) {
        let Some(path) = self.current().cloned() else { return };
        match platform::trash(&path) {
            Ok(t) => {
                let restorable = t.can_restore();
                self.undo.push((t, self.index));
                self.remove_file(&path);
                if self.files.is_empty() {
                    self.should_exit = true;
                    return;
                }
                self.set_note(if restorable { "Moved to Trash · Ctrl+Z to put it back" } else { "Moved to Trash" });
            }
            Err(e) => self.set_note(e),
        }
    }

    fn remove_file(&mut self, path: &Path) {
        let Some(pos) = self.positions.get(path).copied() else { return };
        let mut files = std::mem::take(&mut self.files);
        files.remove(pos);
        let index = self.index.min(files.len().saturating_sub(1));
        self.set_files(files, index);
        if let Some(e) = self.cache.remove(path) {
            if let Some(g) = &mut self.gfx {
                for p in [e.display, e.full].into_iter().flatten() {
                    for id in p.images() {
                        g.canvas.delete_image(id);
                    }
                }
            }
        }
        if let (Some(t), Some(g)) = (self.thumbs.remove(path), &mut self.gfx) {
            g.canvas.delete_image(t.image);
        }
        self.shown = None;
        self.chrome.set_index(self.index, false);
        self.apply_insets();
        self.after_navigation();
    }

    fn undo(&mut self) {
        let Some((t, at)) = self.undo.pop() else { return };
        match platform::restore(&t) {
            Ok(()) => {
                let mut files = std::mem::take(&mut self.files);
                let at = at.min(files.len());
                files.insert(at, t.original.clone());
                self.set_files(files, at);
                self.shown = None;
                self.chrome.set_index(at, false);
                self.apply_insets();
                self.after_navigation();
                self.set_note("Put back");
            }
            Err(e) => self.set_note(e),
        }
    }

    fn open_dialog(&mut self) {
        let proxy = self.proxy.clone();
        let start = self.current().and_then(|p| p.parent().map(Path::to_path_buf));
        std::thread::spawn(move || {
            if let Some(p) = platform::choose_file(start.as_deref()) {
                let _ = proxy.send_event(UserEvent::Open(p));
            }
        });
    }

    // -----------------------------------------------------------------------
    // Actions

    fn perform_action(&mut self, action: Action) {
        match action {
            Action::ZoomOut => self.zoom_centre(1.0 / 1.25),
            Action::ZoomIn => self.zoom_centre(1.25),
            Action::ToggleActual => self.actual(true),
            Action::Previous => self.step(-1),
            Action::Next => self.step(1),
            Action::Slideshow => self.toggle_slideshow(),
            Action::RotateLeft => self.rotate(-1),
            Action::RotateRight => self.rotate(1),
            Action::Reveal => {
                if let Some(p) = self.current() {
                    platform::reveal(p);
                }
            }
            Action::Close => self.dismiss(),
            Action::Select(i) => self.go_to(i),
        }
    }

    /// `--perform`: scripted actions, for screenshots and testing.
    fn perform_scripted(&mut self, step: &str) {
        let (name, arg) = step.split_once(':').unwrap_or((step, ""));
        match name {
            "next" => self.step(1),
            "prev" => self.step(-1),
            "first" => self.go_to(0),
            "last" => self.go_to(usize::MAX),
            "zoomin" => self.zoom_centre(1.25),
            "zoomout" => self.zoom_centre(0.8),
            "wheel" => {
                // wheel:x/y/notches — smooth zoom at a point, like a mouse.
                let v: Vec<f32> = arg.split('/').filter_map(|s| s.parse().ok()).collect();
                if v.len() == 3 {
                    let p = (v[0] * self.size.0, v[1] * self.size.1);
                    self.view.zoom_smoothly(1.12f32.powf(v[2]), p);
                    self.after_zoom(p);
                }
            }
            "fit" => self.fit(),
            "actual" => self.actual(false),
            "rotate" => self.rotate(1),
            "windowed" => self.toggle_windowed(),
            "fullscreen" => self.toggle_fullscreen(),
            "slideshow" => self.toggle_slideshow(),
            "filmstrip" => self.toggle_filmstrip(),
            "chrome" => self.chrome.flash(),
            "nochrome" => self.chrome.hide(),
            "hover" => {
                let v: Vec<f32> = arg.split('/').filter_map(|s| s.parse().ok()).collect();
                if v.len() == 2 {
                    self.pointer = (v[0] * self.size.0, v[1] * self.size.1);
                    self.chrome.pointer_moved(self.pointer);
                    self.chrome.flash();
                }
            }
            "shot" => {
                let _ = std::process::Command::new("spectacle")
                    .args(["-b", "-n", "-f", "-o", arg])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            "quit" => self.should_exit = true,
            "close" => self.dismiss(),
            "wait" => {}
            other => eprintln!("casa: unknown --perform step {other:?}"),
        }
        self.redraw();
    }

    fn handle_key(&mut self, event: &KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        let ctrl = self.mods.control_key();
        let alt = self.mods.alt_key();
        let repeat = event.repeat;
        // Only movement repeats; a held S must not toggle a slideshow on and off.
        match &event.logical_key {
            Key::Named(n) => match n {
                NamedKey::Escape => self.dismiss(),
                NamedKey::ArrowLeft => self.step(if alt { -10 } else { -1 }),
                NamedKey::ArrowRight => self.step(if alt { 10 } else { 1 }),
                NamedKey::ArrowUp => self.zoom_centre(1.25),
                NamedKey::ArrowDown => self.zoom_centre(1.0 / 1.25),
                NamedKey::PageUp => self.step(-10),
                NamedKey::PageDown => self.step(10),
                NamedKey::Home if !repeat => self.go_to(0),
                NamedKey::End if !repeat => self.go_to(usize::MAX),
                NamedKey::Space => self.step(1),
                NamedKey::Backspace => self.step(-1),
                NamedKey::Enter if !repeat => self.toggle_windowed(),
                NamedKey::F11 if !repeat => self.toggle_fullscreen(),
                NamedKey::Delete if !repeat => self.trash_current(),
                _ => {}
            },
            Key::Character(s) if !repeat || matches!(s.as_str(), "+" | "=" | "-" | "_" | "[" | "]") => {
                let s = s.as_str();
                match (s, ctrl, alt) {
                    ("c" | "C", true, true) => {
                        if let Some(p) = self.current().cloned() {
                            if platform::copy_text_to_clipboard(&p.display().to_string()) {
                                self.set_note("Copied the path");
                            }
                        }
                    }
                    ("c" | "C", true, false) => {
                        if let Some(p) = self.current().cloned() {
                            if platform::copy_file_to_clipboard(&p) {
                                self.set_note("Copied");
                            }
                        }
                    }
                    ("z" | "Z", true, _) => self.undo(),
                    ("r" | "R", true, _) => {
                        if let Some(p) = self.current() {
                            platform::reveal(p);
                        }
                    }
                    ("o" | "O", true, _) => self.open_dialog(),
                    ("w" | "W" | "q" | "Q", true, _) => self.dismiss(),
                    ("[", true, _) => self.step(-1),
                    ("]", true, _) => self.step(1),
                    ("{", true, _) => self.rotate(-1),
                    ("}", true, _) => self.rotate(1),
                    ("0", _, _) => self.fit(),
                    ("1", true, _) => self.actual(false),
                    ("1", false, _) => self.actual(true),
                    ("+" | "=", _, _) => self.zoom_centre(1.25),
                    ("-" | "_", _, _) => self.zoom_centre(1.0 / 1.25),
                    ("r", false, _) => self.rotate(1),
                    ("R" | "l" | "L", false, _) => self.rotate(-1),
                    ("s" | "S", false, _) => self.toggle_slideshow(),
                    ("t" | "T", false, _) => self.toggle_filmstrip(),
                    ("f" | "F", false, _) => self.toggle_fullscreen(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn update_cursor(&mut self) {
        let Some(g) = &self.gfx else { return };
        let icon = if self.drag.is_some() {
            CursorIcon::Grabbing
        } else if self.chrome.is_over_control(self.pointer) {
            CursorIcon::Pointer
        } else if self.view.overflows() && self.view.contains_photo(self.pointer.0, self.pointer.1) {
            CursorIcon::Grab
        } else {
            CursorIcon::Default
        };
        if icon != self.cursor {
            self.cursor = icon;
            g.window.set_cursor(icon);
        }
    }

    fn set_cursor_hidden(&mut self, hidden: bool) {
        if hidden != self.cursor_hidden {
            self.cursor_hidden = hidden;
            if let Some(g) = &self.gfx {
                g.window.set_cursor_visible(!hidden);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Drawing

    fn render(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        if self.view.step(dt) {
            let p = self.pointer;
            if self.view.is_smoothing() {
                self.chrome.show_badge(self.view.scale, self.view_anchor_or(p));
            }
        }
        if self.view.is_smoothing() || self.view.is_animating() {
            self.check_escalation();
        }

        let wa = self.window_alpha.value();
        let (w, h) = self.size;
        let filename = self.current().map(|p| display_name(p)).unwrap_or_default();
        let detail = self.detail_line();
        let note = self.note.as_ref().map(|(n, _)| n.clone());
        let error = self.current().and_then(|p| self.cache.get(p)).and_then(|e| e.error.clone());
        self.next_frame_at = None;

        let picture = self
            .files
            .get(self.index)
            .and_then(|p| self.cache.get(p))
            .and_then(|e| e.full.as_ref().or(e.display.as_ref()));
        let Some(g) = self.gfx.as_mut() else { return };
        let fonts = self.fonts.as_ref().expect("fonts");
        let c = &mut g.canvas;
        c.set_size(w as u32, h as u32, 1.0);
        c.clear_rect(0, 0, w as u32, h as u32, Color::rgbaf(0.0, 0.0, 0.0, 0.0));

        // The ground. Picasa's was a light veil, not a blackout: at 0.45 your
        // desktop is still right there behind the photograph.
        let mut ground = VPath::new();
        ground.rect(0.0, 0.0, w, h);
        let ground_color = match self.presentation {
            Presentation::FullBleed => Color::rgbaf(0.06, 0.06, 0.06, 0.45 * wa),
            Presentation::Windowed => Color::rgbaf(0.10, 0.10, 0.10, wa),
        };
        c.fill_path(&ground, &Paint::color(ground_color));

        if let Some(pic) = picture {
            if !self.entered_logged && std::env::var_os("CASA_DEBUG").is_some() {
                self.entered_logged = true;
                if let Some(t0) = crate::LAUNCHED.get() {
                    eprintln!("casa: first photo frame {:.0} ms after launch", t0.elapsed().as_secs_f64() * 1000.0);
                }
            }
            let p = self.view.presented();
            let (iw, ih) = self.view.image_size();
            let (pw, ph) = (iw * p.scale, ih * p.scale);
            let (mut cx, mut cy) = (p.cx, p.cy);
            let mut s = 1.0;
            let mut photo_alpha = 1.0;
            if let Some(f) = &self.flight {
                let t = f.tween.value();
                let seed = (2.0 / pw.max(ph).max(1.0)).max(0.004);
                let (ox, oy) = (w / 2.0, h / 2.0);
                let k = if f.arriving { t } else { 1.0 - t };
                s = seed + (1.0 - seed) * k;
                cx = ox + (cx - ox) * k;
                cy = oy + (cy - oy) * k;
                photo_alpha = (k * 4.0).min(1.0);
            } else if !self.view.is_animating() && (p.angle / std::f32::consts::FRAC_PI_2).fract().abs() < 1e-4 {
                // On the pixel grid: a half-pixel origin is a soft seam.
                let (rw, rh) = if self.view.turns() % 2 == 0 { (pw, ph) } else { (ph, pw) };
                cx = (cx - rw / 2.0).round() + rw / 2.0;
                cy = (cy - rh / 2.0).round() + rh / 2.0;
            }
            let frame = if pic.frames.len() > 1 && pic.total > Duration::ZERO {
                let elapsed = self.anim_clock.elapsed();
                let mut t = Duration::from_nanos((elapsed.as_nanos() % pic.total.as_nanos()) as u64);
                let mut chosen = pic.frames[0].0;
                for (id, d) in &pic.frames {
                    if t < *d {
                        chosen = *id;
                        self.next_frame_at = Some(now + (*d - t));
                        break;
                    }
                    t -= *d;
                }
                chosen
            } else {
                pic.frames[0].0
            };
            c.save();
            c.set_global_alpha(wa * photo_alpha);
            c.translate(cx, cy);
            c.rotate(p.angle);
            c.scale(s, s);
            let mut rect = VPath::new();
            rect.rect(-pw / 2.0, -ph / 2.0, pw, ph);
            if pic.has_alpha {
                if let Some(checker) = self.checker {
                    let tile = (16.0 * self.scale_factor).round();
                    c.fill_path(&rect, &Paint::image(checker, -pw / 2.0, -ph / 2.0, tile, tile, 0.0, 1.0));
                }
            }
            c.fill_path(&rect, &Paint::image(frame, -pw / 2.0, -ph / 2.0, pw, ph, 0.0, 1.0));
            c.restore();
        } else if let Some(err) = error {
            let m = self.chrome.metrics;
            c.save();
            c.set_global_alpha(wa);
            let title = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.9))
                .with_font(&[fonts.semibold])
                .with_font_size(m.title() * 1.2)
                .with_text_align(Align::Center)
                .with_text_baseline(Baseline::Bottom);
            let _ = c.fill_text(w / 2.0, h / 2.0, "Can’t open this file", &title);
            let sub = Paint::color(Color::rgbaf(1.0, 1.0, 1.0, 0.6))
                .with_font(&[fonts.regular])
                .with_font_size(m.caption())
                .with_text_align(Align::Center)
                .with_text_baseline(Baseline::Top);
            let short: String = err.chars().take(120).collect();
            let _ = c.fill_text(w / 2.0, h / 2.0 + m.unit(), &short, &sub);
            c.restore();
        }

        let frame = chrome::Frame {
            size: (w, h),
            filename: &filename,
            detail: &detail,
            note: note.as_deref(),
            count: self.files.len(),
            index: self.index,
            files: &self.files,
            thumbs: &self.thumbs,
            slideshow: self.slideshow.is_set(),
            actual: self.view.is_actual_size(),
            windowed: self.presentation == Presentation::Windowed,
            has_image: self.view.has_image(),
            safe_bottom: self.safe_bottom,
        };
        self.chrome.draw(c, fonts, &frame, wa);

        c.flush();
        g.window.pre_present_notify();
        if let Err(e) = g.surface.swap_buffers(&g.context) {
            eprintln!("casa: swap failed: {e}");
        }

        if self.flight.as_ref().map(|f| !f.tween.is_running()).unwrap_or(false) {
            self.flight = None;
        }
        let animating = self.window_alpha.is_running()
            || self.flight.is_some()
            || self.view.is_animating()
            || self.chrome.is_animating();
        if animating {
            self.redraw();
        }
        self.request_thumbs();
    }

    fn view_anchor_or(&self, p: (f32, f32)) -> (f32, f32) {
        if p.0 < 0.0 { (self.size.0 / 2.0, self.size.1 / 2.0) } else { p }
    }

    /// "5 of 14 · 6016 × 6016 · 25.5 MB"
    fn detail_line(&self) -> String {
        let Some(path) = self.current() else { return String::new() };
        let mut parts = vec![format!("{} of {}", self.index + 1, self.files.len())];
        if let Some((pic, _)) = self.current_picture() {
            let (w, h) = if self.view.turns() % 2 == 0 { pic.native } else { (pic.native.1, pic.native.0) };
            parts.push(format!("{w} × {h}"));
        }
        if let Ok(meta) = std::fs::metadata(path) {
            parts.push(format_size(meta.len()));
        }
        if self.slideshow.is_set() {
            parts.push("Slideshow".into());
        }
        parts.join("  ·  ")
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, _el: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            self.redraw();
        }
    }

    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        // The first decode starts before the window exists: on a cold start
        // the photograph should be decoding while EGL loads.
        let budget = self.budget_from_monitor(el);
        self.pipeline.set_budget(budget);
        self.request_work();

        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::Panels(platform::plasma_panels()));
        });
        if let Err(e) = self.create_window(el) {
            eprintln!("casa: cannot open a window: {e}");
            el.exit();
            return;
        }
        if let Some(file) = self.siblings_of.take() {
            let scan = folder::scan_siblings(&file);
            self.sort_order = scan.order;
            self.set_files(scan.files, scan.start);
            if std::env::var_os("CASA_DEBUG").is_some() {
                eprintln!("casa: {} images, sorted by {}", self.files.len(), self.sort_order.describe());
            }
        }
        self.chrome.set_index(self.index, false);
        self.apply_insets();
        self.request_work();
        for done in std::mem::take(&mut self.pending) {
            self.handle_done(done);
        }
        self.refresh_current();
        // An unreadable file must not leave you staring at nothing.
        self.reveal_deadline = Deadline::after(0.6);
        self.redraw();
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Done(done) => self.handle_done(done),
            UserEvent::Open(path) => self.open_path(path),
            UserEvent::Panels(panels) => {
                self.panels = panels;
                self.apply_insets();
                self.redraw();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.dismiss(),
            WindowEvent::Destroyed => el.exit(),
            WindowEvent::Resized(size) => {
                if let Some(g) = &self.gfx {
                    g.surface.resize(
                        &g.context,
                        NonZeroU32::new(size.width.max(1)).unwrap(),
                        NonZeroU32::new(size.height.max(1)).unwrap(),
                    );
                }
                self.size = (size.width.max(1) as f32, size.height.max(1) as f32);
                if let (Some((want, tries)), Some(g)) = (self.pending_hug, &self.gfx) {
                    let got = size.to_logical::<f32>(self.scale_factor as f64);
                    if (got.width - want.width).abs() < 2.0 && (got.height - want.height).abs() < 2.0 || tries == 0 {
                        self.pending_hug = None;
                    } else {
                        let _ = g.window.request_inner_size(want);
                        self.pending_hug = Some((want, tries - 1));
                    }
                }
                self.apply_insets();
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor as f32;
                self.chrome.metrics = Metrics { u: self.scale_factor };
                self.apply_insets();
                self.redraw();
            }
            WindowEvent::RedrawRequested => self.render(),
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } => self.handle_key(&event),
            WindowEvent::CursorMoved { position, .. } => {
                let p = (position.x as f32, position.y as f32);
                let last = self.pointer;
                self.pointer = p;
                self.set_cursor_hidden(false);
                if let Some(origin) = self.drag {
                    self.view.pan(p.0 - origin.0, p.1 - origin.1);
                    self.drag = Some(p);
                    self.redraw();
                } else if (p.0 - last.0).abs() + (p.1 - last.1).abs() > 0.5 {
                    // Moving the mouse brings the chrome back, as on macOS.
                    let was = self.chrome.is_visible();
                    self.chrome.flash();
                    if !was {
                        self.redraw();
                    }
                }
                let before = self.chrome.is_over_control(last);
                self.chrome.pointer_moved(p);
                if before || self.chrome.is_over_control(p) {
                    self.redraw();
                }
                self.update_cursor();
            }
            WindowEvent::CursorLeft { .. } => {
                self.chrome.pointer_moved((-1.0, -1.0));
                self.redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse_input(state, button),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.chrome.tick() {
            if self.drag.is_none() {
                self.set_cursor_hidden(true);
            }
            self.redraw();
        }
        if self.reveal_deadline.fire() {
            self.reveal();
        }
        if self.slideshow.fire() {
            if self.index + 1 < self.files.len() {
                self.step(1);
                self.slideshow = Deadline::after(SLIDESHOW);
            } else {
                self.chrome.flash();
            }
            self.redraw();
        }
        if self.escalate.fire() {
            self.full_wanted = self.current().cloned();
            self.request_work();
        }
        if let Some((_, d)) = &mut self.note {
            if d.fire() {
                self.note = None;
                self.redraw();
            }
        }
        if self.perform_at.fire() {
            if let Some(step) = self.perform.pop_front() {
                for part in step.split('+') {
                    self.perform_scripted(part);
                }
                self.perform_at = Deadline::after(1.2);
            }
        }
        if let Some(at) = self.next_frame_at {
            if Instant::now() >= at {
                self.redraw();
            }
        }
        if let Some(at) = self.exit_at {
            if Instant::now() >= at {
                self.should_exit = true;
            }
        }
        if self.should_exit {
            el.exit();
            return;
        }

        let mut next: Vec<Instant> = self.chrome.deadlines().iter().filter_map(|d| d.instant()).collect();
        for d in [self.reveal_deadline, self.slideshow, self.escalate, self.perform_at] {
            next.extend(d.instant());
        }
        if let Some((_, d)) = &self.note {
            next.extend(d.instant());
        }
        next.extend(self.next_frame_at);
        next.extend(self.exit_at);
        match next.into_iter().min() {
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl App {
    fn mouse_input(&mut self, state: ElementState, button: MouseButton) {
        let p = self.pointer;
        match (button, state) {
            (MouseButton::Left, ElementState::Pressed) => {
                if self.chrome.press(p) {
                    self.redraw();
                    return;
                }
                let now = Instant::now();
                let slop = 6.0 * self.scale_factor;
                if let Some((t, q)) = self.last_click {
                    if now - t < Duration::from_millis(400) && (q.0 - p.0).abs() < slop && (q.1 - p.1).abs() < slop {
                        self.last_click = None;
                        self.view.toggle_zoom(p);
                        if !self.view.fitted {
                            self.after_zoom(p);
                        } else {
                            self.chrome.hide_badge();
                        }
                        self.redraw();
                        return;
                    }
                }
                self.last_click = Some((now, p));
                // Clicking the ground beside the photograph switches between
                // floating and a window that hugs it, as Picasa did.
                if self.view.is_in_surround(p.0, p.1) && !self.chrome.is_over_strip(p) {
                    self.toggle_windowed();
                    return;
                }
                if self.view.has_image() {
                    self.drag = Some(p);
                    self.update_cursor();
                }
            }
            (MouseButton::Left, ElementState::Released) => {
                if let Some(action) = self.chrome.release(p) {
                    self.perform_action(action);
                }
                if self.drag.take().is_some() {
                    self.update_cursor();
                }
                self.redraw();
            }
            (MouseButton::Back, ElementState::Pressed) => self.step(-1),
            (MouseButton::Forward, ElementState::Pressed) => self.step(1),
            _ => {}
        }
    }

    /// A wheel zooms where you point, as Picasa did; a touchpad pans, as it
    /// does everywhere else. Control plus the wheel walks the folder.
    fn wheel(&mut self, delta: MouseScrollDelta) {
        let p = self.pointer;
        match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                let v = if y.abs() >= x.abs() { y } else { x };
                if v == 0.0 {
                    return;
                }
                if self.chrome.is_over_strip(p) || self.mods.control_key() {
                    self.nav_accum += v;
                    let steps = self.nav_accum.trunc();
                    if steps != 0.0 {
                        self.nav_accum -= steps;
                        self.step(-(steps as isize));
                    }
                    return;
                }
                // A quick spin travels further, like macOS's wheel acceleration.
                let now = Instant::now();
                let quick = self.wheel_last.map(|t| now - t < Duration::from_millis(60)).unwrap_or(false);
                self.wheel_last = Some(now);
                let factor = 1.12f32.powf(y * if quick { 1.6 } else { 1.0 });
                self.view.zoom_smoothly(factor, p);
                self.after_zoom(p);
            }
            MouseScrollDelta::PixelDelta(d) => {
                let (dx, dy) = (d.x as f32, d.y as f32);
                if self.chrome.is_over_strip(p) {
                    let step = self.chrome.metrics.step();
                    self.scrub_accum += if dx.abs() > dy.abs() { dx } else { dy };
                    let steps = (self.scrub_accum / step).trunc();
                    if steps != 0.0 {
                        self.scrub_accum -= steps * step;
                        self.step(-(steps as isize));
                    }
                } else if self.mods.control_key() {
                    self.view.zoom_smoothly((dy * 0.004).exp(), p);
                    self.after_zoom(p);
                } else {
                    self.view.pan(dx, dy);
                    self.update_cursor();
                    self.redraw();
                }
            }
        }
    }
}

fn upload_rgba(canvas: &mut Canvas<OpenGl>, img: &RgbaImage, flags: ImageFlags) -> Option<ImageId> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let src = Img::new(img.as_raw().as_rgba(), w, h);
    canvas.create_image(ImageSource::Rgba(src), flags).ok()
}

/// The ground behind transparent pixels: two greys, so a transparent photo
/// reads as transparent rather than as dark.
fn make_checker(canvas: &mut Canvas<OpenGl>) -> Option<ImageId> {
    let (a, b) = ([77u8, 77, 77, 255], [56u8, 56, 56, 255]);
    let px: Vec<u8> = [a, b, b, a].concat();
    let img = RgbaImage::from_raw(2, 2, px)?;
    upload_rgba(canvas, &img, ImageFlags::REPEAT_X | ImageFlags::REPEAT_Y | ImageFlags::NEAREST)
}

fn display_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Decimal units, the way Casa and Finder show them.
fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1000.0 {
        format!("{bytes} bytes")
    } else if b < 1e6 {
        format!("{:.0} KB", b / 1e3)
    } else if b < 1e9 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.2} GB", b / 1e9)
    }
}
