//! The light on a thread of its own: it is asked for a frame and calls back when there is one, so the app never waits
//! for the graphics card. The device is made with the first frame and freed with the panel.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use livae_core::games::view::{Clock, Sky};

use crate::motion::{Aim, Motion};
use crate::sky::{Grade, Moment, Pane};
use crate::Gpu;

/// A finished picture: opaque BGRA, rows from the top.
#[derive(Debug)]
pub struct Frame {
    /// Counts up, so an app knows a new one.
    pub serial: u64,
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

struct Job {
    pane: Pane,
    width: f64,
    moment: Moment,
    grade: Grade,
}

#[derive(Default)]
struct Shared {
    /// The next frame to draw: a newer one takes the place of one that has not begun.
    next: Option<Job>,
    quit: bool,
    frame: Option<Arc<Frame>>,
    /// Milliseconds the last moving frame took.
    took: Option<f32>,
    /// The picture at rest is the one that is there.
    still: bool,
    /// Moving frames so far, the time they took together and the slowest one's, in ms (for `--dump`).
    moved: (u32, f32, f32),
    /// What draws and how long it took to wake, or why nothing does.
    said: String,
    failed: bool,
}

struct Desk {
    shared: Mutex<Shared>,
    bell: Condvar,
}

impl Desk {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Lamp(Arc<Desk>);

impl Lamp {
    /// `wake` is called on the lamp's thread after each frame, and once when there will be no more.
    fn new(wake: impl Fn() + Send + 'static) -> Self {
        let desk = Arc::new(Desk { shared: Mutex::default(), bell: Condvar::new() });
        let theirs = desk.clone();
        let started = std::thread::Builder::new().name("livae-light".into()).spawn(move || work(&theirs, &wake));
        if started.is_err() {
            desk.lock().failed = true;
        }
        Self(desk)
    }

    fn ask(&self, job: Job) {
        let mut s = self.0.lock();
        if !s.failed {
            s.still = false;
            s.next = Some(job);
            self.0.bell.notify_one();
        }
    }
}

impl Drop for Lamp {
    fn drop(&mut self) {
        self.0.lock().quit = true;
        self.0.bell.notify_one();
    }
}

fn work(desk: &Desk, wake: &dyn Fn()) {
    let mut gpu: Option<Gpu> = None;
    let mut serial = 0;
    loop {
        let job = {
            let mut s = desk.lock();
            loop {
                if s.quit {
                    return;
                }
                match s.next.take() {
                    Some(job) => break job,
                    None => s = desk.bell.wait(s).unwrap_or_else(PoisonError::into_inner),
                }
            }
        };
        // A driver that panics or fails leaves the panel's head black; nothing else is touched.
        let drawn = catch_unwind(AssertUnwindSafe(|| {
            if gpu.is_none() {
                let t = Instant::now();
                gpu = Gpu::new(software());
                desk.lock().said = gpu.as_ref().map_or("no graphics card".into(), |g| format!("{} after {} ms", g.adapter, t.elapsed().as_millis()));
            }
            let t = Instant::now();
            let made = gpu.as_mut()?.draw(job.pane, job.width, &job.moment, &job.grade).ok()?;
            Some((made, t.elapsed().as_secs_f32() * 1000.0))
        }));
        let mut s = desk.lock();
        match drawn.ok().flatten() {
            Some(((sizes, bgra), took)) => {
                serial += 1;
                s.frame = Some(Arc::new(Frame { serial, w: sizes.out.0, h: sizes.out.1, bgra }));
                if job.grade.soft {
                    s.took = Some(took);
                    let (n, all, worst) = s.moved;
                    s.moved = (n + 1, all + took, worst.max(took));
                } else {
                    s.still = s.next.is_none();
                }
            }
            None => {
                (s.failed, s.frame) = (true, None);
                s.said += " (failed)";
                drop(s);
                wake();
                return;
            }
        }
        drop(s);
        wake();
    }
}

/// Checks may take a processor for a graphics card (`LIVAE_LIGHT_SOFTWARE=1`): far too slow for a real panel.
fn software() -> bool {
    std::env::var_os("LIVAE_LIGHT_SOFTWARE").is_some()
}

/// One panel's window: where its light is going, and the pictures of it on the way there.
pub struct Window {
    pane: Pane,
    width: f64,
    scale: f64,
    motion: Motion,
    /// The evening it is, for a screen that asks for no hour of its own.
    clock: Clock,
    lamp: Lamp,
    /// The picture at rest has been asked for.
    rested: bool,
    /// The first picture has been asked for.
    begun: bool,
    /// How much a moving frame is made easier for a slow card: 0 to 2.
    slow: usize,
}

/// A moving frame that takes longer than this, in ms, is made easier; one under a third of it, finer again.
const FRAME_MS: f32 = 13.0;

impl Window {
    /// The window of a panel `width` points wide, on a screen with `scale` pixels a point: the light of `clock`, at rest
    /// where `sky` asks. `wake` is called on another thread whenever there is a new picture.
    pub fn new(pane: Pane, width: f32, scale: f32, clock: Clock, sky: Sky, wake: impl Fn() + Send + 'static) -> Self {
        let Aim { hour, sun, cover, glow } = Aim::of(sky, clock);
        let at = Moment { year: clock.year, day: clock.day, sun, hour, utc: clock.utc as f64, cover, glow, ..Moment::default() };
        Self { pane, width: width as f64, scale: scale as f64, motion: Motion::new(at), clock, lamp: Lamp::new(wake), rested: false, begun: false, slow: 0 }
    }

