//! REC, RESAMPLE and SKIP BACK: turn a stretch of a capture ring into a pad's sample.
//!
//! While playing, REC and RESAMPLE record N bars from the next downbeat and make a loop pad;
//! when stopped they record until stopped and trim the silence. SKIP BACK takes the last N
//! full bars that just played (or the last 10 seconds when stopped). Same rules as the web
//! prototype. Timing is decided here as pure functions so it can be tested exactly.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// From the audio input.
    Rec,
    /// From the master output, going forward.
    Resample,
    /// From the master output, what just played.
    Skip,
    /// From the audio input, one pass of a playing loop pad, mixed into it.
    Overdub,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Rec => "Rec",
            Kind::Resample => "Resample",
            Kind::Skip => "Skip back",
            Kind::Overdub => "Overdub",
        }
    }
    pub fn uses_input(self) -> bool {
        matches!(self, Kind::Rec | Kind::Overdub)
    }
}

/// Where the bars are, on the engine's frame clock.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub playing: bool,
    /// Frame where bar 1 started.
    pub song_start: f64,
    pub bar_frames: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub from: u64,
    /// `None`: until stopped.
    pub to: Option<u64>,
    /// Becomes a loop pad (bar-exact) rather than a one shot.
    pub looped: bool,
    /// Cut silence from both ends.
    pub trim: bool,
    /// A free-length take while playing (`to` is `None`): stopping rounds it up to whole bars
    /// of this many frames. 0 otherwise.
    pub bar: u64,
}

/// The bar choice that means "until you press it again" (also while playing).
pub const FREE: u32 = 0;

impl Plan {
    /// Where a take that runs until stopped ends, when stopped at engine frame `now`.
    pub fn stop_at(&self, now: u64) -> u64 {
        if self.bar > 0 {
            let bars = now.saturating_sub(self.from).div_ceil(self.bar).max(1);
            self.from + bars * self.bar
        } else {
            now.max(self.from + 1)
        }
    }
}

/// How far back SKIP BACK reaches when the transport is stopped.
pub const SKIP_SECONDS: f32 = 10.0;

/// The longest recording (seconds). Captures are copied out of the engine's ring as they go,
/// so this isn't limited by how much the ring holds.
pub const MAX_SECONDS: f32 = 120.0;
/// Bar choices go up to this.
pub const MAX_BARS: u32 = 32;

/// Decide what to record. `now`: newest frame the engine produced. `oldest`: oldest frame the
/// ring still holds. `latency`: frames between a sound being produced and it arriving back at
/// the input (only used for REC, so the take lines up with the beat the player heard).
pub fn plan(
    kind: Kind,
    grid: Grid,
    now: u64,
    oldest: u64,
    bars: u32,
    sr: f32,
    latency: u64,
) -> Result<Plan, String> {
    let free = bars == FREE;
    let bars = bars.clamp(1, MAX_BARS) as f64;
    let span = bars * grid.bar_frames;
    let since_start = now as f64 - grid.song_start;
    match kind {
        // Timed by the loop itself (see `Dub`): nothing to plan from the bars.
        Kind::Overdub => Err("overdubs are planned from the loop".into()),
        Kind::Skip => {
            // Free length has no bars to take: the last 10 seconds, as when stopped.
            if grid.playing && !free && since_start >= span {
                let last_bar =
                    grid.song_start + (since_start / grid.bar_frames).floor() * grid.bar_frames;
                let from = (last_bar - span).round();
                if from < oldest as f64 {
                    return Err(format!(
                        "{} bars at this tempo is longer than Subsuelo keeps ({} s)",
                        bars,
                        subsuelo_engine::RING_SECONDS
                    ));
                }
                Ok(Plan {
                    from: from as u64,
                    to: Some(last_bar.round() as u64),
                    looped: true,
                    trim: false,
                    bar: 0,
                })
            } else {
                let back = (SKIP_SECONDS * sr) as u64;
                let from = now.saturating_sub(back).max(oldest);
                if now <= from {
                    return Err("Nothing has played yet".into());
                }
                Ok(Plan {
                    from,
                    to: Some(now),
                    looped: false,
                    trim: true,
                    bar: 0,
                })
            }
        }
        Kind::Rec | Kind::Resample => {
            let lat = if kind.uses_input() { latency } else { 0 };
            if grid.playing && grid.bar_frames > 0.0 {
                let mut k = (since_start / grid.bar_frames).ceil();
                // Too close to the next downbeat to start cleanly: take the one after.
                if grid.song_start + k * grid.bar_frames - (now as f64) < 0.03 * sr as f64 {
                    k += 1.0;
                }
                let downbeat = grid.song_start + k * grid.bar_frames;
                if free {
                    // From the next downbeat until pressed again, then up to the bar line.
                    return Ok(Plan {
                        from: downbeat.round() as u64 + lat,
                        to: None,
                        looped: true,
                        trim: false,
                        bar: grid.bar_frames.round() as u64,
                    });
                }
                if span > MAX_SECONDS as f64 * sr as f64 {
                    return Err(format!(
                        "{} bars at this tempo is longer than a recording can be ({} s)",
                        bars, MAX_SECONDS
                    ));
                }
                let from = downbeat.round() as u64 + lat;
                Ok(Plan {
                    from,
                    to: Some(from + span.round() as u64),
                    looped: true,
                    trim: false,
                    bar: 0,
                })
            } else {
                Ok(Plan {
                    from: now + lat,
                    to: None,
                    looped: false,
                    trim: true,
                    bar: 0,
                })
            }
        }
    }
}

