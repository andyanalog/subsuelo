//! Vocal chain for an input strip: gate → filter/EQ → compressor → de-esser.
//! One knob per stage (0 = off) so it can be set up quickly while playing:
//! - Gate: threshold −70 … −20 dB; closes 40 dB down, with hold so word ends aren't chopped.
//! - Compressor: threshold −6 … −36 dB and ratio 1.5:1 … 6:1 together, with automatic make-up.
//! - De-esser: sibilance above 6 kHz is turned down (only that band) by up to 12 dB.
//!
//! All state is preallocated; `process` never allocates.

use crate::dsp::{Biquad, FilterKind};
use crate::tone::{Tone, ToneParams};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VocalParams {
    /// 0 = off … 1 = gate the most.
    pub gate: f32,
    /// 0 = off … 1 = squash.
    pub comp: f32,
    /// 0 = off … 1 = strongest.
    pub deess: f32,
    pub tone: ToneParams,
}

impl Default for VocalParams {
    fn default() -> Self {
        Self {
            gate: 0.0,
            comp: 0.0,
            deess: 0.0,
            tone: ToneParams::default(),
        }
    }
}

const SIB_HZ: f32 = 6000.0;

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

fn undb(d: f32) -> f32 {
    10f32.powf(d / 20.0)
}

