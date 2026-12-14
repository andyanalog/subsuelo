//! Small, allocation-free DSP building blocks.

use std::f32::consts::PI;

/// RBJ biquad in transposed direct form II.
#[derive(Debug, Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    LowPass,
    HighPass,
    /// Constant 0 dB peak gain.
    BandPass,
}

impl Biquad {
    pub fn new(kind: FilterKind, sr: f32, freq: f32, q: f32) -> Self {
        let mut b = Self::default();
        b.set(kind, sr, freq, q);
        b
    }

    /// Recompute coefficients, keeping the filter state (safe to call while running).
    pub fn set(&mut self, kind: FilterKind, sr: f32, freq: f32, q: f32) {
        let f = freq.clamp(10.0, sr * 0.45);
        let q = q.max(0.1);
        let w0 = 2.0 * PI * f / sr;
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        let (b0, b1, b2) = match kind {
            FilterKind::LowPass => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0),
            FilterKind::HighPass => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0),
            FilterKind::BandPass => (alpha, 0.0, -alpha),
        };
        let a0 = 1.0 + alpha;
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = -2.0 * c / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[cfg(test)]
    pub fn z1_z2(&self) -> (f32, f32) {
        (self.z1, self.z2)
    }

    /// Take another filter's coefficients, keeping this one's state (no click).
    pub fn copy_coeffs(&mut self, o: &Biquad) {
        (self.b0, self.b1, self.b2, self.a1, self.a2) = (o.b0, o.b1, o.b2, o.a1, o.a2);
    }

    /// RBJ shelf or bell with `gain_db` (keeps the state).
    pub fn set_eq(&mut self, kind: EqKind, sr: f32, freq: f32, q: f32, gain_db: f32) {
        let f = freq.clamp(10.0, sr * 0.45);
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f / sr;
        let (s, c) = w0.sin_cos();
        let (b0, b1, b2, a0, a1, a2) = match kind {
            EqKind::Bell => {
                let alpha = s / (2.0 * q.max(0.1));
                (
                    1.0 + alpha * a,
                    -2.0 * c,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * c,
                    1.0 - alpha / a,
                )
            }
            EqKind::LowShelf | EqKind::HighShelf => {
                // Shelf slope 1.
                let k = 2.0 * a.sqrt() * (s / 2.0 * 2f32.sqrt());
                let (ap, am) = (a + 1.0, a - 1.0);
                if kind == EqKind::LowShelf {
                    (
                        a * (ap - am * c + k),
                        2.0 * a * (am - ap * c),
                        a * (ap - am * c - k),
                        ap + am * c + k,
                        -2.0 * (am + ap * c),
                        ap + am * c - k,
                    )
                } else {
                    (
                        a * (ap + am * c + k),
                        -2.0 * a * (am + ap * c),
                        a * (ap + am * c - k),
                        ap - am * c + k,
                        2.0 * (am - ap * c),
                        ap - am * c - k,
                    )
                }
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqKind {
    LowShelf,
    Bell,
    HighShelf,
}

/// Deterministic xorshift noise, so the starter kit sounds the same every time.
#[derive(Debug, Clone, Copy)]
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    /// Uniform in -1..1.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Saturation curve normalised so that drive never changes the peak level of a full-scale signal.
#[derive(Debug, Clone, Copy)]
pub struct Drive {
    k: f32,
    norm: f32,
    pub active: bool,
}

impl Drive {
    pub fn new(amount: f32) -> Self {
        let k = 1.0 + amount.clamp(0.0, 1.0) * 30.0;
        Self {
            k,
            norm: 1.0 / k.tanh(),
            active: amount > 0.004,
        }
    }

    #[inline]
    pub fn process(&self, x: f32) -> f32 {
        if self.active {
            (self.k * x).tanh() * self.norm
        } else {
            x
        }
    }
}

/// Level trim that keeps driven pads from getting much louder.
#[inline]
pub fn drive_trim(amount: f32) -> f32 {
    1.0 - amount.clamp(0.0, 1.0) * 0.45
}

/// Exponential glide from `a` to `b` over `dur` seconds, then hold (like Web Audio's exponentialRamp).
#[inline]
pub fn exp_ramp(a: f32, b: f32, t: f32, dur: f32) -> f32 {
    a * (b / a).powf((t / dur).min(1.0))
}

/// Linear attack to `peak`, then exponential decay towards silence.
#[inline]
pub fn env_ad(t: f32, attack: f32, peak: f32, decay: f32) -> f32 {
    if t < attack {
        peak * t / attack
    } else {
        peak * (0.0005 / peak).powf(((t - attack) / decay).min(1.0))
    }
}

/// Band-limited sawtooth / square with PolyBLEP, for the offline kit renderer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Osc {
    phase: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Saw,
    Square,
    Triangle,
}

impl Osc {
    #[inline]
    fn blep(t: f32, dt: f32) -> f32 {
        if t < dt {
            let t = t / dt;
            t + t - t * t - 1.0
        } else if t > 1.0 - dt {
            let t = (t - 1.0) / dt;
            t * t + t + t + 1.0
        } else {
            0.0
        }
    }

    #[inline]
    pub fn next(&mut self, wave: Wave, freq: f32, sr: f32) -> f32 {
        let dt = (freq / sr).clamp(0.0, 0.5);
        let t = self.phase;
        let y = match wave {
            Wave::Sine => (2.0 * PI * t).sin(),
            Wave::Saw => 2.0 * t - 1.0 - Self::blep(t, dt),
            Wave::Square => {
                let sq = if t < 0.5 { 1.0 } else { -1.0 };
                sq + Self::blep(t, dt) - Self::blep((t + 0.5) % 1.0, dt)
            }
            Wave::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
        };
        self.phase += dt;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        y
    }
}
