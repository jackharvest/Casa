//! Background decoding.
//!
//! Two queues: *high* for the photograph on screen and its neighbours, *low*
//! for filmstrip thumbnails. One worker only ever takes high work, so a burst
//! of thumbnails can never stand between an arrow key and the next photo;
//! the others take high work first and thumbnails when there is none.
//!
//! The main thread replaces a queue wholesale whenever its idea of what is
//! wanted changes (you pressed an arrow, the filmstrip scrolled), so stale
//! requests simply disappear instead of being decoded and thrown away.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use image::RgbaImage;

use crate::decode::{self, Decoded};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Scaled to fit the screen: what you see when the photo is fitted.
    Display,
    /// Every pixel, for zooming in.
    Full,
    Thumb,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub path: PathBuf,
    pub kind: Kind,
}

pub enum Done {
    Image { key: Key, result: Result<Decoded, String> },
    Thumb { key: Key, result: Result<RgbaImage, String> },
}

struct State {
    high: VecDeque<Key>,
    low: VecDeque<Key>,
    /// Running, or finished but not yet acknowledged by the main thread.
    busy: HashSet<Key>,
    budget: (u32, u32),
    shutdown: bool,
}

pub struct Pipeline {
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl Pipeline {
    pub fn new(budget: (u32, u32), deliver: impl Fn(Done) + Send + Sync + 'static) -> Self {
        let shared = Arc::new((
            Mutex::new(State {
                high: VecDeque::new(),
                low: VecDeque::new(),
                busy: HashSet::new(),
                budget,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let deliver = Arc::new(deliver);
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mixed = (cores.saturating_sub(1)).clamp(1, 3);
        for i in 0..=mixed {
            let shared = shared.clone();
            let deliver = deliver.clone();
            let high_only = i == 0;
            std::thread::Builder::new()
                .name(format!("casa-decode-{i}"))
                .spawn(move || worker(shared, deliver, high_only))
                .expect("spawn decoder");
        }
        Pipeline { shared }
    }

    pub fn set_budget(&self, budget: (u32, u32)) {
        self.shared.0.lock().unwrap().budget = budget;
    }

    /// Replaces the high-priority queue. Order is priority.
    pub fn want_high(&self, keys: Vec<Key>) {
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().unwrap();
        s.high = keys.into_iter().filter(|k| !s.busy.contains(k)).collect();
        cv.notify_all();
    }

    pub fn want_low(&self, keys: Vec<Key>) {
        let (lock, cv) = &*self.shared;
        let mut s = lock.lock().unwrap();
        s.low = keys.into_iter().filter(|k| !s.busy.contains(k)).collect();
        cv.notify_all();
    }

    /// The main thread has taken delivery of `key`; it may be requested again.
    pub fn ack(&self, key: &Key) {
        self.shared.0.lock().unwrap().busy.remove(key);
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        lock.lock().unwrap().shutdown = true;
        cv.notify_all();
    }
}

fn worker(shared: Arc<(Mutex<State>, Condvar)>, deliver: Arc<impl Fn(Done)>, high_only: bool) {
    let (lock, cv) = &*shared;
    loop {
        let (key, budget) = {
            let mut s = lock.lock().unwrap();
            loop {
                if s.shutdown {
                    return;
                }
                // Marked busy under the same lock it is taken under, so the
                // main thread can never queue it a second time in between.
                if let Some(k) = s.high.pop_front() {
                    s.busy.insert(k.clone());
                    break (k, s.budget);
                }
                if !high_only {
                    if let Some(k) = s.low.pop_front() {
                        s.busy.insert(k.clone());
                        break (k, s.budget);
                    }
                }
                s = cv.wait(s).unwrap();
            }
        };
        let done = match key.kind {
            Kind::Display => {
                let result = decode::decode(&key.path, Some(budget));
                Done::Image { key, result }
            }
            Kind::Full => {
                let result = decode::decode(&key.path, None);
                Done::Image { key, result }
            }
            Kind::Thumb => {
                let result = decode::thumbnail(&key.path);
                Done::Thumb { key, result }
            }
        };
        deliver(done);
    }
}
