//! Run a mono f32 file (48 kHz, raw little-endian) through the voice effects, for listening.
//! `cargo run --release --example voicefx_demo -- in.f32 out_prefix`
use subsuelo_engine::voicefx::*;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).expect("read input");
    let x: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let presets: [(&str, VoiceParams, &[u8]); 4] = [
        (
            "hardtune",
            VoiceParams {
                tune: 1.0,
                key: 2,
                scale: 1,
                ..Default::default()
            },
            &[],
        ),
        (
            "boniver",
            VoiceParams {
                tune: 0.85,
                key: 2,
                scale: 1,
                harmony: HARMONY_KEYS,
                harmony_level: 0.8,
                ..Default::default()
            },
            &[50, 57, 62, 66], // D major chord: D3 A3 D4 F#4
        ),
        (
            "choir",
            VoiceParams {
                tune: 0.6,
                key: 2,
                scale: 1,
                harmony: HARMONY_INTERVALS,
                chord: 4,
                harmony_level: 0.6,
                ..Default::default()
            },
            &[],
        ),
        (
            "robot",
            VoiceParams {
                vocoder: 1.0,
                carrier: CARRIER_VOICE,
                ..Default::default()
            },
            &[],
        ),
    ];
    for (name, p, keys) in presets {
        let mut fx = VoiceFx::new(48_000.0);
        fx.configure(&p);
        fx.set_keys(keys);
        let mut out = Vec::with_capacity(x.len() * 8);
        for &s in &x {
            let (l, r) = fx.process(s, s, 0.0);
            out.extend_from_slice(&l.to_le_bytes());
            out.extend_from_slice(&r.to_le_bytes());
        }
        std::fs::write(format!("{}_{name}.f32", args[2]), out).expect("write");
    }
}
