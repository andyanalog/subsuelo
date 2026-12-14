//! Audio files in and out: decode what the user drops on a pad, draw its waveform, and write
//! project samples. Runs on control threads only, never on the audio thread.

use std::fs::File;
use std::path::Path;

use subsuelo_engine::sample::Sample;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Longest sample kept (longer files are cut here): 5 minutes, about 115 MB as stereo floats.
pub const MAX_SECONDS: f32 = 300.0;

/// Name shown on the pad: the file name without extension, shortened.
pub fn display_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "sample".into());
    let mut name: String = stem.chars().take(24).collect();
    if stem.chars().count() > 24 {
        name.push('…');
    }
    name
}

/// Decode an audio file to a sample at its own sample rate (the engine plays any rate in tune).
/// Mono stays mono; more than two channels keep the first two. Returns the sample and whether
/// it was cut at [`MAX_SECONDS`].
pub fn decode(path: &Path) -> Result<(Sample, bool), String> {
    let file = File::open(path).map_err(|e| format!("can't open {}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| {
            format!(
                "{} isn't an audio file Subsuelo can read",
                display_name(path)
            )
        })?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no audio in this file")?;
    let track_id = track.id;
    let rate = track
        .codec_params
        .sample_rate
        .ok_or("the file doesn't say its sample rate")?;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("can't decode this file: {e}"))?;

    let max_frames = (MAX_SECONDS * rate as f32) as usize;
    let mut chans: Vec<Vec<f32>> = Vec::new();
    let mut buf: Option<SampleBuffer<f32>> = None;
    let mut cut = false;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(format!("reading the file failed: {e}")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => continue, // skip a damaged packet
            Err(e) => return Err(format!("decoding failed: {e}")),
        };
        let spec = *decoded.spec();
        let n_in = spec.channels.count().max(1);
        let b = buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        if b.capacity() < decoded.capacity() * n_in {
            *b = SampleBuffer::new(decoded.capacity() as u64, spec);
        }
        b.copy_interleaved_ref(decoded);
        if chans.is_empty() {
            chans = vec![Vec::new(); n_in.min(2)];
        }
        for frame in b.samples().chunks(n_in) {
            if chans[0].len() >= max_frames {
                cut = true;
                break;
            }
            for (c, ch) in chans.iter_mut().enumerate() {
                ch.push(frame[c.min(frame.len() - 1)]);
            }
        }
        if cut {
            break;
        }
    }
    if chans.is_empty() || chans[0].is_empty() {
        return Err("the file has no audio in it".into());
    }
    let name = display_name(path);
    let sample = if chans.len() == 1 {
        Sample::mono(name, rate as f32, chans.remove(0))
    } else {
        let r = chans.remove(1);
        Sample::stereo(name, rate as f32, chans.remove(0), r)
    };
    Ok((sample, cut))
}

/// Peak level (0..1) per column, across channels, for drawing the waveform.
pub fn peaks(sample: &Sample, columns: usize) -> Vec<f32> {
    let len = sample.len();
    let columns = columns.clamp(1, 4096);
    if len == 0 {
        return vec![0.0; columns];
    }
    (0..columns)
        .map(|i| {
            let a = i * len / columns;
            let b = ((i + 1) * len / columns).max(a + 1).min(len);
            // Long samples: look at up to ~256 points per column, which is plenty for a picture.
            let step = ((b - a) / 256).max(1);
            let mut m = 0f32;
            for c in 0..sample.channel_count() {
                let ch = sample.channel(c);
                for x in ch[a..b].iter().step_by(step) {
                    m = m.max(x.abs());
                }
            }
            m.min(1.0)
        })
        .collect()
}

/// Write a sample as a 32-bit float WAV (lossless, any sample rate).
pub fn write_wav(path: &Path, sample: &Sample) -> Result<(), String> {
    let channels = sample.channel_count().clamp(1, 2) as u16;
    let spec = hound::WavSpec {
        channels,
        sample_rate: sample.sample_rate as u32,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)
        .map_err(|e| format!("can't write {}: {e}", path.display()))?;
    for i in 0..sample.len() {
        for c in 0..channels as usize {
            w.write_sample(sample.channel(c)[i])
                .map_err(|e| e.to_string())?;
        }
    }
    w.finalize().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("subsuelo-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn wav_round_trips_at_its_own_rate() {
        let left: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
        let right: Vec<f32> = left.iter().map(|x| -x).collect();
        let s = Sample::stereo("t", 44_100.0, left.clone(), right);
        let p = tmp("My Break Loop 174.wav");
        write_wav(&p, &s).unwrap();
        let (back, cut) = decode(&p).unwrap();
        assert!(!cut);
        assert_eq!(back.name, "My Break Loop 174");
        assert_eq!(back.sample_rate, 44_100.0);
        assert_eq!(back.channel_count(), 2);
        assert_eq!(back.len(), 44_100);
        assert!((back.channel(0)[1234] - left[1234]).abs() < 1e-6);
        assert!((back.channel(1)[1234] + left[1234]).abs() < 1e-6);
    }

    #[test]
    fn sixteen_bit_mono_decodes() {
        let p = tmp("mono16.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 22_050,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&p, spec).unwrap();
        for i in 0..1000 {
            w.write_sample(if i == 500 { 16_384i16 } else { 0 })
                .unwrap();
        }
        w.finalize().unwrap();
        let (s, _) = decode(&p).unwrap();
        assert_eq!(s.channel_count(), 1);
        assert_eq!(s.sample_rate, 22_050.0);
        assert!((s.channel(0)[500] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn not_audio_is_a_clear_error() {
        let p = tmp("notes.txt");
        std::fs::write(&p, "hello").unwrap();
        let e = decode(&p).unwrap_err();
        assert!(e.contains("isn't an audio file"), "{e}");
    }

    #[test]
    fn peaks_find_the_loud_part() {
        let mut data = vec![0.0f32; 1000];
        data[750] = -0.8;
        let s = Sample::mono("p", 48_000.0, data);
        let p = peaks(&s, 4);
        assert_eq!(p, vec![0.0, 0.0, 0.0, 0.8]);
    }

    #[test]
    fn long_names_are_shortened() {
        assert_eq!(
            display_name(Path::new("/x/a very long sample name for a pad.aiff")),
            "a very long sample name …"
        );
    }

    /// Real files in other formats, when `SUBSUELO_DECODE_DIR` points at some
    /// (each should be a ~2 s stereo 440 Hz tone): `cargo test -- --ignored decode_formats`.
    #[test]
    #[ignore]
    fn decode_formats() {
        let dir = std::env::var("SUBSUELO_DECODE_DIR").expect("set SUBSUELO_DECODE_DIR");
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            let (s, _) = decode(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let secs = s.duration();
            let peak = s.peak();
            eprintln!(
                "{:<16} {} ch {:>6} Hz {:.2} s peak {:.2}",
                p.file_name().unwrap().to_string_lossy(),
                s.channel_count(),
                s.sample_rate,
                secs,
                peak
            );
            assert!((1.9..2.2).contains(&secs), "{}: {secs} s", p.display());
            assert!(peak > 0.05, "{}: silent", p.display());
        }
    }
}
