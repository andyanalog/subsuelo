//! The starter kit: 16 sounds synthesized offline, so the app works with no sample files.
//! Same sounds as the web prototype (bank A).

use crate::dsp::{env_ad, exp_ramp, Biquad, FilterKind, Osc, Rng, Wave};
use crate::Sample;

/// Colour family used by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Kick,
    Snare,
    Hat,
    Melodic,
    Fx,
}

impl Category {
    pub fn name(self) -> &'static str {
        match self {
            Self::Kick => "kick",
            Self::Snare => "snare",
            Self::Hat => "hat",
            Self::Melodic => "mel",
            Self::Fx => "fx",
        }
    }
}

pub struct KitSound {
    pub sample: Sample,
    pub category: Category,
}

type Render = fn(&mut Ctx);

struct Ctx {
    sr: f32,
    out: Vec<f32>,
    rng: Rng,
}

impl Ctx {
    fn t(&self, i: usize) -> f32 {
        i as f32 / self.sr
    }
}

const SOUNDS: [(&str, f32, Category, Render); 16] = [
    ("Kick", 0.6, Category::Kick, kick),
    ("Snare", 0.35, Category::Snare, snare),
    ("Clap", 0.4, Category::Snare, clap),
    ("Rim", 0.15, Category::Snare, rim),
    ("Closed hat", 0.12, Category::Hat, closed_hat),
    ("Open hat", 0.6, Category::Hat, open_hat),
    ("Shaker", 0.2, Category::Hat, shaker),
    ("Tom", 0.5, Category::Kick, tom),
    ("Sub 808", 1.4, Category::Kick, sub808),
    ("Bass A", 0.6, Category::Melodic, bass),
    ("Stab Am7", 0.8, Category::Melodic, stab),
    ("Pluck E", 0.5, Category::Melodic, pluck),
    ("Pad Am9", 3.4, Category::Melodic, pad),
    ("Vox ah", 1.1, Category::Fx, vox),
    ("Riser", 2.1, Category::Fx, riser),
    ("Zap", 0.25, Category::Fx, zap),
];

/// Render the 16 starter sounds at `sample_rate`, each normalised to a 0.9 peak.
pub fn starter_kit(sample_rate: f32) -> Vec<KitSound> {
    SOUNDS
        .iter()
        .enumerate()
        .map(|(i, &(name, seconds, category, render))| {
            let mut ctx = Ctx {
                sr: sample_rate,
                out: vec![0.0; (seconds * sample_rate) as usize],
                rng: Rng::new(0x9E37_79B9 ^ (i as u32 + 1)),
            };
            render(&mut ctx);
            normalise(&mut ctx.out, 0.9);
            KitSound {
                sample: Sample::mono(name, sample_rate, ctx.out),
                category,
            }
        })
        .collect()
}

fn normalise(buf: &mut [f32], target: f32) {
    let peak = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    if peak > 0.0 {
        let k = target / peak;
        buf.iter_mut().for_each(|x| *x *= k);
    }
}

/// Linear ramp between breakpoints, like Web Audio's linearRampToValueAtTime.
fn breakpoints(t: f32, points: &[(f32, f32)]) -> f32 {
    for w in points.windows(2) {
        let ((t0, v0), (t1, v1)) = (w[0], w[1]);
        if t <= t1 {
            if t1 <= t0 {
                return v1;
            }
            return v0 + (v1 - v0) * ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
        }
    }
    points.last().map_or(0.0, |p| p.1)
}

fn kick(c: &mut Ctx) {
    let mut osc = Osc::default();
    let mut hp = Biquad::new(FilterKind::HighPass, c.sr, 2500.0, 0.7);
    for i in 0..c.out.len() {
        let t = c.t(i);
        let body =
            osc.next(Wave::Sine, exp_ramp(160.0, 42.0, t, 0.13), c.sr) * env_ad(t, 0.002, 1.0, 0.5);
        let click = hp.process(c.rng.next_f32()) * env_ad(t, 0.001, 0.35, 0.012);
        c.out[i] = body + click;
    }
}

