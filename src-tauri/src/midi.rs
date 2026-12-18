//! MIDI: virtual "Subsuelo" ports (macOS/Linux), one optional hardware input and output,
//! notes in and out, MIDI clock in and out, and MIDI learn for knobs.
//!
//! All midir objects live on one dedicated MIDI thread, so they never move between threads.
//! That thread also sends the engine's MIDI at the moment the matching audio reaches the
//! speakers: each message carries the engine frame it belongs to, and the audio callback
//! publishes which frame is playing when (see `EngineStatus::timing`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use serde::{Deserialize, Serialize};
use subsuelo_engine::{midi_to_pad, Command, EngineStatus, MidiOut, Timing};
use tauri::{AppHandle, Emitter};

use crate::clock::now_nanos;

/// Name of the virtual ports other apps (Ableton, etc.) see.
pub const PORT: &str = "Subsuelo";

/// A control that MIDI CC can drive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    Pad { pad: u8, param: String },
    Master { param: String },
    Swing,
    Bpm,
    Synth { param: String },
}

/// MIDI channel (0-based) whose notes play the synth: channel 5.
pub const SYNTH_CHANNEL: u8 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mapping {
    /// 0–15 (MIDI channel 1–16).
    pub channel: u8,
    pub cc: u8,
    pub target: Target,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MidiSettings {
    /// Hardware input to listen to (the virtual "Subsuelo" input is always on).
    pub input: Option<String>,
    /// Hardware output to send to (the virtual "Subsuelo" output is always on).
    pub output: Option<String>,
    pub send_notes: bool,
    pub send_clock: bool,
    /// Follow tempo and start/stop from incoming MIDI clock.
    pub follow_clock: bool,
    /// Shift outgoing MIDI later (+) or earlier (−) to line up with other gear.
    pub offset_ms: f32,
}

impl Default for MidiSettings {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            send_notes: true,
            send_clock: false,
            follow_clock: false,
            offset_ms: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MidiPorts {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Whether the virtual "Subsuelo" ports exist on this platform.
    pub virtual_ports: bool,
}

#[derive(Debug, Clone, Serialize)]
struct CcPayload {
    target: Target,
    value: f32,
}

/// A value for a [`Target`]: from a CC knob (0..1 across the control's range) or exact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlValue {
    Cc(f32),
    Exact(f32),
}

pub type SendFn = Arc<dyn Fn(Command) + Send + Sync>;
/// Applies a value to a target; returns the value in the target's own units for the UI.
pub type ControlFn = Arc<dyn Fn(&Target, ControlValue) -> Option<f32> + Send + Sync>;

#[derive(Debug, Default)]
struct ClockFollow {
    last_us: Option<u64>,
    interval_us: f64,
    ticks: u32,
    sent_bpm: f32,
    last_sent_us: u64,
}

struct Shared {
    app: AppHandle,
    send: SendFn,
    control: ControlFn,
    settings: Mutex<MidiSettings>,
    learn: Mutex<Option<Target>>,
    mappings: Mutex<Vec<Mapping>>,
    clock: Mutex<ClockFollow>,
    last_activity_us: AtomicU64,
}

enum Control {
    SetInput(Option<String>),
    SetOutput(Option<String>),
    Ports(mpsc::Sender<MidiPorts>),
}

/// Handle kept by the app (Tauri managed state).
pub struct Midi {
    shared: Arc<Shared>,
    tx: mpsc::Sender<Control>,
}

impl Midi {
    pub fn start(
        app: AppHandle,
        send: SendFn,
        control: ControlFn,
        engine_midi: rtrb::Consumer<MidiOut>,
        status: Arc<EngineStatus>,
        sample_rate: f32,
    ) -> Self {
        let shared = Arc::new(Shared {
            app,
            send,
            control,
            settings: Mutex::new(MidiSettings::default()),
            learn: Mutex::new(None),
            mappings: Mutex::new(Vec::new()),
            clock: Mutex::new(ClockFollow::default()),
            last_activity_us: AtomicU64::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let thread_shared = shared.clone();
        std::thread::Builder::new()
            .name("subsuelo-midi".into())
            .spawn(move || run(thread_shared, rx, engine_midi, status, sample_rate))
            .expect("spawn MIDI thread");
        Self { shared, tx }
    }

    pub fn settings(&self) -> MidiSettings {
        self.shared
            .settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    /// Replace the settings; reconnects ports that changed and tells the engine what to send.
    pub fn set_settings(&self, new: MidiSettings) -> MidiSettings {
        let old = {
            let Ok(mut s) = self.shared.settings.lock() else {
                return new;
            };
            std::mem::replace(&mut *s, new.clone())
        };
        (self.shared.send)(Command::SetMidiOut {
            notes: new.send_notes,
            clock: new.send_clock,
        });
        if old.input != new.input {
            let _ = self.tx.send(Control::SetInput(new.input.clone()));
        }
        if old.output != new.output {
            let _ = self.tx.send(Control::SetOutput(new.output.clone()));
        }
        if !new.follow_clock {
            if let Ok(mut c) = self.shared.clock.lock() {
                *c = ClockFollow::default();
            }
        }
        new
    }

    pub fn ports(&self) -> Result<MidiPorts, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(Control::Ports(reply_tx))
            .map_err(|_| "MIDI thread stopped".to_string())?;
        reply_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| "MIDI ports did not answer".to_string())
    }

    /// Arm MIDI learn: the next CC received is mapped to `target`. `None` cancels.
    pub fn learn(&self, target: Option<Target>) {
        if let Ok(mut l) = self.shared.learn.lock() {
            *l = target;
        }
    }

    pub fn mappings(&self) -> Vec<Mapping> {
        self.shared
            .mappings
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default()
    }

    pub fn set_mappings(&self, mappings: Vec<Mapping>) {
        if let Ok(mut m) = self.shared.mappings.lock() {
            *m = mappings;
        }
    }
}

fn list_ports() -> MidiPorts {
    let ours = |n: &String| !n.starts_with(PORT);
    let inputs = MidiInput::new(&format!("{PORT} scan"))
        .map(|m| {
            m.ports()
                .iter()
                .filter_map(|p| m.port_name(p).ok())
                .filter(ours)
                .collect()
        })
        .unwrap_or_default();
    let outputs = MidiOutput::new(&format!("{PORT} scan"))
        .map(|m| {
            m.ports()
                .iter()
                .filter_map(|p| m.port_name(p).ok())
                .filter(ours)
                .collect()
        })
        .unwrap_or_default();
    MidiPorts {
        inputs,
        outputs,
        virtual_ports: cfg!(unix),
    }
}

fn connect_input(shared: &Arc<Shared>, name: &str) -> Result<MidiInputConnection<()>, String> {
    let mut input = MidiInput::new(PORT).map_err(|e| e.to_string())?;
    input.ignore(Ignore::None);
    let port = input
        .ports()
        .into_iter()
        .find(|p| input.port_name(p).is_ok_and(|n| n == name))
        .ok_or_else(|| format!("MIDI input \"{name}\" not found"))?;
    let sh = shared.clone();
    input
        .connect(
            &port,
            &format!("{PORT} in"),
            move |ts, msg, _| handle_input(&sh, ts, msg),
            (),
        )
        .map_err(|e| e.to_string())
}

fn connect_output(name: &str) -> Result<MidiOutputConnection, String> {
    let output = MidiOutput::new(PORT).map_err(|e| e.to_string())?;
    let port = output
        .ports()
        .into_iter()
        .find(|p| output.port_name(p).is_ok_and(|n| n == name))
        .ok_or_else(|| format!("MIDI output \"{name}\" not found"))?;
    output
        .connect(&port, &format!("{PORT} out"))
        .map_err(|e| e.to_string())
}

#[cfg(unix)]
fn virtual_ports(
    shared: &Arc<Shared>,
) -> (
    Option<MidiOutputConnection>,
    Option<MidiInputConnection<()>>,
) {
    use midir::ext::{VirtualInput, VirtualOutput};
    let out = MidiOutput::new(PORT)
        .ok()
        .and_then(|o| o.create_virtual(PORT).ok());
    let sh = shared.clone();
    let input = MidiInput::new(PORT).ok().and_then(|mut i| {
        i.ignore(Ignore::None);
        i.create_virtual(PORT, move |ts, msg, _| handle_input(&sh, ts, msg), ())
            .ok()
    });
    (out, input)
}

#[cfg(not(unix))]
fn virtual_ports(
    _shared: &Arc<Shared>,
) -> (
    Option<MidiOutputConnection>,
    Option<MidiInputConnection<()>>,
) {
    (None, None)
}

/// When a message stamped with engine `frame` should leave, in app nanoseconds.
fn due_nanos(frame: u64, t: &Timing, sample_rate: f32, offset_ms: f32) -> i64 {
    let frames_ahead = frame as i64 - t.frame as i64;
    t.nanos as i64
        + (frames_ahead as f64 / sample_rate as f64 * 1e9) as i64
        + t.latency_nanos as i64
        + (offset_ms as f64 * 1e6) as i64
}

fn run(
    shared: Arc<Shared>,
    ctl: mpsc::Receiver<Control>,
    mut engine_midi: rtrb::Consumer<MidiOut>,
    status: Arc<EngineStatus>,
    sample_rate: f32,
) {
    let (mut virtual_out, _virtual_in) = virtual_ports(&shared);
    let mut hw_out: Option<MidiOutputConnection> = None;
    let mut hw_in: Option<MidiInputConnection<()>> = None;
    let mut pending: Vec<MidiOut> = Vec::with_capacity(1024);
    let error = |msg: String| {
        let _ = shared.app.emit("midi:error", msg);
    };

    loop {
        while let Ok(c) = ctl.try_recv() {
            match c {
                Control::SetInput(name) => {
                    hw_in = None; // dropping the connection closes it
                    if let Some(name) = name {
                        match connect_input(&shared, &name) {
                            Ok(c) => hw_in = Some(c),
                            Err(e) => error(e),
                        }
                    }
                }
                Control::SetOutput(name) => {
                    hw_out = None;
                    if let Some(name) = name {
                        match connect_output(&name) {
                            Ok(c) => hw_out = Some(c),
                            Err(e) => error(e),
                        }
                    }
                }
                Control::Ports(reply) => {
                    let _ = reply.send(list_ports());
                }
            }
        }
        let _ = &hw_in; // kept alive here; its callback runs on the MIDI driver's thread

        while let Ok(m) = engine_midi.pop() {
            pending.push(m);
        }
        if !pending.is_empty() {
            pending.sort_by_key(|m| m.frame); // stable: same-frame messages keep their order
            let t = status.timing();
            let offset = shared.settings.lock().map(|s| s.offset_ms).unwrap_or(0.0);
            let now = now_nanos() as i64;
            let mut sent = 0;
            for m in &pending {
                if due_nanos(m.frame, &t, sample_rate, offset) > now + 300_000 {
                    break;
                }
                for conn in [virtual_out.as_mut(), hw_out.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    let _ = conn.send(m.data());
                }
                sent += 1;
            }
            pending.drain(..sent);
        }
        std::thread::sleep(Duration::from_micros(500));
    }
}

fn handle_input(sh: &Arc<Shared>, ts_us: u64, msg: &[u8]) {
    let Some(&status) = msg.first() else { return };
    let follow = sh.settings.lock().map(|s| s.follow_clock).unwrap_or(false);
    match status {
        0xF8 if follow => clock_tick(sh, ts_us),
        0xFA | 0xFB if follow => {
            if let Ok(mut c) = sh.clock.lock() {
                c.ticks = c.ticks.min(24);
            }
            (sh.send)(Command::Play);
            let _ = sh.app.emit("midi:transport", "play");
        }
        0xFC if follow => {
            (sh.send)(Command::Stop);
            let _ = sh.app.emit("midi:transport", "stop");
        }
        s if s >= 0xF0 => {}
        _ => {
            let ch = status & 0x0F;
            match (status & 0xF0, msg.get(1), msg.get(2)) {
                (0x90, Some(&note), Some(&vel)) if vel > 0 => {
                    if ch == SYNTH_CHANNEL {
                        (sh.send)(Command::NoteOn {
                            note: note & 0x7F,
                            velocity: vel,
                        });
                    } else if let Some(p) = midi_to_pad(ch, note) {
                        // Hit harder, play louder.
                        (sh.send)(Command::PadHit {
                            pad: p,
                            velocity: vel as f32 / 127.0,
                        });
                    }
                }
                (0x80 | 0x90, Some(&note), Some(_)) => {
                    if ch == SYNTH_CHANNEL {
                        (sh.send)(Command::NoteOff(note & 0x7F));
                    } else if let Some(p) = midi_to_pad(ch, note) {
                        (sh.send)(Command::PadUp(p));
                    }
                }
                (0xB0, Some(&cc), Some(&val)) => control_change(sh, ch, cc, val),
                _ => {}
            }
            // Activity light, at most ~20 times a second.
            let last = sh.last_activity_us.load(Ordering::Relaxed);
            if ts_us.saturating_sub(last) > 50_000 || ts_us < last {
                sh.last_activity_us.store(ts_us, Ordering::Relaxed);
                let _ = sh.app.emit("midi:activity", ());
            }
        }
    }
}

fn control_change(sh: &Arc<Shared>, channel: u8, cc: u8, value: u8) {
    let armed = sh.learn.lock().ok().and_then(|mut l| l.take());
    if let Some(target) = armed {
        let mapping = Mapping {
            channel,
            cc,
            target: target.clone(),
        };
        if let Ok(mut m) = sh.mappings.lock() {
            // One control per CC and one CC per control.
            m.retain(|x| !(x.channel == channel && x.cc == cc) && x.target != target);
            m.push(mapping.clone());
        }
        let _ = sh.app.emit("midi:learned", mapping);
        return;
    }
    let targets: Vec<Target> = match sh.mappings.lock() {
        Ok(m) => m
            .iter()
            .filter(|x| x.channel == channel && x.cc == cc)
            .map(|x| x.target.clone())
            .collect(),
        Err(_) => return,
    };
    for target in targets {
        if let Some(v) = (sh.control)(&target, ControlValue::Cc(value as f32 / 127.0)) {
            let _ = sh.app.emit("midi:cc", CcPayload { target, value: v });
        }
    }
}

/// Follow an external MIDI clock: smooth the tick interval, send the tempo when it settles.
fn clock_tick(sh: &Arc<Shared>, ts_us: u64) {
    let Ok(mut c) = sh.clock.lock() else { return };
    if let Some(last) = c.last_us {
        let d = ts_us.saturating_sub(last) as f64;
        // 24 ticks per beat: 2 ms .. 100 ms covers 25–1250 BPM; anything else is a gap.
        if (2_000.0..100_000.0).contains(&d) {
            c.interval_us = if c.ticks < 6 {
                d
            } else {
                c.interval_us * 0.92 + d * 0.08
            };
            c.ticks = c.ticks.saturating_add(1);
        }
    }
    c.last_us = Some(ts_us);
    if c.ticks < 24 || c.interval_us <= 0.0 {
        return;
    }
    let bpm = (60_000_000.0 / (c.interval_us * 24.0)) as f32;
    let bpm = (bpm * 10.0).round() / 10.0;
    if (bpm - c.sent_bpm).abs() >= 0.1 && ts_us.saturating_sub(c.last_sent_us) > 250_000 {
        c.sent_bpm = bpm;
        c.last_sent_us = ts_us;
        drop(c);
        if (sh.control)(&Target::Bpm, ControlValue::Exact(bpm)).is_some() {
            let _ = sh.app.emit("midi:tempo", bpm);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_time_adds_frames_latency_and_offset() {
        let t = Timing {
            frame: 48_000,
            nanos: 2_000_000_000,
            latency_nanos: 5_000_000,
        };
        // 480 frames after the reference = 10 ms, + 5 ms latency, + 1 ms offset.
        assert_eq!(due_nanos(48_480, &t, 48_000.0, 1.0), 2_016_000_000);
        // Earlier frames are already due.
        assert!(due_nanos(47_000, &t, 48_000.0, 0.0) < 2_000_000_000);
    }

    #[test]
    fn targets_serialise_for_the_ui() {
        let t = Target::Pad {
            pad: 3,
            param: "drive".into(),
        };
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"{"kind":"pad","pad":3,"param":"drive"}"#
        );
        let back: Target = serde_json::from_str(r#"{"kind":"swing"}"#).unwrap();
        assert_eq!(back, Target::Swing);
    }
}
