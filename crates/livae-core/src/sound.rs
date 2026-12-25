//! Sound: the microphone and the output the system uses, chosen from a list in order, and the equaliser each output
//! gets. The platform code lists the devices, switches them and runs the equaliser; the choices live here.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::eq::{Design, Profile};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Sound {
    /// Output devices by name, first choice first. The first one connected is always the system's output: when a
    /// device comes or goes, and when anything else switches it. With none connected (or the list empty), the
    /// system's own choice stays.
    pub outputs: Vec<String>,
    /// Microphones the same way.
    pub inputs: Vec<String>,
    /// The equaliser, on or off for every device at once.
    pub eq: bool,
    /// Compare: the 10-band EQ and the filters pause while the preamp, boost and limiter stay, so the difference is
    /// heard at the same level.
    pub bypass: bool,
    /// One per output device, plus one for every device (`device` empty) that comes first.
    pub profiles: Vec<Profile>,
}

/// The device to switch to: the first of `wanted` that is connected, or none (then nothing changes).
pub fn pick<'a>(wanted: &'a [String], connected: &[String]) -> Option<&'a str> {
    wanted.iter().find(|w| connected.iter().any(|c| c == *w)).map(String::as_str)
}

/// Keeps Livae from fighting over a device: when something has switched away from the chosen one six times in ten
/// seconds, it is left alone for a minute. One each for the output and the microphone.
#[derive(Debug, Default)]
pub struct SwitchGuard {
    /// Livae's own recent switches.
    times: Vec<Instant>,
    until: Option<Instant>,
}

impl SwitchGuard {
    pub const fn new() -> Self {
        Self { times: Vec::new(), until: None }
    }

    /// Whether Livae may switch the device at `now`; a yes counts as a switch.
    pub fn allow(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|u| now < u) {
            return false;
        }
        self.times.retain(|t| now.duration_since(*t).as_secs() < 10);
        if self.times.len() >= 6 {
            self.until = Some(now + Duration::from_secs(60));
            self.times.clear();
            return false;
        }
        self.times.push(now);
        true
    }
}

impl Sound {
    /// What `device` plays through: the profile for every device, then its own; none when the equaliser is off or
    /// both are flat. An error names the profile and its bad line.
    pub fn design_for(&self, device: &str) -> Result<Option<Design>, String> {
        if !self.eq {
            return Ok(None);
        }
        let chosen = self.chain(device);
        let mut design = Design::of(&chosen).map_err(|e| {
            let name = chosen.iter().find(|p| crate::eq::parse(&p.filters).is_err()).map(|p| p.device.as_str()).unwrap_or("");
            if name.is_empty() { format!("All devices: {e}") } else { format!("{name}: {e}") }
        })?;
        if self.bypass {
            design.filters.clear();
        }
        Ok((!design.is_flat()).then_some(design))
    }

    /// The profiles `device` plays through, in order: the one for every device, then its own ("" alone: the first).
    pub fn chain(&self, device: &str) -> Vec<&Profile> {
        let mut chosen: Vec<&Profile> = self.profiles.iter().filter(|p| p.device.is_empty()).take(1).collect();
        if !device.is_empty() {
            chosen.extend(self.profiles.iter().filter(|p| p.device == device).take(1));
        }
        chosen
    }

    /// The profile for `device` ("" for every device), made when missing.
    pub fn profile_mut(&mut self, device: &str) -> &mut Profile {
        if let Some(i) = self.profiles.iter().position(|p| p.device == device) {
            return &mut self.profiles[i];
        }
        self.profiles.push(Profile { device: device.to_string(), ..Profile::default() });
        self.profiles.last_mut().unwrap()
    }
}

