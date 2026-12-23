# Changelog

## 0.7.0 (December 2026)
**New**
- **Voice range** in a strip's Effects: how low you sing. Tuned and harmony voices come out 33 ms behind your voice with Low (as before), 22 ms with Medium and 16 ms with High. Notes below the range come out untuned.
- Monitored inputs show their whole delay, microphone to ears (hover for input, voice effects and output), with a warning when the output itself is slow, as Bluetooth headphones are.
- A 32-frame buffer, on devices that accept it.

**Fixed**
- The input kept the buffer size it opened with: with a separate microphone and output (a MacBook's own, for example), choosing 64 or 128 only changed the output, and at launch the input always opened at 256. It now follows the output's.
- An octave-down harmony on a low voice left a very faint copy of itself a third of a second later.

## 0.6.0 (December 2026)
**New**
- **Windows**: a Windows 10/11 installer in every release (`Subsuelo-Setup.exe`), built and tested on Windows on every push. The app shows Windows' shortcuts (Ctrl) and settings, and the MIDI panel explains how to reach Ableton with loopMIDI (Windows can't create Subsuelo's own MIDI port). Audio goes through WASAPI; ASIO and signing come later.

## 0.5.0 (December 2026)
**New**
- The synth has its own view (**Synth**, next to Pads / Both / Code) and can open in its own window (**Synth window**), like the pads and the code. While the synth is in front, the laptop keys play it, like most music apps: `A` to `'` are the white keys, `W E T Y U O P` the black ones, `Z` / `X` an octave down / up. The pads don't sound from the keys then, and in the Pads view the synth doesn't. Notes are let go when you switch views or windows.

**Changed**
- **Free** length for REC and RESAMPLE, next to the bar counts: records until you press the pad again (up to 2 minutes). While the transport plays it starts on the next downbeat and ends on the bar line after you press, so it still loops cleanly. The bar counts work as before (that many bars, then it stops), and the message when you start now says which one it is.
- REC now also makes up for the voice effects' delay when the strip is tuned (before, only the round trip).

## 0.4.0 (December 2026)
**New**
- Voice effects on every input strip (**Effects**, next to **Voice**):
  - **Tune**: snaps your voice to the notes of a key and scale (chromatic, major, minor, pentatonics, dorian). Low settings glide gently; all the way up is the hard, robotic sound.
  - **Harmony**: extra voices made from your own voice, so they keep its character. **Notes you play** sings whatever the synth is playing: a MIDI keyboard, the on-screen keys or `synth` lines in your code (turn the synth's Level down to hear only your voice). **Intervals** adds a third, fifth, octaves or a choir that follow you, fitted to the key.
  - **Vocoder**: your voice makes the synth talk (it works with the synth's Level down), or a buzz at your own pitch for a robot voice with no keys needed.
  - Presets: A Million Voices (tuned, with harmonies from the notes you play), Hard tune, Choir, Robot.
  - Tuned and harmony voices come out about 30 ms after your voice; REC makes up for it on a tuned voice.
- **Out** knob on every input strip: how much of it reaches the master (and the delay/reverb sends), up to +6 dB. The meter, the input stem and REC stay as they were.
- Recordings up to 2 minutes: REC while stopped runs until you stop it or 120 s, and REC/RESAMPLE while playing can take 16 or 32 bars (up to 120 s at the tempo). SKIP BACK still reaches back 30 s.

**Changed**
- Lower monitoring latency for inputs: the input now opens with the same small buffer as the output, and input that piles up (when an input opens, after a hiccup, or from two devices' clocks drifting apart) is trimmed back to about one block instead of staying in the way (it could reach a third of a second).

**Fixed**
- The Mac's microphone (and any audio input) recorded silence in the downloaded app: macOS never asked for microphone access because the app was missing the permission it needs to ask. Now the first time you turn on an input or press REC, macOS asks.
- An input whose sample rate differs from the output's (often the built-in microphone at 48 kHz with headphones at 44.1 kHz) is now converted on the way in, instead of refusing to open.
- An input strip saved as a stereo pair now falls back to the first channel on a mono input like the built-in microphone.
- The Inputs panel says so when an input opens but no sound comes in, and where to allow the microphone.

## 0.3.0 (December 2026)
**New**
- 32 steps: each pad can have 16 steps (one bar, repeating) or 32 (two bars). The sequencer's 16 | 32 switch shows both bars; going to 32 copies bar 1 into bar 2. In code, a 32-character `.steps("…")` is two bars.
- Velocity per step: lit steps show how hard they hit; turn on **Velocity** and drag up and down on the steps (↑/↓ keys too). In code, `x` is a full hit and `1`–`9` a softer one (10–90%): `A1.steps("x...5...x..3x...")`.
- MIDI velocity: hitting a pad harder on a MIDI controller plays it louder (and the MIDI out note carries it).
- Velocity in patterns: `$: "A1 A1:0.4 [A2 A2:0.6]"`, and for synth notes `$: synth "c3:0.5 e3"`.
- Pan per pad: the **Pan** knob (`A1.pan(-0.5)` in code), smooth from left to right and exactly as loud as before at the centre; MIDI-learnable, saved, in stems and export.

**Changed**
- In `.steps("…")`, a `1` now means a soft hit (10%) instead of a full one; `x` is the full hit as before. Projects saved by Subsuelo only ever used `x` and `.`, so they play the same.

**Fixed**
- Opening a saved project and then changing pads could leave a second copy of the `// session` lines in the code view, so the code and the pads drifted apart. The code view now always keeps exactly one session block at the top: session lines found anywhere else are folded into it (your comments, commented-out lines and patterns stay as written). A `//session` header written without the space counts too.
- The Ableton Link timing test no longer fails on busy machines.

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
