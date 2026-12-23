//! Voice effects for an input strip, after the vocal chain: hard tune, harmonizer and vocoder.
//!
//! - **Pitch detection**: YIN on a copy of the voice decimated to about 12 kHz, every ~8 ms.
//! - **Tune and harmonies**: pitch-synchronous overlap-add (TD-PSOLA). Grains two periods long
//!   are taken from the voice one whole period apart, and laid down at the period of the note
//!   wanted. The vowel colour (formants) stays put, so a voice moved a fifth still sounds like
//!   the same singer: the "Messina" / Prismizer sound. This needs a fixed look-back of 2.6
//!   periods of the lowest pitch followed, so tuned and harmony voices come out that much
//!   after the dry voice: 33 ms down to 80 Hz, 16 ms if 165 Hz is low enough ([`RANGES`]).
//! - **Vocoder**: 16 bands from 100 Hz to 8 kHz. The voice's level in each band shapes the
//!   carrier: the synth (whatever it plays, from keys or code) or a buzz at the voice's own
//!   (tuned) pitch, which needs no keys at all.
//!
//! Everything is allocated in [`VoiceFx::new`]; `process` never allocates.

use crate::dsp::{Biquad, FilterKind, Rng};

/// Harmony voices at most.
pub const HARMONY_VOICES: usize = 4;
/// Scales: chromatic, major, natural minor, major pentatonic, minor pentatonic, dorian.
pub const SCALES: [u16; 6] = [
    0b1111_1111_1111,
    0b1010_1011_0101, // C D E F G A B (bit n = semitone n)
    0b0101_1010_1101, // C D Eb F G Ab Bb
    0b0010_1001_0101, // C D E G A
    0b0100_1010_1001, // C Eb F G Bb
    0b0110_1010_1101, // C D Eb F G A Bb
];
/// Interval harmonies, in semitones above (or below) the voice, then fitted to the scale.
pub const CHORDS: [&[i8]; 6] = [
    &[-12],       // octave down
    &[4],         // a third up
    &[4, 7],      // third and fifth
    &[7, 12],     // fifth and octave
    &[-12, 4, 7], // choir: octave down, third, fifth
    &[-12, 12],   // octaves
];

/// Where the harmony notes come from.
pub const HARMONY_OFF: u8 = 0;
/// The synth's held notes: keys played (MIDI keyboard, on-screen keys) and notes from code.
pub const HARMONY_KEYS: u8 = 1;
/// Fixed intervals above/below the voice ([`CHORDS`]).
pub const HARMONY_INTERVALS: u8 = 2;

/// Voice ranges: the lowest pitch followed (Hz). Pitch can only be known after hearing a couple
/// of periods, so the higher this is, the sooner tuned and harmony voices come out. A voice
/// that goes below its range passes through untuned.
pub const RANGES: [f32; 3] = [80.0, 120.0, 165.0];

/// Vocoder carrier: the synth.
pub const CARRIER_SYNTH: u8 = 0;
/// Vocoder carrier: a buzz at the voice's own (tuned) pitch.
pub const CARRIER_VOICE: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceParams {
    /// 0 = off; then how hard notes snap: gentle glide … instant (robotic).
    pub tune: f32,
    /// Key root, 0 = C … 11 = B.
    pub key: u8,
    /// Index into [`SCALES`].
    pub scale: u8,
    /// [`HARMONY_OFF`], [`HARMONY_KEYS`] or [`HARMONY_INTERVALS`].
    pub harmony: u8,
    /// Index into [`CHORDS`] (for intervals).
    pub chord: u8,
    /// Harmony voices' level, 0..1.
    pub harmony_level: f32,
    /// 0 = off … 1 = only the vocoder.
    pub vocoder: f32,
    /// [`CARRIER_SYNTH`] or [`CARRIER_VOICE`].
    pub carrier: u8,
    /// Index into [`RANGES`].
    pub range: u8,
}

impl Default for VoiceParams {
    fn default() -> Self {
        Self {
            tune: 0.0,
            key: 0,
            scale: 0,
            harmony: HARMONY_OFF,
            chord: 2,
            harmony_level: 0.7,
            vocoder: 0.0,
            carrier: CARRIER_SYNTH,
            range: 0,
        }
    }
}

impl VoiceParams {
    pub fn is_off(&self) -> bool {
        self.tune <= 0.0 && self.harmony == HARMONY_OFF && self.vocoder <= 0.0
    }

    fn uses_pitch(&self) -> bool {
        self.tune > 0.0
            || self.harmony != HARMONY_OFF
            || (self.vocoder > 0.0 && self.carrier == CARRIER_VOICE)
    }
}

const MAX_HZ: f32 = 1000.0;
/// Detection: about this rate, this window (in periods of the lowest pitch), this hop.
const DET_RATE: f32 = 12_000.0;
const DET_WINDOW_PERIODS: f32 = 2.56;
const DET_HOP_S: f32 = 0.008;
const DET_RING: usize = 2048;
const HISTORY: usize = 32;
const RING: usize = 16_384;
const BANDS: usize = 16;
/// Brings the vocoder out about as loud as the voice going in (measured in the tests).
const VOCODER_GAIN: f32 = 11.0;

