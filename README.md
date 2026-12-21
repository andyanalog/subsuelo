# Subsuelo

A pad sampler and live-coding instrument for macOS and Windows, built to play next to other instruments, synths and DAWs.
Native Rust audio engine, Svelte interface in a Tauri window. Open source (GPL-3.0-or-later).

## Download
**[⬇ Download Subsuelo for Mac](https://github.com/andyanalog/subsuelo/releases/latest/download/Subsuelo.dmg)**: one app for Apple Silicon and Intel Macs, macOS 11 or later. Always the newest version; older ones are on the [Releases](https://github.com/andyanalog/subsuelo/releases) page.

1. Open `Subsuelo.dmg` and drag **Subsuelo** onto **Applications**.
2. Open Subsuelo. The first time, macOS stops it, because the app isn't signed with an Apple Developer ID yet. Go to **System Settings → Privacy & Security**, scroll down to the message about Subsuelo and click **Open Anyway**, then **Open**. You only do this once per version.
3. Press **Play**, hit the pads (keys `1–4`, `Q–R`, `A–F`, `Z–V`), and open the **Code** view to start live coding. The first time you record, macOS asks for microphone access.

**[⬇ Download Subsuelo for Windows](https://github.com/andyanalog/subsuelo/releases/latest/download/Subsuelo-Setup.exe)** (new, from 0.6): Windows 10 or 11, 64-bit.

1. Run `Subsuelo-Setup.exe`. The installer isn't signed yet, so Windows may say "Windows protected your PC": click **More info**, then **Run anyway**.
2. If recording stays silent, allow the microphone in **Settings → Privacy & security → Microphone** ("Let desktop apps access your microphone").
3. MIDI to Ableton: Windows can't create Subsuelo's own MIDI port, so make one with the free [loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html) and choose it in Subsuelo's MIDI panel. Audio uses Windows' standard driver (WASAPI), with a bit more delay than on a Mac; ASIO support may come later.

Projects, Export, the Inputs panel, Settings, colors and Help are in the **☰** menu at the top right.

## What it does (0.6)
- **Pads**: 4 banks × 16 pads of samples (drop audio files, or record them). One shot, gate or loop, reverse, pitch, trim and crop. Per pad: level, pan, drive, delay and reverb sends, a filter, a 3-band EQ and sidechain ducking.
- **Sequencing**: a step sequencer on every pad, 16 steps (one bar) or 32 (two bars), with a velocity per step, plus code patterns (below) that switch on the bar line. Swing, metronome, step recording. MIDI controllers play pads with velocity.
- **Synth**: 16-voice synth with presets, in its own view or window; play it with the laptop keys, a MIDI keyboard (channel 5), the on-screen keyboard or code.
- **Live input**: up to 4 input strips (an interface or the Mac's microphone) with monitoring, an output level, sends, a vocal chain (gate, filter/EQ, compressor, de-esser) and voice effects: hard tune to a key, a harmonizer that sings the synth notes you play or code (or fixed intervals), and a vocoder. REC, RESAMPLE, SKIP BACK and OVERDUB capture into pads, bar-exact while playing (1 to 32 bars, or Free: until you press the pad again, up to 2 minutes).
- **Master**: DJ filter, bit crush, tempo-synced delay, reverb, volume.
- **With other gear**: MIDI in/out (every hit is a note, Drum Rack layout), MIDI clock in/out, Ableton Link, MIDI learn on every knob, stem outputs, offline export (stems, .mid, samples).
- **Code view**: a `// session` block that mirrors the pads both ways, tokens that light up as they play, a spectrum behind the code, detachable Code and Pads windows, six themes.
- **Projects**: `.subsuelo` folders with autosave, undo/redo, recent projects.

Changes per version: [`CHANGELOG.md`](CHANGELOG.md).

## Code in one minute
```
// session                                  ← mirrors the pads; edit it and run
bpm(124)
A1.steps("x...x...x...x...").duck(0.6)      ← kick on the beat, ducks the rest
A5.steps("x.3.x.3.x.3.x.3.x.3.x.3.x.3.x5x5").pan(-0.4)  ← 32 steps = two bars; 1–9 = softer hits
A9.filter(0.3).low(-6).high(3)              ← filter and EQ on a pad

$: "~ A2 ~ A2"                              ← each $: line loops one bar
$: "[~ A5]*4"                               ← [ ] groups, *n repeats, ~ rests
$: "<A10 A11> A12?"                         ← < > alternates per bar, ? = 50% chance
$: "A7 A7:0.3 A7 A7:0.5"                    ← :0.3 = velocity (how hard it hits)
$: synth "<[c3,eb3,g3] [ab2,c3,eb3]> ~ ~ ~" ← synth notes (c4 = middle C), chords with ,
_$: "A1*8"                                  ← _ mutes a line
```
`Cmd+Enter` runs (new code starts on the next bar), `Cmd+.` hushes the patterns.

## With Ableton
- **Tempo**: press **Link** in Subsuelo and turn Link on in Live (Start Stop Sync shares play/stop). Or use MIDI clock either way.
- **Notes**: Subsuelo's virtual MIDI port sends every hit (banks A–D on channels 1–4, notes 36–51 like a Drum Rack). Record them on MIDI tracks.
- **Audio as separate tracks**: ☰ → **Settings** → Output **Stems** with BlackHole 16ch (or a multi-output interface) as the output, and BlackHole as Live's input. Outputs: 1–2 master, 3–10 banks A–D, 11–14 delay/reverb returns, 15–16 synth, 17–18 input (needs 18+ channels).
- **Or offline**: ☰ → **Export…** renders N bars to stem WAVs, a .mid and the samples, faster than real time.

## Known limitations
- Not signed yet: the Mac app is signed ad hoc and the Windows installer not at all, so both warn once until they're properly signed.
- Windows: no ASIO yet (WASAPI only), no built-in MIDI port (use loopMIDI), and live stems to Ableton need a multichannel device (Export works the same everywhere). Tested by the build machines; less tested by hand than the Mac version.
- Synth notes from code aren't sent on MIDI out or written to the exported .mid (pad hits and MIDI-played synth notes are fine).
- The input stem (17–18) doesn't fit 16-channel outputs such as BlackHole 16ch; record the input straight from your interface in Live.
- OVERDUB records one pass per press.
- Synth settings live in the Synth panel and the project, not in the `// session` code.

## Build from source
Requirements on the Mac: Xcode command line tools (`xcode-select --install`), Rust (`rustup`), Node 22.

```sh
npm install
npm run app          # starts the UI dev server and the desktop app with the engine
```
The first run compiles Tauri and takes a few minutes; later runs start in seconds.

With Ableton Link (needs CMake once: `brew install cmake`):
```sh
npm run app:link
```
Then press **Link** in the transport bar. In Live, turn Link on (and Start Stop Sync, to share play/stop) in Preferences → Link, Tempo & MIDI.

### Build the app (.app and .dmg)
```sh
npm run dist:link    # with Ableton Link (or `npm run dist` without it)
```
The app is at `target/release/bundle/macos/Subsuelo.app` and the disk image at `target/release/bundle/dmg/`. It's signed ad hoc (fine for your own Mac; sharing it with others needs an Apple Developer ID and notarization). Building the .dmg may ask to let Terminal control Finder: that's the step that lays out the disk image window. The built app asks for microphone access itself the first time you press REC.


Other commands:
```sh
npm run test:engine  # engine unit tests + the "audio callback never allocates" test
npm run bench        # worst-case load: 64 voices with every effect, filter/EQ, pan, synth and a vocal chain
```

### Releasing a version
Bump `version` in `package.json`, `src-tauri/tauri.conf.json` and `Cargo.toml`, add a `## x.y.z` section to `CHANGELOG.md`, commit, then push a tag:
```sh
git tag vx.y.z && git push origin vx.y.z
```
GitHub Actions builds the universal `.dmg` and publishes it on the Releases page (the release notes come from that CHANGELOG section); the Download link above then serves it. Every push also runs the checks (formatting, lint, tests, the stress test).

## Keys
In the Pads view `1–4`, `Q–R`, `A–F`, `Z–V` play the 16 pads of the current bank; in the Synth view (or window) `A`–`'` and `W E T Y U O P` play the synth and `Z` / `X` change octave · `Shift` + key mutes · `Shift`+click a step fills or clears them all · `↑`/`↓` on a lit step changes its velocity · `Space` play/stop · `Cmd+Enter` runs the code · `Cmd+.` hushes patterns · `Cmd+Z` / `Shift+Cmd+Z` undo/redo (outside the editor) · `Cmd+S` / `Cmd+O` / `Cmd+N` save/open/new project · `Esc` stops sounds, disarms or cancels a capture (or leaves the editor) · `?` help.

## Recording
REC records from your audio input, RESAMPLE from the master output, SKIP BACK grabs what just played, OVERDUB records one pass from your input over a playing loop pad. Arm one, then press a pad. While playing, REC and RESAMPLE start on the next downbeat and record 1, 2, 4 or 8 bars as a loop; when stopped they record until you press the pad again. The first REC asks for microphone access: when running with `npm run app`, macOS asks on behalf of your terminal app (allow it in System Settings → Privacy & Security → Microphone). The built app asks for itself.

## Architecture
```
engine/      Rust crate. Real-time audio: voices, sampler, synth, effects, filters/EQ, vocal chain, patterns. No UI code.
src-tauri/   Desktop shell: opens the audio device (cpal/CoreAudio), runs the engine, exposes commands to the UI.
src/         Svelte 5 interface.
```
- **Audio thread** only does DSP. Voices, buses and effect buffers are allocated up front; a test (`engine/tests/realtime.rs`) aborts if the audio callback ever allocates or frees memory.
- **UI → engine**: commands through a lock-free queue (`rtrb`).
- **Engine → UI**: atomics (active pads, peak, voices, CPU load, dropouts) sent to the window about 60 times a second.
- **Samples** are shared read-only with the audio thread; replaced samples are returned on a "trash" queue and freed on a normal thread.

## Not planned (for now)
Ideas that came up and are deliberately left out until playing with Subsuelo shows they're missing: synth notes from code on MIDI out, knob moves as MIDI CC, an Ableton Live Set (.als) export, continuous overdub, time-stretch and BPM detection, DJ decks, controller templates with pad lights, Windows and Linux builds, automatic updates.

## License
GPL-3.0-or-later. See [LICENSE](LICENSE). Ableton Link (via rusty_link) is GPLv2+, which this license is compatible with.