/// Cut quiet ends (below `threshold`), keeping a few ms before the first sound so its attack
/// survives. `None` if everything is quiet.
pub fn trim_silence(l: &[f32], r: &[f32], threshold: f32, sr: f32) -> Option<(usize, usize)> {
    let loud = |i: usize| l[i].abs() > threshold || r[i].abs() > threshold;
    let first = (0..l.len()).find(|&i| loud(i))?;
    let last = (0..l.len()).rev().find(|&i| loud(i))?;
    let pre = (0.005 * sr) as usize;
    let post = (0.05 * sr) as usize;
    Some((first.saturating_sub(pre), (last + post).min(l.len())))
}

/// An overdub: one pass of a loop pad, recorded from the input and mixed into its sample.
#[derive(Debug, Clone)]
pub struct Dub {
    /// The loop region in sample frames.
    pub a: usize,
    pub b: usize,
    /// Sample frames the voice moves per engine frame (sample rate ratio × pitch).
    pub step: f64,
    /// Engine frames in one pass of the loop.
    pub pass: u64,
}

impl Dub {
    pub fn new(
        len: usize,
        start: f32,
        end: f32,
        sample_rate: f32,
        engine_rate: f32,
        pitch: f32,
    ) -> Result<Self, String> {
        let a = ((start as f64 * len as f64).floor() as usize).min(len);
        let b = ((end as f64 * len as f64).ceil() as usize).clamp(a, len);
        let step = sample_rate as f64 / engine_rate as f64 * 2f64.powf(pitch as f64 / 12.0);
        if b <= a + 1 || step <= 0.0 {
            return Err("the loop is too short to overdub".into());
        }
        let pass = ((b - a) as f64 / step).round() as u64;
        Ok(Self { a, b, step, pass })
    }

