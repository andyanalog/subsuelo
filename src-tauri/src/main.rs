#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod capture;
mod clock;
mod export;
mod link;
mod midi;
mod projects;
mod samples;
mod scope;
mod synth_cfg;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use link::{Link, LinkInfo};
use midi::{ControlValue, Mapping, Midi, MidiPorts, MidiSettings, Target};
use serde::{Deserialize, Serialize};
use subsuelo_engine::sample::Sample;
use subsuelo_engine::session::{self, MasterState, PadState, Session as KitState};
use subsuelo_engine::CaptureRing;
use subsuelo_engine::{
    kit, pattern, Command, Engine, Garbage, MasterParam, Notice, PadMode, PadParam, Steps, PADS,
};
use tauri::{Emitter, Manager, State};

fn half() -> f32 {
    0.5
}

fn sixteen() -> u8 {
    16
}

impl PadInfo {
    /// The step pattern in the engine's form.
    fn step_pattern(&self) -> Steps {
        let mut vel = [Steps::FULL; subsuelo_engine::MAX_STEPS];
        for (v, &x) in vel.iter_mut().zip(&self.step_vel) {
            *v = x;
        }
        Steps {
            bits: self.steps,
            len: self.step_len,
            vel,
        }
        .normalized()
    }

    fn set_step_pattern(&mut self, st: Steps) {
        let st = st.normalized();
        self.steps = st.bits;
        self.step_len = st.len;
        self.step_vel = if st.vel.iter().all(|&v| v == Steps::FULL) {
            Vec::new()
        } else {
            st.vel.to_vec()
        };
    }
}

/// What the UI needs to draw a pad.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PadInfo {
    pub id: String,
    pub name: String,
    pub category: String,
    pub mode: String,
    pub level: f32,
    pub pitch: f32,
    pub drive: f32,
    pub delay: f32,
    pub reverb: f32,
    /// DJ filter 0..1 (0.5 = off) and EQ in dB; projects from before them load flat.
    #[serde(default = "half")]
    pub filter: f32,
    #[serde(default)]
    pub low: f32,
    #[serde(default)]
    pub mid: f32,
    #[serde(default)]
    pub high: f32,
    /// Sidechain amount (0 = off).
    #[serde(default)]
    pub duck: f32,
    pub muted: bool,
    pub reverse: bool,
    /// Steps as bits (bit 0 = step 1), 16 (one bar) or 32 (two bars) of them.
    pub steps: u32,
    /// 16 or 32 (projects from before 32 steps: 16).
    #[serde(default = "sixteen")]
    pub step_len: u8,
    /// Velocity level per step, 1..=10; empty = all full (and in older projects).
    #[serde(default)]
    pub step_vel: Vec<u8>,
    /// Stereo position, -1..1 (older projects: centre).
    #[serde(default)]
    pub pan: f32,
    /// Trim points, 0..1 of the sample.
    pub start: f32,
    pub end: f32,
    /// Sample length in seconds (0 when empty).
    pub seconds: f32,
}

