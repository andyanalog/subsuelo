//! The synth's settings as the UI, projects and MIDI learn see them (named, serializable),
//! and their conversion to the engine's `SynthParams`.

use serde::{Deserialize, Serialize};
use subsuelo_engine::dsp::Wave;
use subsuelo_engine::synth::{Adsr, SynthParams};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SynthConfig {
    /// "saw", "square", "triangle", "sine".
    pub wave1: String,
    pub wave2: String,
    pub osc2: f32,
    pub detune: f32,
    pub osc2_octave: i8,
    pub sub: f32,
    pub noise: f32,
    pub cutoff: f32,
    pub resonance: f32,
    pub env_amount: f32,
    pub key_track: f32,
    pub velocity: f32,
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub f_attack: f32,
    pub f_decay: f32,
    pub f_sustain: f32,
    pub f_release: f32,
    pub glide: f32,
    pub drive: f32,
    pub level: f32,
    pub delay: f32,
    pub reverb: f32,
    pub octave: i8,
}

impl Default for SynthConfig {
    fn default() -> Self {
        Self::from_params(&SynthParams::default())
    }
}

fn wave_name(w: Wave) -> String {
    match w {
        Wave::Saw => "saw",
        Wave::Square => "square",
        Wave::Triangle => "triangle",
        Wave::Sine => "sine",
    }
    .into()
}

fn wave(name: &str) -> Wave {
    match name {
        "square" => Wave::Square,
        "triangle" => Wave::Triangle,
        "sine" => Wave::Sine,
        _ => Wave::Saw,
    }
}

/// Range of each numeric setting (what a MIDI knob sweeps, what the UI allows).
pub fn range(param: &str) -> Option<(f32, f32)> {
    Some(match param {
        "osc2" | "sub" | "noise" | "cutoff" | "resonance" | "key_track" | "velocity"
        | "sustain" | "f_sustain" | "drive" | "level" | "delay" | "reverb" => (0.0, 1.0),
        "detune" => (0.0, 50.0),
        "env_amount" => (-1.0, 1.0),
        "attack" | "f_attack" => (0.0005, 4.0),
        "decay" | "f_decay" => (0.01, 4.0),
        "release" | "f_release" => (0.01, 6.0),
        "glide" => (0.0, 1.0),
        _ => return None,
    })
}

impl SynthConfig {
    pub fn from_params(p: &SynthParams) -> Self {
        Self {
            wave1: wave_name(p.wave1),
            wave2: wave_name(p.wave2),
            osc2: p.osc2,
            detune: p.detune,
            osc2_octave: p.osc2_octave,
            sub: p.sub,
            noise: p.noise,
            cutoff: p.cutoff,
            resonance: p.resonance,
            env_amount: p.env_amount,
            key_track: p.key_track,
            velocity: p.velocity,
            attack: p.amp.attack,
            decay: p.amp.decay,
            sustain: p.amp.sustain,
            release: p.amp.release,
            f_attack: p.filter_env.attack,
            f_decay: p.filter_env.decay,
            f_sustain: p.filter_env.sustain,
            f_release: p.filter_env.release,
            glide: p.glide,
            drive: p.drive,
            level: p.level,
            delay: p.delay,
            reverb: p.reverb,
            octave: p.octave,
        }
    }

    /// The engine's parameters, every value kept inside its range.
    pub fn to_params(&self) -> SynthParams {
        let c = |name: &str, v: f32| {
            let (lo, hi) = range(name).unwrap_or((0.0, 1.0));
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                lo
            }
        };
        SynthParams {
            wave1: wave(&self.wave1),
            wave2: wave(&self.wave2),
            osc2: c("osc2", self.osc2),
            detune: c("detune", self.detune),
            osc2_octave: self.osc2_octave.clamp(-1, 1),
            sub: c("sub", self.sub),
            noise: c("noise", self.noise),
            cutoff: c("cutoff", self.cutoff),
            resonance: c("resonance", self.resonance),
            env_amount: c("env_amount", self.env_amount),
            key_track: c("key_track", self.key_track),
            velocity: c("velocity", self.velocity),
            amp: Adsr {
                attack: c("attack", self.attack),
                decay: c("decay", self.decay),
                sustain: c("sustain", self.sustain),
                release: c("release", self.release),
            },
            filter_env: Adsr {
                attack: c("f_attack", self.f_attack),
                decay: c("f_decay", self.f_decay),
                sustain: c("f_sustain", self.f_sustain),
                release: c("f_release", self.f_release),
            },
            glide: c("glide", self.glide),
            drive: c("drive", self.drive),
            level: c("level", self.level),
            delay: c("delay", self.delay),
            reverb: c("reverb", self.reverb),
            octave: self.octave.clamp(-2, 2),
        }
    }

    /// Set one numeric setting by name (clamped). Returns the value set.
    pub fn set(&mut self, param: &str, v: f32) -> Option<f32> {
        let (lo, hi) = range(param)?;
        let v = v.clamp(lo, hi);
        let slot = match param {
            "osc2" => &mut self.osc2,
            "detune" => &mut self.detune,
            "sub" => &mut self.sub,
            "noise" => &mut self.noise,
            "cutoff" => &mut self.cutoff,
            "resonance" => &mut self.resonance,
            "env_amount" => &mut self.env_amount,
            "key_track" => &mut self.key_track,
            "velocity" => &mut self.velocity,
            "attack" => &mut self.attack,
            "decay" => &mut self.decay,
            "sustain" => &mut self.sustain,
            "release" => &mut self.release,
            "f_attack" => &mut self.f_attack,
            "f_decay" => &mut self.f_decay,
            "f_sustain" => &mut self.f_sustain,
            "f_release" => &mut self.f_release,
            "glide" => &mut self.glide,
            "drive" => &mut self.drive,
            "level" => &mut self.level,
            "delay" => &mut self.delay,
            "reverb" => &mut self.reverb,
            _ => return None,
        };
        *slot = v;
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_clamps() {
        let c = SynthConfig::default();
        assert_eq!(c.to_params(), SynthParams::default());
        let wild = SynthConfig {
            wave1: "nonsense".into(),
            cutoff: 7.0,
            release: f32::NAN,
            octave: 9,
            ..SynthConfig::default()
        };
        let p = wild.to_params();
        assert_eq!(
            (p.wave1, p.cutoff, p.amp.release, p.octave),
            (Wave::Saw, 1.0, 0.01, 2)
        );
    }

    #[test]
    fn set_by_name_for_midi_learn() {
        let mut c = SynthConfig::default();
        assert_eq!(c.set("cutoff", 0.25), Some(0.25));
        assert_eq!(c.set("detune", 80.0), Some(50.0));
        assert_eq!(c.set("wave1", 1.0), None);
        assert_eq!(c.cutoff, 0.25);
    }

    #[test]
    fn old_projects_without_some_fields_load() {
        let c: SynthConfig = serde_json::from_str(r#"{"wave1":"square","cutoff":0.3}"#).unwrap();
        assert_eq!(
            (c.wave1.as_str(), c.cutoff, c.level),
            ("square", 0.3, SynthConfig::default().level)
        );
    }
}