/// One-pole smoothing coefficient for a time constant in seconds.
fn coef(sr: f32, secs: f32) -> f32 {
    (-1.0 / (secs * sr).max(1.0)).exp()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Vocal {
    p: VocalParams,
    sr: f32,
    tone: Tone,
    // Gate.
    gate_env: f32,
    gate_gain: f32,
    gate_hold: u32,
    // Compressor: smoothed gain reduction in dB (≤ 0).
    comp_gr: f32,
    // De-esser.
    sib_detect: Biquad,
    sib_split: [Biquad; 2],
    sib_env: f32,
    // Coefficients.
    a_fast: f32,
    r_gate: f32,
    g_open: f32,
    g_close: f32,
    a_comp: f32,
    r_comp: f32,
    r_sib: f32,
    hold_frames: u32,
    /// Gain reduction now (dB, ≥ 0), for a meter.
    pub reduction: f32,
}

impl Vocal {
    pub fn new(sr: f32) -> Self {
        let mut v = Self {
            sr,
            gate_gain: 1.0,
            ..Default::default()
        };
        v.configure(&VocalParams::default());
        v
    }

    pub fn configure(&mut self, p: &VocalParams) {
        let sr = self.sr;
        self.p = *p;
        self.tone.configure(sr, &p.tone);
        self.sib_detect.set(FilterKind::HighPass, sr, SIB_HZ, 0.7);
        // Split = low-pass + (input − low-pass): the two always add back to the input exactly.
        for b in &mut self.sib_split {
            b.set(FilterKind::LowPass, sr, SIB_HZ, 0.7);
        }
        self.a_fast = coef(sr, 0.001);
        self.r_gate = coef(sr, 0.05);
        self.g_open = coef(sr, 0.002);
        self.g_close = coef(sr, 0.08);
        self.a_comp = coef(sr, 0.005);
        self.r_comp = coef(sr, 0.12);
        self.r_sib = coef(sr, 0.04);
        self.hold_frames = (0.06 * sr) as u32;
        if p.gate <= 0.0 {
            self.gate_gain = 1.0;
        }
    }

    pub fn is_off(&self) -> bool {
        self.p.gate <= 0.0 && self.p.comp <= 0.0 && self.p.deess <= 0.0 && self.tone.is_flat()
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let p = self.p;
        let (mut l, mut r) = (l, r);
        let mut reduction = 0.0f32;

        if p.gate > 0.0 {
            let x = l.abs().max(r.abs());
            let c = if x > self.gate_env {
                self.a_fast
            } else {
                self.r_gate
            };
            self.gate_env = x + c * (self.gate_env - x);
            let threshold = undb(-70.0 + 50.0 * p.gate.min(1.0));
            let open = if self.gate_env > threshold {
                self.gate_hold = self.hold_frames;
                true
            } else if self.gate_hold > 0 {
                self.gate_hold -= 1;
                true
            } else {
                false
            };
            let (target, c) = if open {
                (1.0, self.g_open)
            } else {
                (undb(-40.0), self.g_close)
            };
            self.gate_gain = target + c * (self.gate_gain - target);
            l *= self.gate_gain;
            r *= self.gate_gain;
            reduction = reduction.max(-db(self.gate_gain));
        }

        (l, r) = self.tone.process(l, r);

        if p.comp > 0.0 {
            let c = p.comp.min(1.0);
            let threshold = -6.0 - 30.0 * c;
            let ratio = 1.5 + 4.5 * c;
            let over = db(l.abs().max(r.abs())) - threshold;
            let want = if over > 0.0 {
                -over * (1.0 - 1.0 / ratio)
            } else {
                0.0
            };
            let k = if want < self.comp_gr {
                self.a_comp
            } else {
                self.r_comp
            };
            self.comp_gr = want + k * (self.comp_gr - want);
            // Make up about half of what the compressor takes off at the threshold's top.
            let makeup = -threshold * (1.0 - 1.0 / ratio) * 0.5;
            let g = undb(self.comp_gr + makeup);
            l *= g;
            r *= g;
            reduction = reduction.max(-self.comp_gr);
        }

        if p.deess > 0.0 {
            let d = p.deess.min(1.0);
            let s = self.sib_detect.process(0.5 * (l + r)).abs();
            let c = if s > self.sib_env {
                self.a_fast
            } else {
                self.r_sib
            };
            self.sib_env = s + c * (self.sib_env - s);
            let threshold = -20.0 - 25.0 * d;
            let over = db(self.sib_env) - threshold;
            let cut = if over > 0.0 {
                (over * 0.75).min(12.0)
            } else {
                0.0
            };
            // Only the part above 6 kHz is turned down.
            let (ll, lr) = (self.sib_split[0].process(l), self.sib_split[1].process(r));
            let keep = undb(-cut);
            l = ll + (l - ll) * keep;
            r = lr + (r - lr) * keep;
            reduction = reduction.max(cut);
        } else {
            // Keep the split filters warm so turning it on doesn't click.
            self.sib_split[0].process(l);
            self.sib_split[1].process(r);
        }

        self.reduction = reduction;
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    const SR: f32 = 48_000.0;

    fn sine(hz: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (2.0 * PI * hz * i as f32 / SR).sin())
            .collect()
    }

    fn run(v: &mut Vocal, x: &[f32]) -> Vec<f32> {
        x.iter().map(|&s| v.process(s, s).0).collect()
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |a, s| a.max(s.abs()))
    }

    fn with(p: VocalParams) -> Vocal {
        let mut v = Vocal::new(SR);
        v.configure(&p);
        v
    }

    #[test]
    fn off_passes_through_untouched() {
        let mut v = Vocal::new(SR);
        assert!(v.is_off());
        assert_eq!(v.process(0.25, -0.5), (0.25, -0.5));
    }

    #[test]
    fn the_gate_closes_on_hiss_and_opens_for_the_voice() {
        let mut v = with(VocalParams {
            gate: 0.5,
            ..Default::default()
        }); // threshold −45 dB
        let hiss = run(&mut v, &sine(3000.0, 0.001, 48_000)); // −60 dB
                                                              // Closes over ~80 ms (word tails fade, not chop); after a second it's 40 dB down.
        assert!(
            peak(&hiss[40_000..]) < 0.001 * 0.02,
            "closed: {}",
            peak(&hiss[40_000..])
        );
        let voice = run(&mut v, &sine(300.0, 0.3, 4800));
        assert!(peak(&voice[480..]) > 0.29, "opens within 10 ms");
        // Hold: a short gap right after the voice stays open.
        let gap = run(&mut v, &sine(3000.0, 0.001, 1200));
        assert!(peak(&gap) > 0.0008, "held open over a 25 ms gap");
    }

    #[test]
    fn the_compressor_evens_out_loud_and_soft() {
        let mut v = with(VocalParams {
            comp: 0.7,
            ..Default::default()
        });
        let loud = peak(&run(&mut v, &sine(200.0, 0.9, 48_000))[24_000..]);
        let mut v = with(VocalParams {
            comp: 0.7,
            ..Default::default()
        });
        let soft = peak(&run(&mut v, &sine(200.0, 0.09, 48_000))[24_000..]);
        // In: 20 dB apart. Out: much closer.
        let spread = db(loud) - db(soft);
        assert!(spread < 12.0 && spread > 3.0, "spread {spread} dB");
    }

    #[test]
    fn the_de_esser_cuts_sibilance_but_not_the_voice() {
        let mut v = with(VocalParams {
            deess: 0.8,
            ..Default::default()
        });
        let ess = peak(&run(&mut v, &sine(8000.0, 0.4, 24_000))[12_000..]);
        assert!(ess < 0.4 * 0.4, "sibilance down: {ess}");
        let mut v = with(VocalParams {
            deess: 0.8,
            ..Default::default()
        });
        let low = peak(&run(&mut v, &sine(300.0, 0.4, 24_000))[12_000..]);
        assert!((low - 0.4).abs() < 0.02, "voice untouched: {low}");
    }

    #[test]
    fn the_strip_filter_high_passes_rumble() {
        let mut v = with(VocalParams {
            tone: ToneParams {
                filter: 0.7,
                ..Default::default()
            },
            ..Default::default()
        });
        let rumble = peak(&run(&mut v, &sine(40.0, 0.5, 48_000))[24_000..]);
        assert!(rumble < 0.5 * 0.3, "rumble cut: {rumble}");
    }
}
