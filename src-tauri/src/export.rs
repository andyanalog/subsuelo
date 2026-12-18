//! Offline export: render N bars of the current set on a separate engine, faster than real
//! time, and write what Ableton (or any DAW) needs: stem WAVs, a .mid of every hit, and the
//! pad samples (trimmed) for a Drum Rack.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use subsuelo_engine::sample::Sample;
use subsuelo_engine::session::{pad_id, Session as KitState};
use subsuelo_engine::{
    pattern, Command, Engine, MasterParam, PadParam, MAX_BLOCK, PADS, STEM_LAYOUT,
};

use crate::samples;

/// Everything about a pad that the render needs beyond the session state.
#[derive(Debug, Clone)]
pub struct PadExtra {
    pub name: String,
    pub start: f32,
    pub end: f32,
}

pub struct ExportJob {
    pub kit: KitState,
    pub extras: Vec<PadExtra>,
    pub samples: Vec<Option<Arc<Sample>>>,
    pub code: String,
    /// The synth's sound (for `synth` lines in the code).
    pub synth: subsuelo_engine::synth::SynthParams,
    pub sample_rate: f32,
    pub bars: u32,
    pub stems: bool,
    pub midi: bool,
    pub pad_samples: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportResult {
    pub folder: String,
    pub files: Vec<String>,
    pub seconds: f32,
}

/// A MIDI message the engine sent: (engine frame, bytes, length).
type MidiEvent = (u64, [u8; 3], usize);

/// One rendered stereo pair (master or a stem).
struct Track {
    name: String,
    l: Vec<f32>,
    r: Vec<f32>,
}

/// Render the set. Returns the master + stems (stereo) and the MIDI the engine sent.
fn render(job: &ExportJob) -> Result<(Vec<Track>, Vec<MidiEvent>), String> {
    let program = pattern::compile(&job.code)
        .map_err(|e| format!("the code has an error, fix it first: {e}"))?;
    let sr = job.sample_rate;
    let (mut e, mut h) = Engine::new(sr);
    let k = &job.kit;
    for (i, s) in job.samples.iter().enumerate() {
        e.apply(Command::SetSample(i as u8, s.clone()));
        let p = &k.pads[i];
        let x = &job.extras[i];
        e.apply(Command::SetMode(i as u8, p.mode));
        for (param, v) in [
            (PadParam::Level, p.level),
            (PadParam::Pitch, p.pitch),
            (PadParam::Drive, p.drive),
            (PadParam::DelaySend, p.delay),
            (PadParam::ReverbSend, p.reverb),
            (PadParam::Filter, p.filter),
            (PadParam::Low, p.low),
            (PadParam::Mid, p.mid),
            (PadParam::High, p.high),
            (PadParam::Duck, p.duck),
            (PadParam::Pan, p.pan),
            (PadParam::Reverse, p.reverse as u8 as f32),
            (PadParam::Mute, p.muted as u8 as f32),
            (PadParam::End, x.end),
            (PadParam::Start, x.start),
        ] {
            e.apply(Command::SetPad(i as u8, param, v));
        }
        e.apply(Command::SetSteps(i as u8, p.steps));
    }
    let m = &k.master;
    for (param, v) in [
        (MasterParam::Filter, m.filter),
        (MasterParam::Crush, m.crush),
        (MasterParam::DelayReturn, m.delay),
        (MasterParam::ReverbReturn, m.reverb),
        (MasterParam::Feedback, m.feedback),
        (MasterParam::Volume, m.volume),
    ] {
        e.apply(Command::SetMaster(param, v));
    }
    e.apply(Command::SetSynth(job.synth));
    e.apply(Command::SetBpm(k.bpm));
    e.apply(Command::SetSwing(k.swing));
    e.apply(Command::SetProgram(Some(Box::new(program))));
    e.apply(Command::SetStems(true));
    e.apply(Command::SetMidiOut {
        notes: true,
        clock: false,
    });
    e.apply(Command::Play);

    let bar_frames = (240.0 / k.bpm as f64 * sr as f64).round() as usize;
    let total = bar_frames * job.bars.clamp(1, 64) as usize;
    let ch = 2 + 2 * STEM_LAYOUT.len();
    let names: Vec<String> = std::iter::once("Master".to_string())
        .chain(STEM_LAYOUT.iter().map(|s| s.to_string()))
        .collect();
    let mut tracks: Vec<Track> = names
        .into_iter()
        .map(|name| Track {
            name,
            l: Vec::with_capacity(total),
            r: Vec::with_capacity(total),
        })
        .collect();
    let mut out = vec![0.0f32; MAX_BLOCK * ch];
    let mut midi = Vec::new();
    let mut done = 0;
    while done < total {
        let n = (total - done).min(MAX_BLOCK);
        e.process_interleaved(&mut out[..n * ch], ch);
        for f in 0..n {
            for (t, track) in tracks.iter_mut().enumerate() {
                track.l.push(out[f * ch + 2 * t]);
                track.r.push(out[f * ch + 2 * t + 1]);
            }
        }
        while let Ok(msg) = h.midi.pop() {
            midi.push((msg.frame, msg.bytes, msg.data().len()));
        }
        done += n;
        // The engine frees replaced things through this queue; keep it empty.
        while h.trash.pop().is_ok() {}
    }
    Ok((tracks, midi))
}

/// A Standard MIDI File (type 1): a tempo track, then one track per bank that played.
pub fn midi_file(
    events: &[(u64, [u8; 3], usize)],
    bpm: f32,
    sample_rate: f32,
    end_frame: u64,
) -> Vec<u8> {
    const PPQ: u16 = 480;
    let ticks = |frame: u64| {
        (frame as f64 / sample_rate as f64 * bpm as f64 / 60.0 * PPQ as f64).round() as u64
    };
    let end = ticks(end_frame);
    let vlq = |mut v: u64, out: &mut Vec<u8>| {
        let mut buf = vec![(v & 0x7F) as u8];
        v >>= 7;
        while v > 0 {
            buf.push(((v & 0x7F) as u8) | 0x80);
            v >>= 7;
        }
        buf.reverse();
        out.extend(buf);
    };
    let track = |body: Vec<u8>| {
        let mut t = b"MTrk".to_vec();
        t.extend((body.len() as u32).to_be_bytes());
        t.extend(body);
        t
    };
    let mut chunks = Vec::new();
    // Tempo track: name, tempo, 4/4, end.
    let mut t0 = Vec::new();
    let tempo = (60_000_000.0 / bpm as f64).round() as u32;
    t0.extend([0x00, 0xFF, 0x03, 8]);
    t0.extend(b"Subsuelo");
    t0.extend([0x00, 0xFF, 0x51, 0x03]);
    t0.extend(&tempo.to_be_bytes()[1..]);
    t0.extend([0x00, 0xFF, 0x58, 0x04, 4, 2, 24, 8]);
    vlq(end, &mut t0);
    t0.extend([0xFF, 0x2F, 0x00]);
    chunks.push(track(t0));
    for bank in 0..4u8 {
        let mut evs: Vec<(u64, [u8; 3])> = events
            .iter()
            .filter(|(_, b, len)| *len == 3 && (b[0] & 0xE0) == 0x80 && (b[0] & 0x0F) == bank)
            .map(|(f, b, _)| (ticks(*f).min(end), *b))
            .collect();
        if evs.is_empty() {
            continue;
        }
        // Close notes still sounding at the end.
        let mut on = [false; 128];
        for (_, b) in &evs {
            let note = b[1] as usize & 0x7F;
            on[note] = b[0] & 0xF0 == 0x90 && b[2] > 0;
        }
        for (note, sounding) in on.iter().enumerate() {
            if *sounding {
                evs.push((end, [0x80 | bank, note as u8, 0]));
            }
        }
        evs.sort_by_key(|(t, b)| (*t, b[0] & 0xF0 == 0x90)); // note-offs before note-ons at the same tick
        let mut body = Vec::new();
        let name = format!("Bank {}", (b'A' + bank) as char);
        body.extend([0x00, 0xFF, 0x03, name.len() as u8]);
        body.extend(name.as_bytes());
        let mut last = 0;
        for (t, b) in evs {
            vlq(t - last, &mut body);
            body.extend(b);
            last = t;
        }
        vlq(end.saturating_sub(last), &mut body);
        body.extend([0xFF, 0x2F, 0x00]);
        chunks.push(track(body));
    }
    let mut f = b"MThd".to_vec();
    f.extend(6u32.to_be_bytes());
    f.extend(1u16.to_be_bytes());
    f.extend((chunks.len() as u16).to_be_bytes());
    f.extend(PPQ.to_be_bytes());
    for c in chunks {
        f.extend(c);
    }
    f
}

/// File names Finder and Ableton are happy with.
fn safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || " .-_".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Render and write everything into `folder` (created if needed).
pub fn export(folder: &Path, job: &ExportJob) -> Result<ExportResult, String> {
    fs::create_dir_all(folder).map_err(|e| format!("can't create {}: {e}", folder.display()))?;
    let mut files = Vec::new();
    let (tracks, midi) = render(job)?;
    let frames = tracks[0].l.len();
    let bars = job.bars;
    if job.stems {
        for (k, t) in tracks.iter().enumerate() {
            // Silent stems (an unused bank, no input) aren't written; the master always is.
            let silent = t.l.iter().chain(&t.r).all(|x| x.abs() < 1e-6);
            if k > 0 && silent || t.name == "Input" {
                continue;
            }
            let name = format!("{:02} {} ({bars} bars).wav", k + 1, t.name);
            let s = Sample::stereo(t.name.clone(), job.sample_rate, t.l.clone(), t.r.clone());
            samples::write_wav(&folder.join(&name), &s)?;
            files.push(name);
        }
    }
    if job.midi {
        let name = format!("Subsuelo ({bars} bars).mid");
        fs::write(
            folder.join(&name),
            midi_file(&midi, job.kit.bpm, job.sample_rate, frames as u64),
        )
        .map_err(|e| e.to_string())?;
        files.push(name);
    }
    if job.pad_samples {
        let dir = folder.join("Samples");
        for (i, s) in job.samples.iter().enumerate().take(PADS) {
            let Some(s) = s else { continue };
            let x = &job.extras[i];
            let a = ((x.start as f64 * s.len() as f64) as usize).min(s.len());
            let b = ((x.end as f64 * s.len() as f64).ceil() as usize).clamp(a, s.len());
            if b <= a {
                continue;
            }
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let cut = |c: usize| s.channel(c)[a..b].to_vec();
            let trimmed = if s.channel_count() == 1 {
                Sample::mono(&x.name, s.sample_rate, cut(0))
            } else {
                Sample::stereo(&x.name, s.sample_rate, cut(0), cut(1))
            };
            let name = format!("{} {}.wav", pad_id(i), safe(&x.name));
            samples::write_wav(&dir.join(&name), &trimmed)?;
            files.push(format!("Samples/{name}"));
        }
    }
    Ok(ExportResult {
        folder: folder.to_string_lossy().into(),
        files,
        seconds: frames as f32 / job.sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use subsuelo_engine::session::Session;

    fn job(code: &str) -> ExportJob {
        let mut kit = Session::default();
        kit.pads[0].steps = subsuelo_engine::Steps::bar(0b0001_0001_0001_0001); // A1 on every beat
        let mut samples = vec![None; PADS];
        samples[0] = Some(Arc::new(Sample::mono("Kick", 48_000.0, vec![0.5; 2400])));
        samples[17] = Some(Arc::new(Sample::mono("Snare", 48_000.0, vec![0.3; 2400])));
        let extras = (0..PADS)
            .map(|i| PadExtra {
                name: if i == 0 {
                    "Kick".into()
                } else {
                    "Snare/2".into()
                },
                start: 0.0,
                end: if i == 17 { 0.5 } else { 1.0 },
            })
            .collect();
        ExportJob {
            kit,
            extras,
            samples,
            code: code.into(),
            synth: subsuelo_engine::synth::SynthParams {
                reverb: 0.0,
                amp: subsuelo_engine::synth::Adsr {
                    attack: 0.005,
                    decay: 0.3,
                    sustain: 0.7,
                    release: 0.02,
                },
                ..Default::default()
            },
            sample_rate: 48_000.0,
            bars: 2,
            stems: true,
            midi: true,
            pad_samples: true,
        }
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("subsuelo-export-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn exports_stems_midi_and_samples() {
        let d = tmp("all");
        // B2 (the snare) from code, twice a bar.
        let r = export(&d, &job("$: \"~ B2 ~ B2\"")).unwrap();
        assert_eq!(r.seconds, 4.0, "2 bars at 120 BPM, exactly");
        assert_eq!(
            r.files,
            vec![
                "01 Master (2 bars).wav",
                "02 Bank A (2 bars).wav",
                "03 Bank B (2 bars).wav",
                "Subsuelo (2 bars).mid",
                "Samples/A1 Kick.wav",
                "Samples/B2 Snare-2.wav"
            ]
        );
        let (a, _) = samples::decode(&d.join("02 Bank A (2 bars).wav")).unwrap();
        assert_eq!(a.len(), 192_000);
        assert!(
            a.channel(0)[23_990..24_000].iter().all(|x| x.abs() < 1e-6)
                && a.channel(0)[24_050..24_150].iter().all(|x| x.abs() > 0.1),
            "kick starts on beat 2 (after a 24-frame fade-in)"
        );
        let (snare, _) = samples::decode(&d.join("Samples/B2 Snare-2.wav")).unwrap();
        assert_eq!(snare.len(), 1200, "trimmed to its end flag");
        // MIDI: header, tempo, and 8 kicks + 4 snares as note-ons.
        let mid = fs::read(d.join("Subsuelo (2 bars).mid")).unwrap();
        assert_eq!(&mid[..4], b"MThd");
        assert_eq!(
            u16::from_be_bytes([mid[10], mid[11]]),
            3,
            "tempo track + banks A and B"
        );
        let ons = |ch: u8, note: u8| {
            mid.windows(3)
                .filter(|w| w[0] == 0x90 | ch && w[1] == note && w[2] > 0)
                .count()
        };
        assert_eq!(ons(0, 36), 8, "A1 = channel 1, note 36");
        assert_eq!(ons(1, 37), 4, "B2 = channel 2, note 37");
    }

    #[test]
    fn synth_lines_export_on_their_own_stem_with_the_project_sound() {
        let d = tmp("synth");
        let r = export(&d, &job("$: synth \"[c3,g3] ~\"")).unwrap();
        assert!(
            r.files.contains(&"08 Synth (2 bars).wav".to_string()),
            "{:?}",
            r.files
        );
        let (s, _) = samples::decode(&d.join("08 Synth (2 bars).wav")).unwrap();
        let rms = |a: &[f32]| (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt();
        assert!(
            rms(&s.channel(0)[100..40_000]) > 0.01,
            "plays during its half bar"
        );
        assert!(
            rms(&s.channel(0)[60_000..96_000]) < 1e-4,
            "released after it"
        );
        // A silent synth sound: the stem is empty, so not written.
        let mut quiet = job("$: synth \"c3\"");
        quiet.synth.level = 0.0;
        let r = export(&tmp("synth0"), &quiet).unwrap();
        assert!(
            !r.files.iter().any(|f| f.contains("Synth")),
            "{:?}",
            r.files
        );
    }

    #[test]
    fn a_code_error_stops_the_export() {
        let e = export(&tmp("err"), &job("$: \"A1 [\"")).unwrap_err();
        assert!(e.contains("fix it first"), "{e}");
    }

    #[test]
    fn variable_lengths_are_written_correctly() {
        // 480 ticks = one beat at PPQ 480: 0x83 0x60.
        let f = midi_file(
            &[(24_000, [0x90, 36, 100], 3), (30_000, [0x80, 36, 0], 3)],
            120.0,
            48_000.0,
            48_000,
        );
        let track = &f[f.windows(4).rposition(|w| w == b"MTrk").unwrap()..];
        assert!(
            track.windows(4).any(|w| w == [0x83, 0x60, 0x90, 36]),
            "{track:02x?}"
        );
    }
}