#[derive(Debug, Clone, Serialize)]
struct SessionInfo {
    audio: audio::AudioInfo,
    pads: Vec<PadInfo>,
    sample_memory_mb: f32,
    /// Sample memory per bank A–D, in MB.
    bank_mb: [f32; 4],
    synth: synth_cfg::SynthConfig,
    bpm: f32,
    swing: f32,
    metronome: bool,
    master: MasterInfo,
    /// Goes up on every change; windows refresh when they see a new value.
    version: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MasterInfo {
    pub filter: f32,
    pub crush: f32,
    pub delay: f32,
    pub reverb: f32,
    pub feedback: f32,
    pub volume: f32,
}

/// Sent to the UI about 60 times a second.
#[derive(Debug, Clone, Serialize)]
struct StatusPayload {
    /// Pads 0..32 and 32..64 as bit masks (JSON numbers can't hold all 64 bits).
    active: [u32; 2],
    peak: f32,
    voices: u32,
    load: f32,
    xruns: u32,
    playing: bool,
    /// Bars since play started (2.5 = halfway through bar 3).
    position: f32,
    /// Output latency reported by the audio driver.
    latency_ms: f32,
    /// From the microphone to the engine: the input driver's latency plus the wait in our queue
    /// (0 until an input has opened).
    input_ms: f32,
    /// What each input strip's voice effects add (a tuned voice comes out later).
    fx_ms: [f32; 4],
    /// Tempo the engine is running at (set from the UI, MIDI clock or Link).
    bpm: f32,
    /// Heaviest audio block since the last status (0..1+ of the time available).
    load_max: f32,
    /// Loudest sample per input strip since the last status.
    input_peaks: [f32; 4],
    /// Gain reduction of each strip's vocal chain (dB).
    input_reduction: [f32; 4],
    link: LinkInfo,
}

/// Result of compiling the code panel.
#[derive(Debug, Clone, Serialize)]
struct RunResult {
    lines: usize,
    bars: usize,
    /// The code had a session block and it changed something: reload the session.
    session_changed: bool,
}

#[derive(Debug, Clone, Serialize)]
struct StepsPayload {
    pad: u8,
    steps: u32,
    step_len: u8,
    step_vel: Vec<u8>,
}

type Commands = Arc<Mutex<rtrb::Producer<Command>>>;
type Session = Arc<Mutex<SessionInfo>>;

struct AppState {
    commands: Commands,
    session: Session,
    link: Arc<Link>,
    status: Arc<subsuelo_engine::EngineStatus>,
    audio: std::sync::mpsc::Sender<audio::Request>,
    /// What each pad holds, kept here for waveforms and saving (the engine has its own Arc).
    samples: Mutex<Vec<Option<Arc<Sample>>>>,
    /// The starter kit as the app opened, for File → New.
    defaults: projects::Snapshot,
    /// Which samples are already in the current project folder.
    saved: Arc<Mutex<projects::SavedState>>,
    sample_rate: f32,
    master_ring: Arc<CaptureRing>,
    input_ring: Arc<CaptureRing>,
    /// The code view's background visuals are on: the status thread sends `engine:scope`.
    visuals: std::sync::atomic::AtomicBool,
    input_stats: Arc<audio::InputStats>,
    /// The capture in progress (one at a time).
    capture: Mutex<Option<ActiveCapture>>,
    history: Mutex<History>,
    /// Which input strip REC records, and how late each strip's voice effects make it (frames).
    rec_source: std::sync::atomic::AtomicU8,
    strip_fx_latency: [std::sync::atomic::AtomicU64; subsuelo_engine::INPUT_STRIPS],
}

/// Undo/redo for the kit: snapshots of every pad, master and tempo (samples are shared, not
/// copied). A burst of changes (a knob drag, a code run) becomes one step.
#[derive(Default)]
struct History {
    undo: Vec<projects::Snapshot>,
    redo: Vec<projects::Snapshot>,
    /// The state after the last finished burst of changes.
    committed: Option<projects::Snapshot>,
    committed_version: u64,
    seen_version: u64,
    last_change: Option<std::time::Instant>,
}

const HISTORY_STEPS: usize = 100;
/// Changes closer together than this are one undo step.
const HISTORY_QUIET: Duration = Duration::from_millis(400);

impl History {
    fn commit(&mut self, snap: projects::Snapshot, version: u64) {
        if let Some(prev) = self.committed.replace(snap) {
            self.undo.push(prev);
            if self.undo.len() > HISTORY_STEPS {
                self.undo.remove(0);
            }
        }
        self.committed_version = version;
        self.seen_version = version;
        self.redo.clear();
    }
}

/// Called ~60 times a second: close a burst of changes into an undo step once things go quiet.
fn history_tick(state: &AppState, now: std::time::Instant, force: bool) {
    let version = state.session.lock().map(|s| s.version).unwrap_or(0);
    let Ok(mut h) = state.history.lock() else {
        return;
    };
    if h.committed.is_none() {
        if let Ok(snap) = snapshot(state, String::new()) {
            h.committed = Some(snap);
            h.committed_version = version;
            h.seen_version = version;
        }
        return;
    }
    if version != h.seen_version {
        h.seen_version = version;
        h.last_change = Some(now);
    }
    let quiet = h
        .last_change
        .is_none_or(|t| now.duration_since(t) >= HISTORY_QUIET);
    if h.seen_version != h.committed_version && (quiet || force) {
        if let Ok(snap) = snapshot(state, String::new()) {
            h.commit(snap, version);
        }
    }
}

fn step_history(state: &AppState, back: bool) -> Result<(), String> {
    history_tick(state, std::time::Instant::now(), true);
    let mut h = state.history.lock().map_err(|_| "lock poisoned")?;
    let target = if back { h.undo.pop() } else { h.redo.pop() }.ok_or(if back {
        "Nothing to undo"
    } else {
        "Nothing to redo"
    })?;
    let current = h.committed.take().ok_or("nothing recorded yet")?;
    if back {
        h.redo.push(current);
    } else {
        h.undo.push(current);
    }
    restore_kit(state, &target.file, &target.samples)?;
    let version = state.session.lock().map(|s| s.version).unwrap_or(0);
    h.committed = Some(target);
    h.committed_version = version;
    h.seen_version = version;
    Ok(())
}

#[tauri::command]
fn undo(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    step_history(&state, true)?;
    let _ = app.emit("session:reload", ());
    Ok(())
}

#[tauri::command]
fn redo(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    step_history(&state, false)?;
    let _ = app.emit("session:reload", ());
    Ok(())
}

struct ActiveCapture {
    kind: capture::Kind,
    pad: u8,
    plan: capture::Plan,
    phase: &'static str,
    heard_at_start: u64,
    /// Overdub: the loop it goes into, and the input latency to add once the pass starts.
    dub: Option<(capture::Dub, Arc<Sample>, u64)>,
    /// What's been copied out of the ring so far (from `plan.from` up to `read_to`), so a take
    /// can be longer than the ring holds.
    got: (Vec<f32>, Vec<f32>),
    read_to: u64,
}

impl ActiveCapture {
    /// Copy what the ring has gained since last time, up to `end`.
    fn drain(&mut self, ring: &CaptureRing, end: u64) -> Result<(), String> {
        if self.plan.from == UNTIMED {
            return Ok(());
        }
        let from = self.read_to.max(self.plan.from);
        let to = end.min(ring.written());
        if to <= from {
            return Ok(());
        }
        let (l, r) = ring
            .read(from, to)
            .ok_or("that audio is no longer held (too long ago)")?;
        self.got.0.extend_from_slice(&l);
        self.got.1.extend_from_slice(&r);
        self.read_to = to;
        Ok(())
    }
}

/// Not known yet (an overdub waiting for the loop to come round).
const UNTIMED: u64 = u64::MAX / 2;

#[derive(Debug, Clone, Serialize)]
struct CaptureState {
    pad: Option<u8>,
    kind: Option<capture::Kind>,
    /// "waiting" (for the downbeat), "recording", "done", "failed", "idle".
    phase: &'static str,
    message: Option<String>,
}

impl CaptureState {
    fn idle() -> Self {
        Self {
            pad: None,
            kind: None,
            phase: "idle",
            message: None,
        }
    }
}

fn ring_for(state: &AppState, kind: capture::Kind) -> &Arc<CaptureRing> {
    if kind.uses_input() {
        &state.input_ring
    } else {
        &state.master_ring
    }
}

/// When a take heard nothing: where this computer lets apps use the microphone.
#[cfg(target_os = "macos")]
const NO_INPUT_HELP: &str = "Nothing came in from the input. Check System Settings → Privacy & Security → Microphone (when running with npm run app, allow your terminal app).";
#[cfg(windows)]
const NO_INPUT_HELP: &str = "Nothing came in from the input. Check Settings → Privacy & security → Microphone, and turn on “Let desktop apps access your microphone”.";
#[cfg(not(any(target_os = "macos", windows)))]
const NO_INPUT_HELP: &str =
    "Nothing came in from the input. Check that it's connected and not muted.";

/// Make the recording into the pad's sample. Called once the ring holds up to `to`.
fn finish_capture(state: &AppState, a: &mut ActiveCapture, to: u64) -> Result<String, String> {
    let ring = ring_for(state, a.kind).clone();
    a.drain(&ring, to)?;
    let (mut l, mut r) = std::mem::take(&mut a.got);
    if a.kind.uses_input()
        && state
            .input_stats
            .heard
            .load(std::sync::atomic::Ordering::Relaxed)
            == a.heard_at_start
    {
        return Err(NO_INPUT_HELP.into());
    }
    if let Some((dub, old, _)) = &a.dub {
        let mut nl = old.channel(0).to_vec();
        let mut nr = old.channel(1).to_vec();
        dub.mix(&mut nl, &mut nr, &l, &r);
        let new = Arc::new(Sample::stereo(old.name.clone(), old.sample_rate, nl, nr));
        // Same length: the loop keeps playing through the swap.
        send(state, Command::SwapSample(a.pad, new.clone()))?;
        let memory = {
            let mut st = state.samples.lock().map_err(|_| "samples lock poisoned")?;
            st[a.pad as usize] = Some(new);
            st.iter().flatten().map(|s| s.memory_bytes()).sum::<usize>()
        };
        with_session(&state.session, |s| s.sample_memory_mb = memory as f32 / 1e6);
        return Ok(format!(
            "Overdub → {} · one pass ({:.2} s)",
            session::pad_id(a.pad as usize),
            dub.pass as f32 / state.sample_rate
        ));
    }
    if a.plan.trim {
        let (a0, b0) = capture::trim_silence(&l, &r, 0.003, state.sample_rate).ok_or(
            if a.kind.uses_input() {
                "Only silence came in"
            } else {
                "Nothing was playing"
            },
        )?;
        l = l[a0..b0].to_vec();
        r = r[a0..b0].to_vec();
    }
    let seconds = l.len() as f32 / state.sample_rate;
    let sample = Sample::stereo(a.kind.name(), state.sample_rate, l, r);
    put_sample(state, a.pad, Some(Arc::new(sample)), "rec")?;
    let mode = if a.plan.looped {
        PadMode::Loop
    } else {
        PadMode::OneShot
    };
    send(state, Command::SetMode(a.pad, mode))?;
    with_session(&state.session, |s| {
        s.pads[a.pad as usize].mode = mode.name().into()
    });
    Ok(format!(
        "{} → {} · {:.2} s{}",
        a.kind.name(),
        session::pad_id(a.pad as usize),
        seconds,
        if a.plan.looped { " · loop" } else { "" }
    ))
}

/// Called ~60 times a second: move the capture along. Returns a state to announce, if changed.
fn capture_tick(state: &AppState) -> Option<CaptureState> {
    let mut cur = state.capture.lock().ok()?;
    let a = cur.as_mut()?;
    let ring = ring_for(state, a.kind);
    let written = ring.written();
    let clock = state.master_ring.written();
    let sr = state.sample_rate as u64;
    let max = (capture::MAX_SECONDS * state.sample_rate) as u64;
    let to = match a.plan.to {
        Some(to) => to.min(a.plan.from.saturating_add(max)),
        // Until stopped, but never longer than a recording can be.
        None if written >= a.plan.from + max => a.plan.from + max,
        None => 0,
    };
    // Copy out what's come in, so the ring never has to hold the whole take.
    if let Err(e) = a.drain(&ring.clone(), if to > 0 { to } else { u64::MAX }) {
        let a = cur.take()?;
        return Some(CaptureState {
            pad: Some(a.pad),
            kind: Some(a.kind),
            phase: "failed",
            message: Some(e),
        });
    }
    let done = to > 0 && written >= to;
    // Input that stopped arriving (device unplugged): give up 2 s after the end.
    let stalled = a.kind.uses_input()
        && to > 0
        && to != UNTIMED
        && clock > to.saturating_add(2 * sr)
        && !done;
    // The loop stopped before its next pass came round: nothing to overdub onto.
    let gave_up = a.plan.from == UNTIMED
        && a.dub.is_some()
        && (state.status.active_pads() & (1u64 << a.pad)) == 0;
    if gave_up {
        let a = cur.take()?;
        return Some(CaptureState {
            pad: Some(a.pad),
            kind: Some(a.kind),
            phase: "failed",
            message: Some("The loop stopped before the overdub could start".into()),
        });
    }
    if done || stalled {
        let mut a = cur.take()?;
        let res = if stalled {
            Err("The input stopped sending audio".into())
        } else {
            finish_capture(state, &mut a, to)
        };
        return Some(match res {
            Ok(msg) => CaptureState {
                pad: Some(a.pad),
                kind: Some(a.kind),
                phase: "done",
                message: Some(msg),
            },
            Err(e) => CaptureState {
                pad: Some(a.pad),
                kind: Some(a.kind),
                phase: "failed",
                message: Some(e),
            },
        });
    }
    let phase = if written >= a.plan.from {
        "recording"
    } else {
        "waiting"
    };
    if phase != a.phase {
        a.phase = phase;
        return Some(CaptureState {
            pad: Some(a.pad),
            kind: Some(a.kind),
            phase,
            message: None,
        });
    }
    None
}

/// Plan a capture into `pad` from the engine's current position.
fn start_capture(
    state: &AppState,
    kind: capture::Kind,
    pad: u8,
    bars: u32,
) -> Result<CaptureState, String> {
    if kind == capture::Kind::Overdub {
        return start_overdub(state, pad);
    }
    let grid = capture::Grid {
        playing: state.status.playing(),
        song_start: state.status.song_start(),
        bar_frames: state.status.bar_frames(),
    };
    let ring = ring_for(state, kind);
    let now = state.master_ring.written();
    // Round trip, plus the voice effects' delay when the REC strip is tuned.
    let latency = input_latency_frames(state);
    let plan = capture::plan(
        kind,
        grid,
        now,
        ring.oldest(),
        bars,
        state.sample_rate,
        latency,
    )?;
    let heard_at_start = state
        .input_stats
        .heard
        .load(std::sync::atomic::Ordering::Relaxed);
    let phase = if now >= plan.from {
        "recording"
    } else {
        "waiting"
    };
    *state.capture.lock().map_err(|_| "lock poisoned")? = Some(ActiveCapture {
        kind,
        pad,
        plan,
        phase,
        heard_at_start,
        dub: None,
        got: Default::default(),
        read_to: 0,
    });
    Ok(CaptureState {
        pad: Some(pad),
        kind: Some(kind),
        phase,
        message: None,
    })
}

/// From the microphone to the engine (ms): the driver's latency, plus the queue. 0 = no input yet.
fn input_ms(state: &AppState, wait: u32) -> f32 {
    let ns = state
        .input_stats
        .latency_nanos
        .load(std::sync::atomic::Ordering::Relaxed);
    if ns == 0 {
        return 0.0;
    }
    ns as f32 / 1e6 + wait as f32 * 1e3 / state.sample_rate
}

fn input_latency_frames(state: &AppState) -> u64 {
    let t = state.status.timing();
    let ns = t.latency_nanos
        + state
            .input_stats
            .latency_nanos
            .load(std::sync::atomic::Ordering::Relaxed);
    let rec = state.rec_source.load(std::sync::atomic::Ordering::Relaxed) as usize;
    let fx = state.strip_fx_latency[rec.min(subsuelo_engine::INPUT_STRIPS - 1)]
        .load(std::sync::atomic::Ordering::Relaxed);
    (ns as f64 * state.sample_rate as f64 / 1e9) as u64 + fx
}

/// Overdub onto a playing loop pad: wait for its next pass, record one pass, mix it in.
fn start_overdub(state: &AppState, pad: u8) -> Result<CaptureState, String> {
    let sample = state.samples.lock().map_err(|_| "samples lock poisoned")?[pad as usize]
        .clone()
        .ok_or("this pad is empty: record a loop into it first")?;
    let p = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned")?
        .pads[pad as usize]
        .clone();
    if p.mode != "loop" {
        return Err(format!(
            "{} isn't a loop pad: set it to Loop (REC while playing makes one)",
            p.id
        ));
    }
    if p.reverse {
        return Err("turn Reverse off to overdub".into());
    }
    let active = state.status.active_pads() & (1u64 << pad) != 0;
    if !active {
        return Err(format!("start the loop on {} first, then overdub", p.id));
    }
    let dub = capture::Dub::new(
        sample.len(),
        p.start,
        p.end,
        sample.sample_rate,
        state.sample_rate,
        p.pitch,
    )?;
    if dub.pass as f32 > capture::MAX_SECONDS * state.sample_rate {
        return Err(format!(
            "this loop is longer than a recording can be ({} s)",
            capture::MAX_SECONDS
        ));
    }
    let latency = input_latency_frames(state);
    let heard_at_start = state
        .input_stats
        .heard
        .load(std::sync::atomic::Ordering::Relaxed);
    let plan = capture::Plan {
        from: UNTIMED,
        to: Some(UNTIMED),
        looped: true,
        trim: false,
        bar: 0,
    };
    *state.capture.lock().map_err(|_| "lock poisoned")? = Some(ActiveCapture {
        kind: capture::Kind::Overdub,
        pad,
        plan,
        phase: "waiting",
        heard_at_start,
        dub: Some((dub, sample, latency)),
        got: Default::default(),
        read_to: 0,
    });
    Ok(CaptureState {
        pad: Some(pad),
        kind: Some(capture::Kind::Overdub),
        phase: "waiting",
        message: None,
    })
}

/// A loop pad started a new pass: an overdub waiting for it starts now.
fn capture_loop_wrap(state: &AppState, pad: u8, frame: u64) {
    let Ok(mut cur) = state.capture.lock() else {
        return;
    };
    if let Some(a) = cur.as_mut() {
        if a.pad == pad && a.plan.from == UNTIMED {
            if let Some((dub, _, latency)) = &a.dub {
                a.plan.from = frame + latency;
                a.plan.to = Some(a.plan.from + dub.pass);
            }
        }
    }
}

/// Arm a capture into `pad`. `bars`: length while playing (1–16).
#[tauri::command]
async fn capture_start(
    state: State<'_, AppState>,
    kind: capture::Kind,
    pad: u8,
    bars: u32,
) -> Result<CaptureState, String> {
    let pad = pad_index(pad)?;
    if kind.uses_input() {
        // Open the input (first time: macOS asks for microphone access).
        let (tx, rx) = std::sync::mpsc::channel();
        state
            .audio
            .send(audio::Request::Input {
                device: None,
                reply: tx,
            })
            .map_err(|_| "audio thread stopped")?;
        tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(20)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|_| "the audio input did not answer".to_string())??;
    }
    start_capture(&state, kind, pad, bars)
}

/// Stop a capture that runs until stopped (it finishes on the next tick).
#[tauri::command]
fn capture_stop(state: State<'_, AppState>) -> Result<(), String> {
    capture_stop_inner(&state);
    Ok(())
}

fn capture_stop_inner(state: &AppState) {
    let Ok(mut cur) = state.capture.lock() else {
        return;
    };
    if let Some(a) = cur.as_mut() {
        if a.plan.to.is_none() {
            let now = ring_for(state, a.kind).written();
            a.plan.to = Some(a.plan.stop_at(now));
        }
    }
}

#[tauri::command]
fn capture_cancel(state: State<'_, AppState>) -> Result<CaptureState, String> {
    *state.capture.lock().map_err(|_| "lock poisoned")? = None;
    Ok(CaptureState::idle())
}

#[tauri::command]
fn input_devices(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    state
        .audio
        .send(audio::Request::InputDevices(tx))
        .map_err(|_| "audio thread stopped")?;
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| "audio devices did not answer".into())
}

/// Choose the input REC records from (`null` = system default). Opens it now.
#[tauri::command]
async fn set_input(
    state: State<'_, AppState>,
    device: Option<String>,
) -> Result<audio::InputInfo, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    state
        .audio
        .send(audio::Request::Input { device, reply: tx })
        .map_err(|_| "audio thread stopped")?;
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(20)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|_| "the audio input did not answer".to_string())?
}

#[derive(Debug, Clone, Serialize)]
struct ProjectInfo {
    path: Option<String>,
    name: String,
    /// The project's code, for the editor (absent after a save).
    code: Option<String>,
}

/// Replace the whole kit (samples, every setting) with a project's. Stops playback first.
fn apply_project(
    state: &AppState,
    file: &projects::ProjectFile,
    loaded: &[Option<Arc<Sample>>],
) -> Result<(), String> {
    send(state, Command::Stop)?;
    send(state, Command::SetProgram(None))?;
    restore_kit(state, file, loaded)
}