fn midi_of(hz: f32) -> f32 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

fn hz_of(midi: f32) -> f32 {
    440.0 * 2f32.powf((midi - 69.0) / 12.0)
}

/// Is MIDI note `n` in the scale?
fn in_scale(n: i32, key: u8, scale: u8) -> bool {
    let mask = SCALES[(scale as usize).min(SCALES.len() - 1)];
    let deg = (n - key as i32).rem_euclid(12);
    mask & (1 << deg) != 0
}

/// The scale note nearest `m` (a fractional MIDI note); ties go down.
fn nearest_in_scale(m: f32, key: u8, scale: u8) -> i32 {
    let base = m.round() as i32;
    let mut best = base;
    let mut dist = f32::MAX;
    for d in -6..=6 {
        let n = base + d;
        if in_scale(n, key, scale) {
            let e = (n as f32 - m).abs();
            if e < dist - 1e-4 {
                best = n;
                dist = e;
            }
        }
    }
    best
}

/// The scale note nearest `n` (an integer), preferring the one below on a tie.
fn fit_to_scale(n: i32, key: u8, scale: u8) -> i32 {
    for d in 0..7 {
        if in_scale(n - d, key, scale) {
            return n - d;
        }
        if in_scale(n + d, key, scale) {
            return n + d;
        }
    }
    n
}

/// The lowest pitch followed (Hz) for a range index.
fn min_hz(range: u8) -> f32 {
    RANGES[(range as usize).min(RANGES.len() - 1)]
}

/// How far the tuned voice trails the dry one at sample rate `sr` (frames): grains need to
/// look back two and a half periods of the lowest pitch followed in this range.
pub fn latency_frames(sr: f32, range: u8) -> u64 {
    (2.6 * sr / min_hz(range)).ceil() as u64
}

#[derive(Debug, Clone, Copy, Default)]
struct Analysis {
    /// Input index (full rate) at the centre of the window.
    at: u64,
    /// Period in full-rate samples (0 = unvoiced).
    period: f32,
}

/// One stream of grains (the tuned lead, or a harmony voice).
struct Shifter {
    acc: Box<[f32]>,
    /// Next grain centre (output index).
    next: u64,
    /// Where the last grain was taken from (input index).
    prev_c: f64,
    on: bool,
}

impl Shifter {
    fn new() -> Self {
        Self {
            acc: vec![0.0; RING].into_boxed_slice(),
            next: 0,
            prev_c: 0.0,
            on: false,
        }
    }

    fn reset(&mut self, t: u64) {
        self.acc.fill(0.0);
        self.next = t;
        self.prev_c = 0.0;
        self.on = false;
    }
}

pub struct VoiceFx {
    p: VoiceParams,
    sr: f32,
    t: u64,
    /// Fixed look-back of the shifted voices (frames).
    latency: u64,
    max_period: f32,
    unvoiced_period: f32,
    inp: Box<[f32]>,
    // Detection.
    dec: usize,
    aa: [Biquad; 2],
    det: Box<[f32]>,
    det_w: u64,
    det_window: usize,
    det_hop: usize,
    tau_min: usize,
    tau_max: usize,
    yin: Box<[f32]>,
    hist: [Analysis; HISTORY],
    hist_w: usize,
    level: f32,
    // Tuned lead.
    lead: Shifter,
    lead_note: i32,
    lead_st: f32,
    have_lead: bool,
    /// The lead's pitch now (Hz), or 0 when unvoiced: the vocoder's buzz follows it.
    lead_hz: f32,
    harm: [Shifter; HARMONY_VOICES],
    keys: [u8; HARMONY_VOICES],
    nkeys: usize,
    // Vocoder.
    mod_bp: [[Biquad; 2]; BANDS],
    car_bp: [[Biquad; 2]; BANDS],
    env: [f32; BANDS],
    env2: [f32; BANDS],
    env_smooth: f32,
    car_pow: f32,
    car_k: f32,
    env_att: f32,
    env_rel: f32,
    sib_hp: Biquad,
    buzz_phase: f32,
    rng: Rng,
}

