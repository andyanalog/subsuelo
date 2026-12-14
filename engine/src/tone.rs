//! Tone shaping for a pad (and an input strip): a one-knob DJ filter (low-pass below the
//! middle, high-pass above it, like the master's) and a 3-band EQ. Coefficients live in a
//! template per pad; each voice keeps its own copy with its own state, so retriggers and
//! overlapping hits don't click, and a change of setting reaches the voices already playing.
//! Sections that are flat are skipped, so an untouched pad costs nothing.

use crate::dsp::{Biquad, EqKind, FilterKind};

/// Band centres: low shelf, mid bell, high shelf.
pub const LOW_HZ: f32 = 200.0;
pub const MID_HZ: f32 = 1000.0;
pub const HIGH_HZ: f32 = 5000.0;
/// EQ gain range in dB (0 = flat).
pub const EQ_MIN_DB: f32 = -24.0;
pub const EQ_MAX_DB: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToneParams {
    /// 0..1, 0.5 = off; below: low-pass, above: high-pass.
    pub filter: f32,
    /// dB, EQ_MIN_DB..EQ_MAX_DB.
    pub low: f32,
    pub mid: f32,
    pub high: f32,
}

impl Default for ToneParams {
    fn default() -> Self {
        Self {
            filter: 0.5,
            low: 0.0,
            mid: 0.0,
            high: 0.0,
        }
    }
}