/// Make the kit match `file` + `loaded`, changing only what differs (playback continues).
fn restore_kit(
    state: &AppState,
    file: &projects::ProjectFile,
    loaded: &[Option<Arc<Sample>>],
) -> Result<(), String> {
    let current: Vec<Option<Arc<Sample>>> = state
        .samples
        .lock()
        .map_err(|_| "samples lock poisoned")?
        .clone();
    for (i, sample) in loaded.iter().enumerate() {
        let same = match (&current[i], sample) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            put_sample(state, i as u8, sample.clone(), &file.pads[i].category)?;
        }
    }
    let current = state
        .session
        .lock()
        .map(|s| to_session(&s))
        .map_err(|_| "session lock poisoned")?;
    let wanted = kit_state(&file.pads, &file.master, file.bpm, file.swing);
    apply_session(state, &current, &wanted)?;
    let now = state
        .session
        .lock()
        .map(|s| s.pads.clone())
        .map_err(|_| "session lock poisoned")?;
    for (i, p) in file.pads.iter().enumerate() {
        if (now[i].start, now[i].end) != (p.start, p.end) {
            // Order matters: start always stays before end.
            let (a, b) = if p.start < now[i].end {
                (PadParam::Start, PadParam::End)
            } else {
                (PadParam::End, PadParam::Start)
            };
            for param in [a, b] {
                send(
                    state,
                    Command::SetPad(
                        i as u8,
                        param,
                        if param == PadParam::Start {
                            p.start
                        } else {
                            p.end
                        },
                    ),
                )?;
            }
        }
    }
    send(state, Command::SetMetronome(file.metronome))?;
    // Projects saved before the synth existed keep the current sound.
    if let Some(cfg) = &file.synth {
        send(state, Command::SetSynth(cfg.to_params()))?;
        with_session(&state.session, |s| s.synth = cfg.clone());
    }
    with_session(&state.session, |s| {
        for (dst, src) in s.pads.iter_mut().zip(&file.pads) {
            dst.name = src.name.clone();
            dst.start = src.start;
            dst.end = src.end;
        }
        s.metronome = file.metronome;
    });
    Ok(())
}

fn snapshot(state: &AppState, code: String) -> Result<projects::Snapshot, String> {
    let s = state.session.lock().map_err(|_| "session lock poisoned")?;
    let samples = state
        .samples
        .lock()
        .map_err(|_| "samples lock poisoned")?
        .clone();
    Ok(projects::Snapshot {
        file: projects::ProjectFile {
            format: projects::FORMAT,
            app_version: env!("CARGO_PKG_VERSION").into(),
            bpm: s.bpm,
            swing: s.swing,
            metronome: s.metronome,
            master: s.master.clone(),
            pads: s.pads.clone(),
            samples: Vec::new(),
            code,
            synth: Some(s.synth.clone()),
        },
        samples,
    })
}