fn snare(c: &mut Ctx) {
    let mut osc = Osc::default();
    let mut hp = Biquad::new(FilterKind::HighPass, c.sr, 1600.0, 0.7);
    for i in 0..c.out.len() {
        let t = c.t(i);
        let noise = hp.process(c.rng.next_f32()) * env_ad(t, 0.001, 0.7, 0.2);
        let tone = osc.next(Wave::Triangle, exp_ramp(185.0, 150.0, t, 0.08), c.sr)
            * env_ad(t, 0.001, 0.7, 0.1);
        c.out[i] = noise + tone;
    }
}

fn clap(c: &mut Ctx) {
    let mut bp = Biquad::new(FilterKind::BandPass, c.sr, 1150.0, 1.6);
    for i in 0..c.out.len() {
        let t = c.t(i);
        let env = if t < 0.036 {
            let burst_t = t % 0.012;
            0.9 * (0.08f32 / 0.9).powf((burst_t / 0.011).min(1.0))
        } else {
            0.85 * (0.0005f32 / 0.85).powf(((t - 0.036) / (0.32 - 0.036)).min(1.0))
        };
        c.out[i] = bp.process(c.rng.next_f32()) * env;
    }
}

fn rim(c: &mut Ctx) {
    let mut osc = Osc::default();
    let mut hp = Biquad::new(FilterKind::HighPass, c.sr, 3500.0, 0.7);
    for i in 0..c.out.len() {
        let t = c.t(i);
        c.out[i] = osc.next(Wave::Sine, 830.0, c.sr) * env_ad(t, 0.001, 0.6, 0.04)
            + hp.process(c.rng.next_f32()) * env_ad(t, 0.001, 0.35, 0.015);
    }
}

fn noise_hit(c: &mut Ctx, kind: FilterKind, freq: f32, q: f32, a: f32, pk: f32, d: f32) {
    let mut f = Biquad::new(kind, c.sr, freq, q);
    for i in 0..c.out.len() {
        let t = c.t(i);
        c.out[i] = f.process(c.rng.next_f32()) * env_ad(t, a, pk, d);
    }
}

fn closed_hat(c: &mut Ctx) {
    noise_hit(c, FilterKind::HighPass, 7800.0, 0.7, 0.001, 0.55, 0.045);
}

fn open_hat(c: &mut Ctx) {
    noise_hit(c, FilterKind::HighPass, 7200.0, 0.7, 0.001, 0.45, 0.4);
}

fn shaker(c: &mut Ctx) {
    noise_hit(c, FilterKind::BandPass, 6200.0, 1.2, 0.018, 0.6, 0.08);
}

fn tom(c: &mut Ctx) {
    let mut osc = Osc::default();
    for i in 0..c.out.len() {
        let t = c.t(i);
        c.out[i] =
            osc.next(Wave::Sine, exp_ramp(150.0, 85.0, t, 0.3), c.sr) * env_ad(t, 0.001, 0.9, 0.4);
    }
}

fn sub808(c: &mut Ctx) {
    let mut osc = Osc::default();
    let norm = 1.0 / 2.2f32.tanh();
    for i in 0..c.out.len() {
        let t = c.t(i);
        let x =
            osc.next(Wave::Sine, exp_ramp(62.0, 50.0, t, 1.2), c.sr) * env_ad(t, 0.003, 0.9, 1.2);
        c.out[i] = (2.2 * x).tanh() * norm;
    }
}

/// Oscillators into a swept low-pass filter (coefficients updated every 32 samples).
fn swept_lp(
    c: &mut Ctx,
    voices: &[(Wave, f32, f32)],
    f0: f32,
    f1: f32,
    sweep: f32,
    q: f32,
    env: impl Fn(f32) -> f32,
) {
    let mut oscs = vec![Osc::default(); voices.len()];
    let mut lp = Biquad::new(FilterKind::LowPass, c.sr, f0, q);
    for i in 0..c.out.len() {
        let t = c.t(i);
        if i % 32 == 0 {
            lp.set(FilterKind::LowPass, c.sr, exp_ramp(f0, f1, t, sweep), q);
        }
        let mut x = 0.0;
        for (o, &(wave, freq, cents)) in oscs.iter_mut().zip(voices) {
            x += o.next(wave, freq * 2f32.powf(cents / 1200.0), c.sr);
        }
        c.out[i] = lp.process(x) * env(t);
    }
}

