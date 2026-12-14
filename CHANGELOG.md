# Changelog

## 0.2.0 (December 2026)
Connects Subsuelo to the rest of a setup and gives it its own sounds.

**Connect**
- Stem outputs: each bank, the delay and reverb returns, the synth and the live input on their own outputs (1–2 master, 3–10 banks A–D, 11–14 returns, 15–16 synth, 17–18 input)
- Offline export: N bars as stem WAVs, a .mid of every hit, the trimmed pad samples
- Live inputs: up to 4 strips (mono or stereo) with gain, monitoring, drive, delay/reverb sends; REC from any strip
- OVERDUB: record one pass from your input onto a playing loop pad

**Sound**
- Synth: 16 voices, two oscillators, sub, noise, resonant filter with its own envelope, glide, drive, presets; play it from MIDI channel 5, the on-screen keyboard, or code (`$: synth "c3 e3 [c4,eb4]"`)
- Filter and 3-band EQ on every pad (`A1.filter(0.3).low(-6).high(3)`)
- Sidechain ducking per pad (`A1.duck(0.6)`)
- Vocal chain on each input strip: gate, filter/EQ, compressor, de-esser, with a preset and a reduction meter
- Spectrum and waveform behind the code view (Visuals button)

**Changed**
- File actions (New, Open, recent projects, Save, Save as, Export), the Synth and Inputs panels, colors, Settings and Help moved into the ☰ menu, for a quieter header
- The input stem moved from outputs 15–16 to 17–18 (the synth takes 15–16, so everything but the input fits BlackHole 16ch)
- Bipolar knobs (EQ, filters, pitch) light from their centre; filter knobs show the cutoff

## 0.1.0 (December 2026)
First desktop alpha (Step 1): Rust engine with 64 voices and master effects, 16-step sequencer and pattern language, MIDI in/out and clock, Ableton Link, CodeMirror code view synced with the pads, six themes, detachable windows, samples and projects, REC / RESAMPLE / SKIP BACK, undo/redo, performance view, `.app` / `.dmg` build.
