//! Master effects. All buffers are allocated once in `new`; processing never allocates.

use crate::dsp::Biquad;

/// Stereo delay with a low-passed feedback path.
pub struct Delay {
    left: Vec<f32>,
    right: Vec<f32>,
    write: usize,
    time: usize,
    pub feedback: f32,
    lp_coef: f32,
    lp_l: f32,
    lp_r: f32,
}

impl Delay {
    pub fn new(sr: f32, max_seconds: f32) -> Self {
        let len = (sr * max_seconds) as usize + 1;
        Self {
            left: vec![0.0; len],
            right: vec![0.0; len],
            write: 0,
            time: (sr * 0.375) as usize,
            feedback: 0.38,
            lp_coef: 1.0 - (-2.0 * std::f32::consts::PI * 3200.0 / sr).exp(),
            lp_l: 0.0,
            lp_r: 0.0,
        }
    }

    pub fn set_time_samples(&mut self, samples: usize) {
        self.time = samples.clamp(1, self.left.len() - 1);
    }

    #[inline]
    pub fn process(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let len = self.left.len();
        let read = (self.write + len - self.time) % len;
        let (yl, yr) = (self.left[read], self.right[read]);
        self.lp_l += self.lp_coef * (yl - self.lp_l);
        self.lp_r += self.lp_coef * (yr - self.lp_r);
        self.left[self.write] = in_l + self.lp_l * self.feedback;
        self.right[self.write] = in_r + self.lp_r * self.feedback;
        self.write = (self.write + 1) % len;
        (self.lp_l, self.lp_r)
    }
}

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
            store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.idx] = x + self.store * feedback;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        self.buf[self.idx] = x + b * 0.5;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        b - x
    }
}

/// Compact Freeverb-style stereo reverb (4 combs + 2 allpasses per side).
pub struct Reverb {
    combs_l: [Comb; 4],
    combs_r: [Comb; 4],
    ap_l: [Allpass; 2],
    ap_r: [Allpass; 2],
    room: f32,
    damp: f32,
}

impl Reverb {
    pub fn new(sr: f32) -> Self {
        let s = sr / 44100.0;
        let n = |x: f32| (x * s) as usize;
        const SPREAD: f32 = 23.0;
        Self {
            combs_l: [n(1116.0), n(1188.0), n(1277.0), n(1356.0)].map(Comb::new),
            combs_r: [
                n(1116.0 + SPREAD),
                n(1188.0 + SPREAD),
                n(1277.0 + SPREAD),
                n(1356.0 + SPREAD),
            ]
            .map(Comb::new),
            ap_l: [n(556.0), n(441.0)].map(Allpass::new),
            ap_r: [n(556.0 + SPREAD), n(441.0 + SPREAD)].map(Allpass::new),
            room: 0.84,
            damp: 0.35,
        }
    }

    #[inline]
    pub fn process(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let x = (in_l + in_r) * 0.04;
        let (mut l, mut r) = (0.0, 0.0);
        for c in &mut self.combs_l {
            l += c.process(x, self.room, self.damp);
        }
        for c in &mut self.combs_r {
            r += c.process(x, self.room, self.damp);
        }
        for a in &mut self.ap_l {
            l = a.process(l);
        }
        for a in &mut self.ap_r {
            r = a.process(r);
        }
        (l, r)
    }
}

/// One-knob DJ filter: left of centre low-pass, right of centre high-pass.
pub struct DjFilter {
    sr: f32,
    left: Biquad,
    right: Biquad,
    active: bool,
}

impl DjFilter {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            left: Biquad::default(),
            right: Biquad::default(),
            active: false,
        }
    }

    pub fn set(&mut self, v: f32) {
        let Some((kind, freq)) = crate::tone::dj_filter(v) else {
            self.active = false;
            self.left.reset();
            self.right.reset();
            return;
        };
        self.left.set(kind, self.sr, freq, 0.9);
        self.right.set(kind, self.sr, freq, 0.9);
        self.active = true;
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        if self.active {
            (self.left.process(l), self.right.process(r))
        } else {
            (l, r)
        }
    }
}

/// Bit-depth reduction: 0 = off, 1 = 3 bits.
#[derive(Debug, Clone, Copy, Default)]
pub struct Crush {
    steps: f32,
}

impl Crush {
    pub fn set(&mut self, v: f32) {
        self.steps = if v < 0.02 {
            0.0
        } else {
            2f32.powf(16.0 - v.clamp(0.0, 1.0) * 13.0)
        };
    }

    #[inline]
    pub fn process(&self, x: f32) -> f32 {
        if self.steps > 0.0 {
            (x * self.steps).round() / self.steps
        } else {
            x
        }
    }
}

/// Sidechain ducking: a hit on a pad with Duck pushes everything else down by `amount`,
/// within 2 ms, and lets it come back over half a beat (eased, so it "pumps").
#[derive(Debug, Clone, Copy, Default)]
pub struct Ducker {
    amount: f32,
    from: f32,
    pos: u32,
    attack: u32,
    release: u32,
    active: bool,
}

impl Ducker {
    /// A hit: dip from wherever it is now (no click on fast retriggers).
    pub fn trigger(&mut self, amount: f32, sr: f32, bpm: f32) {
        self.from = self.reduction();
        self.amount = amount.clamp(0.0, 1.0);
        self.pos = 0;
        self.attack = (0.002 * sr) as u32;
        self.release = ((30.0 / bpm.max(20.0)) * sr) as u32;
        self.active = self.amount > 0.0;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// How far down it is now, 0..1.
    pub fn reduction(&self) -> f32 {
        if !self.active {
            return 0.0;
        }
        if self.pos < self.attack {
            return self.from + (self.amount - self.from) * self.pos as f32 / self.attack as f32;
        }
        let x = (self.pos - self.attack) as f32 / self.release.max(1) as f32;
        if x >= 1.0 {
            0.0
        } else {
            self.amount * (1.0 - x) * (1.0 - x)
        }
    }

    /// The gain for this frame, then advance one frame.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        let g = 1.0 - self.reduction();
        if self.active {
            self.pos += 1;
            if self.pos >= self.attack + self.release {
                self.active = false;
            }
        }
        g
    }
}

#[cfg(test)]
mod duck_tests {
    use super::Ducker;

    #[test]
    fn dips_fast_and_recovers_over_half_a_beat() {
        let mut d = Ducker::default();
        assert_eq!(d.tick(), 1.0, "idle: no effect");
        d.trigger(0.8, 48_000.0, 120.0); // half a beat = 12 000 frames
        let g: Vec<f32> = (0..13_000).map(|_| d.tick()).collect();
        assert!((g[96] - 0.2).abs() < 0.01, "down 80% after 2 ms: {}", g[96]);
        assert!(
            g[96 + 6000] > 0.75 && g[96 + 6000] < 0.85,
            "eased halfway: {}",
            g[96 + 6000]
        );
        assert_eq!(g[12_100], 1.0);
        assert!(!d.is_active());
        // A retrigger mid-recovery starts from where it is: no jump.
        d.trigger(0.8, 48_000.0, 120.0);
        for _ in 0..3000 {
            d.tick();
        }
        let before = d.tick();
        d.trigger(0.8, 48_000.0, 120.0);
        assert!((d.tick() - before).abs() < 0.01);
    }
}