#[tauri::command]
async fn open_project(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<ProjectInfo, String> {
    let dir = std::path::PathBuf::from(&path);
    let load_dir = dir.clone();
    let (file, loaded) = tauri::async_runtime::spawn_blocking(move || projects::load(&load_dir))
        .await
        .map_err(|e| e.to_string())??;
    apply_project(&state, &file, &loaded)?;
    let _ = app.emit("session:reload", ());
    *state.saved.lock().map_err(|_| "lock poisoned")? = projects::SavedState::opened(&dir, &loaded);
    Ok(ProjectInfo {
        name: projects::name_of(&dir),
        path: Some(path),
        code: Some(file.code),
    })
}

/// Save to `path` (a `.subsuelo` folder; the extension is added if missing).
#[tauri::command]
async fn save_project(
    state: State<'_, AppState>,
    path: String,
    code: String,
) -> Result<ProjectInfo, String> {
    let dir = projects::with_extension(std::path::Path::new(&path));
    let snap = snapshot(&state, code)?;
    let saved = state.saved.clone();
    let save_dir = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut saved = saved.lock().map_err(|_| "lock poisoned".to_string())?;
        projects::save(&save_dir, &snap, &mut saved)
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(ProjectInfo {
        name: projects::name_of(&dir),
        path: Some(dir.to_string_lossy().into()),
        code: None,
    })
}

/// Back to the starter kit with default settings.
#[tauri::command]
fn new_project(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<ProjectInfo, String> {
    let d = &state.defaults;
    apply_project(&state, &d.file, &d.samples)?;
    let _ = app.emit("session:reload", ());
    *state.saved.lock().map_err(|_| "lock poisoned")? = projects::SavedState::default();
    Ok(ProjectInfo {
        path: None,
        name: "Untitled".into(),
        code: None,
    })
}

fn push(commands: &Commands, cmd: Command) -> Result<(), String> {
    let mut q = commands
        .lock()
        .map_err(|_| "engine queue lock poisoned".to_string())?;
    q.push(cmd).map_err(|_| "engine queue full".to_string())
}

fn send(state: &AppState, cmd: Command) -> Result<(), String> {
    push(&state.commands, cmd)
}

fn with_session(session: &Session, f: impl FnOnce(&mut SessionInfo)) {
    if let Ok(mut s) = session.lock() {
        f(&mut s);
        s.version += 1;
    }
}

fn pad_index(pad: u8) -> Result<u8, String> {
    if (pad as usize) < PADS {
        Ok(pad)
    } else {
        Err(format!("no pad {pad}"))
    }
}

/// Apply a value to a control (from the UI, MIDI CC or MIDI clock), keeping the session in step.
/// Returns the value in the control's own units.
fn apply_target(
    commands: &Commands,
    session: &Session,
    link: &Link,
    target: &Target,
    value: ControlValue,
) -> Option<f32> {
    let (lo, hi) = match target {
        Target::Synth { param } => synth_cfg::range(param)?,
        Target::Pad { param, .. } if param == "pitch" => (-12.0, 12.0),
        Target::Pad { param, .. } if param == "pan" => (-1.0, 1.0),
        Target::Pad { param, .. } if matches!(param.as_str(), "low" | "mid" | "high") => (
            subsuelo_engine::tone::EQ_MIN_DB,
            subsuelo_engine::tone::EQ_MAX_DB,
        ),
        Target::Master { param } if param == "feedback" => (0.0, 0.9),
        Target::Bpm => (60.0, 200.0),
        _ => (0.0, 1.0),
    };
    let mut v = match value {
        ControlValue::Cc(x) => lo + (hi - lo) * x,
        ControlValue::Exact(x) => x,
    };
    match target {
        Target::Pad { pad, param } => {
            let p = PadParam::from_name(param)?;
            if p == PadParam::Pitch {
                v = v.round();
            }
            push(commands, Command::SetPad(pad_index(*pad).ok()?, p, v)).ok()?;
            with_session(session, |s| {
                let info = &mut s.pads[*pad as usize];
                match p {
                    PadParam::Level => info.level = v,
                    PadParam::Pitch => info.pitch = v,
                    PadParam::Drive => info.drive = v,
                    PadParam::DelaySend => info.delay = v,
                    PadParam::ReverbSend => info.reverb = v,
                    PadParam::Filter => info.filter = v,
                    PadParam::Low => info.low = v,
                    PadParam::Mid => info.mid = v,
                    PadParam::High => info.high = v,
                    PadParam::Duck => info.duck = v,
                    PadParam::Pan => info.pan = v,
                    PadParam::Start => info.start = v.min(info.end - 0.001).max(0.0),
                    PadParam::End => info.end = v.max(info.start + 0.001).min(1.0),
                    _ => {}
                }
            });
        }
        Target::Master { param } => {
            let m = MasterParam::from_name(param)?;
            push(commands, Command::SetMaster(m, v)).ok()?;
            with_session(session, |s| match m {
                MasterParam::Filter => s.master.filter = v,
                MasterParam::Crush => s.master.crush = v,
                MasterParam::DelayReturn => s.master.delay = v,
                MasterParam::ReverbReturn => s.master.reverb = v,
                MasterParam::Feedback => s.master.feedback = v,
                MasterParam::Volume => s.master.volume = v,
            });
        }
        Target::Synth { param } => {
            let mut cfg = session.lock().ok()?.synth.clone();
            v = cfg.set(param, v)?;
            push(commands, Command::SetSynth(cfg.to_params())).ok()?;
            with_session(session, |s| s.synth = cfg);
        }
        Target::Swing => {
            push(commands, Command::SetSwing(v)).ok()?;
            with_session(session, |s| s.swing = v);
        }
        Target::Bpm => {
            v = v.clamp(20.0, 300.0);
            if link.enabled() {
                link.set_tempo(v as f64); // the session tempo; the engine follows it
            }
            push(commands, Command::SetBpm(v)).ok()?;
            with_session(session, |s| s.bpm = v);
        }
    }
    Some(v)
}

#[tauri::command]
fn session(state: State<'_, AppState>) -> Result<SessionInfo, String> {
    state
        .session
        .lock()
        .map(|s| s.clone())
        .map_err(|_| "session lock poisoned".into())
}

/// `record`: also write the hit into the step sequencer (while playing).
#[tauri::command]
fn pad_down(state: State<'_, AppState>, pad: u8, record: Option<bool>) -> Result<(), String> {
    let pad = pad_index(pad)?;
    send(
        &state,
        if record.unwrap_or(false) {
            Command::RecordHit(pad)
        } else {
            Command::PadDown(pad)
        },
    )
}

#[tauri::command]
fn pad_up(state: State<'_, AppState>, pad: u8) -> Result<(), String> {
    send(&state, Command::PadUp(pad_index(pad)?))
}

#[tauri::command]
fn set_pad(state: State<'_, AppState>, pad: u8, param: String, value: f32) -> Result<(), String> {
    let pad = pad_index(pad)?;
    let p = PadParam::from_name(&param).ok_or_else(|| format!("unknown pad setting {param}"))?;
    match p {
        PadParam::Mute | PadParam::Reverse => {
            send(&state, Command::SetPad(pad, p, value))?;
            with_session(&state.session, |s| {
                let info = &mut s.pads[pad as usize];
                if p == PadParam::Mute {
                    info.muted = value > 0.5;
                } else {
                    info.reverse = value > 0.5;
                }
            });
            Ok(())
        }
        _ => apply_target(
            &state.commands,
            &state.session,
            &state.link,
            &Target::Pad { pad, param },
            ControlValue::Exact(value),
        )
        .map(|_| ())
        .ok_or_else(|| "could not apply".into()),
    }
}

#[tauri::command]
fn set_mode(state: State<'_, AppState>, pad: u8, mode: String) -> Result<(), String> {
    let pad = pad_index(pad)?;
    let m = PadMode::from_name(&mode).ok_or_else(|| format!("unknown mode {mode}"))?;
    send(&state, Command::SetMode(pad, m))?;
    with_session(&state.session, |s| {
        s.pads[pad as usize].mode = m.name().into()
    });
    Ok(())
}

#[tauri::command]
fn set_master(state: State<'_, AppState>, param: String, value: f32) -> Result<(), String> {
    MasterParam::from_name(&param).ok_or_else(|| format!("unknown master setting {param}"))?;
    apply_target(
        &state.commands,
        &state.session,
        &state.link,
        &Target::Master { param },
        ControlValue::Exact(value),
    )
    .map(|_| ())
    .ok_or_else(|| "could not apply".into())
}

#[tauri::command]
fn set_bpm(state: State<'_, AppState>, bpm: f32) -> Result<(), String> {
    apply_target(
        &state.commands,
        &state.session,
        &state.link,
        &Target::Bpm,
        ControlValue::Exact(bpm),
    )
    .map(|_| ())
    .ok_or_else(|| "could not apply".into())
}

#[tauri::command]
fn set_swing(state: State<'_, AppState>, swing: f32) -> Result<(), String> {
    apply_target(
        &state.commands,
        &state.session,
        &state.link,
        &Target::Swing,
        ControlValue::Exact(swing),
    )
    .map(|_| ())
    .ok_or_else(|| "could not apply".into())
}

#[tauri::command]
fn set_metronome(state: State<'_, AppState>, on: bool) -> Result<(), String> {
    send(&state, Command::SetMetronome(on))?;
    with_session(&state.session, |s| s.metronome = on);
    Ok(())
}

/// With Link on, play and stop go to the Link session (quantized to its next bar when others
/// are playing); the engine follows the session.
#[tauri::command]
fn play(state: State<'_, AppState>) -> Result<(), String> {
    if state.link.enabled() {
        state.link.play();
        Ok(())
    } else {
        send(&state, Command::Play)
    }
}

#[tauri::command]
fn stop(state: State<'_, AppState>) -> Result<(), String> {
    if state.link.enabled() {
        state.link.stop();
        Ok(())
    } else {
        send(&state, Command::Stop)
    }
}

/// Put an audio file on a pad. Decoding runs off the UI and audio threads.
#[tauri::command]
async fn load_sample(
    state: State<'_, AppState>,
    pad: u8,
    path: String,
) -> Result<LoadResult, String> {
    let pad = pad_index(pad)?;
    let path = std::path::PathBuf::from(path);
    let (sample, cut) = tauri::async_runtime::spawn_blocking(move || samples::decode(&path))
        .await
        .map_err(|e| e.to_string())??;
    let sample = Arc::new(sample);
    put_sample(&state, pad, Some(sample.clone()), "rec")?;
    let info = state
        .session
        .lock()
        .map(|s| s.pads[pad as usize].clone())
        .map_err(|_| "session lock poisoned")?;
    let note = cut.then(|| {
        format!(
            "{} is longer than {} minutes: kept the first {}.",
            sample.name,
            samples::MAX_SECONDS / 60.0,
            samples::MAX_SECONDS / 60.0
        )
    });
    Ok(LoadResult { pad: info, note })
}

#[derive(Debug, Clone, Serialize)]
struct LoadResult {
    pad: PadInfo,
    note: Option<String>,
}

/// Keep only the trimmed part of a pad's sample (frees memory and disk; Cmd+Z brings it back).
#[tauri::command]
fn crop_pad(state: State<'_, AppState>, pad: u8) -> Result<PadInfo, String> {
    let pad = pad_index(pad)?;
    crop(&state, pad)?;
    state
        .session
        .lock()
        .map(|s| s.pads[pad as usize].clone())
        .map_err(|_| "session lock poisoned".into())
}

fn crop(state: &AppState, pad: u8) -> Result<(), String> {
    let sample = state.samples.lock().map_err(|_| "samples lock poisoned")?[pad as usize]
        .clone()
        .ok_or("this pad is empty")?;
    let (name, category, start, end) = {
        let s = state.session.lock().map_err(|_| "session lock poisoned")?;
        let p = &s.pads[pad as usize];
        (p.name.clone(), p.category.clone(), p.start, p.end)
    };
    let len = sample.len();
    let a = ((start as f64 * len as f64).floor() as usize).min(len);
    let b = ((end as f64 * len as f64).ceil() as usize).clamp(a + 1, len);
    if a == 0 && b == len {
        return Err("nothing to crop: the whole sample plays".into());
    }
    let cut = |c: usize| sample.channel(c)[a..b].to_vec();
    let cropped = if sample.channel_count() == 1 {
        Sample::mono(name.clone(), sample.sample_rate, cut(0))
    } else {
        Sample::stereo(name.clone(), sample.sample_rate, cut(0), cut(1))
    };
    put_sample(state, pad, Some(Arc::new(cropped)), &category)?;
    with_session(&state.session, |s| s.pads[pad as usize].name = name);
    Ok(())
}

#[tauri::command]
fn clear_pad(state: State<'_, AppState>, pad: u8) -> Result<(), String> {
    put_sample(&state, pad_index(pad)?, None, "rec")
}

fn put_sample(
    state: &AppState,
    pad: u8,
    sample: Option<Arc<Sample>>,
    category: &str,
) -> Result<(), String> {
    send(state, Command::SetSample(pad, sample.clone()))?;
    // A new sound plays whole: reset its trim.
    send(state, Command::SetPad(pad, PadParam::Start, 0.0))?;
    send(state, Command::SetPad(pad, PadParam::End, 1.0))?;
    with_session(&state.session, |s| {
        let p = &mut s.pads[pad as usize];
        p.name = sample.as_ref().map(|x| x.name.clone()).unwrap_or_default();
        p.category = category.into();
        p.seconds = sample.as_ref().map(|x| x.duration()).unwrap_or(0.0);
        p.start = 0.0;
        p.end = 1.0;
    });
    let memory: usize;
    let banks: [f32; 4];
    {
        let mut st = state.samples.lock().map_err(|_| "samples lock poisoned")?;
        st[pad as usize] = sample;
        memory = st.iter().flatten().map(|s| s.memory_bytes()).sum();
        banks = [0, 1, 2, 3].map(|b| {
            st[b * 16..b * 16 + 16]
                .iter()
                .flatten()
                .map(|s| s.memory_bytes())
                .sum::<usize>() as f32
                / 1e6
        });
    }
    with_session(&state.session, |s| {
        s.sample_memory_mb = memory as f32 / 1e6;
        s.bank_mb = banks;
    });
    Ok(())
}

/// Peak per column of a pad's sample, for the waveform view.
#[tauri::command]
fn waveform(state: State<'_, AppState>, pad: u8, columns: usize) -> Result<Vec<f32>, String> {
    let st = state.samples.lock().map_err(|_| "samples lock poisoned")?;
    Ok(match &st[pad_index(pad)? as usize] {
        Some(s) => samples::peaks(s, columns),
        None => Vec::new(),
    })
}

/// Stem outputs (banks, returns, input on channels 3–16) on or off.
#[tauri::command]
fn set_stems(state: State<'_, AppState>, on: bool) -> Result<StemsInfo, String> {
    send(&state, Command::SetStems(on))?;
    let channels = state.session.lock().map(|s| s.audio.channels).unwrap_or(2);
    Ok(stems_info(on, channels))
}

#[derive(Debug, Clone, Serialize)]
struct StemsInfo {
    on: bool,
    /// Which output channels carry what, for the channels this device has.
    routes: Vec<StemRoute>,
    /// Stems that don't fit on this device.
    missing: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
struct StemRoute {
    name: &'static str,
    /// 1-based output channels, e.g. "3–4".
    channels: String,
}

fn stems_info(on: bool, channels: u16) -> StemsInfo {
    let mut routes = vec![StemRoute {
        name: "Master",
        channels: "1–2".into(),
    }];
    let mut missing = Vec::new();
    for (k, name) in subsuelo_engine::STEM_LAYOUT.iter().enumerate() {
        let first = 3 + 2 * k as u16;
        if first < channels {
            routes.push(StemRoute {
                name,
                channels: format!("{}–{}", first, first + 1),
            });
        } else {
            missing.push(*name);
        }
    }
    StemsInfo {
        on,
        routes,
        missing,
    }
}

/// Render `bars` of the current set into `folder`: stem WAVs, a .mid, the pad samples.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_session(
    state: State<'_, AppState>,
    folder: String,
    bars: u32,
    code: String,
    stems: bool,
    midi: bool,
    samples: bool,
) -> Result<export::ExportResult, String> {
    let job = {
        let s = state.session.lock().map_err(|_| "session lock poisoned")?;
        export::ExportJob {
            kit: to_session(&s),
            extras: s
                .pads
                .iter()
                .map(|p| export::PadExtra {
                    name: p.name.clone(),
                    start: p.start,
                    end: p.end,
                })
                .collect(),
            samples: state
                .samples
                .lock()
                .map_err(|_| "samples lock poisoned")?
                .clone(),
            code,
            synth: s.synth.to_params(),
            sample_rate: state.sample_rate,
            bars,
            stems,
            midi,
            pad_samples: samples,
        }
    };
    let dir = std::path::PathBuf::from(folder);
    tauri::async_runtime::spawn_blocking(move || export::export(&dir, &job))
        .await
        .map_err(|e| e.to_string())?
}

/// One live input strip as the UI sends it (interface channels are 0-based).
#[derive(Debug, Clone, Deserialize)]
struct StripConfig {
    on: bool,
    left: u8,
    right: u8,
    gain: f32,
    monitor: bool,
    drive: f32,
    delay: f32,
    reverb: f32,
    /// Level to the master (missing in older settings: as is).
    #[serde(default = "unity")]
    out: f32,
    // Vocal chain (missing in settings saved before it: off).
    #[serde(default)]
    gate: f32,
    #[serde(default = "half")]
    filter: f32,
    #[serde(default)]
    low: f32,
    #[serde(default)]
    mid: f32,
    #[serde(default)]
    high: f32,
    #[serde(default)]
    comp: f32,
    #[serde(default)]
    deess: f32,
    // Voice effects (missing in settings saved before them: off).
    #[serde(default)]
    tune: f32,
    #[serde(default)]
    key: u8,
    #[serde(default)]
    scale: u8,
    #[serde(default)]
    harmony: u8,
    #[serde(default = "default_chord")]
    chord: u8,
    #[serde(default = "default_harmony_level")]
    harmony_level: f32,
    #[serde(default)]
    vocoder: f32,
    #[serde(default)]
    carrier: u8,
    #[serde(default)]
    range: u8,
}

fn unity() -> f32 {
    1.0
}

fn default_chord() -> u8 {
    subsuelo_engine::voicefx::VoiceParams::default().chord
}

fn default_harmony_level() -> f32 {
    subsuelo_engine::voicefx::VoiceParams::default().harmony_level
}

fn strip_voice(c: &StripConfig) -> subsuelo_engine::voicefx::VoiceParams {
    let fin = |v: f32, d: f32| if v.is_finite() { v } else { d };
    subsuelo_engine::voicefx::VoiceParams {
        tune: fin(c.tune, 0.0).clamp(0.0, 1.0),
        key: c.key % 12,
        scale: c
            .scale
            .min(subsuelo_engine::voicefx::SCALES.len() as u8 - 1),
        harmony: if c.harmony <= subsuelo_engine::voicefx::HARMONY_INTERVALS {
            c.harmony
        } else {
            0
        },
        chord: c
            .chord
            .min(subsuelo_engine::voicefx::CHORDS.len() as u8 - 1),
        harmony_level: fin(c.harmony_level, 0.7).clamp(0.0, 1.0),
        vocoder: fin(c.vocoder, 0.0).clamp(0.0, 1.0),
        carrier: c.carrier.min(1),
        range: c
            .range
            .min(subsuelo_engine::voicefx::RANGES.len() as u8 - 1),
    }
}

fn strip_vocal(c: &StripConfig) -> subsuelo_engine::vocal::VocalParams {
    use subsuelo_engine::tone::{ToneParams, EQ_MAX_DB, EQ_MIN_DB};
    let fin = |v: f32, d: f32| if v.is_finite() { v } else { d };
    let eq = |v: f32| fin(v, 0.0).clamp(EQ_MIN_DB, EQ_MAX_DB);
    subsuelo_engine::vocal::VocalParams {
        gate: fin(c.gate, 0.0).clamp(0.0, 1.0),
        comp: fin(c.comp, 0.0).clamp(0.0, 1.0),
        deess: fin(c.deess, 0.0).clamp(0.0, 1.0),
        tone: ToneParams {
            filter: fin(c.filter, 0.5).clamp(0.0, 1.0),
            low: eq(c.low),
            mid: eq(c.mid),
            high: eq(c.high),
        },
    }
}

/// Configure input strip `strip` (0–3). Opens the audio input when a strip is on (the first
/// time, macOS asks for microphone access). Returns the open input (for its channel count).
#[tauri::command]
async fn set_input_strip(
    state: State<'_, AppState>,
    strip: u8,
    config: StripConfig,
    open: Option<bool>,
) -> Result<Option<audio::InputInfo>, String> {
    if strip as usize >= subsuelo_engine::INPUT_STRIPS {
        return Err(format!("no input strip {}", strip + 1));
    }
    let c = config;
    let engine_strip = subsuelo_engine::InputStrip {
        on: c.on,
        left: c.left,
        right: c.right,
        gain: c.gain.clamp(0.0, 4.0),
        out: if c.out.is_finite() {
            c.out.clamp(0.0, 2.0)
        } else {
            1.0
        },
        monitor: c.monitor,
        drive: c.drive.clamp(0.0, 1.0),
        delay: c.delay.clamp(0.0, 1.0),
        reverb: c.reverb.clamp(0.0, 1.0),
        vocal: strip_vocal(&c),
        voice: strip_voice(&c),
    };
    // A tuned voice comes out later than it went in: REC from this strip makes up for it.
    let fx_latency = if c.on && engine_strip.voice.tune > 0.0 {
        subsuelo_engine::voicefx::latency_frames(state.sample_rate, engine_strip.voice.range)
    } else {
        0
    };
    state.strip_fx_latency[strip as usize].store(fx_latency, std::sync::atomic::Ordering::Relaxed);
    send(&state, Command::SetInputStrip(strip, engine_strip))?;
    // `open: false` (restoring settings at launch): don't open the input just for this.
    if !c.on || open == Some(false) {
        return Ok(None);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    state
        .audio
        .send(audio::Request::Input {
            device: None,
            reply: tx,
        })
        .map_err(|_| "audio thread stopped")?;
    let info =
        tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(20)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|_| "the audio input did not answer".to_string())??;
    Ok(Some(info))
}

/// Which input strip REC records.
#[tauri::command]
fn set_rec_source(state: State<'_, AppState>, strip: u8) -> Result<(), String> {
    state.rec_source.store(
        strip.min(subsuelo_engine::INPUT_STRIPS as u8 - 1),
        std::sync::atomic::Ordering::Relaxed,
    );
    send(&state, Command::SetRecSource(strip))
}

/// Turn the code view's background visuals on or off (off costs nothing).
#[tauri::command]
fn set_visuals(state: State<'_, AppState>, on: bool) {
    state
        .visuals
        .store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The last `scope::FFT` frames of the master output, if the engine has run that long.
fn scope_frames(ring: &CaptureRing) -> Option<(Vec<f32>, Vec<f32>)> {
    let to = ring.written();
    ring.read(to.checked_sub(scope::FFT as u64)?, to)
}

/// Replace the whole synth sound (a preset, or every setting at once).
#[tauri::command]
fn set_synth(
    state: State<'_, AppState>,
    config: synth_cfg::SynthConfig,
) -> Result<synth_cfg::SynthConfig, String> {
    let p = config.to_params();
    send(&state, Command::SetSynth(p))?;
    let clean = synth_cfg::SynthConfig {
        wave1: config.wave1.clone(),
        wave2: config.wave2.clone(),
        ..synth_cfg::SynthConfig::from_params(&p)
    };
    with_session(&state.session, |s| s.synth = clean.clone());
    Ok(clean)
}

/// One synth setting by name (UI knobs; MIDI learn uses the same path).
#[tauri::command]
fn set_synth_param(state: State<'_, AppState>, param: String, value: f32) -> Result<f32, String> {
    apply_target(
        &state.commands,
        &state.session,
        &state.link,
        &Target::Synth { param },
        ControlValue::Exact(value),
    )
    .ok_or_else(|| "unknown synth setting".into())
}

/// Play (velocity 1–127) or release (velocity 0) a synth note: the on-screen keyboard.
#[tauri::command]
fn synth_note(state: State<'_, AppState>, note: u8, velocity: u8) -> Result<(), String> {
    send(
        &state,
        if velocity == 0 {
            Command::NoteOff(note.min(127))
        } else {
            Command::NoteOn {
                note: note.min(127),
                velocity: velocity.min(127),
            }
        },
    )
}

#[tauri::command]
fn audio_devices(state: State<'_, AppState>) -> Result<Vec<audio::DeviceInfo>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    state
        .audio
        .send(audio::Request::Devices(tx))
        .map_err(|_| "audio thread stopped")?;
    rx.recv_timeout(Duration::from_secs(5))
        .map_err(|_| "audio devices did not answer".into())
}

/// Switch output device and/or buffer size while running. `device: null` = system default,
/// `buffer: null` = let the driver choose.
#[tauri::command]
async fn set_audio(
    state: State<'_, AppState>,
    device: Option<String>,
    buffer: Option<u32>,
) -> Result<audio::AudioInfo, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    state
        .audio
        .send(audio::Request::Configure {
            device,
            buffer,
            reply: tx,
        })
        .map_err(|_| "audio thread stopped")?;
    let info =
        tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(10)))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|_| "the audio device did not answer".to_string())??;
    with_session(&state.session, |s| s.audio = info.clone());
    Ok(info)
}

