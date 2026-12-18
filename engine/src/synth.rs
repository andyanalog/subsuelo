//! The built-in polyphonic synth: two PolyBLEP oscillators (detune, octave), sub, noise,
//! a resonant state-variable low-pass with its own envelope and key tracking, amp ADSR,
//! glide and drive. 16 preallocated voices, oldest stolen; nothing allocates while playing.

use crate::dsp::{drive_trim, Drive, Osc, Rng, Wave};

pub const SYNTH_VOICES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Adsr {
    /// Seconds.
    pub attack: f32,
    pub decay: f32,
    /// 0..1.
    pub sustain: f32,
    pub release: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthParams {
    pub wave1: Wave,
    pub wave2: Wave,
    /// Oscillator 2 level, 0..1.
    pub osc2: f32,
    /// Oscillator 2 detune in cents (0..50) and octave (-1, 0, 1).
    pub detune: f32,
    pub osc2_octave: i8,
    /// Square sub one octave down, 0..1.
    pub sub: f32,
    pub noise: f32,
    /// Filter cutoff 0..1 (20 Hz … 18 kHz, exponential), resonance 0..1.
    pub cutoff: f32,
    pub resonance: f32,
    /// How far the filter envelope opens the filter (-1..1, in cutoff units).
    pub env_amount: f32,
    /// 0 = same cutoff for every note, 1 = cutoff follows the note.
    pub key_track: f32,
    /// How much velocity opens the filter, 0..1.
    pub velocity: f32,
    pub amp: Adsr,
    pub filter_env: Adsr,
    /// Seconds to slide to a new note (0 = off).
    pub glide: f32,
    pub drive: f32,
    pub level: f32,
    pub delay: f32,
    pub reverb: f32,
    /// Whole-synth transpose in octaves (-2..2).
    pub octave: i8,
}

impl Default for SynthParams {
    fn default() -> Self {
        Self {
            wave1: Wave::Saw,
            wave2: Wave::Saw,
            osc2: 0.5,
            detune: 8.0,
            osc2_octave: 0,
            sub: 0.2,
            noise: 0.0,
            cutoff: 0.55,
            resonance: 0.25,
            env_amount: 0.3,
            key_track: 0.5,
            velocity: 0.3,
            amp: Adsr {
                attack: 0.005,
                decay: 0.3,
                sustain: 0.7,
                release: 0.25,
            },
            filter_env: Adsr {
                attack: 0.005,
                decay: 0.35,
                sustain: 0.2,
                release: 0.3,
            },
            glide: 0.0,
            drive: 0.0,
            level: 0.7,
            delay: 0.0,
            reverb: 0.15,
            octave: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Attack,
    Decay,
    Sustain,
    Release,
    Off,
}

#[derive(Debug, Clone, Copy)]
struct Env {
    stage: Stage,
    value: f32,
}

impl Env {
    const OFF: Env = Env {
        stage: Stage::Off,
        value: 0.0,
    };

    #[inline]
    fn next(&mut self, a: &Adsr, sr: f32) -> f32 {
        // Linear attack, exponential decay and release (time constant ≈ the set time / 4).
        let coef = |t: f32| 1.0 - (-4.0 / (t.max(0.001) * sr)).exp();
        match self.stage {
            Stage::Attack => {
                self.value += 1.0 / (a.attack.max(0.0005) * sr);
                if self.value >= 1.0 {
                    self.value = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.value += (a.sustain - self.value) * coef(a.decay);
                if (self.value - a.sustain).abs() < 1e-4 {
                    self.value = a.sustain;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => self.value = a.sustain,
            Stage::Release => {
                self.value -= self.value * coef(a.release);
                if self.value < 1e-4 {
                    self.value = 0.0;
                    self.stage = Stage::Off;
                }
            }
            Stage::Off => {}
        }
        self.value
    }
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    note: u8,
    velocity: f32,
    freq: f32,
    target: f32,
    age: u64,
    /// Frames left before the voice releases by itself (notes from code); 0 = until note off.
    hold: u32,
    o1: Osc,
    o2: Osc,
    sub: Osc,
    amp: Env,
    fenv: Env,
    // State-variable filter (TPT) state.
    ic1: f32,
    ic2: f32,
}

impl Voice {
    fn active(&self) -> bool {
        self.amp.stage != Stage::Off
    }
}

pub struct Synth {
    pub params: SynthParams,
    voices: [Voice; SYNTH_VOICES],
    age: u64,
    rng: Rng,
    /// The last note played (where glide starts from).
    last_freq: f32,
    /// This block's sound before the level knob and ducking: the vocoder's carrier
    /// (so it works with the synth turned down). The engine reads and clears it.
    pub carrier: Box<[f32]>,
}

fn note_freq(note: f32) -> f32 {
    440.0 * 2f32.powf((note - 69.0) / 12.0)
}

/// Cutoff 0..1 → Hz (20 … 18 000, exponential).
pub fn cutoff_hz(c: f32) -> f32 {
    20.0 * 900f32.powf(c.clamp(0.0, 1.0))
}

impl Default for Synth {
    fn default() -> Self {
        Self::new()
    }
}

impl Synth {
    pub fn new() -> Self {
        let v = Voice {
            note: 0,
            velocity: 0.0,
            freq: 0.0,
            target: 0.0,
            age: 0,
            hold: 0,
            o1: Osc::default(),
            o2: Osc::default(),
            sub: Osc::default(),
            amp: Env::OFF,
            fenv: Env::OFF,
            ic1: 0.0,
            ic2: 0.0,
        };
        Self {
            params: SynthParams::default(),
            voices: [v; SYNTH_VOICES],
            age: 0,
            rng: Rng::new(0x5eed),
            last_freq: 0.0,
            carrier: vec![0.0; crate::MAX_BLOCK].into_boxed_slice(),
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active()).count()
    }

    /// Voices still held (sounding and not yet in their release).
    pub fn held_voices(&self) -> usize {
        self.voices
            .iter()
            .filter(|v| v.active() && v.amp.stage != Stage::Release)
            .count()
    }

    /// Notes held now (sounding, not releasing), lowest first, as heard (with the octave
    /// setting). Fills `out`, returns how many.
    pub fn held_notes(&self, out: &mut [u8]) -> usize {
        let shift = 12 * self.params.octave as i32;
        let mut n = 0;
        for v in self
            .voices
            .iter()
            .filter(|v| v.active() && v.amp.stage != Stage::Release)
        {
            let note = (v.note as i32 + shift).clamp(0, 127) as u8;
            if n < out.len() && !out[..n].contains(&note) {
                out[n] = note;
                n += 1;
            }
        }
        out[..n].sort_unstable();
        n
    }

    pub fn note_on(&mut self, note: u8, velocity: u8) {
        if velocity == 0 {
            return self.note_off(note);
        }
        self.start(note, velocity, 0);
    }

    /// A note that releases by itself after `frames` (a note from a code pattern).
    pub fn note_for(&mut self, note: u8, velocity: u8, frames: u32) {
        if velocity > 0 {
            self.start(note, velocity, frames.max(1));
        }
    }

    fn start(&mut self, note: u8, velocity: u8, hold: u32) {
        self.age += 1;
        let p = self.params;
        let freq = note_freq(note as f32 + 12.0 * p.octave as f32);
        // Same note again: retrigger that voice; else a free one; else steal the oldest.
        let idx = self
            .voices
            .iter()
            .position(|v| v.active() && v.note == note)
            .or_else(|| self.voices.iter().position(|v| !v.active()))
            .unwrap_or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            });
        let start = if p.glide > 0.0 && self.last_freq > 0.0 {
            self.last_freq
        } else {
            freq
        };
        let v = &mut self.voices[idx];
        let fresh = !v.active();
        v.note = note;
        v.velocity = velocity as f32 / 127.0;
        v.freq = start;
        v.target = freq;
        v.age = self.age;
        v.hold = hold;
        v.amp.stage = Stage::Attack;
        v.fenv.stage = Stage::Attack;
        if fresh {
            v.amp.value = 0.0;
            v.fenv.value = 0.0;
            v.ic1 = 0.0;
            v.ic2 = 0.0;
        }
        self.last_freq = freq;
    }

    pub fn note_off(&mut self, note: u8) {
        for v in self
            .voices
            .iter_mut()
            .filter(|v| v.active() && v.note == note)
        {
            v.amp.stage = Stage::Release;
            v.fenv.stage = Stage::Release;
            v.hold = 0;
        }
    }

    pub fn all_off(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.active()) {
            v.amp.stage = Stage::Release;
            v.fenv.stage = Stage::Release;
        }
    }

    /// Add frames `from..to` into the dry and send buffers (and the synth stem, if given).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        sr: f32,
        from: usize,
        to: usize,
        dry_l: &mut [f32],
        dry_r: &mut [f32],
        dsend: (&mut [f32], &mut [f32]),
        rsend: (&mut [f32], &mut [f32]),
        mut stem: Option<(&mut [f32], &mut [f32])>,
        duck: Option<&[f32]>,
    ) {
        let p = self.params;
        if from >= to || !self.voices.iter().any(|v| v.active()) {
            return;
        }
        let drive = Drive::new(p.drive);
        let gain = p.level * drive_trim(p.drive) * 0.5;
        let carrier_gain = drive_trim(p.drive) * 0.5;
        let detune = 2f32.powf(p.detune / 1200.0) * 2f32.powi(p.osc2_octave as i32);
        let glide = if p.glide > 0.0 {
            1.0 - (-1.0 / (p.glide * sr / 4.0)).exp()
        } else {
            1.0
        };
        let k = 2.0 - 1.96 * p.resonance.clamp(0.0, 1.0); // damping: 2 (none) … 0.04 (near self-oscillation)
        let (dl, dr) = dsend;
        let (rl, rr) = rsend;
        for v in self.voices.iter_mut().filter(|v| v.active()) {
            let mut g = 0.0f32;
            let (mut a1, mut a2, mut a3) = (0.0, 0.0, 0.0);
            for i in from..to {
                if v.hold > 0 {
                    v.hold -= 1;
                    if v.hold == 0 {
                        v.amp.stage = Stage::Release;
                        v.fenv.stage = Stage::Release;
                    }
                }
                v.freq += (v.target - v.freq) * glide;
                let amp = v.amp.next(&p.amp, sr);
                let fe = v.fenv.next(&p.filter_env, sr);
                if v.amp.stage == Stage::Off {
                    break;
                }
                // Filter coefficients every 8 frames (tan is the costly part).
                if (i - from).is_multiple_of(8) {
                    let note_oct = (v.freq / 261.63).log2(); // octaves from middle C
                    let c = p.cutoff
                        + p.env_amount * fe
                        + p.key_track * note_oct / 9.8
                        + p.velocity * (v.velocity - 0.5) * 0.3;
                    let fc = cutoff_hz(c).min(sr * 0.45);
                    g = (std::f32::consts::PI * fc / sr).tan();
                    a1 = 1.0 / (1.0 + g * (g + k));
                    a2 = g * a1;
                    a3 = g * a2;
                }
                let x = v.o1.next(p.wave1, v.freq, sr)
                    + p.osc2 * v.o2.next(p.wave2, v.freq * detune, sr)
                    + p.sub * v.sub.next(Wave::Square, v.freq * 0.5, sr)
                    + p.noise * (self.rng.next_f32() * 2.0 - 1.0);
                // TPT state-variable low-pass (Zavalishin / Simper).
                let v3 = x - v.ic2;
                let v1 = a1 * v.ic1 + a2 * v3;
                let v2 = v.ic2 + a2 * v.ic1 + a3 * v3;
                v.ic1 = 2.0 * v1 - v.ic1;
                v.ic2 = 2.0 * v2 - v.ic2;
                let y0 = drive.process(v2 * 0.5) * amp * (0.5 + 0.5 * v.velocity);
                if let Some(c) = self.carrier.get_mut(i) {
                    *c += y0 * carrier_gain;
                }
                let mut y = y0 * gain;
                if let Some(d) = duck {
                    y *= d[i];
                }
                dry_l[i] += y;
                dry_r[i] += y;
                if let Some((sl, sr)) = stem.as_mut() {
                    sl[i] += y;
                    sr[i] += y;
                }
                if p.delay > 0.0 {
                    dl[i] += y * p.delay;
                    dr[i] += y * p.delay;
                }
                if p.reverb > 0.0 {
                    rl[i] += y * p.reverb;
                    rr[i] += y * p.reverb;
                }
            }
            let _ = g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Synth, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames];
        let (mut r, mut a, mut b, mut c, mut d) = (
            vec![0.0; frames],
            vec![0.0; frames],
            vec![0.0; frames],
            vec![0.0; frames],
            vec![0.0; frames],
        );
        s.render(
            48_000.0,
            0,
            frames,
            &mut out,
            &mut r,
            (&mut a, &mut b),
            (&mut c, &mut d),
            None,
            None,
        );
        out
    }

    #[test]
    fn plays_the_right_pitch() {
        let mut s = Synth::new();
        s.params = SynthParams {
            wave1: Wave::Sine,
            osc2: 0.0,
            sub: 0.0,
            cutoff: 1.0,
            resonance: 0.0,
            env_amount: 0.0,
            ..SynthParams::default()
        };
        s.note_on(69, 127); // A4 = 440 Hz
        let out = run(&mut s, 48_000);
        // Count rising zero crossings over the last half second.
        let crossings = out[24_000..]
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count();
        assert!(
            (219..=221).contains(&crossings),
            "{crossings} cycles in 0.5 s"
        );
    }

    #[test]
    fn envelope_releases_and_the_voice_frees() {
        let mut s = Synth::new();
        s.note_on(60, 100);
        let a = run(&mut s, 4_800);
        assert!(a.iter().any(|x| x.abs() > 0.01));
        assert_eq!(s.active_voices(), 1);
        s.note_off(60);
        run(&mut s, 48_000); // release 0.25 s
        assert_eq!(s.active_voices(), 0);
    }

    #[test]
    fn steals_the_oldest_when_full_and_retriggers_the_same_note() {
        let mut s = Synth::new();
        for n in 0..SYNTH_VOICES as u8 {
            s.note_on(40 + n, 100);
        }
        s.note_on(40, 100); // same note: no new voice
        assert_eq!(s.active_voices(), SYNTH_VOICES);
        s.note_on(90, 100); // full: steals note 41 (the oldest still holding its first trigger)
        assert_eq!(s.active_voices(), SYNTH_VOICES);
        assert!(s.voices.iter().any(|v| v.note == 90) && !s.voices.iter().any(|v| v.note == 41));
    }

    #[test]
    fn filter_darkens_and_resonance_stays_stable() {
        let play = |cutoff: f32, resonance: f32| {
            let mut s = Synth::new();
            s.params = SynthParams {
                cutoff,
                resonance,
                env_amount: 0.0,
                key_track: 0.0,
                velocity: 0.0,
                ..SynthParams::default()
            };
            s.note_on(72, 127); // C5, 523 Hz
            run(&mut s, 9_600)
        };
        let rms = |v: &[f32]| (v[4_800..].iter().map(|x| x * x).sum::<f32>() / 4_800.0).sqrt();
        // Cutoff 0.3 ≈ 150 Hz: nearly two octaves below the note, so most of it is gone.
        let (bright, dark) = (play(1.0, 0.0), play(0.3, 0.0));
        assert!(
            rms(&dark) < rms(&bright) * 0.2,
            "{} vs {}",
            rms(&dark),
            rms(&bright)
        );
        // Full resonance at a low and a high cutoff: rings, but stays bounded and finite.
        for c in [0.1, 0.95] {
            let r = play(c, 1.0);
            assert!(
                r.iter().all(|x| x.is_finite() && x.abs() < 4.0),
                "cutoff {c}: max {}",
                r.iter().fold(0f32, |m, x| m.max(x.abs()))
            );
        }
    }

    #[test]
    fn notes_from_code_release_on_the_exact_frame() {
        let mut s = Synth::new();
        s.params.amp = Adsr {
            attack: 0.001,
            decay: 0.01,
            sustain: 1.0,
            release: 0.01,
        };
        s.note_for(60, 100, 1000);
        // Still holding at frame 999, releasing from frame 1000.
        run(&mut s, 999);
        assert!(s
            .voices
            .iter()
            .any(|v| v.active() && v.amp.stage != Stage::Release));
        run(&mut s, 1);
        assert!(s
            .voices
            .iter()
            .filter(|v| v.active())
            .all(|v| v.amp.stage == Stage::Release));
        run(&mut s, 48_000);
        assert_eq!(s.active_voices(), 0);
        // A held MIDI note never releases by itself.
        s.note_on(64, 100);
        run(&mut s, 5000);
        assert_eq!(s.active_voices(), 1);
    }
}