    /// The light comes in from beyond the right edge.
    pub fn enter(&mut self) {
        self.motion.enter();
        self.rested = false;
    }

    /// Where a screen wants the light from here; with `still` it is there at once. True when that is somewhere new.
    pub fn aim(&mut self, sky: Sky, still: bool) -> bool {
        let new = self.motion.aim(Aim::of(sky, self.clock));
        if still {
            self.motion.settle();
        }
        if new {
            self.rested = false;
        }
        new
    }

    /// `ms` later: asks for the next picture. False once the light rests and its last picture was asked for: the
    /// clock can stop.
    pub fn tick(&mut self, ms: u32) -> bool {
        if self.rested {
            return false;
        }
        // The graphics card takes a moment to wake: the light waits for its first picture, then it moves.
        if self.begun {
            let s = self.lamp.0.lock();
            if s.failed || s.frame.is_none() {
                self.rested = s.failed;
                return !s.failed;
            }
        }
        let moving = self.motion.step(if self.begun { ms } else { 0 });
        self.begun = true;
        self.rested = !moving;
        let grade = if moving {
            let took = self.lamp.0.lock().took.take();
            if took.is_some_and(|t| t > FRAME_MS) {
                self.slow = (self.slow + 1).min(2);
            } else if took.is_some_and(|t| t < FRAME_MS / 3.0) {
                self.slow = self.slow.saturating_sub(1);
            }
            Grade::moving(self.scale, self.slow)
        } else {
            Grade::still(self.scale)
        };
        self.lamp.ask(Job { pane: self.pane, width: self.width, moment: *self.motion.moment(), grade });
        moving
    }

    /// The newest picture, and how high it is in points.
    pub fn frame(&self) -> Option<(Arc<Frame>, f32)> {
        let frame = self.lamp.0.lock().frame.clone()?;
        Some((frame, self.pane.height(self.width) as f32))
    }

    /// Nothing moves any more and the picture at rest is there (or never will be).
    pub fn at_rest(&self) -> bool {
        let s = self.lamp.0.lock();
        self.rested && (s.still || s.failed)
    }

    /// What draws it, for `--dump`.
    pub fn describe(&self) -> String {
        let s = self.lamp.0.lock();
        let m = self.motion.moment();
        let (n, all, worst) = s.moved;
        let frame = s.frame.as_ref().map_or("none".into(), |f| format!("{} ({}x{})", f.serial, f.w, f.h));
        format!("{}, frame {frame}, {n} moving in {:.1} ms each, {worst:.1} at most, hour {:.2} cover {:.2} glow {:.2} lag {:.3}", if s.said.is_empty() { "starting" } else { &s.said }, all / n.max(1) as f32, m.hour, m.cover, m.glow, m.lag)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// With a graphics card or without one, the light comes to rest and its clock can stop.
    #[test]
    fn it_always_comes_to_rest() {
        let (woke, wakes) = mpsc::channel();
        let clock = Clock { year: 2026, day: 358, hour: 20.0, utc: 2.0 };
        let mut w = Window::new(Pane::Nudge, 480.0, 1.0, clock, Sky::default(), move || {
            let _ = woke.send(());
        });
        w.enter();
        let start = Instant::now();
        while w.tick(60) {
            let _ = wakes.recv_timeout(Duration::from_millis(200));
            assert!(start.elapsed() < Duration::from_secs(60), "{}", w.describe());
        }
        while !w.at_rest() {
            wakes.recv_timeout(Duration::from_secs(10)).expect("the last picture, or word that there is none");
        }
        assert_eq!(w.frame().is_none(), w.describe().contains("failed"), "{}", w.describe());
        assert!(!w.tick(16));
    }
}