/// The Equalizer APO config for the outputs in `devices` (Windows name, endpoint GUID): each output its whole chain
/// (the profile for every device, then its own) under its own `Device:` line. Equalizer APO finds every word of a
/// pattern in "device name, connection name, GUID", so each line names the output twice, by GUID or by its
/// connection and device names ("Speakers (Realtek(R) Audio)" is connection "Speakers", device "Realtek(R)
/// Audio"). Equalizer APO has no limiter, so the gain is held where the curve peaks at 0 dB: a boost uses only the
/// headroom the filters leave, and nothing clips.
pub fn equalizer_apo(sound: &Sound, devices: &[(String, String)]) -> String {
    let mut out = String::from("# Written by Livae from its settings ([sound]); edits here are replaced. Livae, Settings, Equaliser.\n");
    for (name, guid) in devices {
        let Ok(Some(mut design)) = sound.design_for(name) else { continue };
        let peak = design.peak_db(48000.0);
        if peak > 0.0 {
            design.gain_db -= peak;
        }
        let parametric = crate::eq::Parametric { preamp: design.gain_db, filters: design.filters };
        let words = match name.strip_suffix(')').and_then(|n| n.split_once(" (")) {
            Some((connection, device)) => format!("{connection} {device}"),
            None => name.clone(),
        };
        out.push_str(&format!("Device: {guid}; {words}\n"));
        for line in crate::eq::format(&parametric).lines() {
            // Equalizer APO numbers nothing: "Filter: ON PK ...".
            let line = match line.split_once(": ON ") {
                Some((head, rest)) if head.starts_with("Filter") => format!("Filter: ON {rest}"),
                _ => line.to_string(),
            };
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.push_str("Device: all\n");
    out
}

/// Equalizer APO's `config.txt` with `Include: livae.txt` once, at the end after `Device: all`: Equalizer APO skips
/// every command that follows a `Device:` line naming another device, so without it Livae's file would load only
/// for that device.
pub fn include_livae(config: &str) -> String {
    let is = |l: &str, what: &str| l.trim().eq_ignore_ascii_case(what);
    let mut lines: Vec<&str> = config.lines().filter(|l| !is(l, "Include: livae.txt")).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty() || is(l, "Device: all")) {
        lines.pop();
    }
    let mut out = lines.join("\r\n");
    if !out.is_empty() {
        out.push_str("\r\n\r\n");
    }
    out.push_str("Device: all\r\nInclude: livae.txt\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_first_connected_choice_wins_and_none_leaves_the_system_alone() {
        let wanted = names(&["Shure MV7", "MacBook Pro Microphone"]);
        assert_eq!(pick(&wanted, &names(&["MacBook Pro Microphone", "Shure MV7", "AirPods"])), Some("Shure MV7"));
        assert_eq!(pick(&wanted, &names(&["AirPods", "MacBook Pro Microphone"])), Some("MacBook Pro Microphone"));
        assert_eq!(pick(&wanted, &names(&["AirPods"])), None);
        assert_eq!(pick(&[], &names(&["AirPods"])), None);
    }

    #[test]
    fn six_switches_in_ten_seconds_stand_livae_down_for_a_minute() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut g = SwitchGuard::new();
        assert!((0..6).all(|s| g.allow(at(s))));
        assert!(!g.allow(at(6)), "the seventh in ten seconds");
        assert!(!g.allow(at(65)));
        assert!(g.allow(at(66)), "a minute later");
        let mut slow = SwitchGuard::new();
        assert!((0..20).all(|i| slow.allow(at(i * 2))), "five in ten seconds is no fight");
    }

    #[test]
    fn each_device_gets_the_shared_profile_then_its_own() {
        let mut s = Sound { eq: true, ..Sound::default() };
        s.profile_mut("External Headphones").boost = 6.0;
        assert_eq!(s.design_for("External Headphones").unwrap().unwrap().gain_db, 6.0);
        assert!(s.design_for("MacBook Pro Speakers").unwrap().is_none(), "no profile: the sound is left alone");
        s.profile_mut("").boost = -1.0;
        assert_eq!(s.design_for("External Headphones").unwrap().unwrap().gain_db, 5.0);
        assert_eq!(s.design_for("MacBook Pro Speakers").unwrap().unwrap().gain_db, -1.0);
        s.profile_mut("MacBook Pro Speakers").filters = "Filter: ON ZZ Fc 1 Hz".into();
        assert!(s.design_for("MacBook Pro Speakers").unwrap_err().starts_with("MacBook Pro Speakers: Line 1"));
        s.profile_mut("MacBook Pro Speakers").filters = "Preamp: -2 dB\nFilter 1: ON PK Fc 1000 Hz Gain 3 dB Q 1".into();
        s.bypass = true;
        let compare = s.design_for("MacBook Pro Speakers").unwrap().unwrap();
        assert!(compare.filters.is_empty() && compare.gain_db == -3.0, "compare keeps the gains, pauses the filters");
        s.eq = false;
        assert!(s.design_for("External Headphones").unwrap().is_none());
    }

    #[test]
    fn equalizer_apo_gets_each_chain_by_guid_and_never_clips() {
        let mut s = Sound { eq: true, ..Sound::default() };
        let hp = s.profile_mut("Headphones (Realtek(R) Audio)");
        hp.boost = 12.0;
        hp.filters = "Preamp: -3 dB\nFilter 1: ON PK Fc 1000 Hz Gain 4 dB Q 1".into();
        let devices = [("Headphones (Realtek(R) Audio)".to_string(), "{guid-hp}".to_string()), ("Speakers".to_string(), "{guid-sp}".to_string())];
        let text = equalizer_apo(&s, &devices);
        assert!(text.contains("Device: {guid-hp}; Headphones Realtek(R) Audio\nPreamp: -4 dB\nFilter: ON PK Fc 1000 Hz Gain 4 dB Q 1\n"), "{text}");
        assert!(!text.contains("{guid-sp}") && text.ends_with("Device: all\n"));
        s.eq = false;
        assert!(!equalizer_apo(&s, &devices).contains("Device: {"));
    }

    #[test]
    fn livae_loads_for_every_device_whatever_came_before() {
        // A microphone section ends the owner's file: the include must not run only for that device.
        let config = "Device: USB Advanced Audio Device\nVSTPlugin: Library \"x.dll\"\nInclude: livae.txt\n";
        let fixed = include_livae(config);
        assert!(fixed.ends_with("VSTPlugin: Library \"x.dll\"\r\n\r\nDevice: all\r\nInclude: livae.txt\r\n"), "{fixed}");
        assert_eq!(include_livae(&fixed), fixed, "once is enough");
        assert_eq!(include_livae(""), "Device: all\r\nInclude: livae.txt\r\n");
    }
}