/// The DJ filter knob → (kind, cutoff), or None in the middle (off). Shared with the master.
pub fn dj_filter(v: f32) -> Option<(FilterKind, f32)> {
    let v = v.clamp(0.0, 1.0);
    if v < 0.47 {
        Some((
            FilterKind::LowPass,
            60.0 * (20000.0f32 / 60.0).powf(v / 0.47),
        ))
    } else if v > 0.53 {
        Some((
            FilterKind::HighPass,
            20.0 * (9000.0f32 / 20.0).powf((v - 0.53) / 0.47),
        ))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Tone {
    filt: [Biquad; 2],
    bands: [[Biquad; 2]; 3],
    filt_on: bool,
    band_on: [bool; 3],
}

impl Tone {
    /// Set the coefficients from `p` (keeps state, clears sections that turn off).
    pub fn configure(&mut self, sr: f32, p: &ToneParams) {
        match dj_filter(p.filter) {
            Some((kind, f)) => {
                for b in &mut self.filt {
                    b.set(kind, sr, f, 0.9);
                }
                self.filt_on = true;
            }
            None => {
                self.filt_on = false;
                self.filt.iter_mut().for_each(Biquad::reset);
            }
        }
        let gains = [p.low, p.mid, p.high];
        let shapes = [
            (EqKind::LowShelf, LOW_HZ, 0.7),
            (EqKind::Bell, MID_HZ, 0.8),
            (EqKind::HighShelf, HIGH_HZ, 0.7),
        ];
        for (k, ((kind, f, q), g)) in shapes.into_iter().zip(gains).enumerate() {
            let g = g.clamp(EQ_MIN_DB, EQ_MAX_DB);
            if g.abs() < 0.05 {
                self.band_on[k] = false;
                self.bands[k].iter_mut().for_each(Biquad::reset);
            } else {
                for b in &mut self.bands[k] {
                    b.set_eq(kind, sr, f, q, g);
                }
                self.band_on[k] = true;
            }
        }
    }

    /// Take `t`'s settings, keeping this voice's filter state (a section turning on starts clean).
    pub fn follow(&mut self, t: &Tone) {
        if t.filt_on && !self.filt_on {
            self.filt.iter_mut().for_each(Biquad::reset);
        }
        for (a, b) in self.filt.iter_mut().zip(&t.filt) {
            a.copy_coeffs(b);
        }
        self.filt_on = t.filt_on;
        for k in 0..3 {
            if t.band_on[k] && !self.band_on[k] {
                self.bands[k].iter_mut().for_each(Biquad::reset);
            }
            for (a, b) in self.bands[k].iter_mut().zip(&t.bands[k]) {
                a.copy_coeffs(b);
            }
            self.band_on[k] = t.band_on[k];
        }
    }

    /// A fresh copy for a new voice: same settings, empty state.
    pub fn fresh(&self) -> Tone {
        let mut t = *self;
        t.filt.iter_mut().for_each(Biquad::reset);
        t.bands.iter_mut().flatten().for_each(Biquad::reset);
        t
    }

    pub fn is_flat(&self) -> bool {
        !self.filt_on && !self.band_on.iter().any(|&b| b)
    }

    #[inline]
    pub fn process(&mut self, mut l: f32, mut r: f32) -> (f32, f32) {
        for k in 0..3 {
            if self.band_on[k] {
                l = self.bands[k][0].process(l);
                r = self.bands[k][1].process(r);
            }
        }
        if self.filt_on {
            l = self.filt[0].process(l);
            r = self.filt[1].process(r);
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    const SR: f32 = 48_000.0;

    /// Gain in dB of a sine at `hz` through a tone with `p`.
    fn gain_db(p: ToneParams, hz: f32) -> f32 {
        let mut t = Tone::default();
        t.configure(SR, &p);
        let mut peak = 0.0f32;
        for i in 0..48_000 {
            let x = (2.0 * PI * hz * i as f32 / SR).sin();
            let (y, _) = t.process(x, x);
            if i > 24_000 {
                peak = peak.max(y.abs());
            }
        }
        20.0 * peak.log10()
    }

    #[test]
    fn flat_is_untouched_and_costs_nothing() {
        let mut t = Tone::default();
        t.configure(SR, &ToneParams::default());
        assert!(t.is_flat());
        assert_eq!(t.process(0.3, -0.2), (0.3, -0.2));
    }

    #[test]
    fn bands_boost_and_cut_where_they_should() {
        let p = |low, mid, high| ToneParams {
            low,
            mid,
            high,
            ..Default::default()
        };
        // Low shelf −12 dB: 50 Hz cut ~12, 5 kHz untouched.
        assert!((gain_db(p(-12.0, 0.0, 0.0), 50.0) + 12.0).abs() < 0.5);
        assert!(gain_db(p(-12.0, 0.0, 0.0), 5000.0).abs() < 0.3);
        // Mid bell +9 dB at 1 kHz, little at 60 Hz and 15 kHz.
        assert!((gain_db(p(0.0, 9.0, 0.0), 1000.0) - 9.0).abs() < 0.3);
        assert!(gain_db(p(0.0, 9.0, 0.0), 60.0).abs() < 0.7);
        assert!(gain_db(p(0.0, 9.0, 0.0), 15_000.0).abs() < 1.0);
        // High shelf −24 dB (a kill): 15 kHz far down, 100 Hz untouched.
        assert!(gain_db(p(0.0, 0.0, -24.0), 15_000.0) < -20.0);
        assert!(gain_db(p(0.0, 0.0, -24.0), 100.0).abs() < 0.3);
    }

    #[test]
    fn the_filter_knob_goes_dark_or_thin() {
        let f = |filter| ToneParams {
            filter,
            ..Default::default()
        };
        assert!(gain_db(f(0.2), 5000.0) < -12.0, "low-pass darkens");
        assert!(gain_db(f(0.2), 100.0).abs() < 1.0);
        assert!(gain_db(f(0.8), 80.0) < -12.0, "high-pass thins");
        assert!(gain_db(f(0.8), 10_000.0).abs() < 1.0);
    }

    #[test]
    fn voices_follow_changes_without_losing_state() {
        let mut template = Tone::default();
        template.configure(
            SR,
            &ToneParams {
                filter: 0.3,
                ..Default::default()
            },
        );
        let mut v = template.fresh();
        for i in 0..100 {
            v.process((i as f32).sin(), 0.0);
        }
        let before = v.filt[0];
        template.configure(
            SR,
            &ToneParams {
                filter: 0.35,
                low: 3.0,
                ..Default::default()
            },
        );
        v.follow(&template);
        assert_eq!(
            (v.filt[0].z1_z2(), v.band_on[0]),
            (before.z1_z2(), true),
            "state kept, new band on"
        );
    }
}