    /// Mix a take (engine frames from the start of a pass) into the loop region of `l`/`r`.
    pub fn mix(&self, l: &mut [f32], r: &mut [f32], take_l: &[f32], take_r: &[f32]) {
        let n = take_l.len();
        if n == 0 {
            return;
        }
        for j in self.a..self.b {
            // Sample frame j plays (j - a) / step engine frames into the pass.
            let t = (j - self.a) as f64 / self.step;
            let k = t.floor() as usize;
            if k >= n {
                break;
            }
            let frac = (t - k as f64) as f32;
            let k1 = (k + 1).min(n - 1);
            l[j] += take_l[k] + (take_l[k1] - take_l[k]) * frac;
            r[j] += take_r[k] + (take_r[k1] - take_r[k]) * frac;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const BAR: f64 = 96_000.0; // 120 BPM

    fn playing(start: f64) -> Grid {
        Grid {
            playing: true,
            song_start: start,
            bar_frames: BAR,
        }
    }
    const STOPPED: Grid = Grid {
        playing: false,
        song_start: 0.0,
        bar_frames: BAR,
    };

    #[test]
    fn resample_while_playing_starts_on_the_next_downbeat() {
        // Started at frame 1000; now in the middle of bar 2.
        let p = plan(Kind::Resample, playing(1000.0), 150_000, 0, 2, SR, 999).unwrap();
        assert_eq!(
            p,
            Plan {
                from: 1000 + 2 * 96_000,
                to: Some(1000 + 4 * 96_000),
                looped: true,
                trim: false,
                bar: 0,
            }
        );
    }

    #[test]
    fn rec_shifts_by_the_round_trip_latency() {
        let p = plan(Kind::Rec, playing(0.0), 50_000, 0, 1, SR, 600).unwrap();
        assert_eq!((p.from, p.to), (96_600, Some(192_600)));
    }

    #[test]
    fn too_close_to_the_downbeat_waits_for_the_next_one() {
        // 10 ms before bar 2: not enough to start cleanly.
        let p = plan(Kind::Resample, playing(0.0), 96_000 - 480, 0, 1, SR, 0).unwrap();
        assert_eq!(p.from, 192_000);
    }

    #[test]
    fn stopped_records_until_stopped_and_trims() {
        let p = plan(Kind::Rec, STOPPED, 5000, 0, 2, SR, 300).unwrap();
        assert_eq!(
            p,
            Plan {
                from: 5300,
                to: None,
                looped: false,
                trim: true,
                bar: 0,
            }
        );
    }

    #[test]
    fn free_length_while_playing_starts_on_the_downbeat_and_ends_on_a_bar() {
        let p = plan(Kind::Rec, playing(0.0), 50_000, 0, FREE, SR, 600).unwrap();
        assert_eq!(
            p,
            Plan {
                from: 96_600,
                to: None,
                looped: true,
                trim: false,
                bar: 96_000,
            }
        );
        // Pressed again 2.2 bars in: rounds up to 3 bars.
        assert_eq!(p.stop_at(96_600 + (2.2 * BAR) as u64), 96_600 + 3 * 96_000);
        // Pressed before the downbeat came: one bar.
        assert_eq!(p.stop_at(10_000), 96_600 + 96_000);
        // Stopped transport: free is the usual "until pressed again".
        let p = plan(Kind::Rec, STOPPED, 5000, 0, FREE, SR, 0).unwrap();
        assert_eq!((p.to, p.looped, p.bar), (None, false, 0));
        assert_eq!(p.stop_at(9000), 9000);
        // SKIP BACK with free length: the last 10 seconds.
        let p = plan(Kind::Skip, playing(0.0), 20 * 48_000, 0, FREE, SR, 0).unwrap();
        assert_eq!((p.from, p.to), (10 * 48_000, Some(20 * 48_000)));
    }

    #[test]
    fn skip_back_takes_the_last_full_bars() {
        // Playing since 0, now 30% into bar 4: takes bars 2 and 3.
        let now = (3.3 * BAR) as u64;
        let p = plan(Kind::Skip, playing(0.0), now, 0, 2, SR, 0).unwrap();
        assert_eq!(
            p,
            Plan {
                from: 96_000,
                to: Some(288_000),
                looped: true,
                trim: false,
                bar: 0,
            }
        );
    }

    #[test]
    fn skip_back_when_stopped_or_too_early_takes_ten_seconds() {
        let p = plan(Kind::Skip, STOPPED, 1_000_000, 0, 2, SR, 0).unwrap();
        assert_eq!(
            (p.from, p.to, p.trim),
            (1_000_000 - 480_000, Some(1_000_000), true)
        );
        // Only half a bar played: not enough for a bar loop.
        let p = plan(Kind::Skip, playing(0.0), 48_000, 0, 1, SR, 0).unwrap();
        assert_eq!((p.from, p.looped), (0, false));
    }

    #[test]
    fn refuses_what_the_ring_cant_hold() {
        // REC and RESAMPLE: up to 120 s. 32 bars at 120 BPM (64 s) is fine…
        let p = plan(Kind::Resample, playing(0.0), 10, 0, 32, SR, 0).unwrap();
        assert_eq!(p.to.unwrap() - p.from, 32 * BAR as u64);
        // … at 60 BPM it's 128 s: too long.
        let slow = Grid {
            bar_frames: 2.0 * BAR,
            ..playing(0.0)
        };
        assert!(plan(Kind::Rec, slow, 10, 0, 32, SR, 0).is_err());
        // SKIP BACK only reaches as far back as the ring (30 s).
        let now = (20.0 * BAR) as u64;
        assert!(plan(Kind::Skip, playing(0.0), now, now - 1_440_000, 16, SR, 0).is_err());
    }

    #[test]
    fn trimming_keeps_the_attack() {
        let mut l = vec![0.0; 48_000];
        l[10_000] = 0.5;
        l[20_000] = 0.5;
        let r = vec![0.0; 48_000];
        assert_eq!(
            trim_silence(&l, &r, 0.003, SR),
            Some((10_000 - 240, 20_000 + 2400))
        );
        assert_eq!(trim_silence(&r, &r, 0.003, SR), None);
    }

    #[test]
    fn overdubs_map_engine_frames_onto_the_loop() {
        // A 44.1 kHz loop played an octave up at 48 kHz, trimmed to its second half.
        let d = Dub::new(1000, 0.5, 1.0, 44_100.0, 48_000.0, 12.0).unwrap();
        assert_eq!((d.a, d.b), (500, 1000));
        assert!((d.step - 1.8375).abs() < 1e-9);
        assert_eq!(d.pass, 272, "500 sample frames at 1.8375 per engine frame");
        let mut l = vec![0.0; 1000];
        let mut r = vec![0.0; 1000];
        let take: Vec<f32> = (0..272).map(|k| k as f32).collect();
        d.mix(&mut l, &mut r, &take, &take);
        assert!(
            l[..500].iter().all(|x| *x == 0.0),
            "outside the loop untouched"
        );
        assert!(
            (l[500 + 147] - 147.0 / 1.8375).abs() < 1e-3,
            "sample frame 647 = engine frame 80: {}",
            l[647]
        );
    }
}
