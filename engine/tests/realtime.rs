//! Proves the audio callback path never touches the allocator.
//! `assert_no_alloc` aborts the test process if `process_interleaved` allocates or frees.

use std::sync::Arc;

use assert_no_alloc::{assert_no_alloc, AllocDisabler};
use subsuelo_engine::{
    kit, pattern, Command, Engine, Garbage, MasterParam, PadMode, PadParam, Sample, Steps,
    SyncPoint,
};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

#[test]
fn audio_callback_does_not_allocate() {
    let (mut engine, mut handle) = Engine::new(48000.0);
    for (i, sound) in kit::starter_kit(48000.0).into_iter().enumerate() {
        engine.apply(Command::SetSample(i as u8, Some(Arc::new(sound.sample))));
    }
    // Prepared outside the real-time section: these allocate, which is allowed here.
    let replacement = Arc::new(Sample::mono("replacement", 48000.0, vec![0.2; 4800]));
    let program_a =
        Box::new(pattern::compile("$: \"A1*4\"\n$: \"[~ A5]*8\"\n$: \"<A10 A11>? A12\"\n$: synth \"[c3,eb3:0.5,g3]*4 <c4 d4:0.3?>*8\"\n$: \"A2:0.5 A2 [A3:0.2 A3]\"").unwrap());
    let program_b = Box::new(pattern::compile("$: \"[A2 A3]*8\"").unwrap());
    let mut out = vec![0.0f32; 512 * 2];

    let commands = [
        Command::SetMaster(MasterParam::Filter, 0.2),
        Command::SetMaster(MasterParam::Crush, 0.4),
        Command::SetMaster(MasterParam::Feedback, 0.6),
        Command::SetPad(3, PadParam::Drive, 0.7),
        Command::SetPad(4, PadParam::DelaySend, 0.5),
        Command::SetPad(5, PadParam::ReverbSend, 0.5),
        Command::SetPad(0, PadParam::Duck, 0.7),
        Command::SetPad(1, PadParam::Low, -9.0),
        Command::SetPad(2, PadParam::Filter, 0.25),
        Command::SetPad(6, PadParam::Reverse, 1.0),
        Command::SetMode(7, PadMode::Loop),
        Command::SetBpm(97.0),
        Command::SetSwing(0.4),
        Command::SetMetronome(true),
        Command::SetMidiOut {
            notes: true,
            clock: true,
        },
        Command::SetSteps(0, Steps::bar(0x1111)),
        // A 32-step pad (two bars) with mixed velocities.
        Command::SetSteps(4, {
            let mut st = Steps {
                bits: 0xF0F0_FFFF,
                len: 32,
                ..Steps::default()
            };
            for (i, v) in st.vel.iter_mut().enumerate() {
                *v = (i % 10) as u8 + 1;
            }
            st
        }),
        Command::SetPad(4, PadParam::Pan, -0.7),
        Command::SetPad(5, PadParam::Pan, 0.4),
        Command::SetProgram(Some(program_a)),
        Command::Play,
    ];
    for c in commands {
        handle.commands.push(c).unwrap();
    }
    handle
        .commands
        .push(Command::SetSample(2, Some(replacement)))
        .unwrap();

    let mut program_b = Some(program_b);
    let mut out16 = vec![0.0f32; 256 * 16];
    // Two live input strips: a monitored mono mic with sends, and REC from the second.
    engine.apply(Command::SetInputStrip(
        0,
        subsuelo_engine::InputStrip {
            on: true,
            left: 0,
            right: 0,
            monitor: true,
            drive: 0.4,
            delay: 0.3,
            reverb: 0.5,
            // The whole vocal chain on.
            vocal: subsuelo_engine::vocal::VocalParams {
                gate: 0.4,
                comp: 0.6,
                deess: 0.5,
                tone: subsuelo_engine::tone::ToneParams {
                    filter: 0.7,
                    low: -3.0,
                    mid: 2.0,
                    high: 4.0,
                },
            },
            // Hard tune, harmonies from the keys played below, and the synth vocoder.
            voice: subsuelo_engine::voicefx::VoiceParams {
                tune: 0.9,
                key: 2,
                scale: 2,
                harmony: subsuelo_engine::voicefx::HARMONY_KEYS,
                harmony_level: 0.8,
                vocoder: 0.4,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    engine.apply(Command::SetInputStrip(
        1,
        subsuelo_engine::InputStrip {
            on: true,
            left: 2,
            right: 3,
            // Interval harmonies and the buzz vocoder.
            voice: subsuelo_engine::voicefx::VoiceParams {
                harmony: subsuelo_engine::voicefx::HARMONY_INTERVALS,
                chord: 4,
                vocoder: 0.7,
                carrier: subsuelo_engine::voicefx::CARRIER_VOICE,
                ..Default::default()
            },
            ..Default::default()
        },
    ));
    engine.apply(Command::SetRecSource(1));
    // The synth with a resonant, gliding, driven sound.
    engine.apply(Command::SetSynth(subsuelo_engine::synth::SynthParams {
        resonance: 0.9,
        glide: 0.05,
        drive: 0.5,
        delay: 0.3,
        ..Default::default()
    }));
    assert_no_alloc(|| {
        for block in 0..400 {
            if block == 200 {
                // New patterns while playing: swapped at the next bar, old one sent to the trash.
                engine.apply(Command::SetProgram(program_b.take()));
            }
            if block == 250 {
                engine.apply(Command::RecordHit(9));
            }
            // Fire every pad repeatedly, more hits than the voice pool holds.
            for p in 0..16u8 {
                if (block + p as usize).is_multiple_of(5) {
                    engine.apply(Command::PadDown(p));
                } else if (block + p as usize).is_multiple_of(7) {
                    // A MIDI hit with a velocity.
                    engine.apply(Command::PadHit {
                        pad: p,
                        velocity: 0.3,
                    });
                }
            }
            // Audio input arriving from an interface, including a burst too big to keep.
            let burst = if block == 120 { 20_000 } else { 128 };
            for i in 0..burst {
                // A sung note (so pitch is found and every voice effect works).
                let x = ((block * 128 + i) as f32 * 0.035).sin() * 0.3;
                let _ = handle.input.push(frame8(x, 0.0));
            }
            // Chords from a keyboard: more notes than voices, releases.
            if block % 7 == 0 {
                for k in 0..5u8 {
                    engine.apply(Command::NoteOn {
                        note: 40 + ((block + k as usize * 3) % 40) as u8,
                        velocity: 100,
                    });
                }
            }
            if block % 11 == 0 {
                engine.apply(Command::NoteOff(40 + (block as u8 % 40)));
            }
            if block % 3 == 0 {
                // Stem outputs on a 16-channel device.
                engine.apply(Command::SetStems(block % 2 == 0));
                engine.process_interleaved(&mut out16, 16);
            } else {
                engine.process_interleaved(&mut out, 2);
            }
        }
        // Following Ableton Link: count-in, tempo change, drift, a jump, then Link stops.
        let mut beat = -0.75;
        for block in 0..200 {
            let wobble = if block % 9 == 0 { -0.003 } else { 0.0 };
            let jump = if block == 150 { 8.0 } else { 0.0 };
            beat += jump;
            engine.follow(SyncPoint {
                bpm: 126.0,
                beat: beat + wobble,
                playing: true,
            });
            engine.process_interleaved(&mut out, 2);
            beat += out.len() as f64 / 2.0 / 48_000.0 * 126.0 / 60.0;
        }
        engine.follow(SyncPoint {
            bpm: 126.0,
            beat,
            playing: false,
        });
        engine.process_interleaved(&mut out, 2);
        engine.apply(Command::Stop);
        engine.process_interleaved(&mut out, 2);
    });

    // What the audio thread let go of came back to this (non-real-time) thread to be freed here.
    let mut garbage = Vec::new();
    while let Ok(g) = handle.trash.pop() {
        garbage.push(g);
    }
    assert!(garbage
        .iter()
        .any(|g| matches!(g, Garbage::Sample(s) if s.name == "Clap")));
    assert!(garbage.iter().any(|g| matches!(g, Garbage::Program(_))));
    assert!(handle.notices.pop().is_ok(), "pattern hits were reported");
    assert!(handle.midi.pop().is_ok(), "MIDI was produced");
}

fn frame8(l: f32, r: f32) -> [f32; subsuelo_engine::INPUT_CHANNELS] {
    let mut f = [0.0; subsuelo_engine::INPUT_CHANNELS];
    f[0] = l;
    f[1] = r;
    f
}