impl VoiceFx {
    pub fn new(sr: f32) -> Self {
        let dec = (sr / DET_RATE).round().max(1.0) as usize;
        let det_sr = sr / dec as f32;
        // Buffers for the lowest range, the longest: changing range never allocates.
        let longest = (det_sr / RANGES[0]).ceil() as usize + 1;
        let mut v = Self {
            p: VoiceParams::default(),
            sr,
            t: 0,
            latency: 0,
            max_period: 0.0,
            unvoiced_period: (sr / 200.0).round(),
            inp: vec![0.0; RING].into_boxed_slice(),
            dec,
            aa: [Biquad::new(FilterKind::LowPass, sr, det_sr * 0.4, 0.707); 2],
            det: vec![0.0; DET_RING].into_boxed_slice(),
            det_w: 0,
            det_window: 0,
            det_hop: (DET_HOP_S * det_sr) as usize,
            tau_min: (det_sr / MAX_HZ).floor().max(2.0) as usize,
            tau_max: 0,
            yin: vec![0.0; longest + 2].into_boxed_slice(),
            hist: [Analysis::default(); HISTORY],
            hist_w: 0,
            level: 0.0,
            lead: Shifter::new(),
            lead_note: 60,
            lead_st: 60.0,
            have_lead: false,
            lead_hz: 0.0,
            harm: std::array::from_fn(|_| Shifter::new()),
            keys: [0; HARMONY_VOICES],
            nkeys: 0,
            mod_bp: [[Biquad::default(); 2]; BANDS],
            car_bp: [[Biquad::default(); 2]; BANDS],
            env: [0.0; BANDS],
            env2: [0.0; BANDS],
            env_smooth: 1.0 - (-1.0 / (0.008 * sr)).exp(),
            car_pow: 0.0,
            car_k: 1.0 - (-1.0 / (0.08 * sr)).exp(),
            env_att: 1.0 - (-1.0 / (0.006 * sr)).exp(),
            env_rel: 1.0 - (-1.0 / (0.04 * sr)).exp(),
            sib_hp: Biquad::new(FilterKind::HighPass, sr, 5000.0, 0.707),
            buzz_phase: 0.0,
            rng: Rng::new(0xb0e1),
        };
        for b in 0..BANDS {
            let f = 100.0 * 80f32.powf(b as f32 / (BANDS - 1) as f32);
            let bp = Biquad::new(FilterKind::BandPass, sr, f, 5.0);
            v.mod_bp[b] = [bp; 2];
            v.car_bp[b] = [bp; 2];
        }
        v.set_range(0);
        v
    }

    /// Look-back and pitch detection for a range (no allocation).
    fn set_range(&mut self, range: u8) {
        let lowest = min_hz(range);
        let det_sr = self.sr / self.dec as f32;
        self.latency = latency_frames(self.sr, range);
        self.max_period = self.sr / lowest;
        self.det_window = (DET_WINDOW_PERIODS / lowest * det_sr) as usize;
        self.tau_max = (det_sr / lowest).ceil() as usize + 1;
        self.hist = [Analysis::default(); HISTORY];
    }

    /// How far tuned and harmony voices trail the dry voice (frames).
    pub fn latency(&self) -> u64 {
        self.latency
    }

    pub fn is_off(&self) -> bool {
        self.p.is_off()
    }

    pub fn configure(&mut self, p: &VoiceParams) {
        let was_off = !self.p.uses_pitch();
        let mut p = *p;
        p.tune = p.tune.clamp(0.0, 1.0);
        p.harmony_level = p.harmony_level.clamp(0.0, 1.0);
        p.vocoder = p.vocoder.clamp(0.0, 1.0);
        p.key %= 12;
        p.scale = p.scale.min(SCALES.len() as u8 - 1);
        p.chord = p.chord.min(CHORDS.len() as u8 - 1);
        if p.harmony > HARMONY_INTERVALS {
            p.harmony = HARMONY_OFF;
        }
        p.range = p.range.min(RANGES.len() as u8 - 1);
        let new_range = p.range != self.p.range;
        self.p = p;
        if new_range {
            self.set_range(p.range);
        }
        if (was_off || new_range) && p.uses_pitch() {
            // Start clean: nothing stale in the grain buffers.
            self.lead.reset(self.t);
            for h in &mut self.harm {
                h.reset(self.t);
            }
            self.have_lead = false;
        }
    }

    /// The synth's held notes (lowest first), for harmonies from keys. Call once per block.
    pub fn set_keys(&mut self, notes: &[u8]) {
        self.nkeys = notes.len().min(HARMONY_VOICES);
        self.keys[..self.nkeys].copy_from_slice(&notes[..self.nkeys]);
    }

    /// The pitch detected now (Hz), or 0 when there is no clear pitch. For a tuner display.
    pub fn pitch(&self) -> f32 {
        let a = self.hist[(self.hist_w + HISTORY - 1) % HISTORY];
        if a.period > 0.0 {
            self.sr / a.period
        } else {
            0.0
        }
    }

    /// One frame: the strip's voice (after the vocal chain) and the synth carrier.
    /// Returns the new left/right.
    #[inline]
    pub fn process(&mut self, l: f32, r: f32, carrier: f32) -> (f32, f32) {
        let x = 0.5 * (l + r);
        let t = self.t;
        self.inp[(t as usize) % RING] = x;
        let pitch = self.p.uses_pitch();
        if pitch {
            self.detect_feed(x);
        }
        let (mut ol, mut or) = (l, r);
        if self.p.tune > 0.0 {
            let y = self.run_lead(t);
            ol = y;
            or = y;
        } else if pitch {
            // Lead isn't shifted, but harmonies and the buzz still need its pitch.
            self.track_lead();
        }
        if self.p.harmony != HARMONY_OFF {
            let n = self.harm.len();
            let mut hl = 0.0;
            let mut hr = 0.0;
            for i in 0..n {
                let y = self.run_harmony(i, t);
                if y != 0.0 {
                    // Spread the voices across the stereo field.
                    let pan = if n > 1 {
                        i as f32 / (n - 1) as f32 * 1.2 - 0.6
                    } else {
                        0.0
                    };
                    let a = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                    hl += y * a.cos();
                    hr += y * a.sin();
                }
            }
            let g = self.p.harmony_level * std::f32::consts::SQRT_2 * 0.8;
            ol += hl * g;
            or += hr * g;
        }
        if self.p.vocoder > 0.0 {
            let car = if self.p.carrier == CARRIER_VOICE {
                self.buzz()
            } else {
                carrier
            };
            let v = self.vocode(x, car);
            let w = self.p.vocoder;
            ol = ol * (1.0 - w) + v * w;
            or = or * (1.0 - w) + v * w;
        }
        self.t += 1;
        (ol, or)
    }

