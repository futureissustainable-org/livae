//! How the light moves. It comes in from beyond the right edge, an hour behind and out of focus, and runs to now fast at
//! first and slower and slower; a game moves the sun on the same way; clouds and dusk follow at their own pace. Then
//! nothing moves, and nothing is drawn.

use livae_core::games::view::{Clock, Sky};

use crate::sky::{Moment, LONG_DAY};

/// Seconds in which about two thirds of the way is covered.
const LIGHT: f64 = 0.75;
const GLOW: f64 = 0.38;
const COVER: f64 = 0.55;
const HOUR: f64 = 0.62;
const WIND: f64 = 0.9;
/// The wind as the light comes in, and when the sun is moved on.
const GUST: f64 = 1.35;
const BREEZE: f64 = 0.8;

/// Where the light should be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aim {
    pub hour: f64,
    /// The day whose path the sun takes.
    pub sun: f64,
    pub cover: f64,
    pub glow: f64,
}

impl Aim {
    /// What `sky` asks for in the evening of `clock`: its own hour, or an hour of the long day.
    pub fn of(sky: Sky, clock: Clock) -> Self {
        let utc = clock.utc as f64;
        let (sun, hour) = match sky.hour {
            None => (clock.day as f64, clock.hour as f64),
            Some(h) => (LONG_DAY.0, h as f64 + if (2.0..=3.0).contains(&utc) { utc - LONG_DAY.1 } else { 0.0 }),
        };
        Self { hour, sun, cover: sky.cover as f64, glow: sky.glow as f64 }
    }
}

#[derive(Clone, Debug)]
pub struct Motion {
    at: Moment,
    aim: Aim,
}

/// `at` closer to `to`; the last bit at once. True while it still moves.
fn ease(at: &mut f64, to: f64, s: f64, tau: f64, near: f64) -> bool {
    if *at == to {
        return false;
    }
    *at += (to - *at) * (1.0 - (-s / tau).exp());
    if (to - *at).abs() < near {
        *at = to;
    }
    true
}

impl Motion {
    /// At rest where `at` says.
    pub fn new(at: Moment) -> Self {
        Self { aim: Aim { hour: at.hour, sun: at.sun, cover: at.cover, glow: at.glow }, at }
    }

    pub fn moment(&self) -> &Moment {
        &self.at
    }

    /// The light comes in.
    pub fn enter(&mut self) {
        (self.at.lag, self.at.glow, self.at.wind) = (1.0, 0.0, GUST);
        (self.at.hour, self.at.sun, self.at.cover) = (self.aim.hour, self.aim.sun, self.aim.cover);
    }

    /// Where it should go from here. True when that is somewhere new.
    pub fn aim(&mut self, aim: Aim) -> bool {
        if aim == self.aim {
            return false;
        }
        if aim.hour != self.aim.hour {
            self.at.wind = self.at.wind.max(BREEZE);
        }
        self.aim = aim;
        true
    }

    /// Everything where it should be, at once.
    pub fn settle(&mut self) {
        let Aim { hour, sun, cover, glow } = self.aim;
        self.at = Moment { hour, sun, cover, glow, lag: 0.0, wind: 0.0, ..self.at };
    }

    /// `ms` later. True while something still moves.
    pub fn step(&mut self, ms: u32) -> bool {
        // A frame that came late is not caught up with in one leap.
        let s = ms.min(60) as f64 / 1000.0;
        let m = &mut self.at;
        m.time += s;
        let mut moving = ease(&mut m.lag, 0.0, s, LIGHT, 0.0012);
        moving |= ease(&mut m.wind, 0.0, s, WIND, 0.006);
        moving |= ease(&mut m.cover, self.aim.cover, s, COVER, 0.0015);
        moving |= ease(&mut m.glow, self.aim.glow, s, GLOW, 0.0015);
        moving |= ease(&mut m.sun, self.aim.sun, s, HOUR, 0.1);
        moving | ease(&mut m.hour, self.aim.hour, s, HOUR, 0.004)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(m: &mut Motion) -> f64 {
        let mut frames = 0;
        while m.step(16) {
            frames += 1;
            assert!(frames < 1000, "never comes to rest");
        }
        frames as f64 * 0.016
    }

    #[test]
    fn the_light_comes_in_fast_and_settles() {
        let mut m = Motion::new(Moment::default());
        assert!(!m.step(16), "at rest nothing moves");
        m.enter();
        assert_eq!((m.moment().lag, m.moment().glow), (1.0, 0.0));
        // Half the way in the first half second, never back.
        let mut before = 1.0;
        for _ in 0..33 {
            m.step(16);
            assert!(m.moment().lag < before);
            before = m.moment().lag;
        }
        assert!(before < 0.52, "{before}");
        let s = rest(&mut m);
        assert!((3.0..6.0).contains(&s), "{s} s");
        assert_eq!((m.moment().lag, m.moment().wind, m.moment().glow), (0.0, 0.0, 1.0));
    }

    #[test]
    fn the_sun_moves_on_and_clouds_follow() {
        let mut m = Motion::new(Moment::default());
        assert!(m.aim(Aim { hour: 20.5, sun: 263.0, cover: 1.0, glow: 0.26 }));
        assert!(!m.aim(Aim { hour: 20.5, sun: 263.0, cover: 1.0, glow: 0.26 }));
        assert!(m.moment().wind > 0.0, "a breeze goes with it");
        rest(&mut m);
        assert_eq!((m.moment().hour, m.moment().cover, m.moment().glow), (20.5, 1.0, 0.26));
        // With Reduce Motion it is there at once.
        m.aim(Aim { hour: 7.5, sun: 263.0, cover: 0.0, glow: 1.0 });
        m.settle();
        assert!(!m.step(16));
    }

    #[test]
    fn a_run_has_the_same_day_in_every_season() {
        let sky = |hour| Sky { hour, ..Sky::default() };
        let (winter, autumn) = (Clock { year: 2026, day: 358, hour: 20.0, utc: 2.0 }, Clock { year: 2026, day: 263, hour: 20.0, utc: 3.0 });
        // The same height of the sun: an hour less on the clock in winter time.
        assert_eq!((Aim::of(sky(Some(7.5)), winter).sun, Aim::of(sky(Some(7.5)), winter).hour), (263.0, 6.5));
        assert_eq!((Aim::of(sky(Some(7.5)), autumn).sun, Aim::of(sky(Some(7.5)), autumn).hour), (263.0, 7.5));
        // The journal and the nudge have the evening's own sky.
        assert_eq!((Aim::of(sky(None), winter).sun, Aim::of(sky(None), winter).hour), (358.0, 20.0));
    }
}