fn bass(c: &mut Ctx) {
    swept_lp(
        c,
        &[(Wave::Saw, 55.0, 0.0), (Wave::Saw, 55.4, 0.0)],
        1800.0,
        180.0,
        0.3,
        5.0,
        |t| env_ad(t, 0.004, 0.5, 0.5),
    );
}

fn stab(c: &mut Ctx) {
    let notes = [220.0, 261.63, 329.63, 392.0].map(|f| (Wave::Saw, f, 0.0));
    swept_lp(c, &notes, 2600.0, 500.0, 0.5, 2.0, |t| {
        env_ad(t, 0.004, 0.22, 0.65)
    });
}

fn pluck(c: &mut Ctx) {
    swept_lp(
        c,
        &[(Wave::Square, 659.25, 0.0)],
        4200.0,
        500.0,
        0.18,
        3.0,
        |t| env_ad(t, 0.002, 0.35, 0.4),
    );
}

fn pad(c: &mut Ctx) {
    let mut notes = Vec::new();
    for f in [220.0, 261.63, 329.63, 392.0, 493.88] {
        notes.push((Wave::Saw, f, -7.0));
        notes.push((Wave::Saw, f, 7.0));
    }
    swept_lp(c, &notes, 1300.0, 1300.0, 1.0, 0.5, |t| {
        breakpoints(t, &[(0.0, 0.0), (0.9, 0.07), (2.4, 0.07), (3.3, 0.0)])
    });
}

fn vox(c: &mut Ctx) {
    let mut osc = Osc::default();
    let mut lfo = Osc::default();
    let mut formants = [(700.0, 8.0, 1.0), (1220.0, 10.0, 0.5), (2600.0, 12.0, 0.25)]
        .map(|(f, q, g)| (Biquad::new(FilterKind::BandPass, c.sr, f, q), g));
    for i in 0..c.out.len() {
        let t = c.t(i);
        let vib = lfo.next(Wave::Sine, 5.5, c.sr) * 3.0;
        let x = osc.next(Wave::Saw, 220.0 + vib, c.sr);
        let y: f32 = formants.iter_mut().map(|(f, g)| f.process(x) * *g).sum();
        c.out[i] = y * breakpoints(t, &[(0.0, 0.0), (0.08, 0.9), (0.7, 0.9), (1.05, 0.0)]);
    }
}

fn riser(c: &mut Ctx) {
    let mut bp = Biquad::new(FilterKind::BandPass, c.sr, 300.0, 5.0);
    for i in 0..c.out.len() {
        let t = c.t(i);
        if i % 32 == 0 {
            bp.set(
                FilterKind::BandPass,
                c.sr,
                exp_ramp(300.0, 7000.0, t, 2.0),
                5.0,
            );
        }
        c.out[i] =
            bp.process(c.rng.next_f32()) * breakpoints(t, &[(0.0, 0.0), (1.9, 0.7), (2.05, 0.0)]);
    }
}

fn zap(c: &mut Ctx) {
    let mut osc = Osc::default();
    for i in 0..c.out.len() {
        let t = c.t(i);
        c.out[i] = osc.next(Wave::Sine, exp_ramp(2400.0, 50.0, t, 0.18), c.sr)
            * env_ad(t, 0.001, 0.6, 0.2);
    }
}

#[cfg(test)]
impl Sample {
    fn iter_finite(&self) -> bool {
        (0..self.channel_count()).all(|c| self.channel(c).iter().all(|x| x.is_finite()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kit_has_16_normalised_sounds() {
        let kit = starter_kit(48000.0);
        assert_eq!(kit.len(), 16);
        for k in &kit {
            let peak = k.sample.peak();
            assert!((peak - 0.9).abs() < 1e-3, "{} peak {}", k.sample.name, peak);
            assert!(k.sample.iter_finite(), "{} has NaN/inf", k.sample.name);
        }
    }
}