    // ---- Detection ----

    fn detect_feed(&mut self, x: f32) {
        let y0 = self.aa[0].process(x);
        let y = self.aa[1].process(y0);
        self.level += (x.abs() - self.level) * 0.001;
        if !self.t.is_multiple_of(self.dec as u64) {
            return;
        }
        self.det[(self.det_w as usize) % DET_RING] = y;
        self.det_w += 1;
        let need = (self.det_window + self.tau_max) as u64;
        if self.det_w >= need && self.det_w.is_multiple_of(self.det_hop as u64) {
            let period = self.yin_now();
            let centre = self
                .t
                .saturating_sub(((self.det_window + self.tau_max) * self.dec / 2) as u64);
            self.hist[self.hist_w] = Analysis { at: centre, period };
            self.hist_w = (self.hist_w + 1) % HISTORY;
        }
    }

    /// YIN over the latest window: the period in full-rate frames, or 0 if no clear pitch.
    fn yin_now(&mut self) -> f32 {
        if self.level < 0.0015 {
            return 0.0;
        }
        let w = self.det_window;
        let start = self.det_w as usize - w - self.tau_max;
        let at = |i: usize| self.det[(start + i) % DET_RING];
        // Difference function, then cumulative mean normalized.
        let mut run = 0.0f32;
        self.yin[0] = 1.0;
        for tau in 1..=self.tau_max {
            let mut d = 0.0f32;
            for j in 0..w {
                let e = at(j) - at(j + tau);
                d += e * e;
            }
            run += d;
            self.yin[tau] = if run > 0.0 { d * tau as f32 / run } else { 1.0 };
        }
        let mut tau = self.tau_min;
        let found = loop {
            if tau >= self.tau_max {
                break None;
            }
            if self.yin[tau] < 0.15 {
                while tau + 1 < self.tau_max && self.yin[tau + 1] < self.yin[tau] {
                    tau += 1;
                }
                break Some(tau);
            }
            tau += 1;
        };
        let Some(tau) = found else { return 0.0 };
        // Parabolic interpolation around the dip.
        let (a, b, c) = (self.yin[tau - 1], self.yin[tau], self.yin[tau + 1]);
        let den = a - 2.0 * b + c;
        let shift = if den.abs() > 1e-9 {
            0.5 * (a - c) / den
        } else {
            0.0
        };
        (tau as f32 + shift.clamp(-1.0, 1.0)) * self.dec as f32
    }

    /// The analysis nearest input index `c` (at or before it, when there is one).
    fn analysis_at(&self, c: u64) -> f32 {
        let mut best = Analysis::default();
        let mut best_d = u64::MAX;
        for a in &self.hist {
            if a.at == 0 && a.period == 0.0 {
                continue;
            }
            let d = a.at.abs_diff(c);
            if d < best_d {
                best = *a;
                best_d = d;
            }
        }
        // Too old to trust (silence before it): unvoiced.
        if best_d > (0.05 * self.sr) as u64 {
            0.0
        } else {
            best.period
        }
    }

    // ---- Lead ----

    /// The tuned lead's target note for a detected pitch (Hz), with a little hysteresis.
    fn lead_target(&mut self, hz: f32) -> f32 {
        let m = midi_of(hz);
        let cand = nearest_in_scale(m, self.p.key, self.p.scale);
        if !self.have_lead
            || (cand != self.lead_note && (m - self.lead_note as f32).abs() > 0.65)
            || !in_scale(self.lead_note, self.p.key, self.p.scale)
        {
            self.lead_note = cand;
        }
        if !self.have_lead {
            self.lead_st = m;
            self.have_lead = true;
        }
        self.lead_note as f32
    }

    /// The lead isn't shifted (no tune): follow the newest detection, for the buzz.
    fn track_lead(&mut self) {
        let now = self.pitch();
        if now > 0.0 {
            self.lead_hz = now;
        } else {
            self.lead_hz = 0.0;
        }
    }

    fn run_lead(&mut self, t: u64) -> f32 {
        let max_p = self.max_period as u64;
        while self.lead.next <= t + max_p {
            let next = self.lead.next;
            let c0 = next.saturating_sub(self.latency);
            let period = self.analysis_at(c0);
            let (p_in, hop) = if period > 0.0 {
                let hz = self.sr / period;
                let target = self.lead_target(hz);
                // Retune: 0.2 s glide at the lowest setting … instant at the top.
                let tau = 0.2 * (1.0 - self.p.tune).powi(2);
                let hop0 = period.max(1.0);
                let a = if tau <= 1e-4 {
                    1.0
                } else {
                    1.0 - (-hop0 / (tau * self.sr)).exp()
                };
                self.lead_st += (target - self.lead_st) * a;
                let out_hz = hz_of(self.lead_st);
                self.lead_hz = out_hz;
                (period, (self.sr / out_hz).clamp(period * 0.5, period * 2.0))
            } else {
                self.lead_hz = 0.0;
                self.have_lead = false;
                (0.0, self.unvoiced_period)
            };
            let mut lead = std::mem::replace(&mut self.lead, Shifter::placeholder());
            self.grain(&mut lead, next, p_in, hop);
            self.lead = lead;
        }
        let i = (t as usize) % RING;
        let y = self.lead.acc[i];
        self.lead.acc[i] = 0.0;
        y
    }

