// Thin bridge to the Rust engine. Every call goes through Tauri's IPC to a #[tauri::command].
import { invoke } from '@tauri-apps/api/core';
import { emit, listen } from '@tauri-apps/api/event';

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

const call = (cmd, args) => (inTauri ? invoke(cmd, args) : Promise.resolve(null));

export const session = () => call('session');
export const padDown = (pad, record = false) => call('pad_down', { pad, record });
export const padUp = (pad) => call('pad_up', { pad });
export const setPad = (pad, param, value) => call('set_pad', { pad, param, value });
export const setMode = (pad, mode) => call('set_mode', { pad, mode });
export const setMaster = (param, value) => call('set_master', { param, value });
export const setBpm = (bpm) => call('set_bpm', { bpm });
export const setSwing = (swing) => call('set_swing', { swing });
export const setMetronome = (on) => call('set_metronome', { on });
export const play = () => call('play');
export const stop = () => call('stop');
export const setSteps = (pad, steps, len, vel) => call('set_steps', { pad, steps, len: len ?? null, vel: vel ?? null });
/** Compiles on the Rust side. Resolves to { lines, bars } or rejects with "Line N: ...". */
export const runCode = (code) => call('run_code', { code });
export const hush = () => call('hush');
/** The session block for the current state, or null if `code` already describes it. */
export const sessionCode = (code) => call('session_code', { code });
export const stopAll = () => call('stop_all');

// MIDI. Targets look like {kind:'pad',pad,param} | {kind:'master',param} | {kind:'swing'} | {kind:'bpm'}.
export const midiPorts = () => call('midi_ports');
export const midiSettings = () => call('midi_settings');
export const setMidiSettings = (settings) => call('set_midi_settings', { settings });
export const midiLearn = (target) => call('midi_learn', { target });
export const setMidiMappings = (mappings) => call('set_midi_mappings', { mappings });

// Samples. loadSample → { pad: PadInfo, note }.
export const loadSample = (pad, path) => call('load_sample', { pad, path });
export const clearPad = (pad) => call('clear_pad', { pad });
/** Peak (0..1) per column of a pad's sample; [] when empty. */
export const waveform = (pad, columns) => call('waveform', { pad, columns });

// Projects (a .subsuelo folder). Each resolves to { path, name, code }.
export const openProject = (path) => call('open_project', { path });
export const saveProject = (path, code) => call('save_project', { path, code });
export const newProject = () => call('new_project');

// Audio output. audioDevices() → [{ name, is_default, usable, buffer_min, buffer_max }].
export const audioDevices = () => call('audio_devices');
/** device: name or null (system default); buffer: frames or null (driver default). → AudioInfo */
export const setAudio = (device, buffer) => call('set_audio', { device, buffer });

// Ableton Link. linkInfo() → { available, enabled, peers, start_stop }.
export const linkInfo = () => call('link_info');
export const setLink = (enabled) => call('set_link', { enabled });
export const setLinkStartStop = (on) => call('set_link_start_stop', { on });

function on(event, cb) {
  if (!inTauri) return () => {};
  let unlisten = () => {};
  let done = false;
  listen(event, (e) => cb(e.payload)).then((u) => (done ? u() : (unlisten = u)));
  return () => {
    done = true;
    unlisten();
  };
}

/** ~60 times a second: { active:[lo,hi], peak, voices, load, xruns, playing, position, latency_ms, bpm, link }. */
export const onStatus = (cb) => on('engine:status', cb);
/** Pattern tokens that just played: array of keys, (line << 16) | column. */
export const onHits = (cb) => on('engine:hits', cb);
/** The kit changed (from any source): refresh what you show. Payload: version number. */
export const onSessionChanged = (cb) => on('session:changed', cb);
/** Code changed the kit (possibly in another window): reload pads, master and tempo. */
export const onSessionReload = (cb) => on('session:reload', cb);
/** Code text from the window that has the editor (so docking it back keeps the latest). */
export const onCodeText = (cb) => on('code:text', cb);
export const sendCodeText = (text) => (inTauri ? emit('code:text', text) : Promise.resolve());
/** Look settings shared by all windows (theme). */
export const sendUi = (ui) => (inTauri ? emit('ui', ui) : Promise.resolve());
export const onUi = (cb) => on('ui', cb);
/** Steps written by step recording: { pad, steps }. */
export const onSteps = (cb) => on('engine:steps', cb);

/** Is pad `i` (0..63) sounding, given the status mask pair? */
export const isActive = (active, i) => (i < 32 ? (active[0] >>> i) & 1 : (active[1] >>> (i - 32)) & 1) === 1;

/** A CC moved a mapped control: { target, value } (value in the control's own units). */
export const onMidiCc = (cb) => on('midi:cc', cb);
/** MIDI learn finished: { channel, cc, target }. */
export const onMidiLearned = (cb) => on('midi:learned', cb);
/** Tempo followed from incoming MIDI clock (BPM). */
export const onMidiTempo = (cb) => on('midi:tempo', cb);
/** Something arrived on a MIDI input (rate-limited). */
export const onMidiActivity = (cb) => on('midi:activity', cb);
export const onMidiError = (cb) => on('midi:error', cb);

export const sameTarget = (a, b) => !!a && !!b && a.kind === b.kind && a.pad === b.pad && a.param === b.param;

// Capture: REC (input), RESAMPLE (master), SKIP BACK (what just played).
export const captureStart = (kind, pad, bars) => call('capture_start', { kind, pad, bars });
export const captureStop = () => call('capture_stop');
export const captureCancel = () => call('capture_cancel');
/** { pad, kind, phase: 'waiting'|'recording'|'done'|'failed'|'idle', message } */
export const onCapture = (cb) => on('capture:state', cb);
export const inputDevices = () => call('input_devices');
export const setInput = (device) => call('set_input', { device });

// Undo / redo for the kit (pads, samples, master, tempo). The code editor has its own.
export const undo = () => call('undo');
export const redo = () => call('redo');
export const cropPad = (pad) => call('crop_pad', { pad });
/** Stem outputs on/off → { on, routes: [{ name, channels }], missing: [names] } */
export const setStems = (on) => call('set_stems', { on });
/** Render bars of the set into folder → { folder, files, seconds } */
export const exportSession = (folder, bars, code, stems, midi, samples) => call('export_session', { folder, bars, code, stems, midi, samples });
/** Configure input strip 0–3 → the open input ({ device, channels }) or null. */
export const setInputStrip = (strip, config, open = true) => call('set_input_strip', { strip, config, open });
export const setRecSource = (strip) => call('set_rec_source', { strip });
// Synth: whole sound (presets), one setting, notes (velocity 0 releases).
export const setSynth = (config) => call('set_synth', { config });
export const setSynthParam = (param, value) => call('set_synth_param', { param, value });
export const synthNote = (note, velocity) => call('synth_note', { note, velocity });
// Code view background visuals: spectrum + waveform of the master, sent while on.
export const setVisuals = (on) => call('set_visuals', { on });
export const onScope = (cb) => on('engine:scope', cb);
