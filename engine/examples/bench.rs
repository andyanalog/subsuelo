//! Worst-case load test: all 64 voices busy, every effect on, sequencer and patterns playing,
//! audio input arriving and both capture rings recording, MIDI notes and clock going out.
//! Run with `cargo run --release -p subsuelo-engine --example bench`.
//!
//! `-- --check` fails (exit 1) when the engine goes over its budget, for CI: median block
//! under 40% of the time available, 99th percentile under 80%. (The 99.9th and the worst
//! block are printed but not checked: on shared CI machines those are the OS, not us.)

use std::sync::Arc;
use std::time::Instant;

use subsuelo_engine::{
    kit, pattern, Command, Engine, MasterParam, PadMode, PadParam, MAX_VOICES, PADS,
};

fn main() {
    let sr = 48000.0;
    let check = std::env::args().any(|a| a == "--check");
    let (mut engine, mut handle) = Engine::new(sr);
    let kit = kit::starter_kit(sr);
    for p in 0..PADS {
        let s = Arc::new(subsuelo_engine::Sample::mono(
            "k",
            sr,
            kit[p % 16].sample.channel(0).to_vec(),
        ));
        engine.apply(Command::SetSample(p as u8, Some(s)));
        engine.apply(Command::SetMode(p as u8, PadMode::Loop));
        engine.apply(Command::SetPad(p as u8, PadParam::Drive, 0.5));
        engine.apply(Command::SetPad(p as u8, PadParam::DelaySend, 0.4));
        engine.apply(Command::SetPad(p as u8, PadParam::ReverbSend, 0.4));
        // Every pad filtered and EQ'd: the most work a voice can do.
        engine.apply(Command::SetPad(
            p as u8,
            PadParam::Filter,
            if p % 2 == 0 { 0.3 } else { 0.7 },
        ));
        engine.apply(Command::SetPad(p as u8, PadParam::Low, -6.0));
        engine.apply(Command::SetPad(p as u8, PadParam::Mid, 3.0));
        engine.apply(Command::SetPad(p as u8, PadParam::High, 4.0));
        engine.apply(Command::SetPad(
            p as u8,
            PadParam::Pan,
            (p as f32 / 32.0) - 1.0,
        ));
        if p % 16 == 0 {
            engine.apply(Command::SetPad(p as u8, PadParam::Duck, 0.6));
        }
        engine.apply(Command::SetPad(
            p as u8,
            PadParam::Pitch,
            (p % 7) as f32 - 3.0,
        ));
        engine.apply(Command::PadDown(p as u8));
    }
    // A monitored input with the whole vocal chain on.
    engine.apply(Command::SetInputStrip(
        0,
        subsuelo_engine::InputStrip {
            on: true,
            monitor: true,
            drive: 0.2,
            delay: 0.2,
            reverb: 0.3,
            vocal: subsuelo_engine::vocal::VocalParams {
                gate: 0.3,
                comp: 0.6,
                deess: 0.5,
                tone: subsuelo_engine::tone::ToneParams {
                    filter: 0.68,
                    low: -2.0,
                    mid: 1.0,
                    high: 3.0,
                },
            },
            // Every voice effect: hard tune, four harmonies from held keys, the vocoder.
            voice: subsuelo_engine::voicefx::VoiceParams {
                tune: 1.0,
                scale: 1,
                harmony: subsuelo_engine::voicefx::HARMONY_KEYS,
                vocoder: 0.5,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    for note in [48, 55, 60, 64] {
        engine.apply(Command::NoteOn {
            note,
            velocity: 100,
        });
    }
    engine.apply(Command::SetMaster(MasterParam::Filter, 0.3));
    engine.apply(Command::SetMaster(MasterParam::Crush, 0.3));
    assert_eq!(engine.active_voices(), MAX_VOICES);
    // Sequencer running too: hi-hat 16ths on steps, three pattern lines.
    // Every 16th on, two bars long, with varied velocities.
    engine.apply(Command::SetSteps(
        4,
        subsuelo_engine::Steps {
            bits: u32::MAX,
            len: 32,
            vel: std::array::from_fn(|i| (i % 10) as u8 + 1),
        },
    ));
    let program = pattern::compile(
        "$: \"A1*4\"\n$: \"[~ A2]*2\"\n$: \"<A10 A11>*8?\"\n$: synth \"[c2,g2,c3,eb3]*16\"",
    )
    .expect("bench pattern");
    engine.apply(Command::SetProgram(Some(Box::new(program))));
    engine.apply(Command::SetMidiOut {
        notes: true,
        clock: true,
    });
    // Worst case for the synth: every voice held, resonant, with glide and drive.
    engine.apply(Command::SetSynth(subsuelo_engine::synth::SynthParams {
        resonance: 0.8,
        glide: 0.05,
        drive: 0.4,
        delay: 0.3,
        reverb: 0.3,
        ..Default::default()
    }));
    for n in 0..subsuelo_engine::synth::SYNTH_VOICES as u8 {
        engine.apply(Command::NoteOn {
            note: 36 + n * 3,
            velocity: 100,
        });
    }
    engine.apply(Command::Play);

    let block = 128;
    let seconds = 20.0;
    let ch = 2 + subsuelo_engine::STEM_CHANNELS;
    let mut out = vec![0.0f32; block * ch];
    let blocks = (seconds * sr) as usize / block;
    let mut times = Vec::with_capacity(blocks);
    let start = Instant::now();
    for n in 0..blocks {
        // An interface sending stereo input (lands in the input ring), MIDI drained elsewhere.
        for i in 0..block {
            let mut f = [0.0; subsuelo_engine::INPUT_CHANNELS];
            // A sung note: pitch detection and every grain stream at work.
            f[0] = ((n * block + i) as f32 * 0.035).sin() * 0.3;
            let _ = handle.input.push(f);
        }
        while handle.midi.pop().is_ok() {}
        let t = Instant::now();
        engine.process_interleaved(&mut out, ch);
        times.push(t.elapsed().as_secs_f64());
    }
    let total = start.elapsed().as_secs_f64();
    let budget = block as f64 / sr as f64;
    times.sort_by(f64::total_cmp);
    let pct = |q: f64| 100.0 * times[((times.len() - 1) as f64 * q) as usize] / budget;
    println!("{MAX_VOICES} voices + drive + delay + reverb + filter + crush + sequencer + patterns + pad filter/EQ + ducking + monitored input with vocal chain + hard tune + 4 harmonies + vocoder + synth + stems on {ch} outputs + capture rings + MIDI, {block}-frame blocks at {sr} Hz");
    println!(
        "rendered {seconds} s of audio in {:.3} s -> {:.0}x faster than real time",
        total,
        seconds as f64 / total
    );
    println!(
        "callback budget used: average {:.1}%, median {:.1}%, 99th {:.1}%, 99.9th {:.1}%, worst {:.1}%",
        100.0 * total / (blocks as f64 * budget),
        pct(0.5),
        pct(0.99),
        pct(0.999),
        pct(1.0)
    );
    println!("(a worst block far above the 99.9th percentile is the OS pausing the process, not the engine)");
    println!(
        "sample memory: {:.1} MB",
        engine.sample_memory_bytes() as f64 / 1e6
    );
    if check {
        let (median, p99) = (pct(0.5), pct(0.99));
        let ok = median <= MEDIAN_BUDGET && p99 <= P99_BUDGET;
        println!(
            "check: median {median:.1}% (limit {MEDIAN_BUDGET}%), 99th {p99:.1}% (limit {P99_BUDGET}%): {}",
            if ok { "ok" } else { "OVER BUDGET" }
        );
        if !ok {
            std::process::exit(1);
        }
    }
}

/// CI limits, as a share of the time each audio block has.
const MEDIAN_BUDGET: f64 = 40.0;
const P99_BUDGET: f64 = 80.0;