    // ---- Harmonies ----

    /// Harmony voice `i`'s pitch (Hz) given the voice's pitch at that point, or 0 for none.
    fn harmony_hz(&self, i: usize, voice_hz: f32) -> f32 {
        match self.p.harmony {
            HARMONY_KEYS => {
                if i < self.nkeys {
                    let mut f = hz_of(self.keys[i] as f32);
                    // Keep it within two octaves of the voice (beyond that it falls apart).
                    while f > voice_hz * 4.0 {
                        f *= 0.5;
                    }
                    while f < voice_hz * 0.25 {
                        f *= 2.0;
                    }
                    f
                } else {
                    0.0
                }
            }
            HARMONY_INTERVALS => {
                let chord = CHORDS[self.p.chord as usize];
                if i >= chord.len() {
                    return 0.0;
                }
                // Lead as sung (or as tuned), and its scale note.
                let lead_hz = if self.p.tune > 0.0 && self.lead_hz > 0.0 {
                    self.lead_hz
                } else {
                    voice_hz
                };
                let base = nearest_in_scale(midi_of(lead_hz), self.p.key, self.p.scale);
                let note = fit_to_scale(base + chord[i] as i32, self.p.key, self.p.scale);
                lead_hz * 2f32.powf((note - base) as f32 / 12.0)
            }
            _ => 0.0,
        }
    }

    fn run_harmony(&mut self, i: usize, t: u64) -> f32 {
        let max_p = self.max_period as u64;
        while self.harm[i].next <= t + max_p {
            let next = self.harm[i].next;
            let c0 = next.saturating_sub(self.latency);
            let period = self.analysis_at(c0);
            let target = if period > 0.0 {
                self.harmony_hz(i, self.sr / period)
            } else {
                0.0
            };
            let mut h = std::mem::replace(&mut self.harm[i], Shifter::placeholder());
            if target > 0.0 {
                let hop = (self.sr / target).clamp(period * 0.25, period * 4.0);
                self.grain(&mut h, next, period, hop);
                h.on = true;
            } else {
                // No pitch or no note: stay silent, keep time.
                h.next = next + self.unvoiced_period as u64;
                h.on = false;
            }
            self.harm[i] = h;
        }
        let k = (t as usize) % RING;
        let y = self.harm[i].acc[k];
        self.harm[i].acc[k] = 0.0;
        y
    }

    /// Lay one grain centred at output index `next`, taken from about `next − latency`, one
    /// whole input period (`p_in`, 0 = unvoiced) on from the last grain; advance by `hop`.
    fn grain(&self, s: &mut Shifter, next: u64, p_in: f32, hop: f32) {
        let c0 = next.saturating_sub(self.latency) as f64;
        let c = if p_in > 0.0 && s.prev_c > 0.0 {
            let p = p_in as f64;
            let k = ((c0 - s.prev_c) / p).round().max(0.0);
            let c = s.prev_c + k * p;
            // Drifted (a long gap, a jump): start over where we should be.
            if (c - c0).abs() > p {
                c0
            } else {
                c
            }
        } else {
            c0
        };
        let half = if p_in > 0.0 { p_in.max(hop) } else { hop };
        // Never wider than the look-ahead: the grain would start before what's playing now,
        // and that part would come round again a buffer later.
        let half = half.min(self.max_period);
        let hw = half.round().max(2.0) as i64;
        let norm = (hop / half).min(1.0);
        let ci = c.floor();
        let frac = (c - ci) as f32;
        let ci = ci as i64;
        let inv = std::f32::consts::PI / hw as f32;
        for o in -hw..=hw {
            let w = 0.5 * (1.0 + (o as f32 * inv).cos());
            let a = (ci + o).rem_euclid(RING as i64) as usize;
            let b = (a + 1) % RING;
            let x = self.inp[a] + (self.inp[b] - self.inp[a]) * frac;
            let k = (next as i64 + o).rem_euclid(RING as i64) as usize;
            s.acc[k] += x * w * norm;
        }
        s.prev_c = c;
        s.next = next + hop.round().max(1.0) as u64;
    }

    // ---- Vocoder ----

    /// A bright buzz at the lead's pitch (band-limited enough for a vocoder), noise when unvoiced.
    fn buzz(&mut self) -> f32 {
        let noise = self.rng.next_f32() * 2.0 - 1.0;
        if self.lead_hz <= 0.0 {
            return noise * 0.3;
        }
        self.buzz_phase += self.lead_hz / self.sr;
        if self.buzz_phase >= 1.0 {
            self.buzz_phase -= 1.0;
        }
        // Saw plus a little noise (breath, consonants).
        (2.0 * self.buzz_phase - 1.0) * 0.8 + noise * 0.05
    }