#[tauri::command]
fn link_info(state: State<'_, AppState>) -> LinkInfo {
    state.link.info()
}

#[tauri::command]
fn set_link(state: State<'_, AppState>, enabled: bool) -> LinkInfo {
    let link = &state.link;
    if enabled && !link.enabled() {
        // Offer our tempo (a session that is already running keeps its own), and keep playing
        // if we already were.
        let bpm = state.session.lock().map(|s| s.bpm).unwrap_or(120.0);
        link.set_tempo(bpm as f64);
        link.set_enabled(true);
        if state.status.playing() {
            link.play();
        } else {
            link.stop();
        }
    } else if !enabled && link.enabled() {
        link.set_enabled(false);
        // The engine carries on with its own clock at the tempo Link left it on.
        let bpm = state.status.bpm();
        if bpm > 0.0 {
            with_session(&state.session, |s| s.bpm = bpm);
        }
    }
    link.info()
}

#[tauri::command]
fn set_link_start_stop(state: State<'_, AppState>, on: bool) -> LinkInfo {
    state.link.set_start_stop(on);
    state.link.info()
}

/// A pad's steps: bits, and optionally the length (16/32) and velocity levels (1..=10 per
/// step); left out, they stay as they are.
#[tauri::command]
fn set_steps(
    state: State<'_, AppState>,
    pad: u8,
    steps: u32,
    len: Option<u8>,
    vel: Option<Vec<u8>>,
) -> Result<(), String> {
    let pad = pad_index(pad)?;
    let mut st = state
        .session
        .lock()
        .map_err(|_| "session lock poisoned")?
        .pads[pad as usize]
        .step_pattern();
    st.bits = steps;
    if let Some(len) = len {
        st.len = len;
    }
    if let Some(vel) = vel {
        for (v, x) in st.vel.iter_mut().zip(vel) {
            *v = x;
        }
    }
    let st = st.normalized();
    send(&state, Command::SetSteps(pad, st))?;
    with_session(&state.session, |s| {
        s.pads[pad as usize].set_step_pattern(st)
    });
    Ok(())
}

/// Compile the code panel here (not on the audio thread) and hand the result to the engine.
/// While playing, the new patterns start on the next bar line.
#[tauri::command]
fn run_code(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    code: String,
) -> Result<RunResult, String> {
    // Check everything first: nothing changes if either part has an error.
    let current = state
        .session
        .lock()
        .map(|s| to_session(&s))
        .map_err(|_| "session lock poisoned")?;
    let wanted = session::apply(&code, &current).map_err(|e| e.to_string())?;
    let program = pattern::compile(&code).map_err(|e| e.to_string())?;
    let session_changed = match wanted {
        Some(w) if w != current => {
            apply_session(&state, &current, &w)?;
            // Every window (main, detached pads) reloads the kit it shows.
            let _ = app.emit("session:reload", ());
            true
        }
        _ => false,
    };
    let result = RunResult {
        lines: program.lines,
        bars: program.bars.len(),
        session_changed,
    };
    send(&state, Command::SetProgram(Some(Box::new(program))))?;
    Ok(result)
}

/// The session block for the current state, to put at the top of the code.
/// The session block for the current state, or `None` when `code` already describes it
/// (so the editor keeps the user's own formatting).
#[tauri::command]
fn session_code(
    state: State<'_, AppState>,
    code: Option<String>,
) -> Result<Option<String>, String> {
    let s = state.session.lock().map_err(|_| "session lock poisoned")?;
    Ok(session_block_for(&to_session(&s), code.as_deref()))
}

/// The block to write, or `None` when the code already describes the state in a single
/// block (then the user's formatting is kept). Stray session lines elsewhere always get a
/// rewrite, which folds them into the one block at the top.
fn session_block_for(current: &KitState, code: Option<&str>) -> Option<String> {
    let block = session::generate(current);
    if let Some(code) = code {
        if !session::has_stray_lines(code) {
            if let Ok(Some(described)) = session::apply(code, current) {
                if session::generate(&described) == block {
                    return None;
                }
            }
        }
    }
    Some(block)
}

fn to_session(info: &SessionInfo) -> KitState {
    kit_state(&info.pads, &info.master, info.bpm, info.swing)
}

fn kit_state(pads: &[PadInfo], m: &MasterInfo, bpm: f32, swing: f32) -> KitState {
    KitState {
        bpm,
        swing,
        master: MasterState {
            filter: m.filter,
            crush: m.crush,
            delay: m.delay,
            reverb: m.reverb,
            feedback: m.feedback,
            volume: m.volume,
        },
        pads: pads
            .iter()
            .map(|p| PadState {
                level: p.level,
                pitch: p.pitch,
                drive: p.drive,
                delay: p.delay,
                reverb: p.reverb,
                filter: p.filter,
                low: p.low,
                mid: p.mid,
                high: p.high,
                duck: p.duck,
                mode: PadMode::from_name(&p.mode).unwrap_or(PadMode::OneShot),
                reverse: p.reverse,
                muted: p.muted,
                steps: p.step_pattern(),
                pan: p.pan,
            })
            .collect(),
    }
}

/// Send the engine only what differs between two session states.
fn apply_session(state: &AppState, from: &KitState, to: &KitState) -> Result<(), String> {
    let exact = ControlValue::Exact;
    let set = |t: Target, v: f32| {
        apply_target(&state.commands, &state.session, &state.link, &t, exact(v));
    };
    if from.bpm != to.bpm {
        set(Target::Bpm, to.bpm);
    }
    if from.swing != to.swing {
        set(Target::Swing, to.swing);
    }
    let (a, b) = (&from.master, &to.master);
    for (name, x, y) in [
        ("filter", a.filter, b.filter),
        ("crush", a.crush, b.crush),
        ("delay", a.delay, b.delay),
        ("reverb", a.reverb, b.reverb),
        ("feedback", a.feedback, b.feedback),
        ("volume", a.volume, b.volume),
    ] {
        if x != y {
            set(Target::Master { param: name.into() }, y);
        }
    }
    for (i, (a, b)) in from.pads.iter().zip(&to.pads).enumerate() {
        if a == b {
            continue;
        }
        let pad = i as u8;
        for (name, x, y) in [
            ("level", a.level, b.level),
            ("pitch", a.pitch, b.pitch),
            ("drive", a.drive, b.drive),
            ("delay", a.delay, b.delay),
            ("reverb", a.reverb, b.reverb),
            ("filter", a.filter, b.filter),
            ("low", a.low, b.low),
            ("mid", a.mid, b.mid),
            ("high", a.high, b.high),
            ("duck", a.duck, b.duck),
            ("pan", a.pan, b.pan),
        ] {
            if x != y {
                set(
                    Target::Pad {
                        pad,
                        param: name.into(),
                    },
                    y,
                );
            }
        }
        if a.mode != b.mode {
            send(state, Command::SetMode(pad, b.mode))?;
            with_session(&state.session, |s| s.pads[i].mode = b.mode.name().into());
        }
        if a.reverse != b.reverse {
            send(
                state,
                Command::SetPad(pad, PadParam::Reverse, b.reverse as u8 as f32),
            )?;
            with_session(&state.session, |s| s.pads[i].reverse = b.reverse);
        }
        if a.muted != b.muted {
            send(
                state,
                Command::SetPad(pad, PadParam::Mute, b.muted as u8 as f32),
            )?;
            with_session(&state.session, |s| s.pads[i].muted = b.muted);
        }
        if a.steps != b.steps {
            send(state, Command::SetSteps(pad, b.steps))?;
            with_session(&state.session, |s| s.pads[i].set_step_pattern(b.steps));
        }
    }
    Ok(())
}

#[tauri::command]
fn hush(state: State<'_, AppState>) -> Result<(), String> {
    send(&state, Command::SetProgram(None))
}

#[tauri::command]
fn stop_all(state: State<'_, AppState>) -> Result<(), String> {
    send(&state, Command::StopAll)
}

#[tauri::command]
fn midi_ports(midi: State<'_, Midi>) -> Result<MidiPorts, String> {
    midi.ports()
}

#[tauri::command]
fn midi_settings(midi: State<'_, Midi>) -> MidiSettings {
    midi.settings()
}

#[tauri::command]
fn set_midi_settings(midi: State<'_, Midi>, settings: MidiSettings) -> MidiSettings {
    midi.set_settings(settings)
}

/// Arm MIDI learn for a control; the next CC received is mapped to it. `null` cancels.
#[tauri::command]
fn midi_learn(midi: State<'_, Midi>, target: Option<Target>) {
    midi.learn(target);
}

