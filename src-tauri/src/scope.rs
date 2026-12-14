//! What the code view's background draws: a spectrum (40 bands) and a waveform of the
//! master output. Computed on the status thread from the master capture ring, so the
//! audio thread does nothing extra. Same look as the web prototype's analyser
//! (1024-point FFT, −100..−30 dB, smoothed over time).

use serde::Serialize;
use std::f32::consts::PI;

pub const FFT: usize = 1024;
pub const BANDS: usize = 40;
pub const WAVE_POINTS: usize = 512;
const MIN_DB: f32 = -100.0;
const MAX_DB: f32 = -30.0;
/// How much of the previous frame each band keeps (the web analyser's default).
const SMOOTHING: f32 = 0.8;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Scope {
    /// 0..1 per band, low to high.
    pub bands: Vec<f32>,
    /// −1..1, the last 1024 samples (mono) thinned to 512 points.
    pub wave: Vec<f32>,
}

pub struct Analyzer {
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    /// Smoothed magnitude per FFT bin.
    mag: Vec<f32>,
    /// First bin of each band (and one past the last band).
    edges: [usize; BANDS + 1],
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        let window = (0..FFT)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / FFT as f32).cos())
            .collect();
        // Bands spread like the prototype: bin = (i / n)^1.7 × 75% of the bins.
        let bins = FFT / 2;
        let mut edges = [0usize; BANDS + 1];
        for (i, e) in edges.iter_mut().enumerate() {
            *e = ((i as f32 / BANDS as f32).powf(1.7) * bins as f32 * 0.75) as usize;
        }
        for i in 1..=BANDS {
            edges[i] = edges[i].max(edges[i - 1] + 1);
        }
        Self {
            window,
            re: vec![0.0; FFT],
            im: vec![0.0; FFT],
            mag: vec![0.0; bins],
            edges,
        }
    }

    /// Analyse the most recent `FFT` frames (`l`, `r` at least that long; extra ignored).
    pub fn analyse(&mut self, l: &[f32], r: &[f32]) -> Scope {
        let n = FFT.min(l.len()).min(r.len());
        let (l, r) = (&l[l.len() - n..], &r[r.len() - n..]);
        for i in 0..FFT {
            let x = if i < n { 0.5 * (l[i] + r[i]) } else { 0.0 };
            self.re[i] = x * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);
        for (k, m) in self.mag.iter_mut().enumerate() {
            let v = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() / FFT as f32;
            *m = SMOOTHING * *m + (1.0 - SMOOTHING) * v;
        }
        let bands = (0..BANDS)
            .map(|b| {
                let peak = self.mag[self.edges[b]..self.edges[b + 1].min(self.mag.len())]
                    .iter()
                    .fold(0.0f32, |a, &v| a.max(v));
                let db = 20.0 * peak.max(1e-9).log10();
                round2(((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0))
            })
            .collect();
        let step = n.max(1) as f32 / WAVE_POINTS as f32;
        let wave = (0..WAVE_POINTS)
            .map(|i| {
                let k = ((i as f32 * step) as usize).min(n.saturating_sub(1));
                if n == 0 {
                    0.0
                } else {
                    round2((0.5 * (l[k] + r[k])).clamp(-1.0, 1.0))
                }
            })
            .collect();
        Scope { bands, wave }
    }
}

/// Three decimals is plenty for drawing and keeps the event small.
fn round2(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// In-place radix-2 FFT (length must be a power of two).
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let nc = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = nc;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, amp: f32) -> Vec<f32> {
        (0..FFT)
            .map(|i| amp * (2.0 * PI * hz * i as f32 / 48_000.0).sin())
            .collect()
    }

    fn settle(a: &mut Analyzer, x: &[f32]) -> Scope {
        let mut s = a.analyse(x, x);
        for _ in 0..40 {
            s = a.analyse(x, x);
        }
        s
    }

    #[test]
    fn silence_is_flat_and_empty() {
        let mut a = Analyzer::new();
        let s = a.analyse(&[0.0; FFT], &[0.0; FFT]);
        assert_eq!((s.bands.len(), s.wave.len()), (BANDS, WAVE_POINTS));
        assert!(s.bands.iter().all(|&b| b == 0.0) && s.wave.iter().all(|&w| w == 0.0));
    }

    #[test]
    fn a_tone_lights_its_band() {
        // Bin width is 46.9 Hz at 48 kHz; 2 kHz is bin ~43.
        let x = tone(2000.0, 0.5);
        let s = settle(&mut Analyzer::new(), &x);
        let loudest = (0..BANDS)
            .max_by(|&i, &j| s.bands[i].total_cmp(&s.bands[j]))
            .unwrap();
        let a = Analyzer::new();
        assert!(
            a.edges[loudest] <= 43 && 43 < a.edges[loudest + 1],
            "band {loudest} holds bin 43"
        );
        assert!(s.bands[loudest] > 0.8, "loud: {}", s.bands[loudest]);
        assert!(s.bands[BANDS - 1] < 0.3, "far bands stay low");
        assert!(s.wave.iter().any(|&w| w > 0.4) && s.wave.iter().any(|&w| w < -0.4));
    }

    #[test]
    fn short_input_is_padded() {
        let s = Analyzer::new().analyse(&[0.3; 100], &[0.3; 100]);
        assert_eq!(s.wave.len(), WAVE_POINTS);
        assert!((s.wave[0] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn bands_fall_back_smoothly() {
        let mut a = Analyzer::new();
        let x = tone(500.0, 0.02);
        let loud = settle(&mut a, &x);
        let next = a.analyse(&[0.0; FFT], &[0.0; FFT]);
        let b = (0..BANDS)
            .max_by(|&i, &j| loud.bands[i].total_cmp(&loud.bands[j]))
            .unwrap();
        assert!(
            next.bands[b] > 0.5 && next.bands[b] < loud.bands[b],
            "decays, not drops"
        );
    }
}