    fn vocode(&mut self, m: f32, c: f32) -> f32 {
        // Any carrier at the same level: a quiet synth patch talks as loud as a loud one.
        self.car_pow += (c * c - self.car_pow) * self.car_k;
        let c = c / self.car_pow.sqrt().max(0.003);
        let mut out = 0.0;
        for b in 0..BANDS {
            let m1 = self.mod_bp[b][0].process(m);
            let mb = self.mod_bp[b][1].process(m1);
            let a = mb.abs();
            let k = if a > self.env[b] {
                self.env_att
            } else {
                self.env_rel
            };
            self.env[b] += (a - self.env[b]) * k;
            // A second smoothing stage: no buzz at the voice's own pitch in the envelope.
            self.env2[b] += (self.env[b] - self.env2[b]) * self.env_smooth;
            let c1 = self.car_bp[b][0].process(c);
            let cb = self.car_bp[b][1].process(c1);
            out += cb * self.env2[b];
        }
        // Keep the consonants: a little of the voice's top end.
        let sib = self.sib_hp.process(m);
        out * VOCODER_GAIN + sib * 0.25
    }
}

impl Shifter {
    /// An empty stand-in while a real one is borrowed out (no allocation).
    fn placeholder() -> Self {
        Self {
            acc: Box::new([]),
            next: 0,
            prev_c: 0.0,
            on: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    /// A vowel-ish voice: a pulse train at `hz` through two formant resonances.
    fn voice(hz: impl Fn(usize) -> f32, secs: f32) -> Vec<f32> {
        let n = (secs * SR) as usize;
        let mut f1 = [Biquad::new(FilterKind::BandPass, SR, 700.0, 4.0); 1];
        let mut f2 = Biquad::new(FilterKind::BandPass, SR, 1200.0, 5.0);
        let mut ph = 0.0f32;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            ph += hz(i) / SR;
            let pulse = if ph >= 1.0 {
                ph -= 1.0;
                1.0
            } else {
                0.0
            };
            let x = f1[0].process(pulse) + f2.process(pulse);
            out.push(x * 5.0);
        }
        out
    }

    /// Pitch of a mono signal by YIN-like autocorrelation (test helper, slow is fine).
    fn measure(x: &[f32]) -> f32 {
        let lo = (SR / 1000.0) as usize;
        let hi = (SR / 60.0) as usize;
        let mut best = (0usize, f32::MAX);
        let w = 2048.min(x.len() - hi - 1);
        let mut run = 0.0;
        let mut d = vec![0.0f32; hi + 1];
        for tau in 1..=hi {
            let mut s = 0.0;
            for j in 0..w {
                let e = x[j] - x[j + tau];
                s += e * e;
            }
            run += s;
            d[tau] = s * tau as f32 / run;
        }
        for tau in lo..hi {
            if d[tau] < 0.2 {
                let mut t = tau;
                while t + 1 < hi && d[t + 1] < d[t] {
                    t += 1;
                }
                best = (t, d[t]);
                break;
            }
            if d[tau] < best.1 {
                best = (tau, d[tau]);
            }
        }
        // Parabolic interpolation: integer lags alone are 0.1 semitone apart up here.
        let t = best.0;
        let (a, b, c) = (d[t - 1], d[t], d[t + 1]);
        let den = a - 2.0 * b + c;
        let shift = if den.abs() > 1e-12 {
            0.5 * (a - c) / den
        } else {
            0.0
        };
        SR / (t as f32 + shift.clamp(-1.0, 1.0))
    }

    fn run(fx: &mut VoiceFx, x: &[f32], carrier: impl Fn(usize) -> f32) -> (Vec<f32>, Vec<f32>) {
        let mut l = Vec::with_capacity(x.len());
        let mut r = Vec::with_capacity(x.len());
        for (i, &s) in x.iter().enumerate() {
            let (a, b) = fx.process(s, s, carrier(i));
            l.push(a);
            r.push(b);
        }
        (l, r)
    }

    #[test]
    fn scale_helpers() {
        // C major: 61 (C#) → 60 or 62; ties go down.
        assert_eq!(nearest_in_scale(61.0, 0, 1), 60);
        assert_eq!(nearest_in_scale(60.4, 0, 1), 60);
        assert_eq!(nearest_in_scale(61.6, 0, 1), 62);
        assert_eq!(nearest_in_scale(63.2, 0, 1), 64);
        // A minor = C major's notes.
        assert_eq!(nearest_in_scale(56.4, 9, 2), 57);
        // A third above D in C major is F (diatonic), above C it's E.
        assert_eq!(fit_to_scale(62 + 4, 0, 1), 65);
        assert_eq!(fit_to_scale(60 + 4, 0, 1), 64);
        // A fifth above B in C major: F.
        assert_eq!(fit_to_scale(59 + 7, 0, 1), 65);
        // Chromatic: exact.
        assert_eq!(fit_to_scale(66, 0, 0), 66);
    }

    #[test]
    fn detects_the_pitch_of_a_voice() {
        for hz in [98.0, 220.0, 330.0, 523.0] {
            let mut fx = VoiceFx::new(SR);
            fx.configure(&VoiceParams {
                harmony: HARMONY_INTERVALS,
                harmony_level: 0.0,
                ..VoiceParams::default()
            });
            let x = voice(|_| hz, 0.5);
            run(&mut fx, &x, |_| 0.0);
            let got = fx.pitch();
            assert!((got / hz - 1.0).abs() < 0.01, "{hz} Hz read as {got}");
        }
    }

    #[test]
    fn hard_tune_snaps_an_off_key_voice_to_the_scale() {
        // 227 Hz is between A3 (220) and A#3 (233): C major snaps it to A3.
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            tune: 1.0,
            key: 0,
            scale: 1,
            ..VoiceParams::default()
        });
        let x = voice(|_| 227.0, 1.0);
        let (l, r) = run(&mut fx, &x, |_| 0.0);
        let got = measure(&l[30_000..]);
        assert!((got / 220.0 - 1.0).abs() < 0.01, "tuned to {got} Hz");
        assert_eq!(l, r);
        // Loud enough: about as loud as the voice.
        let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        let ratio = rms(&l[30_000..]) / rms(&x[30_000..]);
        assert!((0.6..1.5).contains(&ratio), "level ratio {ratio}");
        assert!(l.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn a_sliding_voice_comes_out_in_steps() {
        // Slide 200 → 300 Hz over a second; tuned (chromatic, instant) it holds notes.
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            tune: 1.0,
            ..VoiceParams::default()
        });
        let x = voice(|i| 200.0 + 100.0 * i as f32 / SR, 1.2);
        let (l, _) = run(&mut fx, &x, |_| 0.0);
        // Short windows across the slide: nearly all sit on a note (a few straddle a change).
        let mut on = 0;
        let mut total = 0;
        for k in 0..30 {
            let i = 12_000 + k * 1_200;
            let got = midi_of(measure(&l[i..i + 2_400]));
            total += 1;
            if (got - got.round()).abs() < 0.12 {
                on += 1;
            }
        }
        assert!(on * 10 >= total * 8, "{on} of {total} windows on a note");
    }

    #[test]
    fn harmonies_from_keys_sing_the_held_notes() {
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            harmony: HARMONY_KEYS,
            harmony_level: 1.0,
            ..VoiceParams::default()
        });
        // The voice sings A3; one key held: E4 (329.6 Hz). Listen to the harmony alone by
        // taking the right channel minus the dry voice.
        fx.set_keys(&[64]);
        let x = voice(|_| 220.0, 1.0);
        let (l, r) = run(&mut fx, &x, |_| 0.0);
        let h: Vec<f32> = l.iter().zip(&x).map(|(y, d)| y - d).collect();
        let got = measure(&h[30_000..]);
        assert!((got / 329.63 - 1.0).abs() < 0.01, "harmony at {got} Hz");
        // One voice is panned to one side (the first of four): louder left than right.
        let e = |v: &[f32]| v[30_000..].iter().map(|x| x * x).sum::<f32>();
        let hr: Vec<f32> = r.iter().zip(&x).map(|(y, d)| y - d).collect();
        assert!(e(&h) > e(&hr));
        // No keys: nothing added.
        fx.set_keys(&[]);
        let (l2, _) = run(&mut fx, &x[..20_000], |_| 0.0);
        let extra: f32 = l2[10_000..]
            .iter()
            .zip(&x[10_000..20_000])
            .map(|(a, b)| (a - b).abs())
            .sum();
        assert!(extra < 1e-3, "{extra}");
    }

    #[test]
    fn interval_harmonies_follow_the_voice() {
        // Third + fifth in C major over an A3: C4 and E4 (a minor triad).
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            harmony: HARMONY_INTERVALS,
            chord: 2,
            scale: 1,
            harmony_level: 1.0,
            ..VoiceParams::default()
        });
        let x = voice(|_| 220.0, 1.0);
        assert!((fx.harmony_hz(0, 220.0) / 261.63 - 1.0).abs() < 0.002);
        assert!((fx.harmony_hz(1, 220.0) / 329.63 - 1.0).abs() < 0.002);
        assert_eq!(fx.harmony_hz(2, 220.0), 0.0);
        let (l, _) = run(&mut fx, &x, |_| 0.0);
        assert!(l.iter().all(|v| v.is_finite() && v.abs() < 4.0));
    }

    #[test]
    fn vocoder_makes_the_carrier_follow_the_voice() {
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            vocoder: 1.0,
            ..VoiceParams::default()
        });
        // Carrier: a saw at 110 Hz. With the voice it's heard; in silence it isn't.
        let saw = |i: usize| ((i as f32 * 110.0 / SR) % 1.0) * 2.0 - 1.0;
        let mut x = voice(|_| 220.0, 0.5);
        x.extend(std::iter::repeat_n(0.0, 24_000));
        let (l, _) = run(&mut fx, &x, saw);
        let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        let talking = rms(&l[6_000..22_000]);
        let quiet = rms(&l[40_000..]);
        let voice_rms = rms(&x[6_000..22_000]);
        let ratio = talking / voice_rms;
        assert!((0.5..2.0).contains(&ratio), "vocoder/voice level {ratio}");
        assert!(quiet < talking * 0.01, "{quiet} vs {talking}");
        // Its pitch is the carrier's, not the voice's.
        let got = measure(&l[6_000..22_000]);
        assert!((got / 110.0 - 1.0).abs() < 0.03, "{got}");
    }

    #[test]
    fn the_buzz_carrier_needs_no_synth() {
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            vocoder: 1.0,
            carrier: CARRIER_VOICE,
            ..VoiceParams::default()
        });
        let x = voice(|_| 220.0, 0.6);
        let (l, _) = run(&mut fx, &x, |_| 0.0);
        let rms = (l[15_000..].iter().map(|x| x * x).sum::<f32>() / 13_800.0).sqrt();
        assert!(rms > 0.02, "{rms}");
        let got = measure(&l[15_000..]);
        assert!((got / 220.0 - 1.0).abs() < 0.03, "{got}");
    }

    /// How many frames `y` trails `x` (best match over 0..max).
    fn trail(x: &[f32], y: &[f32], max: usize) -> usize {
        let (from, n) = (20_000, 6_000);
        let score = |d: usize| -> f32 { (0..n).map(|i| x[from + i] * y[from + i + d]).sum() };
        (0..max)
            .max_by(|&a, &b| score(a).total_cmp(&score(b)))
            .unwrap()
    }

    #[test]
    fn a_higher_range_brings_the_tuned_voice_out_sooner() {
        // A word with vibrato.
        let wobble = |i: usize| 220.0 + 40.0 * (i as f32 / SR * 56.0).sin();
        let mut trails = Vec::new();
        for range in 0..RANGES.len() as u8 {
            let mut fx = VoiceFx::new(SR);
            fx.configure(&VoiceParams {
                tune: 1.0,
                scale: 1,
                range,
                ..VoiceParams::default()
            });
            // Still in tune: 227 Hz snaps to A3.
            let x = voice(|_| 227.0, 1.0);
            let (l, _) = run(&mut fx, &x, |_| 0.0);
            let got = measure(&l[30_000..]);
            assert!((got / 220.0 - 1.0).abs() < 0.01, "range {range}: {got} Hz");
            // A word that starts out of silence comes out `latency` later.
            let mut x = vec![0.0; 24_000];
            x.extend(voice(wobble, 0.4));
            let (l, _) = run(&mut fx, &x, |_| 0.0);
            let at = |v: &[f32]| v.iter().skip(20_000).position(|s| s.abs() > 0.05).unwrap();
            let d = at(&l) as i64 - at(&x) as i64;
            let want = latency_frames(SR, range) as i64;
            assert!(
                (d - want).abs() < 300,
                "range {range}: {d} frames, not {want}"
            );
            trails.push(want);
        }
        assert_eq!(trails, [1560, 1040, 757]);
    }

    #[test]
    fn a_voice_below_its_range_passes_through() {
        // 100 Hz with the high range: no pitch followed, the voice comes out as sung.
        let mut fx = VoiceFx::new(SR);
        fx.configure(&VoiceParams {
            tune: 1.0,
            range: 2,
            ..VoiceParams::default()
        });
        let x = voice(|_| 100.0, 1.0);
        let (l, _) = run(&mut fx, &x, |_| 0.0);
        assert_eq!(fx.pitch(), 0.0);
        // Same waveform, `latency` later (give or take whole periods: it's a steady note).
        let d = trail(&x, &l, 1_000);
        let want = fx.latency() as usize;
        assert!((d as i64 - want as i64).abs() % 480 <= 2, "{d} vs {want}");
        let e = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>();
        let ratio = e(&l[20_000..44_000]) / e(&x[20_000..44_000]);
        assert!((0.8..1.2).contains(&ratio), "{ratio}");
    }

    #[test]
    fn a_low_harmony_leaves_no_ghost_behind() {
        // An octave below a low voice needs grains longer than the look-ahead: they used to
        // wrap around the buffer and come back a third of a second later.
        for (range, hz) in [(0u8, 95.0), (1, 140.0), (2, 200.0)] {
            let mut fx = VoiceFx::new(SR);
            fx.configure(&VoiceParams {
                harmony: HARMONY_INTERVALS,
                chord: 0,
                harmony_level: 1.0,
                range,
                ..VoiceParams::default()
            });
            let mut x = voice(|_| hz, 0.6);
            let end = x.len();
            x.extend(std::iter::repeat_n(0.0, 40_000));
            let (l, _) = run(&mut fx, &x, |_| 0.0);
            let loud = l[..end].iter().fold(0.0f32, |m, v| m.max(v.abs()));
            let ghost = l[end + 4_800..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(
                ghost < loud * 0.001,
                "range {range}: ghost {ghost} vs {loud}"
            );
        }
    }

    #[test]
    fn off_passes_through_untouched() {
        let mut fx = VoiceFx::new(SR);
        assert!(fx.is_off());
        let (l, r) = fx.process(0.3, -0.2, 0.9);
        assert_eq!((l, r), (0.3, -0.2));
    }
}