#[tauri::command]
fn midi_mappings(midi: State<'_, Midi>) -> Vec<Mapping> {
    midi.mappings()
}

#[tauri::command]
fn set_midi_mappings(midi: State<'_, Midi>, mappings: Vec<Mapping>) {
    midi.set_mappings(mappings);
}

fn main() {
    clock::now_nanos(); // fix the app's time base before audio starts
    let (audio_info, engine_tx) = audio::start();
    let sample_rate = audio_info.sample_rate as f32;
    let (mut engine, handle) = Engine::new(sample_rate);

    // Starter kit in bank A, with the same defaults as the web prototype.
    let kit = kit::starter_kit(sample_rate);
    let mut pads: Vec<PadInfo> = (0..PADS)
        .map(|i| PadInfo {
            id: format!("{}{}", ["A", "B", "C", "D"][i / 16], i % 16 + 1),
            name: String::new(),
            category: "rec".into(),
            mode: "oneshot".into(),
            level: 0.9,
            pitch: 0.0,
            drive: 0.0,
            delay: 0.0,
            reverb: 0.0,
            filter: 0.5,
            low: 0.0,
            mid: 0.0,
            high: 0.0,
            duck: 0.0,
            muted: false,
            reverse: false,
            steps: 0,
            step_len: 16,
            step_vel: Vec::new(),
            pan: 0.0,
            start: 0.0,
            end: 1.0,
            seconds: 0.0,
        })
        .collect();
    let mut stored: Vec<Option<Arc<Sample>>> = vec![None; PADS];
    for (i, sound) in kit.into_iter().enumerate() {
        pads[i].name = sound.sample.name.clone();
        pads[i].category = sound.category.name().into();
        pads[i].seconds = sound.sample.duration();
        let sample = Arc::new(sound.sample);
        stored[i] = Some(sample.clone());
        engine.apply(Command::SetSample(i as u8, Some(sample)));
    }
    engine.apply(Command::SetMode(12, PadMode::Gate));
    pads[12].mode = "gate".into();
    for (i, d, r) in [
        (10usize, 0.3f32, 0.3f32),
        (11, 0.4, 0.25),
        (12, 0.0, 0.5),
        (13, 0.25, 0.45),
    ] {
        engine.apply(Command::SetPad(i as u8, PadParam::DelaySend, d));
        engine.apply(Command::SetPad(i as u8, PadParam::ReverbSend, r));
        pads[i].delay = d;
        pads[i].reverb = r;
    }
    let sample_memory_mb = engine.sample_memory_bytes() as f32 / 1e6;

    let link = Arc::new(Link::new(120.0));
    if audio_info.error.is_none() {
        let _ = engine_tx.send(audio::Request::Start(Box::new(audio::Realtime {
            engine,
            follow: link.follower(),
        })));
    }

    let subsuelo_engine::EngineHandle {
        commands,
        mut trash,
        mut notices,
        midi: engine_midi,
        status,
        input: input_queue,
        master_ring,
        input_ring,
    } = handle;
    let input_stats = Arc::new(audio::InputStats::default());
    let _ = engine_tx.send(audio::Request::InputQueue(input_queue, input_stats.clone()));
    let commands: Commands = Arc::new(Mutex::new(commands));
    let defaults_pads = pads.clone();
    let master = MasterInfo {
        filter: 0.5,
        crush: 0.0,
        delay: 0.7,
        reverb: 0.8,
        feedback: 0.38,
        volume: 0.85,
    };
    let shared_session: Session = Arc::new(Mutex::new(SessionInfo {
        audio: audio_info,
        pads,
        sample_memory_mb,
        bank_mb: [sample_memory_mb, 0.0, 0.0, 0.0],
        synth: synth_cfg::SynthConfig::default(),
        bpm: 120.0,
        swing: 0.0,
        metronome: false,
        master,
        version: 0,
    }));
    let state = AppState {
        commands: commands.clone(),
        session: shared_session.clone(),
        link: link.clone(),
        status: status.clone(),
        audio: engine_tx.clone(),
        defaults: projects::Snapshot {
            file: projects::ProjectFile {
                format: projects::FORMAT,
                app_version: env!("CARGO_PKG_VERSION").into(),
                bpm: 120.0,
                swing: 0.0,
                metronome: false,
                master: MasterInfo {
                    filter: 0.5,
                    crush: 0.0,
                    delay: 0.7,
                    reverb: 0.8,
                    feedback: 0.38,
                    volume: 0.85,
                },
                pads: defaults_pads,
                samples: Vec::new(),
                code: String::new(),
                synth: Some(synth_cfg::SynthConfig::default()),
            },
            samples: stored.clone(),
        },
        samples: Mutex::new(stored),
        saved: Arc::new(Mutex::new(projects::SavedState::default())),
        sample_rate,
        master_ring,
        input_ring,
        visuals: std::sync::atomic::AtomicBool::new(false),
        input_stats,
        capture: Mutex::new(None),
        history: Mutex::new(History::default()),
        rec_source: Default::default(),
        strip_fx_latency: Default::default(),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .setup(move |app| {
            let app_handle = app.handle().clone();

            // MIDI: virtual "Subsuelo" ports, hardware ports, clock, learn.
            let send_cmds = commands.clone();
            let ctl_cmds = commands.clone();
            let ctl_session = shared_session.clone();
            let ctl_link = link.clone();
            let midi = Midi::start(
                app_handle.clone(),
                Arc::new(move |cmd| {
                    let _ = push(&send_cmds, cmd);
                }),
                Arc::new(move |target, value| {
                    apply_target(&ctl_cmds, &ctl_session, &ctl_link, target, value)
                }),
                engine_midi,
                status.clone(),
                sample_rate,
            );
            app.manage(midi);

            let status_session = shared_session.clone();
            let status_link = link.clone();
            let status_app = app.handle().clone();
            let mut seen_version = 0u64;
            let mut analyzer = scope::Analyzer::new();
            let mut scope_quiet = 0u32;
            std::thread::Builder::new()
                .name("subsuelo-status".into())
                .spawn(move || loop {
                    // Free what the audio thread let go of (never freed on the audio thread).
                    while let Ok(garbage) = trash.pop() {
                        match garbage {
                            Garbage::Sample(s) => drop(s),
                            Garbage::Program(p) => drop(p),
                        }
                    }
                    // Captures in progress: finish them when their audio is in the ring.
                    history_tick(
                        &status_app.state::<AppState>(),
                        std::time::Instant::now(),
                        false,
                    );
                    if let Some(cs) = capture_tick(&status_app.state::<AppState>()) {
                        let _ = app_handle.emit("capture:state", cs);
                    }
                    // Something changed the kit (UI, code, MIDI, recording): windows refresh.
                    let version = status_session.lock().map(|s| s.version).unwrap_or(0);
                    if version != seen_version {
                        seen_version = version;
                        let _ = app_handle.emit("session:changed", version);
                    }
                    // Pattern hits (to highlight the code) and steps written by step recording.
                    let mut hits = Vec::new();
                    while let Ok(notice) = notices.pop() {
                        match notice {
                            Notice::Hit { key } => hits.push(key),
                            Notice::LoopWrap { pad, frame } => {
                                capture_loop_wrap(&status_app.state::<AppState>(), pad, frame)
                            }
                            Notice::Steps { pad, steps } => {
                                with_session(&status_session, |s| {
                                    s.pads[pad as usize].set_step_pattern(steps)
                                });
                                let st = steps.normalized();
                                let _ = app_handle.emit(
                                    "engine:steps",
                                    StepsPayload {
                                        pad,
                                        steps: st.bits,
                                        step_len: st.len,
                                        step_vel: st.vel.to_vec(),
                                    },
                                );
                            }
                        }
                    }
                    if !hits.is_empty() {
                        let _ = app_handle.emit("engine:hits", hits);
                    }
                    let a = status.active_pads();
                    let st = status_app.state::<AppState>();
                    let payload = StatusPayload {
                        active: [a as u32, (a >> 32) as u32],
                        peak: status.take_peak(),
                        voices: status.voices(),
                        load: status.load(),
                        xruns: status.xruns(),
                        playing: status.playing(),
                        position: status.position(),
                        latency_ms: status.timing().latency_nanos as f32 / 1e6,
                        input_ms: input_ms(&st, status.input_wait()),
                        fx_ms: std::array::from_fn(|i| {
                            let f =
                                st.strip_fx_latency[i].load(std::sync::atomic::Ordering::Relaxed);
                            f as f32 * 1e3 / st.sample_rate
                        }),
                        bpm: status.bpm(),
                        load_max: status.take_load_max(),
                        input_peaks: status.take_input_peaks(),
                        input_reduction: status.take_input_reduction(),
                        link: status_link.info(),
                    };
                    let _ = app_handle.emit("engine:status", payload);
                    if st.visuals.load(std::sync::atomic::Ordering::Relaxed) {
                        if let Some((l, r)) = scope_frames(&st.master_ring) {
                            let sc = analyzer.analyse(&l, &r);
                            // Once it has gone fully quiet, stop sending until sound returns.
                            let silent = sc.bands.iter().all(|&b| b == 0.0)
                                && sc.wave.iter().all(|&w| w == 0.0);
                            scope_quiet = if silent { scope_quiet + 1 } else { 0 };
                            if scope_quiet < 3 {
                                let _ = app_handle.emit("engine:scope", sc);
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(16));
                })?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            session,
            pad_down,
            pad_up,
            set_pad,
            set_mode,
            set_master,
            set_bpm,
            set_swing,
            set_metronome,
            play,
            stop,
            set_steps,
            run_code,
            hush,
            stop_all,
            midi_ports,
            midi_settings,
            set_midi_settings,
            midi_learn,
            midi_mappings,
            set_midi_mappings,
            link_info,
            set_link,
            set_link_start_stop,
            session_code,
            audio_devices,
            set_audio,
            load_sample,
            clear_pad,
            waveform,
            open_project,
            save_project,
            new_project,
            capture_start,
            capture_stop,
            capture_cancel,
            input_devices,
            set_input,
            undo,
            redo,
            crop_pad,
            set_stems,
            export_session,
            set_input_strip,
            set_rec_source,
            set_synth,
            set_synth_param,
            set_visuals,
            synth_note
        ])
        .on_window_event(|window, event| {
            // Closing the main window quits, detached Code/Pads windows included.
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                window.app_handle().exit(0);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Subsuelo");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// App state around a real engine, without a window or audio device.
    fn test_state() -> (AppState, Engine) {
        let (state, engine, _input) = test_state_with_input();
        (state, engine)
    }

    fn test_state_with_input() -> (
        AppState,
        Engine,
        rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>,
    ) {
        let (state, engine, input, _notices) = test_state_full();
        (state, engine, input)
    }

    fn test_state_full() -> (
        AppState,
        Engine,
        rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>,
        rtrb::Consumer<Notice>,
    ) {
        let (engine, handle) = Engine::new(48_000.0);
        let pads: Vec<PadInfo> = (0..PADS)
            .map(|i| PadInfo {
                id: session::pad_id(i),
                name: String::new(),
                category: "rec".into(),
                mode: "oneshot".into(),
                level: 0.9,
                pitch: 0.0,
                drive: 0.0,
                delay: 0.0,
                reverb: 0.0,
                filter: 0.5,
                low: 0.0,
                mid: 0.0,
                high: 0.0,
                duck: 0.0,
                muted: false,
                reverse: false,
                steps: 0,
                step_len: 16,
                step_vel: Vec::new(),
                pan: 0.0,
                start: 0.0,
                end: 1.0,
                seconds: 0.0,
            })
            .collect();
        let master = MasterInfo {
            filter: 0.5,
            crush: 0.0,
            delay: 0.7,
            reverb: 0.8,
            feedback: 0.38,
            volume: 0.85,
        };
        let info = SessionInfo {
            audio: audio::AudioInfo::failed("test".into()),
            pads: pads.clone(),
            sample_memory_mb: 0.0,
            bank_mb: [0.0; 4],
            synth: synth_cfg::SynthConfig::default(),
            bpm: 120.0,
            swing: 0.0,
            metronome: false,
            master: master.clone(),
            version: 0,
        };
        let file = projects::ProjectFile {
            format: projects::FORMAT,
            app_version: "t".into(),
            bpm: 120.0,
            swing: 0.0,
            metronome: false,
            master,
            pads,
            samples: vec![],
            code: String::new(),
            synth: None,
        };
        let state = AppState {
            commands: Arc::new(Mutex::new(handle.commands)),
            session: Arc::new(Mutex::new(info)),
            link: Arc::new(Link::new(120.0)),
            status: handle.status,
            audio: std::sync::mpsc::channel().0,
            samples: Mutex::new(vec![None; PADS]),
            defaults: projects::Snapshot {
                file,
                samples: vec![None; PADS],
            },
            saved: Arc::new(Mutex::new(projects::SavedState::default())),
            sample_rate: 48_000.0,
            master_ring: handle.master_ring,
            input_ring: handle.input_ring,
            visuals: std::sync::atomic::AtomicBool::new(false),
            input_stats: Arc::new(audio::InputStats::default()),
            capture: Mutex::new(None),
            history: Mutex::new(History::default()),
            rec_source: Default::default(),
            strip_fx_latency: Default::default(),
        };
        (state, engine, handle.input, handle.notices)
    }

    #[test]
    fn open_then_save_gives_the_same_project() {
        let (state, mut engine) = test_state();
        let mut snap = snapshot(&state, "$: \"B2*4\"".into()).unwrap();
        snap.file.bpm = 98.5;
        snap.file.swing = 0.3;
        snap.file.metronome = true;
        snap.file.master.filter = 0.2;
        let b2 = &mut snap.file.pads[17];
        b2.name = "Break".into();
        b2.pitch = -2.0;
        b2.start = 0.25;
        b2.end = 0.75;
        b2.steps = 0b1001;
        snap.file.pads[3].mode = "gate".into();
        snap.file.pads[3].muted = true;
        let mut loaded = vec![None; PADS];
        loaded[17] = Some(Arc::new(Sample::mono("B2", 44_100.0, vec![0.1; 4410])));

        apply_project(&state, &snap.file, &loaded).unwrap();
        // The engine takes every command (the queue never filled up).
        let queued = {
            let q = state.commands.lock().unwrap();
            q.buffer().capacity() - q.slots()
        };
        assert!(queued > 0 && queued < 2048, "{queued} commands queued");
        let mut out = vec![0.0; 512];
        engine.process_interleaved(&mut out, 2);
        engine.process_interleaved(&mut out, 2);

        let back = snapshot(&state, "$: \"B2*4\"".into()).unwrap();
        let (a, b) = (&back.file, &snap.file);
        assert_eq!(
            (a.bpm, a.swing, a.metronome, a.master.filter),
            (b.bpm, b.swing, b.metronome, b.master.filter)
        );
        let p = &a.pads[17];
        assert_eq!(
            (p.name.as_str(), p.pitch, p.start, p.end, p.steps),
            ("Break", -2.0, 0.25, 0.75, 0b1001)
        );
        assert!(
            (p.seconds - 0.1).abs() < 1e-6,
            "length from the loaded sample"
        );
        assert_eq!((a.pads[3].mode.as_str(), a.pads[3].muted), ("gate", true));
        assert!(back.samples[17].is_some() && back.samples[0].is_none());
    }

    fn frame8(l: f32, r: f32) -> [f32; subsuelo_engine::INPUT_CHANNELS] {
        let mut f = [0.0; subsuelo_engine::INPUT_CHANNELS];
        f[0] = l;
        f[1] = r;
        f
    }

    /// Run the engine block by block, feeding it input, ticking captures, until one finishes.
    fn run_until_captured(
        state: &AppState,
        engine: &mut Engine,
        input: &mut rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>,
    ) -> CaptureState {
        let mut out = vec![0.0; 256 * 2];
        for _ in 0..20_000 {
            // Input frames carry their own engine frame number, to check alignment exactly.
            let f0 = engine.frame_count();
            for i in 0..256u64 {
                let _ = input.push(frame8(((f0 + i) as f32) / 1e7, 0.25));
            }
            state
                .input_stats
                .heard
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            engine.process_interleaved(&mut out, 2);
            if let Some(cs) = capture_tick(state) {
                if cs.phase == "done" || cs.phase == "failed" {
                    return cs;
                }
            }
        }
        panic!("capture never finished");
    }

    fn run(
        engine: &mut Engine,
        input: &mut rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>,
        frames: usize,
    ) {
        let mut out = vec![0.0; 256 * 2];
        for _ in 0..frames / 256 {
            let f0 = engine.frame_count();
            for i in 0..256u64 {
                let _ = input.push(frame8(((f0 + i) as f32) / 1e7, 0.25));
            }
            engine.process_interleaved(&mut out, 2);
        }
    }

    #[test]
    fn resample_rec_and_skip_back_make_bar_loops() {
        let (state, mut engine, mut input) = test_state_with_input();
        let kick = Sample::mono(
            "kick",
            48_000.0,
            (0..4800).map(|i| (i as f32 * 0.1).sin() * 0.5).collect(),
        );
        put_sample(&state, 0, Some(Arc::new(kick)), "kick").unwrap();
        send(
            &state,
            Command::SetSteps(0, Steps::bar(0b0001_0001_0001_0001)),
        )
        .unwrap();
        run(&mut engine, &mut input, 10_240); // running a while before play
        send(&state, Command::Play).unwrap();
        run(&mut engine, &mut input, 48_128); // half a bar in

        // RESAMPLE 1 bar: from the next downbeat, exactly one bar, as a loop.
        let cs = start_capture(&state, capture::Kind::Resample, 20, 1).unwrap();
        assert_eq!(cs.phase, "waiting");
        let cs = run_until_captured(&state, &mut engine, &mut input);
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let pad = state.session.lock().unwrap().pads[20].clone();
        assert_eq!(
            (pad.mode.as_str(), pad.name.as_str(), pad.seconds),
            ("loop", "Resample", 2.0)
        );
        let s = state.samples.lock().unwrap()[20].clone().unwrap();
        assert_eq!(s.len(), 96_000);
        assert!(
            s.channel(0)[..4800].iter().any(|x| x.abs() > 0.1),
            "starts with the downbeat kick"
        );

        // REC 1 bar: the input that arrived from the downbeat on (no latency in this test).
        let cs = start_capture(&state, capture::Kind::Rec, 21, 1).unwrap();
        assert_eq!(cs.phase, "waiting");
        let song_start = state.status.song_start();
        let cs = run_until_captured(&state, &mut engine, &mut input);
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let s = state.samples.lock().unwrap()[21].clone().unwrap();
        assert_eq!(s.len(), 96_000);
        let first_frame = (s.channel(0)[0] as f64 * 1e7).round();
        let bar = 96_000.0;
        let downbeat = song_start + ((first_frame - song_start) / bar).round() * bar;
        assert!(
            (first_frame - downbeat).abs() <= 1.0,
            "REC starts on a downbeat: frame {first_frame}, downbeat {downbeat}"
        );

        // SKIP BACK 2 bars: the last two full bars, right away.
        let cs = start_capture(&state, capture::Kind::Skip, 22, 2).unwrap();
        assert_eq!(cs.phase, "recording");
        let cs = run_until_captured(&state, &mut engine, &mut input);
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let pad = state.session.lock().unwrap().pads[22].clone();
        assert_eq!((pad.mode.as_str(), pad.seconds), ("loop", 4.0));
    }

    #[test]
    fn rec_while_stopped_runs_until_stopped_and_trims() {
        let (state, mut engine, mut input) = test_state_with_input();
        run(&mut engine, &mut input, 4096);
        start_capture(&state, capture::Kind::Rec, 30, 2).unwrap();
        run(&mut engine, &mut input, 48_000);
        assert!(
            state.capture.lock().unwrap().is_some(),
            "still recording until stopped"
        );
        capture_stop_inner(&state);
        let cs = run_until_captured(&state, &mut engine, &mut input);
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let pad = state.session.lock().unwrap().pads[30].clone();
        assert_eq!(pad.mode, "oneshot");
        assert!(
            (0.9..1.1).contains(&pad.seconds),
            "about a second: {}",
            pad.seconds
        );
    }

    /// Run `frames` of audio, moving the capture along every block like the status thread.
    fn run_ticking(
        state: &AppState,
        engine: &mut Engine,
        input: &mut rtrb::Producer<[f32; subsuelo_engine::INPUT_CHANNELS]>,
        frames: usize,
    ) -> Option<CaptureState> {
        let mut last = None;
        for _ in 0..frames / 256 {
            run(engine, input, 256);
            state
                .input_stats
                .heard
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Some(cs) = capture_tick(state) {
                last = Some(cs);
            }
        }
        last
    }

    #[test]
    fn recordings_can_be_longer_than_the_ring_up_to_two_minutes() {
        let (state, mut engine, mut input) = test_state_with_input();
        run(&mut engine, &mut input, 4096);
        // 45 s while stopped: longer than the 30 s ring, and every frame is there in order.
        start_capture(&state, capture::Kind::Rec, 40, 2).unwrap();
        run_ticking(&state, &mut engine, &mut input, 45 * 48_000);
        capture_stop_inner(&state);
        let cs = run_until_captured(&state, &mut engine, &mut input);
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let s = state.samples.lock().unwrap()[40].clone().unwrap();
        assert!(
            (s.len() as f32 / 48_000.0 - 45.0).abs() < 0.1,
            "{}",
            s.len()
        );
        let l = s.channel(0);
        // The left channel counts frames (f32 gets coarse as numbers grow: allow rounding).
        let span = ((l[l.len() - 1] - l[0]) as f64 * 1e7).round() as i64;
        assert!(
            (span - l.len() as i64 + 1).abs() < 64,
            "no frames missing: {span}"
        );

        // Left running, it stops by itself at 120 s.
        start_capture(&state, capture::Kind::Rec, 41, 2).unwrap();
        let cs = run_ticking(&state, &mut engine, &mut input, 125 * 48_000).unwrap();
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let s = state.samples.lock().unwrap()[41].clone().unwrap();
        assert_eq!(s.len(), 120 * 48_000);
    }

    #[test]
    fn undo_and_redo_restore_the_kit_in_steps() {
        let (state, _engine) = test_state();
        let t0 = std::time::Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let level = |state: &AppState| state.session.lock().unwrap().pads[0].level;
        let pad0 = Target::Pad {
            pad: 0,
            param: "level".into(),
        };
        history_tick(&state, at(0), false); // remembers the starting state
                                            // A knob drag: many changes close together = one step.
        for (k, v) in [0.8, 0.7, 0.6, 0.5].iter().enumerate() {
            apply_target(
                &state.commands,
                &state.session,
                &state.link,
                &pad0,
                ControlValue::Exact(*v),
            );
            history_tick(&state, at(10 + k as u64 * 30), false);
        }
        history_tick(&state, at(1000), false);
        // A new sample on A2, then a tempo change.
        put_sample(
            &state,
            1,
            Some(Arc::new(Sample::mono("x", 48_000.0, vec![0.1; 10]))),
            "rec",
        )
        .unwrap();
        history_tick(&state, at(1100), false);
        history_tick(&state, at(2000), false);
        apply_target(
            &state.commands,
            &state.session,
            &state.link,
            &Target::Bpm,
            ControlValue::Exact(133.0),
        );

        step_history(&state, true).unwrap(); // undoes the tempo (closed by the undo itself)
        assert_eq!(state.session.lock().unwrap().bpm, 120.0);
        assert!(state.samples.lock().unwrap()[1].is_some());
        step_history(&state, true).unwrap(); // undoes the sample
        assert!(state.samples.lock().unwrap()[1].is_none());
        assert_eq!(level(&state), 0.5);
        step_history(&state, true).unwrap(); // undoes the whole drag
        assert_eq!(level(&state), 0.9);
        assert!(step_history(&state, true).is_err(), "nothing left");
        step_history(&state, false).unwrap();
        step_history(&state, false).unwrap();
        assert!(
            state.samples.lock().unwrap()[1].is_some(),
            "redo brings the sample back (same one)"
        );
        assert_eq!(level(&state), 0.5);
        // The undo's own changes didn't become steps.
        history_tick(&state, at(9000), false);
        step_history(&state, false).unwrap();
        assert_eq!(state.session.lock().unwrap().bpm, 133.0);
    }

    #[test]
    fn crop_keeps_the_trimmed_part_and_undo_brings_it_back() {
        let (state, _engine) = test_state();
        let t0 = std::time::Instant::now();
        history_tick(&state, t0, false);
        let data: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        put_sample(
            &state,
            5,
            Some(Arc::new(Sample::mono("Track", 44_100.0, data))),
            "rec",
        )
        .unwrap();
        with_session(&state.session, |s| s.pads[5].name = "My track".into());
        apply_target(
            &state.commands,
            &state.session,
            &state.link,
            &Target::Pad {
                pad: 5,
                param: "start".into(),
            },
            ControlValue::Exact(0.25),
        );
        apply_target(
            &state.commands,
            &state.session,
            &state.link,
            &Target::Pad {
                pad: 5,
                param: "end".into(),
            },
            ControlValue::Exact(0.5),
        );
        // The app ticks ~60 times a second: one tick sees the change, a later quiet one closes it.
        history_tick(&state, t0 + Duration::from_millis(100), false);
        history_tick(&state, t0 + Duration::from_secs(1), false);
        crop(&state, 5).unwrap();
        let s = state.samples.lock().unwrap()[5].clone().unwrap();
        assert_eq!(
            (s.len(), s.channel(0)[0], s.sample_rate),
            (250, 250.0, 44_100.0)
        );
        let p = state.session.lock().unwrap().pads[5].clone();
        assert_eq!((p.name.as_str(), p.start, p.end), ("My track", 0.0, 1.0));
        assert!(crop(&state, 5).is_err(), "already cropped");
        step_history(&state, true).unwrap();
        assert_eq!(
            state.samples.lock().unwrap()[5].as_ref().unwrap().len(),
            1000
        );
        let p = state.session.lock().unwrap().pads[5].clone();
        assert_eq!((p.start, p.end), (0.25, 0.5), "trim comes back too");
    }

    #[test]
    fn stem_routes_fit_the_device() {
        let all = stems_info(true, 18);
        assert_eq!(all.routes.len(), 9);
        assert_eq!(
            (all.routes[1].name, all.routes[1].channels.as_str()),
            ("Bank A", "3–4")
        );
        assert_eq!(
            (all.routes[7].name, all.routes[7].channels.as_str()),
            ("Synth", "15–16")
        );
        assert_eq!(all.routes[8].channels, "17–18");
        assert!(all.missing.is_empty());
        // BlackHole 16ch: everything but the input stem.
        assert_eq!(stems_info(true, 16).missing, ["Input"]);
        let eight = stems_info(true, 8);
        assert_eq!(
            eight.routes.iter().map(|r| r.name).collect::<Vec<_>>(),
            ["Master", "Bank A", "Bank B", "Bank C"]
        );
        assert_eq!(
            eight.missing,
            ["Bank D", "Delay return", "Reverb return", "Synth", "Input"]
        );
        assert_eq!(stems_info(true, 2).routes.len(), 1);
    }

    #[test]
    fn overdub_waits_for_the_loop_and_mixes_one_pass_in_place() {
        let (state, mut engine, mut input, mut notices) = test_state_full();
        let pass = 9_600usize; // 0.2 s loop
        put_sample(
            &state,
            7,
            Some(Arc::new(Sample::mono("Loop", 48_000.0, vec![0.1; pass]))),
            "rec",
        )
        .unwrap();
        send(&state, Command::SetMode(7, PadMode::Loop)).unwrap();
        with_session(&state.session, |s| s.pads[7].mode = "loop".into());
        assert!(
            start_overdub(&state, 7)
                .unwrap_err()
                .contains("start the loop"),
            "refuses a stopped loop"
        );
        run(&mut engine, &mut input, 2_560);
        send(&state, Command::PadDown(7)).unwrap();
        run(&mut engine, &mut input, 512);
        let cs = start_overdub(&state, 7).unwrap();
        assert_eq!(cs.phase, "waiting");
        // Drive the engine like the app does: notices to the capture, ticks.
        let mut out = vec![0.0; 256 * 2];
        let mut wrap_at = None;
        let mut result = None;
        for _ in 0..400 {
            let f0 = engine.frame_count();
            for i in 0..256u64 {
                let _ = input.push(frame8(((f0 + i) as f32) / 1e7, 0.0));
            }
            state
                .input_stats
                .heard
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            engine.process_interleaved(&mut out, 2);
            while let Ok(n) = notices.pop() {
                if let Notice::LoopWrap { pad, frame } = n {
                    wrap_at.get_or_insert(frame);
                    capture_loop_wrap(&state, pad, frame);
                }
            }
            if let Some(cs) = capture_tick(&state) {
                if cs.phase == "done" || cs.phase == "failed" {
                    result = Some(cs);
                    break;
                }
            }
        }
        let cs = result.expect("overdub finished");
        assert_eq!(cs.phase, "done", "{:?}", cs.message);
        let wrap = wrap_at.unwrap();
        let s = state.samples.lock().unwrap()[7].clone().unwrap();
        assert_eq!(
            (s.len(), s.channel_count()),
            (pass, 2),
            "same length, now stereo"
        );
        // Sample frame j got the input from engine frame wrap + j (step 1, no latency here).
        for j in [0usize, 1234, pass - 1] {
            let want = 0.1 + (wrap + j as u64) as f32 / 1e7;
            assert!(
                (s.channel(0)[j] - want).abs() < 1e-5,
                "frame {j}: {} vs {want}",
                s.channel(0)[j]
            );
        }
        assert_eq!(
            engine.active_voices(),
            1,
            "the loop kept playing through the swap"
        );
        let p = state.session.lock().unwrap().pads[7].clone();
        assert_eq!((p.mode.as_str(), p.start, p.end), ("loop", 0.0, 1.0));
    }

    #[test]
    fn synth_sound_is_saved_and_undoable() {
        let (state, _engine) = test_state();
        let t0 = std::time::Instant::now();
        history_tick(&state, t0, false);
        let cutoff = Target::Synth {
            param: "cutoff".into(),
        };
        // A MIDI knob at 25% of its sweep: cutoff 0.25.
        assert_eq!(
            apply_target(
                &state.commands,
                &state.session,
                &state.link,
                &cutoff,
                ControlValue::Cc(0.25)
            ),
            Some(0.25)
        );
        history_tick(&state, t0 + Duration::from_millis(100), false);
        history_tick(&state, t0 + Duration::from_secs(1), false);
        let snap = snapshot(&state, String::new()).unwrap();
        assert_eq!(
            snap.file.synth.as_ref().unwrap().cutoff,
            0.25,
            "in the project file"
        );
        step_history(&state, true).unwrap();
        assert_eq!(
            state.session.lock().unwrap().synth.cutoff,
            synth_cfg::SynthConfig::default().cutoff,
            "undo restores the sound"
        );
        // Projects from before the synth keep the current sound.
        let mut old = snap.file.clone();
        old.synth = None;
        apply_target(
            &state.commands,
            &state.session,
            &state.link,
            &cutoff,
            ControlValue::Exact(0.8),
        );
        restore_kit(&state, &old, &snap.samples).unwrap();
        assert_eq!(state.session.lock().unwrap().synth.cutoff, 0.8);
    }

    #[test]
    fn pad_eq_learns_its_db_range_and_old_pads_load_flat() {
        let (state, _engine) = test_state();
        let low = Target::Pad {
            pad: 3,
            param: "low".into(),
        };
        let at = |x| {
            apply_target(
                &state.commands,
                &state.session,
                &state.link,
                &low,
                ControlValue::Cc(x),
            )
        };
        assert_eq!((at(0.0), at(1.0)), (Some(-24.0), Some(12.0)));
        let filter = Target::Pad {
            pad: 3,
            param: "filter".into(),
        };
        apply_target(
            &state.commands,
            &state.session,
            &state.link,
            &filter,
            ControlValue::Cc(0.2),
        );
        let p = state.session.lock().unwrap().pads[3].clone();
        assert_eq!((p.low, p.filter), (12.0, 0.2));
        // A pad saved before the filter and EQ existed.
        let mut old = serde_json::to_value(&p).unwrap();
        for k in ["filter", "low", "mid", "high"] {
            old.as_object_mut().unwrap().remove(k);
        }
        let back: PadInfo = serde_json::from_value(old).unwrap();
        assert_eq!(
            (back.filter, back.low, back.mid, back.high),
            (0.5, 0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn strip_settings_from_before_the_vocal_chain_load_with_it_off() {
        let old: StripConfig = serde_json::from_str(
            r#"{"on":true,"left":0,"right":1,"gain":1,"monitor":true,"drive":0,"delay":0,"reverb":0}"#,
        )
        .unwrap();
        assert_eq!(old.out, 1.0, "older settings: full level to the master");
        assert_eq!(
            strip_vocal(&old),
            subsuelo_engine::vocal::VocalParams::default()
        );
        let wild = StripConfig {
            gate: 5.0,
            low: -99.0,
            filter: f32::NAN,
            ..old
        };
        let v = strip_vocal(&wild);
        assert_eq!((v.gate, v.tone.low, v.tone.filter), (1.0, -24.0, 0.5));
        // Voice effects: off in old settings, and out-of-range values kept in range.
        assert_eq!(
            strip_voice(&old),
            subsuelo_engine::voicefx::VoiceParams::default()
        );
        let wild = StripConfig {
            tune: 3.0,
            key: 14,
            scale: 99,
            harmony: 9,
            range: 9,
            chord: 99,
            harmony_level: f32::NAN,
            vocoder: -1.0,
            carrier: 7,
            ..old
        };
        let v = strip_voice(&wild);
        assert_eq!(
            (
                v.tune,
                v.key,
                v.harmony,
                v.harmony_level,
                v.vocoder,
                v.carrier
            ),
            (1.0, 2, 0, 0.7, 0.0, 1)
        );
        assert_eq!(v.scale as usize, subsuelo_engine::voicefx::SCALES.len() - 1);
        assert_eq!(v.range as usize, subsuelo_engine::voicefx::RANGES.len() - 1);
        assert_eq!(v.chord as usize, subsuelo_engine::voicefx::CHORDS.len() - 1);
    }

    #[test]
    fn a_second_session_block_is_never_left_behind() {
        let (state, _engine) = test_state();
        let kit = to_session(&state.session.lock().unwrap());
        let block = session::generate(&kit);
        // The code already says exactly this, in one block: leave it (keeps the user's formatting).
        assert_eq!(
            session_block_for(&kit, Some(&format!("{block}\n\n$: \"A1*4\"\n"))),
            None
        );
        // Same state, but an old copy of the block lower down: rewrite so it gets folded in.
        let dup = format!("{block}\n\n$: \"A1*4\"\n\n{block}\n");
        assert_eq!(session_block_for(&kit, Some(&dup)), Some(block.clone()));
    }

    #[test]
    fn steps_velocity_and_pan_in_saved_pads() {
        let (state, _engine) = test_state();
        let mut p = state.session.lock().unwrap().pads[0].clone();
        // A pad saved before 32 steps, velocity and pan.
        let mut old = serde_json::to_value(&p).unwrap();
        let o = old.as_object_mut().unwrap();
        for k in ["step_len", "step_vel", "pan"] {
            o.remove(k);
        }
        o.insert("steps".into(), serde_json::json!(0b0001_0001_0001_0001u16));
        let back: PadInfo = serde_json::from_value(old).unwrap();
        assert_eq!(back.step_pattern(), Steps::bar(0b0001_0001_0001_0001));
        assert_eq!(back.pan, 0.0);
        // Two bars with velocities survive saving and loading.
        let mut st = Steps {
            len: 32,
            ..Steps::default()
        };
        st.set(0, 10);
        st.set(20, 4);
        p.set_step_pattern(st);
        let json = serde_json::to_string(&p).unwrap();
        let again: PadInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(again.step_pattern(), st);
        // All full: no velocity list stored.
        p.set_step_pattern(Steps::bar(1));
        assert!(p.step_vel.is_empty());
        // Pan over MIDI learn sweeps left to right.
        let pan = Target::Pad {
            pad: 0,
            param: "pan".into(),
        };
        let at = |x| {
            apply_target(
                &state.commands,
                &state.session,
                &state.link,
                &pan,
                ControlValue::Cc(x),
            )
        };
        assert_eq!(
            (at(0.0), at(0.5), at(1.0)),
            (Some(-1.0), Some(0.0), Some(1.0))
        );
    }
}
