//! Subsuelo audio engine.
//!
//! Real-time rules: [`Engine::process_interleaved`] never allocates, frees, locks or blocks.
//! Everything it needs (voices, buses, effect buffers, the event schedule) is allocated in
//! [`Engine::new`]. The control side talks to it through lock-free queues and reads
//! [`EngineStatus`] atomics; anything the audio thread lets go of comes back as [`Garbage`].

pub mod command;
pub mod dsp;
pub mod fx;
pub mod kit;
pub mod pattern;
pub mod ring;
pub mod sample;
pub mod session;
pub mod status;
pub mod synth;
pub mod tone;
pub mod vocal;
pub mod voicefx;

use std::sync::Arc;

pub use command::{Command, InputStrip, MasterParam, PadMode, PadParam, Steps, MAX_STEPS};
pub use pattern::{PatEvent, Program, Sound};
pub use ring::CaptureRing;
pub use sample::Sample;
pub use status::{EngineStatus, Timing};

use dsp::{drive_trim, Drive};
use fx::{Crush, Delay, DjFilter, Ducker, Reverb};

/// 4 banks of 16 pads.
pub const PADS: usize = 64;
/// Fixed voice pool. When it is full, the oldest voice is reused.
pub const MAX_VOICES: usize = 64;
/// Internal render block. Larger driver buffers are processed in chunks of this size.
pub const MAX_BLOCK: usize = 1024;
/// Vocoder carrier history (a power of two, at least two blocks).
const CARRIER_RING: usize = 4 * MAX_BLOCK;
/// Commands handled per callback, so a flood of messages can't blow the time budget.
const MAX_COMMANDS_PER_CALLBACK: usize = 512;
/// Events scheduled inside one render block (steps + pattern hits + clicks).
const MAX_EVENTS_PER_BLOCK: usize = 1024;

const ATTACK_SECONDS: f32 = 0.0005;
const RELEASE_SECONDS: f32 = 0.006;

/// Settings of one pad, readable from the control side via [`Engine::pad`].
#[derive(Debug, Clone)]
pub struct Pad {
    pub sample: Option<Arc<Sample>>,
    pub mode: PadMode,
    pub level: f32,
    pub pitch: f32,
    pub drive: f32,
    pub delay_send: f32,
    pub reverb_send: f32,
    pub reverse: bool,
    pub muted: bool,
    pub start: f32,
    pub end: f32,
    /// Filter and EQ settings, and the coefficients new voices start from.
    pub tone: tone::ToneParams,
    /// Sidechain: hits duck everything else by this much (0 = off).
    pub duck: f32,
    /// Stereo position, -1..1.
    pub pan: f32,
    tone_fx: tone::Tone,
}

impl Default for Pad {
    fn default() -> Self {
        Self {
            sample: None,
            mode: PadMode::OneShot,
            level: 0.9,
            pitch: 0.0,
            drive: 0.0,
            delay_send: 0.0,
            reverb_send: 0.0,
            reverse: false,
            muted: false,
            start: 0.0,
            end: 1.0,
            tone: tone::ToneParams::default(),
            tone_fx: tone::Tone::default(),
            duck: 0.0,
            pan: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Voice {
    active: bool,
    pad: usize,
    /// Read position in sample frames.
    pos: f64,
    start: f64,
    end: f64,
    reverse: bool,
    looping: bool,
    releasing: bool,
    env: f32,
    age: u64,
    /// This voice's filter and EQ (its own state; settings follow the pad).
    tone: tone::Tone,
    /// How hard it was hit, 0..1.
    vel: f32,
}

/// Things the audio thread is done with. They are freed on the control thread, never on the audio thread.
#[derive(Debug)]
pub enum Garbage {
    Sample(Arc<Sample>),
    Program(Box<Program>),
}

/// Messages from the audio thread to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// A pattern token played (key = `(line << 16) | column` in the code).
    Hit { key: u32 },
    /// Step recording changed a pad's steps.
    Steps { pad: u8, steps: Steps },
    /// A looping pad started a new pass at this engine frame (overdubs line up with it).
    LoopWrap { pad: u8, frame: u64 },
}

/// A MIDI message produced by the engine, stamped with the engine frame it belongs to.
/// The MIDI thread converts the frame to wall-clock time (see [`EngineStatus::timing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiOut {
    /// Absolute engine frame (frames rendered since the engine started).
    pub frame: u64,
    pub bytes: [u8; 3],
    pub len: u8,
}

impl MidiOut {
    pub fn data(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

/// MIDI note for a pad: banks A–D on channels 1–4, pads 1–16 on notes 36–51 (Drum Rack layout).
/// Gains for a stereo position, -1..1: smooth (equal power) between the sides, both 1 at
/// the centre so an unpanned pad is exactly as loud as before, one side silent at the ends.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let t = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    let k = std::f32::consts::SQRT_2;
    ((t.cos() * k).min(1.0), (t.sin() * k).min(1.0))
}

pub fn pad_to_midi(pad: usize) -> (u8, u8) {
    ((pad / 16) as u8, 36 + (pad % 16) as u8)
}

/// Inverse of [`pad_to_midi`]: channel 0–3 (MIDI channels 1–4), notes 36–51.
pub fn midi_to_pad(channel: u8, note: u8) -> Option<u8> {
    if channel < 4 && (36..52).contains(&note) {
        Some(channel * 16 + note - 36)
    } else {
        None
    }
}

/// Control-side ends of the engine's queues.
pub struct EngineHandle {
    pub commands: rtrb::Producer<Command>,
    /// Drain it from a normal thread so released memory is freed there.
    pub trash: rtrb::Consumer<Garbage>,
    pub notices: rtrb::Consumer<Notice>,
    /// Notes, clock and transport messages to send to MIDI ports.
    pub midi: rtrb::Consumer<MidiOut>,
    pub status: Arc<EngineStatus>,
    /// Audio input frames (L, R) from an input stream's callback, in arrival order.
    pub input: rtrb::Producer<[f32; INPUT_CHANNELS]>,
    /// The last seconds of the master output (before the metronome), by engine frame.
    pub master_ring: Arc<ring::CaptureRing>,
    /// The last seconds of audio input, by engine frame (when it arrived).
    pub input_ring: Arc<ring::CaptureRing>,
}

/// Stem outputs after the master pair (output channels 3–18), each a stereo pair.
/// Banks and the synth are post level/drive, before the master section; returns are wet only.
/// The synth comes before the input so it fits a 16-channel device (BlackHole 16ch): the
/// input can be recorded straight from the interface in the DAW anyway.
pub const STEM_LAYOUT: [&str; 8] = [
    "Bank A",
    "Bank B",
    "Bank C",
    "Bank D",
    "Delay return",
    "Reverb return",
    "Synth",
    "Input",
];
/// Mono stem channels (2 per stereo stem).
pub const STEM_CHANNELS: usize = STEM_LAYOUT.len() * 2;
const STEM_DELAY: usize = 8;
const STEM_REVERB: usize = 10;
const STEM_SYNTH: usize = 12;

/// Live input strips, and interface channels the engine receives per frame.
pub const INPUT_STRIPS: usize = 4;
pub const INPUT_CHANNELS: usize = 8;
const STEM_INPUT: usize = 14;

/// Seconds the capture rings hold (SKIP BACK reaches this far).
pub const RING_SECONDS: f32 = 30.0;
/// Input frames allowed to queue before old ones are dropped (about 0.3 s at 48 kHz).
const INPUT_BACKLOG: usize = 16_384;
/// Input frames kept in hand beyond one block, against the two devices' callbacks jittering.
const INPUT_MARGIN: usize = 48;

#[derive(Debug, Clone, Copy)]
struct Scheduled {
    /// Frame inside the block.
    frame: u32,
    /// Pad 0..64, or CLICK / CLICK_ACCENT / SYNTH_NOTE.
    what: u8,
    chance: f32,
    key: u32,
    /// SYNTH_NOTE: the note and how many frames it lasts.
    note: u8,
    hold: u32,
    /// Velocity of the hit, 0..1 (step velocity, or a `:0.4` in the code).
    vel: f32,
}

impl Default for Scheduled {
    fn default() -> Self {
        Self {
            frame: 0,
            what: 0,
            chance: 1.0,
            key: 0,
            note: 0,
            hold: 0,
            vel: 1.0,
        }
    }
}

const SYNTH_NOTE: u8 = 253;
/// Velocity of synth notes from code.
const CODE_VELOCITY: u8 = 100;

const CLICK: u8 = 254;
const CLICK_ACCENT: u8 = 255;

/// Short sine blip for the metronome. Mixed after the master effects.
#[derive(Debug, Clone, Copy, Default)]
struct Click {
    phase: f32,
    freq: f32,
    env: f32,
}

#[derive(Debug, Clone, Copy)]
struct Transport {
    playing: bool,
    bpm: f32,
    swing: f32,
    metronome: bool,
    /// Frames since play started.
    pos: f64,
    /// Last bar whose events were scheduled (-1 before the first).
    last_bar: i64,
    /// Events before this position were already scheduled. Guards against firing twice
    /// when following an external clock nudges the playhead back a little.
    done_until: f64,
    /// MIDI start waits for the count-in of a quantized start to reach beat 0.
    midi_start_pending: bool,
}

/// Where an external clock (Ableton Link) says the transport is at the start of a block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncPoint {
    pub bpm: f64,
    /// Beats (quarter notes) since the transport started, at the moment this block is heard.
    /// Negative while waiting for a quantized start.
    pub beat: f64,
    pub playing: bool,
}

pub struct Engine {
    sr: f32,
    pads: Vec<Pad>,
    voices: Vec<Voice>,
    age: u64,
    commands: rtrb::Consumer<Command>,
    trash: rtrb::Producer<Garbage>,
    notices: rtrb::Producer<Notice>,
    midi: rtrb::Producer<MidiOut>,
    input: rtrb::Consumer<[f32; INPUT_CHANNELS]>,
    /// This block's input frames (interface channels), and how many arrived.
    in_buf: Vec<[f32; INPUT_CHANNELS]>,
    in_len: usize,
    strips: [InputStrip; INPUT_STRIPS],
    /// Each strip's vocal chain state.
    vocals: [vocal::Vocal; INPUT_STRIPS],
    voicefx: [voicefx::VoiceFx; INPUT_STRIPS],
    /// The synth's recent sound (pre-level), for the vocoder: written after each block,
    /// read by the next one (a block late, which a vocoder can't hear).
    carrier: Box<[f32]>,
    carrier_w: usize,
    synth: synth::Synth,
    rec_source: usize,
    /// Engine frame the next input frame is written at (`None` until input first arrives).
    in_cursor: Option<u64>,
    /// Input queue control: the lowest fill seen at a block's start in this window, frames
    /// counted, and spare frames still to drop (so monitoring stays as close as it can).
    in_low: usize,
    in_seen: usize,
    in_trim: usize,
    master_ring: Arc<ring::CaptureRing>,
    input_ring: Arc<ring::CaptureRing>,
    status: Arc<EngineStatus>,
    transport: Transport,
    /// Frames rendered since creation (start of the current block).
    frames: u64,
    /// Absolute frame of whatever is happening right now (for MIDI time stamps).
    now_frame: u64,
    /// Pads whose MIDI note is currently on.
    notes_on: u64,
    midi_notes: bool,
    midi_clock: bool,
    steps: [Steps; PADS],
    program: Option<Box<Program>>,
    pending: Option<Box<Program>>,
    sched: Vec<Scheduled>,
    sched_len: usize,
    click: Click,
    rng: dsp::Rng,
    triggers: u64,
    dry_l: Vec<f32>,
    dry_r: Vec<f32>,
    dsend_l: Vec<f32>,
    dsend_r: Vec<f32>,
    rsend_l: Vec<f32>,
    rsend_r: Vec<f32>,
    click_buf: Vec<f32>,
    /// Stem channels, each MAX_BLOCK long, back to back (see STEM_LAYOUT).
    stems: Vec<f32>,
    stems_on: bool,
    delay: Delay,
    reverb: Reverb,
    filter: DjFilter,
    /// Sidechain ducking, and its gain per frame of the current segment.
    ducker: Ducker,
    duck_buf: Vec<f32>,
    crush: Crush,
    delay_return: f32,
    reverb_return: f32,
    volume: f32,
    attack_step: f32,
    release_step: f32,
}

impl Engine {
    /// Build an engine for `sample_rate`. Returns the engine (move it to the audio thread)
    /// and the handle the control side keeps.
    pub fn new(sample_rate: f32) -> (Engine, EngineHandle) {
        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(4096);
        let (trash_tx, trash_rx) = rtrb::RingBuffer::new(PADS * 4);
        let (notice_tx, notice_rx) = rtrb::RingBuffer::new(4096);
        let (midi_tx, midi_rx) = rtrb::RingBuffer::new(8192);
        let (input_tx, input_rx) = rtrb::RingBuffer::new(INPUT_BACKLOG * 2);
        let ring_frames = (RING_SECONDS * sample_rate) as usize;
        let master_ring = Arc::new(ring::CaptureRing::new(ring_frames));
        let input_ring = Arc::new(ring::CaptureRing::new(ring_frames));
        let status = Arc::new(EngineStatus::default());
        let mut engine = Engine {
            sr: sample_rate,
            pads: vec![Pad::default(); PADS],
            voices: vec![Voice::default(); MAX_VOICES],
            age: 0,
            commands: cmd_rx,
            trash: trash_tx,
            notices: notice_tx,
            midi: midi_tx,
            input: input_rx,
            in_buf: vec![[0.0; INPUT_CHANNELS]; MAX_BLOCK],
            in_len: 0,
            // Strip 1 = channels 1–2 (what REC recorded before strips existed), not monitored.
            vocals: [vocal::Vocal::new(sample_rate); INPUT_STRIPS],
            voicefx: std::array::from_fn(|_| voicefx::VoiceFx::new(sample_rate)),
            carrier: vec![0.0; CARRIER_RING].into_boxed_slice(),
            carrier_w: 0,
            strips: [
                InputStrip {
                    on: true,
                    ..InputStrip::default()
                },
                InputStrip::default(),
                InputStrip::default(),
                InputStrip::default(),
            ],
            rec_source: 0,
            synth: synth::Synth::new(),
            in_cursor: None,
            in_low: usize::MAX,
            in_seen: 0,
            in_trim: 0,
            master_ring,
            input_ring,
            frames: 0,
            now_frame: 0,
            notes_on: 0,
            midi_notes: true,
            midi_clock: false,
            status: status.clone(),
            transport: Transport {
                playing: false,
                bpm: 120.0,
                swing: 0.0,
                metronome: false,
                pos: 0.0,
                last_bar: -1,
                done_until: 0.0,
                midi_start_pending: false,
            },
            steps: [Steps::default(); PADS],
            program: None,
            pending: None,
            sched: vec![Scheduled::default(); MAX_EVENTS_PER_BLOCK],
            sched_len: 0,
            click: Click::default(),
            rng: dsp::Rng::new(0x5EED),
            triggers: 0,
            dry_l: vec![0.0; MAX_BLOCK],
            dry_r: vec![0.0; MAX_BLOCK],
            dsend_l: vec![0.0; MAX_BLOCK],
            dsend_r: vec![0.0; MAX_BLOCK],
            rsend_l: vec![0.0; MAX_BLOCK],
            rsend_r: vec![0.0; MAX_BLOCK],
            click_buf: vec![0.0; MAX_BLOCK],
            stems: vec![0.0; STEM_CHANNELS * MAX_BLOCK],
            stems_on: false,
            delay: Delay::new(sample_rate, 2.5),
            reverb: Reverb::new(sample_rate),
            filter: DjFilter::new(sample_rate),
            ducker: Ducker::default(),
            duck_buf: vec![1.0; MAX_BLOCK],
            crush: Crush::default(),
            delay_return: 0.7,
            reverb_return: 0.8,
            volume: 0.85,
            attack_step: 1.0 / (ATTACK_SECONDS * sample_rate),
            release_step: 1.0 / (RELEASE_SECONDS * sample_rate),
        };
        engine.set_bpm(120.0);
        let handle = EngineHandle {
            commands: cmd_tx,
            trash: trash_rx,
            notices: notice_rx,
            midi: midi_rx,
            status,
            input: input_tx,
            master_ring: engine.master_ring.clone(),
            input_ring: engine.input_ring.clone(),
        };
        (engine, handle)
    }

    pub fn sample_rate(&self) -> f32 {
        self.sr
    }

    pub fn status(&self) -> Arc<EngineStatus> {
        self.status.clone()
    }

    pub fn pad(&self, index: usize) -> &Pad {
        &self.pads[index]
    }

    pub fn steps(&self, pad: usize) -> Steps {
        self.steps[pad]
    }

    /// Frames rendered since the engine started. Read it right before `process_interleaved`
    /// to map engine frames to wall-clock time.
    pub fn frame_count(&self) -> u64 {
        self.frames
    }

    /// Total voices started since creation (for tests and diagnostics).
    pub fn triggers(&self) -> u64 {
        self.triggers
    }

    /// Apply a command directly. Used before the engine moves to the audio thread
    /// and by the command queue while running.
    pub fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::PadDown(p) => self.pad_down(p as usize, 1.0),
            Command::PadHit { pad, velocity } => {
                self.pad_down(pad as usize, velocity.clamp(0.0, 1.0))
            }
            Command::PadUp(p) => self.pad_up(p as usize),
            Command::SetPad(p, param, v) => self.set_pad(p as usize, param, v),
            Command::SetMode(p, mode) => {
                if let Some(pad) = self.pads.get_mut(p as usize) {
                    if pad.mode != mode {
                        pad.mode = mode;
                        self.release_pad(p as usize);
                    }
                }
            }
            Command::SetMaster(param, v) => self.set_master(param, v),
            Command::SetBpm(bpm) => self.set_bpm(bpm),
            Command::SetSample(p, sample) => self.set_sample(p as usize, sample),
            Command::SwapSample(p, sample) => {
                let i = p as usize;
                let same = self
                    .pads
                    .get(i)
                    .and_then(|pad| pad.sample.as_ref())
                    .is_some_and(|old| old.len() == sample.len());
                if same {
                    // Voices keep their positions; only the audio under them changes.
                    if let Some(old) = self.pads[i].sample.replace(sample) {
                        self.discard(Garbage::Sample(old));
                    }
                } else {
                    self.set_sample(i, Some(sample));
                }
            }
            Command::StopAll => {
                self.release_all();
                self.synth.all_off();
            }
            Command::Play => self.start_transport(0.0),
            Command::Stop => self.stop_transport(),
            Command::SetInputStrip(k, strip) => {
                if let Some(s) = self.strips.get_mut(k as usize) {
                    let c = INPUT_CHANNELS as u8 - 1;
                    *s = InputStrip {
                        left: strip.left.min(c),
                        right: strip.right.min(c),
                        ..strip
                    };
                    self.vocals[k as usize].configure(&strip.vocal);
                    self.voicefx[k as usize].configure(&strip.voice);
                }
            }
            Command::SetRecSource(k) => self.rec_source = (k as usize).min(INPUT_STRIPS - 1),
            Command::SetSynth(p) => self.synth.params = p,
            Command::NoteOn { note, velocity } => {
                self.synth.note_on(note.min(127), velocity.min(127))
            }
            Command::NoteOff(note) => self.synth.note_off(note),
            Command::SetStems(on) => {
                self.stems_on = on;
                self.stems.fill(0.0);
            }
            Command::SetMidiOut { notes, clock } => {
                if !notes {
                    self.all_notes_off();
                }
                self.midi_notes = notes;
                self.midi_clock = clock;
            }
            Command::SetSwing(v) => self.transport.swing = v.clamp(0.0, 1.0),
            Command::SetMetronome(on) => self.transport.metronome = on,
            Command::SetSteps(p, steps) => {
                if let Some(s) = self.steps.get_mut(p as usize) {
                    *s = steps.normalized();
                }
            }
            Command::SetProgram(program) => {
                let program = program.unwrap_or_else(|| {
                    Box::new(Program {
                        bars: Vec::new(),
                        lines: 0,
                    })
                });
                if self.transport.playing {
                    // Starts on the next bar line.
                    if let Some(old) = self.pending.replace(program) {
                        self.discard(Garbage::Program(old));
                    }
                } else if let Some(old) = self.program.replace(program) {
                    self.discard(Garbage::Program(old));
                }
            }
            Command::RecordHit(p) => self.record_hit(p as usize),
        }
    }

    fn send_midi(&mut self, data: &[u8]) {
        let mut bytes = [0u8; 3];
        let len = data.len().min(3);
        bytes[..len].copy_from_slice(&data[..len]);
        let _ = self.midi.push(MidiOut {
            frame: self.now_frame,
            bytes,
            len: len as u8,
        });
    }

    fn note_off(&mut self, pad: usize) {
        let (ch, note) = pad_to_midi(pad);
        self.send_midi(&[0x80 | ch, note, 0]);
        self.notes_on &= !(1u64 << pad);
    }

    fn all_notes_off(&mut self) {
        for pad in 0..PADS {
            if self.notes_on & (1u64 << pad) != 0 {
                self.note_off(pad);
            }
        }
    }

    /// Send note-offs for pads that have stopped sounding during this block.
    fn finish_notes(&mut self) {
        if self.notes_on == 0 {
            return;
        }
        let mut sounding = 0u64;
        for v in self.voices.iter().filter(|v| v.active) {
            sounding |= 1u64 << v.pad;
        }
        let ended = self.notes_on & !sounding;
        if ended != 0 {
            for pad in 0..PADS {
                if ended & (1u64 << pad) != 0 {
                    self.note_off(pad);
                }
            }
        }
    }

    fn release_all(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.active) {
            v.releasing = true;
        }
    }

    /// Start at `pos` frames. A negative `pos` is a count-in: silent until it reaches 0.
    fn start_transport(&mut self, pos: f64) {
        let bf = self.bar_frames();
        self.transport.playing = true;
        self.transport.pos = pos;
        self.transport.done_until = pos.max(0.0);
        self.transport.last_bar = (pos.max(0.0) / bf).floor() as i64 - 1;
        self.transport.midi_start_pending = pos < 0.0;
        if self.midi_clock && pos >= 0.0 {
            // Song position counts 16ths; start from the top, or continue from mid-song.
            let spp = (pos / (bf / 16.0)).round().min(16383.0) as u16;
            self.send_midi(&[0xF2, (spp & 0x7F) as u8, (spp >> 7) as u8]);
            self.send_midi(&[if spp == 0 { 0xFA } else { 0xFB }]);
        }
    }

    fn stop_transport(&mut self) {
        if self.transport.playing && self.midi_clock {
            self.send_midi(&[0xFC]);
        }
        self.transport.playing = false;
        self.transport.pos = 0.0;
        self.transport.done_until = 0.0;
        self.transport.midi_start_pending = false;
        self.release_all();
    }

    /// Follow an external clock for the next block (call before `process_interleaved`).
    /// Tempo follows exactly; small phase drift is eased out over a few blocks, and a big
    /// difference (joining a session, a jump) moves the playhead at once. Real-time safe.
    pub fn follow(&mut self, s: SyncPoint) {
        if s.bpm.is_finite() && (s.bpm as f32 - self.transport.bpm).abs() > 1e-3 {
            self.set_bpm(s.bpm as f32);
        }
        if !(s.playing && s.beat.is_finite()) {
            if self.transport.playing {
                self.stop_transport();
            }
            return;
        }
        let bf = self.bar_frames();
        let target = s.beat / 4.0 * bf;
        if !self.transport.playing {
            self.start_transport(target);
            return;
        }
        let err = target - self.transport.pos;
        if err.abs() > self.sr as f64 * 0.05 {
            self.transport.pos = target;
            self.transport.done_until = target.max(0.0);
            let bar = (target.max(0.0) / bf).floor() as i64;
            if bar <= self.transport.last_bar {
                self.transport.last_bar = bar - 1;
            }
        } else {
            self.transport.pos += err * 0.25;
        }
    }

    fn bar_frames(&self) -> f64 {
        240.0 / self.transport.bpm as f64 * self.sr as f64
    }

    fn set_bpm(&mut self, bpm: f32) {
        let bpm = bpm.clamp(20.0, 300.0);
        // Keep the same musical position when the tempo changes.
        let bars = self.transport.pos / self.bar_frames();
        let done = self.transport.done_until / self.bar_frames();
        self.transport.bpm = bpm;
        self.transport.pos = bars * self.bar_frames();
        self.transport.done_until = done * self.bar_frames();
        let bar = 240.0 / bpm;
        self.delay
            .set_time_samples((bar * 3.0 / 16.0 * self.sr) as usize);
    }

    fn set_master(&mut self, param: MasterParam, v: f32) {
        match param {
            MasterParam::Filter => self.filter.set(v),
            MasterParam::Crush => self.crush.set(v),
            MasterParam::DelayReturn => self.delay_return = v.clamp(0.0, 1.0),
            MasterParam::ReverbReturn => self.reverb_return = v.clamp(0.0, 1.0),
            MasterParam::Feedback => self.delay.feedback = v.clamp(0.0, 0.9),
            MasterParam::Volume => self.volume = v.clamp(0.0, 1.0),
        }
    }

    fn set_pad(&mut self, index: usize, param: PadParam, v: f32) {
        let Some(pad) = self.pads.get_mut(index) else {
            return;
        };
        let t = &mut pad.tone;
        let db = v.clamp(tone::EQ_MIN_DB, tone::EQ_MAX_DB);
        let tone_param = match param {
            PadParam::Filter => Some(&mut t.filter),
            PadParam::Low => Some(&mut t.low),
            PadParam::Mid => Some(&mut t.mid),
            PadParam::High => Some(&mut t.high),
            _ => None,
        };
        if let Some(slot) = tone_param {
            *slot = if param == PadParam::Filter {
                v.clamp(0.0, 1.0)
            } else {
                db
            };
            pad.tone_fx.configure(self.sr, &pad.tone);
            let fx = pad.tone_fx;
            for v in self
                .voices
                .iter_mut()
                .filter(|v| v.active && v.pad == index)
            {
                v.tone.follow(&fx);
            }
            return;
        }
        match param {
            PadParam::Level => pad.level = v.clamp(0.0, 1.0),
            PadParam::Pitch => pad.pitch = v.clamp(-24.0, 24.0),
            PadParam::Drive => pad.drive = v.clamp(0.0, 1.0),
            PadParam::DelaySend => pad.delay_send = v.clamp(0.0, 1.0),
            PadParam::ReverbSend => pad.reverb_send = v.clamp(0.0, 1.0),
            PadParam::Start => pad.start = v.clamp(0.0, pad.end - 0.001),
            PadParam::End => pad.end = v.clamp(pad.start + 0.001, 1.0),
            PadParam::Reverse => {
                pad.reverse = v > 0.5;
                self.release_pad(index);
            }
            PadParam::Mute => {
                pad.muted = v > 0.5;
                if pad.muted {
                    self.release_pad(index);
                }
            }
            PadParam::Duck => pad.duck = v.clamp(0.0, 1.0),
            PadParam::Pan => pad.pan = v.clamp(-1.0, 1.0),
            PadParam::Filter | PadParam::Low | PadParam::Mid | PadParam::High => {}
        }
    }

    fn set_sample(&mut self, index: usize, sample: Option<Arc<Sample>>) {
        if index >= PADS {
            // Not ours to keep: hand it straight back.
            if let Some(s) = sample {
                self.discard(Garbage::Sample(s));
            }
            return;
        }
        // Voices read the pad's sample, so stop them before it changes.
        for v in self
            .voices
            .iter_mut()
            .filter(|v| v.active && v.pad == index)
        {
            v.active = false;
        }
        let old = std::mem::replace(&mut self.pads[index].sample, sample);
        if let Some(old) = old {
            self.discard(Garbage::Sample(old));
        }
    }

    fn discard(&mut self, garbage: Garbage) {
        if let Err(rtrb::PushError::Full(g)) = self.trash.push(garbage) {
            // The control thread is not draining the trash. Leaking is safer than freeing here.
            std::mem::forget(g);
        }
    }

    fn release_pad(&mut self, index: usize) {
        for v in self
            .voices
            .iter_mut()
            .filter(|v| v.active && v.pad == index)
        {
            v.releasing = true;
        }
    }

    /// Write a live hit into the steps, quantized to the nearest 16th. If that step is still
    /// ahead, the sequencer plays it when it arrives; otherwise it plays now.
    fn record_hit(&mut self, index: usize) {
        if index >= PADS {
            return;
        }
        if !self.transport.playing {
            self.pad_down(index, 1.0);
            return;
        }
        let step_len = self.bar_frames() / 16.0;
        let k = (self.transport.pos / step_len).round();
        let step = self.steps[index].index(k as i64);
        self.steps[index].set(step, Steps::FULL);
        let _ = self.notices.push(Notice::Steps {
            pad: index as u8,
            steps: self.steps[index],
        });
        if k * step_len < self.transport.pos {
            self.pad_down(index, 1.0);
        }
    }

    /// Start pad `index` with velocity `vel` (0..1).
    fn pad_down(&mut self, index: usize, vel: f32) {
        let Some(pad) = self.pads.get(index) else {
            return;
        };
        if pad.muted {
            return;
        }
        let Some(sample) = pad.sample.as_ref() else {
            return;
        };
        let len = sample.len() as f64;
        let start = (pad.start as f64 * len).floor();
        let end = (pad.end as f64 * len).ceil().min(len);
        if end - start < 2.0 {
            return;
        }
        let (mode, reverse) = (pad.mode, pad.reverse);
        if pad.duck > 0.0 {
            self.ducker.trigger(pad.duck, self.sr, self.transport.bpm);
        }

        if mode == PadMode::Loop {
            let mut was_looping = false;
            for v in self
                .voices
                .iter_mut()
                .filter(|v| v.active && v.pad == index && v.looping && !v.releasing)
            {
                v.releasing = true;
                was_looping = true;
            }
            if was_looping {
                return; // second press stops the loop
            }
        }
        // Choke: a new hit on the same pad fades out the previous one.
        self.release_pad(index);

        let slot = match self.voices.iter().position(|v| !v.active) {
            Some(i) => i,
            None => {
                // Pool full: reuse the oldest voice.
                let (i, _) = self
                    .voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .expect("pool is not empty");
                i
            }
        };
        self.age += 1;
        self.triggers += 1;
        if self.midi_notes {
            // Retrigger: close the previous note first so the DAW doesn't cut the new one.
            if self.notes_on & (1u64 << index) != 0 {
                self.note_off(index);
            }
            let (ch, note) = pad_to_midi(index);
            let velocity = (self.pads[index].level * vel * 127.0)
                .round()
                .clamp(1.0, 127.0) as u8;
            self.send_midi(&[0x90 | ch, note, velocity]);
            self.notes_on |= 1u64 << index;
        }
        self.voices[slot] = Voice {
            active: true,
            pad: index,
            pos: if reverse { end - 1.0 } else { start },
            start,
            end,
            reverse,
            looping: mode == PadMode::Loop,
            releasing: false,
            env: 0.0,
            age: self.age,
            tone: self.pads[index].tone_fx.fresh(),
            vel,
        };
    }

    fn pad_up(&mut self, index: usize) {
        if self
            .pads
            .get(index)
            .is_some_and(|p| p.mode == PadMode::Gate)
        {
            self.release_pad(index);
        }
    }

    /// Render into an interleaved buffer with `channels` channels.
    /// Channels beyond the first two are written as silence.
    pub fn process_interleaved(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        self.now_frame = self.frames;
        for _ in 0..MAX_COMMANDS_PER_CALLBACK {
            match self.commands.pop() {
                Ok(cmd) => self.apply(cmd),
                Err(_) => break,
            }
        }
        let frames = out.len() / channels;
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(MAX_BLOCK);
            self.render(n);
            for i in 0..n {
                let base = (done + i) * channels;
                let c = self.click_buf[i];
                if channels == 1 {
                    out[base] = 0.5 * (self.dry_l[i] + self.dry_r[i]) + c;
                } else {
                    out[base] = self.dry_l[i] + c;
                    out[base + 1] = self.dry_r[i] + c;
                    for (k, x) in out[base + 2..base + channels].iter_mut().enumerate() {
                        *x = if self.stems_on && k < STEM_CHANNELS {
                            self.stems[k * MAX_BLOCK + i]
                        } else {
                            0.0
                        };
                    }
                }
            }
            done += n;
        }
        self.publish_status();
    }

    /// Collect the steps, pattern hits and clicks that fall inside the next `n` frames.
    /// Swaps in pending patterns at bar lines. Allocation-free (fixed-size schedule).
    fn schedule(&mut self, n: usize) {
        self.sched_len = 0;
        if !self.transport.playing {
            return;
        }
        let bf = self.bar_frames();
        let step_len = bf / 16.0;
        let start = self.transport.pos;
        let end = start + n as f64;
        // Schedule from where the last block left off: nothing fires twice when the playhead
        // eases back, and nothing is skipped when it eases forward (late by a few frames).
        let lo = self.transport.done_until;
        self.transport.done_until = end.max(lo);
        let at = |t: f64| (t - start).max(0.0).round() as u32;
        if self.transport.midi_start_pending && end > 0.0 {
            self.transport.midi_start_pending = false;
            if self.midi_clock {
                let frame = self.frames + at(0.0) as u64;
                let _ = self.midi.push(MidiOut {
                    frame,
                    bytes: [0xF2, 0, 0],
                    len: 3,
                });
                let _ = self.midi.push(MidiOut {
                    frame,
                    bytes: [0xFA, 0, 0],
                    len: 1,
                });
            }
        }
        if end <= 0.0 {
            return; // still counting in
        }
        let first_bar = (lo.min(start).max(0.0) / bf).floor() as i64;
        let last_bar = (((end - 1e-9) / bf).floor() as i64).max(first_bar);
        if self.midi_clock {
            // 24 clock ticks per beat, 96 per bar.
            let tick = bf / 96.0;
            let mut k = (lo / tick).ceil();
            while k * tick < end {
                let frame = self.frames + at(k * tick) as u64;
                let _ = self.midi.push(MidiOut {
                    frame,
                    bytes: [0xF8, 0, 0],
                    len: 1,
                });
                k += 1.0;
            }
        }
        for bar in first_bar..=last_bar {
            if bar > self.transport.last_bar {
                self.transport.last_bar = bar;
                if let Some(next) = self.pending.take() {
                    if let Some(old) = self.program.replace(next) {
                        self.discard(Garbage::Program(old));
                    }
                }
            }
            let bar_start = bar as f64 * bf;
            for s in 0..16u32 {
                let swing = if s % 2 == 1 {
                    self.transport.swing as f64 * step_len * 0.66
                } else {
                    0.0
                };
                let t = bar_start + s as f64 * step_len + swing;
                if t < lo || t >= end {
                    continue;
                }
                let frame = at(t);
                if self.transport.metronome && s % 4 == 0 {
                    let what = if s == 0 { CLICK_ACCENT } else { CLICK };
                    self.push_event(Scheduled {
                        frame,
                        what,
                        chance: 1.0,
                        key: 0,
                        ..Default::default()
                    });
                }
                for pad in 0..PADS {
                    // 32-step pads play their second bar on odd bars.
                    let st = self.steps[pad];
                    let idx = st.index(bar * 16 + s as i64);
                    if st.on(idx) {
                        self.push_event(Scheduled {
                            frame,
                            what: pad as u8,
                            vel: st.velocity(idx),
                            ..Default::default()
                        });
                    }
                }
            }
            if let Some(program) = self.program.as_deref() {
                if !program.bars.is_empty() {
                    let events = &program.bars[bar.rem_euclid(program.bars.len() as i64) as usize];
                    for e in events {
                        let t = bar_start + e.offset as f64 * bf;
                        if t >= lo && t < end && self.sched_len < MAX_EVENTS_PER_BLOCK {
                            let (what, note, hold) = match e.sound {
                                Sound::Pad(p) => (p, 0, 0),
                                Sound::Note { note, len } => {
                                    (SYNTH_NOTE, note, (len as f64 * bf).round().max(1.0) as u32)
                                }
                            };
                            self.sched[self.sched_len] = Scheduled {
                                frame: at(t),
                                what,
                                chance: e.chance,
                                key: e.key,
                                note,
                                hold,
                                vel: e.vel,
                            };
                            self.sched_len += 1;
                        }
                    }
                }
            }
        }
        // Insertion sort by frame: the list is short and nearly sorted already.
        for i in 1..self.sched_len {
            let mut j = i;
            while j > 0 && self.sched[j - 1].frame > self.sched[j].frame {
                self.sched.swap(j - 1, j);
                j -= 1;
            }
        }
    }

    #[inline]
    fn push_event(&mut self, e: Scheduled) {
        if self.sched_len < MAX_EVENTS_PER_BLOCK {
            self.sched[self.sched_len] = e;
            self.sched_len += 1;
        }
    }

    fn fire(&mut self, e: Scheduled) {
        match e.what {
            CLICK | CLICK_ACCENT => {
                let freq = if e.what == CLICK_ACCENT {
                    1700.0
                } else {
                    1150.0
                };
                self.click = Click {
                    phase: 0.0,
                    freq,
                    env: 0.25,
                };
            }
            SYNTH_NOTE => {
                if e.chance < 1.0 && self.rng.next_f32() * 0.5 + 0.5 >= e.chance {
                    return;
                }
                let velocity = (CODE_VELOCITY as f32 * e.vel).round().clamp(1.0, 127.0) as u8;
                self.synth.note_for(e.note, velocity, e.hold);
                if e.key != 0 {
                    let _ = self.notices.push(Notice::Hit { key: e.key });
                }
            }
            pad => {
                // `?` hits: roll the dice (uniform 0..1).
                if e.chance < 1.0 && self.rng.next_f32() * 0.5 + 0.5 >= e.chance {
                    return;
                }
                let p = pad as usize;
                if self.pads[p].muted || self.pads[p].sample.is_none() {
                    return;
                }
                self.pad_down(p, e.vel);
                if e.key != 0 {
                    let _ = self.notices.push(Notice::Hit { key: e.key });
                }
            }
        }
    }

    /// Take this block's input (up to `n` frames) from the queue, on the engine's clock.
    ///
    /// Monitoring latency is whatever sits in the queue, so it's kept near the minimum: the
    /// lowest fill at a block's start over a quarter second, less one block and a small margin,
    /// is spare. A lot of spare (a burst when the input opened, a hiccup) goes at once; a
    /// little (two devices' clocks drifting) goes a frame or two per block, which can't be heard.
    fn take_input(&mut self, n: usize) {
        self.in_len = 0;
        let mut avail = self.input.slots();
        // Too much queued (the input ran far ahead): drop the oldest, keep about one block.
        if avail > INPUT_BACKLOG {
            let drop = avail - n;
            if let Ok(chunk) = self.input.read_chunk(drop) {
                chunk.commit_all();
            }
            avail = n;
            self.in_trim = 0;
        }
        self.in_low = self.in_low.min(avail);
        self.in_seen += n;
        if self.in_seen as f32 >= self.sr * 0.25 {
            self.in_trim = self.in_low.saturating_sub(n + INPUT_MARGIN);
            // What stays once the spare is gone.
            self.status
                .set_input_wait(self.in_low.saturating_sub(n).min(INPUT_MARGIN) as u32);
            self.in_low = usize::MAX;
            self.in_seen = 0;
        }
        if self.in_trim > 0 && avail > n {
            let big = (self.sr * 0.004) as usize;
            let drop = if self.in_trim > big { self.in_trim } else { 2 }
                .min(self.in_trim)
                .min(avail - n);
            if let Ok(chunk) = self.input.read_chunk(drop) {
                chunk.commit_all();
            }
            avail -= drop;
            self.in_trim -= drop;
        }
        if avail == 0 {
            return;
        }
        let k = avail.min(n);
        for i in 0..k {
            let Ok(frame) = self.input.pop() else { break };
            self.in_buf[i] = frame;
            self.in_len = i + 1;
        }
    }

    /// Input strips into the mix (monitored), the sends, the input stem and the REC ring.
    /// Runs after the block's buffers were cleared.
    fn mix_inputs(&mut self) {
        let k = self.in_len;
        if k == 0 {
            return;
        }
        // Keep the input near "now" (devices drift, streams start late): resync when far off.
        let now = self.frames;
        let slack = 4 * MAX_BLOCK as u64;
        let cursor = match self.in_cursor {
            Some(c) if c.abs_diff(now) <= slack => c,
            _ => now,
        };
        for si in 0..INPUT_STRIPS {
            let strip = self.strips[si];
            if !strip.on {
                continue;
            }
            let chain = !self.vocals[si].is_off();
            let fx = !self.voicefx[si].is_off();
            if fx {
                let mut held = [0u8; voicefx::HARMONY_VOICES];
                let n = self.synth.held_notes(&mut held);
                self.voicefx[si].set_keys(&held[..n]);
            }
            // The carrier's last k frames (the previous block's synth).
            let car0 = (self.carrier_w + CARRIER_RING - k) % CARRIER_RING;
            let mut reduction = 0.0f32;
            let drive = Drive::new(strip.drive);
            let g = strip.gain * drive_trim(strip.drive);
            let (li, ri) = (strip.left as usize, strip.right as usize);
            let mut peak = 0.0f32;
            let is_rec = si == self.rec_source;
            for i in 0..k {
                let f = &self.in_buf[i];
                let mut l = drive.process(f[li]) * g;
                let mut r = drive.process(f[ri]) * g;
                if chain {
                    (l, r) = self.vocals[si].process(l, r);
                    reduction = reduction.max(self.vocals[si].reduction);
                }
                if fx {
                    let c = self.carrier[(car0 + i) % CARRIER_RING];
                    (l, r) = self.voicefx[si].process(l, r, c);
                }
                peak = peak.max(l.abs()).max(r.abs());
                if strip.monitor {
                    let (ol, or) = (l * strip.out, r * strip.out);
                    self.dry_l[i] += ol;
                    self.dry_r[i] += or;
                    self.dsend_l[i] += ol * strip.delay;
                    self.dsend_r[i] += or * strip.delay;
                    self.rsend_l[i] += ol * strip.reverb;
                    self.rsend_r[i] += or * strip.reverb;
                }
                if self.stems_on {
                    self.stems[STEM_INPUT * MAX_BLOCK + i] += l;
                    self.stems[(STEM_INPUT + 1) * MAX_BLOCK + i] += r;
                }
                if is_rec {
                    self.input_ring.write(cursor + i as u64, l, r);
                }
            }
            self.status.push_input_peak(si, peak);
            self.status.push_input_reduction(si, reduction);
        }
        self.in_cursor = Some(cursor + k as u64);
    }

    fn render(&mut self, n: usize) {
        self.take_input(n);
        for buf in [
            &mut self.dry_l,
            &mut self.dry_r,
            &mut self.dsend_l,
            &mut self.dsend_r,
            &mut self.rsend_l,
            &mut self.rsend_r,
            &mut self.click_buf,
        ] {
            buf[..n].fill(0.0);
        }
        if self.stems_on {
            for c in 0..STEM_CHANNELS {
                self.stems[c * MAX_BLOCK..c * MAX_BLOCK + n].fill(0.0);
            }
        }
        self.mix_inputs();
        // Render voices up to each event, fire it, continue: hits land on the exact frame.
        self.schedule(n);
        let mut t = 0usize;
        for k in 0..self.sched_len {
            let e = self.sched[k];
            let f = (e.frame as usize).min(n);
            if f > t {
                self.render_voices(t, f);
                t = f;
            }
            self.now_frame = self.frames + f as u64;
            self.fire(e);
        }
        self.render_voices(t, n);
        // Keep the synth's sound for the vocoder, and clear it for the next block.
        for i in 0..n {
            self.carrier[self.carrier_w] = self.synth.carrier[i];
            self.carrier_w = (self.carrier_w + 1) % CARRIER_RING;
        }
        self.synth.carrier[..n].fill(0.0);
        self.now_frame = self.frames + n as u64;
        self.finish_notes();
        self.frames += n as u64;
        if self.transport.playing {
            self.transport.pos += n as f64;
        }
        self.render_master(n);
    }

    fn render_voices(&mut self, from: usize, to: usize) {
        if from >= to {
            return;
        }
        let dt = 1.0 / self.sr;
        for i in from..to {
            if self.click.env > 0.0005 {
                self.click.phase += self.click.freq * dt;
                self.click_buf[i] =
                    (self.click.phase * std::f32::consts::TAU).sin() * self.click.env;
                self.click.env *= 0.9985;
            }
        }

        let Engine {
            sr,
            pads,
            voices,
            dry_l,
            dry_r,
            dsend_l,
            dsend_r,
            rsend_l,
            rsend_r,
            attack_step,
            release_step,
            stems,
            stems_on,
            notices,
            frames,
            synth,
            ducker,
            duck_buf,
            ..
        } = self;
        let block_start = *frames;
        let ducking = ducker.is_active();
        if ducking {
            for d in &mut duck_buf[from..to] {
                *d = ducker.tick();
            }
        }
        for v in voices.iter_mut().filter(|v| v.active) {
            let pad = &pads[v.pad];
            let Some(sample) = pad.sample.as_deref() else {
                v.active = false;
                continue;
            };
            let src_l = sample.channel(0);
            let src_r = sample.channel(1);
            let last = src_l.len() - 1;
            let step = (sample.sample_rate / *sr) as f64 * 2f64.powf(pad.pitch as f64 / 12.0);
            let drive = Drive::new(pad.drive);
            let gain = pad.level * drive_trim(pad.drive);
            let (ds, rs) = (pad.delay_send, pad.reverb_send);
            let (pan_l, pan_r) = pan_gains(pad.pan);
            let gain = gain * v.vel;
            // Pads that duck aren't ducked themselves.
            let ducked = ducking && pad.duck == 0.0;
            // This pad's bank stem (left channel offset; right follows MAX_BLOCK later).
            let bank = (v.pad / 16) * 2 * MAX_BLOCK;
            let span = v.end - v.start;

            for i in from..to {
                if v.releasing {
                    v.env -= *release_step;
                    if v.env <= 0.0 {
                        v.active = false;
                        break;
                    }
                } else if v.env < 1.0 {
                    v.env = (v.env + *attack_step).min(1.0);
                }

                let i0 = v.pos as usize;
                let frac = (v.pos - i0 as f64) as f32;
                let i0 = i0.min(last);
                let i1 = (i0 + 1).min(last);
                let xl = src_l[i0] + (src_l[i1] - src_l[i0]) * frac;
                let xr = src_r[i0] + (src_r[i1] - src_r[i0]) * frac;
                let (xl, xr) = v.tone.process(xl, xr);
                let g = gain * v.env * if ducked { duck_buf[i] } else { 1.0 };
                let (yl, yr) = (drive.process(xl) * g * pan_l, drive.process(xr) * g * pan_r);
                dry_l[i] += yl;
                dry_r[i] += yr;
                if *stems_on {
                    stems[bank + i] += yl;
                    stems[bank + MAX_BLOCK + i] += yr;
                }
                if ds > 0.0 {
                    dsend_l[i] += yl * ds;
                    dsend_r[i] += yr * ds;
                }
                if rs > 0.0 {
                    rsend_l[i] += yl * rs;
                    rsend_r[i] += yr * rs;
                }

                if v.reverse {
                    v.pos -= step;
                    if v.pos < v.start {
                        if v.looping {
                            v.pos += span;
                            let _ = notices.push(Notice::LoopWrap {
                                pad: v.pad as u8,
                                frame: block_start + i as u64 + 1,
                            });
                        } else {
                            v.active = false;
                            break;
                        }
                    }
                } else {
                    v.pos += step;
                    if v.pos >= v.end {
                        if v.looping {
                            v.pos -= span;
                            let _ = notices.push(Notice::LoopWrap {
                                pad: v.pad as u8,
                                frame: block_start + i as u64 + 1,
                            });
                        } else {
                            v.active = false;
                            break;
                        }
                    }
                }
            }
        }
        // The synth renders into the same segments, so its notes can land on exact frames.
        let stem = if *stems_on {
            let (l, rest) = stems[STEM_SYNTH * MAX_BLOCK..].split_at_mut(MAX_BLOCK);
            Some((l, &mut rest[..MAX_BLOCK]))
        } else {
            None
        };
        synth.render(
            *sr,
            from,
            to,
            dry_l,
            dry_r,
            (dsend_l, dsend_r),
            (rsend_l, rsend_r),
            stem,
            ducking.then_some(&duck_buf[..]),
        );
    }

    fn render_master(&mut self, n: usize) {
        let mut peak = 0.0f32;
        for i in 0..n {
            let (dl, dr) = self.delay.process(self.dsend_l[i], self.dsend_r[i]);
            let (rl, rr) = self.reverb.process(self.rsend_l[i], self.rsend_r[i]);
            let l = self.dry_l[i] + dl * self.delay_return + rl * self.reverb_return;
            let r = self.dry_r[i] + dr * self.delay_return + rr * self.reverb_return;
            if self.stems_on {
                self.stems[STEM_DELAY * MAX_BLOCK + i] = dl * self.delay_return;
                self.stems[(STEM_DELAY + 1) * MAX_BLOCK + i] = dr * self.delay_return;
                self.stems[STEM_REVERB * MAX_BLOCK + i] = rl * self.reverb_return;
                self.stems[(STEM_REVERB + 1) * MAX_BLOCK + i] = rr * self.reverb_return;
            }
            let (l, r) = self.filter.process(l, r);
            let l = (self.crush.process(l) * self.volume).clamp(-1.0, 1.0);
            let r = (self.crush.process(r) * self.volume).clamp(-1.0, 1.0);
            peak = peak.max(l.abs()).max(r.abs());
            self.dry_l[i] = l;
            self.dry_r[i] = r;
        }
        // `frames` already counts this block: frame i of it is frames - n + i.
        let first = self.frames - n as u64;
        self.master_ring
            .write_block(first, &self.dry_l[..n], &self.dry_r[..n]);
        self.status.push_peak(peak);
    }

    fn publish_status(&self) {
        let mut mask = 0u64;
        let mut count = 0u32;
        for v in self.voices.iter().filter(|v| v.active) {
            count += 1;
            if !v.releasing {
                mask |= 1u64 << v.pad;
            }
        }
        self.status.set_active_pads(mask);
        self.status.set_voices(count);
        let bars = if self.transport.playing {
            (self.transport.pos.max(0.0) / self.bar_frames()) as f32
        } else {
            0.0
        };
        self.status
            .set_transport(self.transport.playing, bars, self.transport.bpm);
        // Where bar 1 started, on the engine's frame clock (for capture to find downbeats).
        let song_start = self.frames as f64 - self.transport.pos;
        self.status.set_grid(song_start, self.bar_frames());
    }

    /// Number of voices currently playing (including fading ones).
    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    /// Bytes of sample data held by pads.
    pub fn sample_memory_bytes(&self) -> usize {
        self.pads
            .iter()
            .filter_map(|p| p.sample.as_ref())
            .map(|s| s.memory_bytes())
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_with(sample: Vec<f32>) -> (Engine, EngineHandle) {
        let (mut e, h) = Engine::new(48000.0);
        e.apply(Command::SetSample(
            0,
            Some(Arc::new(Sample::mono("t", 48000.0, sample))),
        ));
        (e, h)
    }

    fn render(e: &mut Engine, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        e.process_interleaved(&mut out, 2);
        out
    }

    fn energy(buf: &[f32]) -> f32 {
        buf.iter().map(|x| x * x).sum()
    }

    #[test]
    fn silent_until_triggered() {
        let (mut e, _h) = engine_with(vec![0.5; 4800]);
        assert_eq!(energy(&render(&mut e, 512)), 0.0);
        e.apply(Command::PadDown(0));
        assert!(energy(&render(&mut e, 512)) > 1.0);
    }

    #[test]
    fn one_shot_ends_by_itself() {
        let (mut e, _h) = engine_with(vec![0.5; 1000]);
        e.apply(Command::PadDown(0));
        render(&mut e, 2048);
        assert_eq!(e.active_voices(), 0);
    }

    #[test]
    fn choke_keeps_one_voice_per_pad() {
        let (mut e, _h) = engine_with(vec![0.5; 48000]);
        for _ in 0..10 {
            e.apply(Command::PadDown(0));
            render(&mut e, 600); // longer than the release fade
        }
        assert_eq!(e.active_voices(), 1);
    }

    #[test]
    fn voice_pool_never_exceeds_limit() {
        let (mut e, _h) = Engine::new(48000.0);
        let s = Arc::new(Sample::mono("t", 48000.0, vec![0.1; 48000]));
        for p in 0..PADS {
            e.apply(Command::SetSample(p as u8, Some(s.clone())));
        }
        for p in 0..PADS {
            e.apply(Command::PadDown(p as u8));
        }
        e.apply(Command::PadDown(0)); // one more than the pool holds
        assert!(e.active_voices() <= MAX_VOICES);
        render(&mut e, 256);
    }

    #[test]
    fn gate_stops_on_release() {
        let (mut e, _h) = engine_with(vec![0.5; 48000]);
        e.apply(Command::SetMode(0, PadMode::Gate));
        e.apply(Command::PadDown(0));
        render(&mut e, 256);
        e.apply(Command::PadUp(0));
        render(&mut e, 1024);
        assert_eq!(e.active_voices(), 0);
    }

    #[test]
    fn loop_toggles_on_second_press() {
        let (mut e, _h) = engine_with(vec![0.5; 480]);
        e.apply(Command::SetMode(0, PadMode::Loop));
        e.apply(Command::PadDown(0));
        render(&mut e, 4800); // ten times the sample length
        assert_eq!(e.active_voices(), 1, "loop keeps playing");
        e.apply(Command::PadDown(0));
        render(&mut e, 1024);
        assert_eq!(e.active_voices(), 0, "second press stops it");
    }

    #[test]
    fn muted_pad_is_silent() {
        let (mut e, _h) = engine_with(vec![0.5; 4800]);
        e.apply(Command::SetPad(0, PadParam::Mute, 1.0));
        e.apply(Command::PadDown(0));
        assert_eq!(energy(&render(&mut e, 512)), 0.0);
    }

    #[test]
    fn reverse_starts_from_the_end() {
        let ramp: Vec<f32> = (0..4800).map(|i| i as f32 / 4800.0).collect();
        let (mut e, _h) = engine_with(ramp);
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        e.apply(Command::SetPad(0, PadParam::Level, 1.0));
        e.apply(Command::SetPad(0, PadParam::Reverse, 1.0));
        e.apply(Command::PadDown(0));
        let out = render(&mut e, 200);
        // After the 0.5 ms fade-in the reversed ramp is near the top and falling.
        assert!(out[100 * 2] > 0.9 && out[150 * 2] < out[100 * 2]);
    }

    #[test]
    fn replaced_samples_go_to_the_trash_queue() {
        let (mut e, mut h) = engine_with(vec![0.5; 100]);
        e.apply(Command::SetSample(
            0,
            Some(Arc::new(Sample::mono("new", 48000.0, vec![0.1; 100]))),
        ));
        match h.trash.pop().expect("old sample returned") {
            Garbage::Sample(old) => assert_eq!(old.name, "t"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn commands_arrive_through_the_queue() {
        let (mut e, mut h) = engine_with(vec![0.5; 4800]);
        h.commands.push(Command::PadDown(0)).unwrap();
        assert!(energy(&render(&mut e, 256)) > 0.0);
        assert_eq!(h.status.active_pads() & 1, 1);
        assert!(h.status.take_peak() > 0.0);
    }

    const SR: f32 = 48000.0;
    /// One bar at 120 BPM.
    const BAR: usize = 96000;

    fn frame8(l: f32, r: f32) -> [f32; INPUT_CHANNELS] {
        let mut f = [0.0; INPUT_CHANNELS];
        f[0] = l;
        f[1] = r;
        f
    }

    fn kit_engine() -> (Engine, EngineHandle) {
        let (mut e, h) = Engine::new(SR);
        for p in 0..16u8 {
            e.apply(Command::SetSample(
                p,
                Some(Arc::new(Sample::mono("s", SR, vec![0.3; 2000]))),
            ));
        }
        (e, h)
    }

    fn run_frames(e: &mut Engine, frames: usize, block: usize) {
        let mut out = vec![0.0; block * 2];
        let mut done = 0;
        while done < frames {
            let n = block.min(frames - done);
            e.process_interleaved(&mut out[..n * 2], 2);
            done += n;
        }
    }

    #[test]
    fn steps_play_on_the_beat() {
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(0b0001_0001_0001_0001))); // steps 1, 5, 9, 13
        e.apply(Command::Play);
        run_frames(&mut e, 1, 1);
        assert_eq!(e.triggers(), 1, "step 1 fires on the very first frame");
        run_frames(&mut e, BAR - 1, 128);
        assert_eq!(e.triggers(), 4, "four hits in one bar");
        run_frames(&mut e, BAR, 333);
        assert_eq!(e.triggers(), 8, "block size doesn't change the count");
    }

    #[test]
    fn step_lands_on_the_exact_frame() {
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(1 << 4))); // beat 2 = frame 24000
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        e.apply(Command::Play);
        run_frames(&mut e, 23_936, 128); // up to 64 frames before the beat
        let mut out = vec![0.0; 128 * 2];
        e.process_interleaved(&mut out, 2);
        let first = out
            .chunks(2)
            .position(|f| f[0].abs() > 0.0)
            .expect("hit in this block");
        assert_eq!(first, 64, "silent until exactly frame 24000");
    }

    #[test]
    fn patterns_switch_on_the_bar_line() {
        let (mut e, mut h) = kit_engine();
        e.apply(Command::SetProgram(Some(Box::new(
            pattern::compile("$: \"A1\"").unwrap(),
        ))));
        e.apply(Command::Play);
        run_frames(&mut e, BAR / 2, 128);
        // Send a new program mid-bar: the old one must finish the bar.
        e.apply(Command::SetProgram(Some(Box::new(
            pattern::compile("\n$: \"A2*2\"").unwrap(),
        ))));
        run_frames(&mut e, BAR / 2 + BAR, 128);
        let mut lines = Vec::new();
        while let Ok(n) = h.notices.pop() {
            if let Notice::Hit { key } = n {
                lines.push(key >> 16);
            }
        }
        assert_eq!(
            lines,
            vec![0, 1, 1],
            "bar 1 old pattern, bar 2 new pattern twice"
        );
        assert!(
            matches!(h.trash.pop(), Ok(Garbage::Program(_))),
            "old program returned to the control thread"
        );
    }

    #[test]
    fn swing_delays_odd_steps() {
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(1 << 1))); // step 2 at frame 6000
        e.apply(Command::SetSwing(1.0)); // + 0.66 of a step = 3960 frames
        e.apply(Command::Play);
        run_frames(&mut e, 6000 + 3959, 1);
        assert_eq!(e.triggers(), 0);
        run_frames(&mut e, 2, 1);
        assert_eq!(e.triggers(), 1);
    }

    #[test]
    fn record_hit_quantizes_to_the_nearest_step() {
        let (mut e, mut h) = kit_engine();
        e.apply(Command::Play);
        run_frames(&mut e, 6000 * 3 + 1000, 128); // just after step 4
        e.apply(Command::RecordHit(2));
        assert_eq!(e.steps(2), Steps::bar(1 << 3));
        assert_eq!(
            h.notices.pop().unwrap(),
            Notice::Steps {
                pad: 2,
                steps: Steps::bar(1 << 3)
            }
        );
        assert_eq!(e.triggers(), 1, "late hit plays immediately");
        run_frames(&mut e, 6000 * 2 - 2000, 128); // just before step 6
        e.apply(Command::RecordHit(2));
        assert_eq!(e.steps(2), Steps::bar((1 << 3) | (1 << 5)));
        assert_eq!(e.triggers(), 1, "early hit waits for the sequencer");
        run_frames(&mut e, 3000, 128);
        assert_eq!(e.triggers(), 2);
    }

    #[test]
    fn stop_silences_and_rewinds() {
        let (mut e, h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(0xFFFF)));
        e.apply(Command::Play);
        run_frames(&mut e, BAR / 3, 128);
        assert!(h.status.playing() && h.status.position() > 0.3);
        e.apply(Command::Stop);
        run_frames(&mut e, 2048, 128);
        assert_eq!(e.active_voices(), 0);
        assert!(!h.status.playing());
    }

    fn drain_midi(h: &mut EngineHandle) -> Vec<(u64, Vec<u8>)> {
        let mut v = Vec::new();
        while let Ok(m) = h.midi.pop() {
            v.push((m.frame, m.data().to_vec()));
        }
        v
    }

    #[test]
    fn pad_mapping_round_trips() {
        assert_eq!(pad_to_midi(0), (0, 36));
        assert_eq!(pad_to_midi(17), (1, 37));
        for p in 0..PADS {
            let (c, n) = pad_to_midi(p);
            assert_eq!(midi_to_pad(c, n), Some(p as u8));
        }
        assert_eq!(midi_to_pad(4, 36), None);
        assert_eq!(midi_to_pad(0, 52), None);
    }

    #[test]
    fn notes_follow_the_sound() {
        let (mut e, mut h) = kit_engine(); // 2000-frame samples
        run_frames(&mut e, 300, 100);
        e.apply(Command::PadDown(0)); // applied directly: stamped at the current frame
        run_frames(&mut e, 4000, 128);
        let m = drain_midi(&mut h);
        assert_eq!(
            m[0],
            (300, vec![0x90, 36, 114]),
            "note on with velocity from the level"
        );
        assert_eq!(m[1].1, vec![0x80, 36, 0]);
        assert!(
            m[1].0 >= 2300 && m[1].0 <= 2300 + 128,
            "note off when the sample ends: {}",
            m[1].0
        );
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn retrigger_closes_the_previous_note_first() {
        let (mut e, mut h) = kit_engine();
        e.apply(Command::PadDown(1));
        run_frames(&mut e, 64, 64);
        e.apply(Command::PadDown(1));
        run_frames(&mut e, 4000, 128);
        let m: Vec<Vec<u8>> = drain_midi(&mut h).into_iter().map(|(_, b)| b).collect();
        assert_eq!(
            m,
            vec![
                vec![0x90, 37, 114],
                vec![0x80, 37, 0],
                vec![0x90, 37, 114],
                vec![0x80, 37, 0]
            ]
        );
    }

    #[test]
    fn clock_sends_24_ticks_per_beat_with_start_and_stop() {
        let (mut e, mut h) = kit_engine();
        e.apply(Command::SetMidiOut {
            notes: false,
            clock: true,
        });
        e.apply(Command::Play);
        run_frames(&mut e, BAR, 256);
        e.apply(Command::Stop);
        let m = drain_midi(&mut h);
        assert_eq!(m[0].1, vec![0xF2, 0, 0]);
        assert_eq!(m[1].1, vec![0xFA]);
        let ticks: Vec<u64> = m
            .iter()
            .filter(|(_, b)| b == &vec![0xF8])
            .map(|(f, _)| *f)
            .collect();
        assert_eq!(ticks.len(), 96);
        assert_eq!(ticks[0], 0);
        assert_eq!(ticks[24], 24000, "beat 2 tick on the exact frame");
        assert_eq!(m.last().unwrap().1, vec![0xFC]);
    }

    #[test]
    fn timing_reference_round_trips() {
        let (_e, h) = Engine::new(SR);
        let t = Timing {
            frame: 48_000,
            nanos: 1_000_000_000,
            latency_nanos: 5_000_000,
        };
        h.status.set_timing(t);
        assert_eq!(h.status.timing(), t);
    }

    /// Drive the engine block by block from a simulated Link timeline.
    fn follow_frames(e: &mut Engine, frames: usize, block: usize, bpm: f64, beat0: f64) -> f64 {
        let mut out = vec![0.0; block * 2];
        let mut beat = beat0;
        let mut done = 0;
        while done < frames {
            let n = block.min(frames - done);
            e.follow(SyncPoint {
                bpm,
                beat,
                playing: true,
            });
            e.process_interleaved(&mut out[..n * 2], 2);
            beat += n as f64 / SR as f64 * bpm / 60.0;
            done += n;
        }
        beat
    }

    #[test]
    fn follow_starts_on_the_downbeat_at_the_link_tempo() {
        let (mut e, h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(0b0001_0001_0001_0001)));
        follow_frames(&mut e, 1, 1, 100.0, 0.0);
        assert!(h.status.playing());
        assert_eq!(h.status.bpm(), 100.0);
        assert_eq!(e.triggers(), 1, "step 1 on the first frame");
        // One bar at 100 BPM = 2.4 s = 115200 frames: 4 hits, then the next bar's first.
        follow_frames(&mut e, 115_200, 128, 100.0, 1.0 / SR as f64 * 100.0 / 60.0);
        assert_eq!(e.triggers(), 5);
    }

    #[test]
    fn follow_waits_for_a_quantized_start() {
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(1)));
        // Link starts half a beat from now (12000 frames at 120 BPM).
        let beat = follow_frames(&mut e, 11_904, 128, 120.0, -0.5);
        assert_eq!(e.triggers(), 0, "silent during the count-in");
        let mut out = vec![0.0; 256 * 2];
        e.follow(SyncPoint {
            bpm: 120.0,
            beat,
            playing: true,
        });
        e.process_interleaved(&mut out, 2);
        assert_eq!(e.triggers(), 1, "fires once Link reaches beat 0");
        let first = out
            .chunks(2)
            .position(|f| f[0].abs() > 0.0)
            .expect("hit in this block");
        assert_eq!(first, 96, "on the exact frame of beat 0");
    }

    #[test]
    fn follow_joins_mid_bar() {
        let (mut e, h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(1))); // step 1 only
        e.apply(Command::SetSteps(1, Steps::bar(1 << 8))); // step 9 = beat 2.0
        follow_frames(&mut e, 128, 128, 120.0, 2.0);
        assert_eq!(
            e.triggers(),
            1,
            "only step 9, not the downbeat that already passed"
        );
        assert!((h.status.position() - 0.5).abs() < 0.01);
    }

    #[test]
    fn drift_correction_never_fires_a_step_twice() {
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(0xFFFF))); // all 16 steps
                                                           // Link runs 0.3% slow against our clock and wobbles: the engine keeps easing back.
        let mut out = vec![0.0; 256];
        let mut beat = 0.0;
        for k in 0..((BAR * 4) / 128) {
            let wobble = if k % 7 == 0 { -0.004 } else { 0.0 };
            e.follow(SyncPoint {
                bpm: 120.0,
                beat: beat + wobble,
                playing: true,
            });
            e.process_interleaved(&mut out, 2);
            beat += 128.0 / SR as f64 * 2.0 * 0.997;
        }
        // About 4 bars × 0.997 of steps; each step exactly once (no repeats, no gaps).
        let t = e.triggers();
        assert!((63..=64).contains(&t), "got {t}");
    }

    #[test]
    fn follow_jumps_and_stops() {
        let (mut e, h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(1)));
        follow_frames(&mut e, 1280, 128, 120.0, 0.0);
        assert_eq!(e.triggers(), 1);
        // Someone moved the session two bars on: jump, and the next downbeat plays once.
        let beat = follow_frames(&mut e, 128, 128, 120.0, 11.99);
        assert!((h.status.position() - 3.0).abs() < 0.01);
        follow_frames(&mut e, 1280, 128, 120.0, beat);
        assert_eq!(e.triggers(), 2);
        e.follow(SyncPoint {
            bpm: 120.0,
            beat: 13.0,
            playing: false,
        });
        let mut out = vec![0.0; 256];
        e.process_interleaved(&mut out, 2);
        assert!(!h.status.playing());
    }

    #[test]
    fn starting_mid_song_sends_song_position_and_continue() {
        let (mut e, mut h) = kit_engine();
        e.apply(Command::SetMidiOut {
            notes: false,
            clock: true,
        });
        e.follow(SyncPoint {
            bpm: 120.0,
            beat: 4.0,
            playing: true,
        }); // bar 2 = 16 sixteenths
        let mut msgs = Vec::new();
        while let Ok(m) = h.midi.pop() {
            msgs.push(m.data().to_vec());
        }
        assert_eq!(msgs[0], vec![0xF2, 16, 0]);
        assert_eq!(msgs[1], vec![0xFB]);
    }

    #[test]
    fn master_ring_holds_the_output_by_frame_without_the_click() {
        let (mut e, h) = kit_engine();
        e.apply(Command::SetSteps(0, Steps::bar(1 << 4))); // a kick on beat 2 = frame 24000
        e.apply(Command::SetMetronome(true));
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        e.apply(Command::Play);
        run_frames(&mut e, 30_000, 256);
        let ring = &h.master_ring;
        assert_eq!(ring.written(), 30_000);
        let (l, _) = ring.read(23_990, 24_010).unwrap();
        assert!(
            l[..10].iter().all(|x| *x == 0.0),
            "silent before the kick (click not recorded)"
        );
        assert!(l[10..].iter().any(|x| *x != 0.0), "kick from frame 24000");
    }

    #[test]
    fn input_lands_on_the_engine_clock() {
        let (mut e, mut h) = kit_engine();
        run_frames(&mut e, 4096, 256); // the engine has been running a while
        for i in 0..256 {
            h.input.push(frame8(i as f32, 0.5)).unwrap();
        }
        run_frames(&mut e, 256, 256);
        let ring = &h.input_ring;
        assert_eq!(ring.written(), 4096 + 256, "written at the current frame");
        let (l, r) = ring.read(4096, 4096 + 256).unwrap();
        assert_eq!((l[0], l[255], r[3]), (0.0, 255.0, 0.5));
    }

    #[test]
    fn grid_points_at_bar_one() {
        let (mut e, h) = kit_engine();
        run_frames(&mut e, 10_000, 500);
        e.apply(Command::Play);
        run_frames(&mut e, 5_000, 500);
        assert_eq!(h.status.song_start(), 10_000.0);
        assert_eq!(h.status.bar_frames(), 96_000.0);
        // Following Link through a count-in: bar 1 is still ahead.
        let (mut e, h) = kit_engine();
        run_frames(&mut e, 1_000, 500);
        e.follow(SyncPoint {
            bpm: 120.0,
            beat: -1.0,
            playing: true,
        });
        run_frames(&mut e, 500, 500);
        assert!(
            (h.status.song_start() - (1_000.0 + 24_000.0)).abs() < 1.0,
            "{}",
            h.status.song_start()
        );
    }

    #[test]
    fn stems_put_each_bank_and_the_returns_on_their_own_outputs() {
        let (mut e, _h) = Engine::new(SR);
        let s = Arc::new(Sample::mono("s", SR, vec![0.5; 4000]));
        e.apply(Command::SetSample(16, Some(s.clone()))); // B1
        e.apply(Command::SetSample(0, Some(s))); // A1
        e.apply(Command::SetPad(16, PadParam::DelaySend, 1.0));
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        let ch = 16;
        let mut out = vec![0.0; 256 * ch];
        let frame = |out: &[f32], f: usize, c: usize| out[f * ch + c];
        // Off: nothing above the master pair.
        e.apply(Command::PadDown(16));
        e.process_interleaved(&mut out, ch);
        assert!(frame(&out, 100, 0) != 0.0);
        assert!((2..16).all(|c| frame(&out, 100, c) == 0.0));
        // On: B1 on bank B (channels 5–6 = index 4–5), nothing on bank A.
        e.apply(Command::SetStems(true));
        let mut delay_heard = false;
        // The delay is 3/16 of a bar: 18 000 frames at 120 BPM.
        for _ in 0..100 {
            e.process_interleaved(&mut out, ch);
            assert!((0..256).all(|f| frame(&out, f, 2) == 0.0), "bank A silent");
            delay_heard |= (0..256).any(|f| frame(&out, f, 10).abs() > 1e-4);
        }
        e.apply(Command::PadDown(16));
        e.process_interleaved(&mut out, ch);
        assert!(
            (frame(&out, 200, 4) - 0.5 * 0.9).abs() < 0.05,
            "bank B stem: {}",
            frame(&out, 200, 4)
        );
        assert_eq!(
            frame(&out, 200, 4),
            frame(&out, 200, 5),
            "mono sample: both sides"
        );
        assert!(delay_heard, "delay return stem (channels 11–12)");
        // A1 now: bank A stem only.
        e.apply(Command::StopAll);
        for _ in 0..4 {
            e.process_interleaved(&mut out, ch);
        }
        e.apply(Command::PadDown(0));
        e.process_interleaved(&mut out, ch);
        assert!(frame(&out, 200, 2) > 0.3 && frame(&out, 200, 4).abs() < 1e-6);
    }

    /// A sung "ah" at `hz` (pulses through two formants), loud like a real mic.
    fn sung(hz: f32, frames: usize) -> Vec<f32> {
        use crate::dsp::{Biquad, FilterKind};
        let mut f1 = Biquad::new(FilterKind::BandPass, SR, 700.0, 4.0);
        let mut f2 = Biquad::new(FilterKind::BandPass, SR, 1200.0, 5.0);
        let mut ph = 0.0f32;
        (0..frames)
            .map(|_| {
                ph += hz / SR;
                let p = if ph >= 1.0 {
                    ph -= 1.0;
                    1.0
                } else {
                    0.0
                };
                (f1.process(p) + f2.process(p)) * 5.0
            })
            .collect()
    }

    /// Run `voice` through strip 1 (monitored, mono channel 1); returns the master's left.
    fn through_strip(e: &mut Engine, h: &mut EngineHandle, voice: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0; 256 * 2];
        let mut left = Vec::new();
        for chunk in voice.chunks(256) {
            for &x in chunk {
                let mut f = [0.0; INPUT_CHANNELS];
                f[0] = x;
                h.input.push(f).unwrap();
            }
            e.process_interleaved(&mut out[..chunk.len() * 2], 2);
            left.extend(out[..chunk.len() * 2].iter().step_by(2));
        }
        left
    }

    /// Pitch by the first strong autocorrelation dip (cumulative mean normalized, like YIN).
    fn pitch_hz(x: &[f32]) -> f32 {
        let sr = SR;
        let (lo, hi) = ((sr / 1000.0) as usize, (sr / 60.0) as usize);
        let w = 2048.min(x.len() - hi - 1);
        let mut d = vec![1.0f32; hi + 2];
        let mut run = 0.0;
        for tau in 1..=hi + 1 {
            let s: f32 = (0..w).map(|j| (x[j] - x[j + tau]).powi(2)).sum();
            run += s;
            d[tau] = s * tau as f32 / run.max(1e-12);
        }
        let mut t = (lo..hi).find(|&t| d[t] < 0.2).unwrap_or(lo);
        while t + 1 < hi && d[t + 1] < d[t] {
            t += 1;
        }
        let (a, b, c) = (d[t - 1], d[t], d[t + 1]);
        let den = a - 2.0 * b + c;
        let shift = if den.abs() > 1e-12 {
            0.5 * (a - c) / den
        } else {
            0.0
        };
        sr / (t as f32 + shift.clamp(-1.0, 1.0))
    }

    #[test]
    fn a_strip_with_hard_tune_and_a_vocoder_played_from_the_synth() {
        let (mut e, mut h) = Engine::new(SR);
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        e.apply(Command::SetMaster(MasterParam::DelayReturn, 0.0));
        e.apply(Command::SetMaster(MasterParam::ReverbReturn, 0.0));
        let strip = |voice: voicefx::VoiceParams| InputStrip {
            on: true,
            left: 0,
            right: 0,
            monitor: true,
            voice,
            ..InputStrip::default()
        };
        // Hard tune, C major: a voice at 227 Hz comes out at A3 (220 Hz).
        e.apply(Command::SetInputStrip(
            0,
            strip(voicefx::VoiceParams {
                tune: 1.0,
                scale: 1,
                ..Default::default()
            }),
        ));
        let out = through_strip(&mut e, &mut h, &sung(227.0, 48_000));
        let hz = pitch_hz(&out[24_000..]);
        assert!((hz / 220.0 - 1.0).abs() < 0.02, "tuned to {hz} Hz");

        // Vocoder from the synth: a bright saw holding A2 (110 Hz), turned all the way down
        // (the vocoder still hears it); the voice sings at 300 Hz.
        e.apply(Command::SetSynth(synth::SynthParams {
            wave1: crate::dsp::Wave::Saw,
            osc2: 0.0,
            sub: 0.0,
            cutoff: 1.0,
            env_amount: 0.0,
            level: 0.0,
            ..Default::default()
        }));
        e.apply(Command::SetInputStrip(
            0,
            strip(voicefx::VoiceParams {
                vocoder: 1.0,
                ..Default::default()
            }),
        ));
        e.apply(Command::NoteOn {
            note: 45,
            velocity: 127,
        });
        let out = through_strip(&mut e, &mut h, &sung(300.0, 24_000));
        let hz = pitch_hz(&out[8_000..]);
        assert!((hz / 110.0 - 1.0).abs() < 0.05, "vocoder at {hz} Hz");
        let rms = (out[8_000..].iter().map(|x| x * x).sum::<f32>() / 16_000.0).sqrt();
        assert!(rms > 0.02, "vocoder level {rms}");
    }

    #[test]
    fn monitoring_latency_settles_near_one_block() {
        // Input arrives 512 frames at a time; output runs 256-frame blocks. The input opened
        // with 100 ms already queued, and its clock runs 0.5% fast. The queue must come down
        // to about one input chunk and stay there, with every block getting a full block.
        let (mut e, mut h) = Engine::new(SR);
        e.apply(Command::SetInputStrip(
            0,
            InputStrip {
                on: true,
                left: 0,
                right: 0,
                monitor: true,
                ..InputStrip::default()
            },
        ));
        let mut out = vec![0.0; 256 * 2];
        let push = |h: &mut EngineHandle, frames: usize| {
            for _ in 0..frames {
                let mut f = [0.0; INPUT_CHANNELS];
                f[0] = 0.5;
                h.input.push(f).unwrap();
            }
        };
        push(&mut h, 4_800);
        let mut owed = 0.0f64;
        let mut most_queued = 0;
        // The queue's capacity is twice the backlog; the producer sees the free part.
        let queued = |h: &EngineHandle| 2 * INPUT_BACKLOG - h.input.slots();
        for block in 0..(10 * 48_000 / 256) {
            // The input device's callbacks: 512 frames every other block, 0.5% extra.
            owed += 256.0 * 1.005;
            if block % 2 == 1 {
                let n = owed as usize;
                push(&mut h, n);
                owed -= n as f64;
            }
            let waiting = queued(&h);
            e.process_interleaved(&mut out, 2);
            if block > 48_000 / 256 {
                // Settled (after a second): full blocks only, and little waiting.
                assert_eq!(e.in_len, 256, "block {block} got {} frames", e.in_len);
                most_queued = most_queued.max(waiting);
            }
        }
        // At most one input chunk + one block + the margin (and the drift in between).
        assert!(
            most_queued <= 512 + 256 + INPUT_MARGIN + 16,
            "{most_queued} frames queued"
        );
    }

    #[test]
    fn a_strips_out_level_sets_how_much_reaches_the_master_only() {
        let (mut e, mut h) = Engine::new(SR);
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        e.apply(Command::SetMaster(MasterParam::DelayReturn, 0.0));
        e.apply(Command::SetMaster(MasterParam::ReverbReturn, 0.0));
        e.apply(Command::SetStems(true));
        let mut run = |e: &mut Engine, out_level: f32| {
            e.apply(Command::SetInputStrip(
                0,
                InputStrip {
                    on: true,
                    left: 0,
                    right: 0,
                    monitor: true,
                    out: out_level,
                    ..InputStrip::default()
                },
            ));
            let mut out = vec![0.0; 256 * 18];
            for _ in 0..8 {
                for _ in 0..256 {
                    let mut f = [0.0; INPUT_CHANNELS];
                    f[0] = 0.25;
                    h.input.push(f).unwrap();
                }
                e.process_interleaved(&mut out, 18);
            }
            // Master left (output 1) and the input stem left (output 17), last frame.
            (out[255 * 18], out[255 * 18 + 16])
        };
        let (master, stem) = run(&mut e, 1.0);
        assert!(
            (master - 0.25).abs() < 1e-3 && (stem - 0.25).abs() < 1e-3,
            "{master} {stem}"
        );
        let (master, stem) = run(&mut e, 0.5);
        assert!(
            (master - 0.125).abs() < 1e-3,
            "half to the master: {master}"
        );
        assert!((stem - 0.25).abs() < 1e-3, "the stem is untouched: {stem}");
        let (master, _) = run(&mut e, 0.0);
        assert!(master.abs() < 1e-6);
    }

    #[test]
    fn input_strips_monitor_feed_the_stem_and_choose_what_rec_records() {
        let (mut e, mut h) = Engine::new(SR);
        e.apply(Command::SetMaster(MasterParam::Volume, 1.0));
        e.apply(Command::SetMaster(MasterParam::DelayReturn, 0.0));
        e.apply(Command::SetMaster(MasterParam::ReverbReturn, 0.0));
        // Strip 1: mono interface channel 3 at half gain, monitored. Strip 2: channels 5–6.
        e.apply(Command::SetInputStrip(
            0,
            InputStrip {
                on: true,
                left: 2,
                right: 2,
                gain: 0.5,
                monitor: true,
                ..InputStrip::default()
            },
        ));
        e.apply(Command::SetInputStrip(
            1,
            InputStrip {
                on: true,
                left: 4,
                right: 5,
                ..InputStrip::default()
            },
        ));
        e.apply(Command::SetRecSource(1));
        e.apply(Command::SetStems(true));
        let ch = 18;
        let mut out = vec![0.0; 256 * ch];
        for _ in 0..4 {
            for _ in 0..256 {
                let mut f = [0.0; INPUT_CHANNELS];
                f[2] = 0.8; // mic on channel 3
                f[4] = 0.1; // synth L on channel 5
                f[5] = -0.1;
                h.input.push(f).unwrap();
            }
            e.process_interleaved(&mut out, ch);
        }
        let at = |out: &[f32], f: usize, c: usize| out[f * ch + c];
        assert!(
            (at(&out, 100, 0) - 0.4).abs() < 1e-3 && (at(&out, 100, 1) - 0.4).abs() < 1e-3,
            "monitored mic on both sides: {}",
            at(&out, 100, 0)
        );
        assert!(
            (at(&out, 100, 16) - 0.5).abs() < 1e-3,
            "input stem carries both strips (mic 0.4 + synth 0.1): {}",
            at(&out, 100, 16)
        );
        let peaks = h.status.take_input_peaks();
        assert!(
            (peaks[0] - 0.4).abs() < 1e-3 && (peaks[1] - 0.1).abs() < 1e-3,
            "{peaks:?}"
        );
        let ring = &h.input_ring;
        let (l, r) = ring.read(ring.written() - 10, ring.written()).unwrap();
        assert!(
            l.iter().all(|x| (x - 0.1).abs() < 1e-6) && r.iter().all(|x| (x + 0.1).abs() < 1e-6),
            "REC records strip 2 only"
        );
        // Monitoring off: gone from the master, still on the stem.
        e.apply(Command::SetInputStrip(
            0,
            InputStrip {
                on: true,
                left: 2,
                right: 2,
                gain: 0.5,
                monitor: false,
                ..InputStrip::default()
            },
        ));
        for _ in 0..256 {
            let mut f = [0.0; INPUT_CHANNELS];
            f[2] = 0.8;
            h.input.push(f).unwrap();
        }
        e.process_interleaved(&mut out, ch);
        assert!(at(&out, 100, 0).abs() < 1e-6 && (at(&out, 100, 16) - 0.4).abs() < 1e-3);
    }

    #[test]
    fn loops_report_each_new_pass_and_overdubs_swap_without_stopping() {
        let (mut e, mut h) = Engine::new(SR);
        e.apply(Command::SetSample(
            3,
            Some(Arc::new(Sample::mono("loop", SR, vec![0.2; 1000]))),
        ));
        e.apply(Command::SetMode(3, PadMode::Loop));
        run_frames(&mut e, 100, 100);
        e.apply(Command::PadDown(3)); // starts at frame 100
        run_frames(&mut e, 2_500, 256);
        let wraps: Vec<u64> = std::iter::from_fn(|| h.notices.pop().ok())
            .filter_map(|n| match n {
                Notice::LoopWrap { pad: 3, frame } => Some(frame),
                _ => None,
            })
            .collect();
        assert_eq!(
            wraps,
            vec![1100, 2100],
            "a new pass every 1000 frames from the start"
        );
        // Same length: the loop keeps playing (now louder); different length: it stops.
        e.apply(Command::SwapSample(
            3,
            Arc::new(Sample::mono("dub", SR, vec![0.6; 1000])),
        ));
        let mut out = vec![0.0; 512];
        e.process_interleaved(&mut out, 2);
        assert_eq!(e.active_voices(), 1);
        assert!(
            (out[200] - 0.6 * 0.9 * 0.85).abs() < 1e-3,
            "level x master volume: {}",
            out[200]
        );
        assert!(
            matches!(h.trash.pop(), Ok(Garbage::Sample(_))),
            "old sample freed off the audio thread"
        );
        e.apply(Command::SwapSample(
            3,
            Arc::new(Sample::mono("other", SR, vec![0.6; 500])),
        ));
        e.process_interleaved(&mut out, 2);
        assert_eq!(e.active_voices(), 0);
    }

    #[test]
    fn synth_notes_play_through_the_master_and_stop_all_releases_them() {
        let (mut e, _h) = Engine::new(SR);
        e.apply(Command::NoteOn {
            note: 57,
            velocity: 110,
        });
        let mut out = vec![0.0; 1024];
        e.process_interleaved(&mut out, 2);
        assert!(out.iter().any(|x| x.abs() > 0.01));
        assert_eq!(e.synth.active_voices(), 1);
        e.apply(Command::StopAll);
        for _ in 0..200 {
            e.process_interleaved(&mut out, 2);
        }
        assert_eq!(e.synth.active_voices(), 0);
    }

    #[test]
    fn synth_patterns_start_on_the_beat_and_release_after_their_slot() {
        let (mut e, mut h) = kit_engine();
        e.apply(Command::SetProgram(Some(Box::new(
            pattern::compile("$: synth \"[c4,e4] ~\"").unwrap(),
        ))));
        e.apply(Command::Play);
        run_frames(&mut e, 1, 1);
        assert_eq!(e.synth.held_voices(), 2, "the chord starts on frame 0");
        run_frames(&mut e, BAR / 2 - 2, 1);
        assert_eq!(e.synth.held_voices(), 2, "held through its half bar");
        run_frames(&mut e, 1, 1);
        assert_eq!(
            e.synth.held_voices(),
            0,
            "released exactly half a bar later"
        );
        let mut keys = Vec::new();
        while let Ok(n) = h.notices.pop() {
            if let Notice::Hit { key } = n {
                keys.push(key);
            }
        }
        assert_eq!(keys, vec![11, 14], "both notes light up in the code");
        // Next bar (its downbeat is the next frame): again.
        run_frames(&mut e, BAR / 2 + 64, 64);
        assert_eq!(e.synth.held_voices(), 2);
    }

    #[test]
    fn the_synth_has_its_own_stem() {
        let (mut e, _h) = Engine::new(SR);
        e.apply(Command::SetStems(true));
        e.apply(Command::NoteOn {
            note: 57,
            velocity: 110,
        });
        let ch = 2 + STEM_CHANNELS;
        let mut out = vec![0.0; 512 * ch];
        e.process_interleaved(&mut out, ch);
        let energy = |c: usize| out.chunks(ch).map(|f| f[c].abs()).sum::<f32>();
        let synth = STEM_LAYOUT.iter().position(|s| *s == "Synth").unwrap();
        assert!(
            energy(2 + 2 * synth) > 1.0 && energy(2 + 2 * synth + 1) > 1.0,
            "on its stem"
        );
        for (k, name) in STEM_LAYOUT.iter().enumerate().filter(|(k, _)| *k != synth) {
            // No sends, no pads: every other stem must be empty.
            assert_eq!(energy(2 + 2 * k), 0.0, "{name} stays empty");
        }
        // Dry synth, no master effects: the stem matches the master.
        let f = out.chunks(ch).nth(300).unwrap();
        assert!(
            (f[0] - f[2 + 2 * synth] * 0.85).abs() < 1e-4,
            "master = stem × master volume"
        );
    }

    #[test]
    fn pad_filter_and_eq_shape_the_sound_and_reach_playing_voices() {
        // A loud 6 kHz tone on A1, looping.
        let tone: Vec<f32> = (0..48_000)
            .map(|i| 0.5 * (2.0 * std::f32::consts::PI * 6000.0 * i as f32 / SR).sin())
            .collect();
        let (mut e, _h) = Engine::new(SR);
        e.apply(Command::SetSample(
            0,
            Some(Arc::new(Sample::mono("Tone", SR, tone))),
        ));
        e.apply(Command::SetMode(0, PadMode::Loop));
        e.apply(Command::PadDown(0));
        let level = |e: &mut Engine| {
            let out = render(e, 4800);
            out.iter().skip(2400).fold(0.0f32, |a, x| a.max(x.abs()))
        };
        let open = level(&mut e);
        // Turned while it plays: the high shelf cut reaches the voice already sounding.
        e.apply(Command::SetPad(0, PadParam::High, -24.0));
        let cut = level(&mut e);
        // 6 kHz sits just above the 5 kHz shelf corner: well down, not yet the full -24 dB.
        assert!(cut < open * 0.25, "high cut: {cut} vs {open}");
        // Back to flat, then the low-pass filter darkens it instead.
        e.apply(Command::SetPad(0, PadParam::High, 0.0));
        e.apply(Command::SetPad(0, PadParam::Filter, 0.2));
        let dark = level(&mut e);
        assert!(dark < open * 0.1, "low-pass: {dark}");
        // Middle = off: as before.
        e.apply(Command::SetPad(0, PadParam::Filter, 0.5));
        assert!((level(&mut e) - open).abs() < open * 0.02);
        // New hits start from the pad's settings (one shot: a second hit on a loop stops it).
        e.apply(Command::SetMode(0, PadMode::OneShot));
        e.apply(Command::SetPad(0, PadParam::High, 9.0));
        render(&mut e, 4800);
        e.apply(Command::PadDown(0));
        assert!(
            level(&mut e) > open * 1.5,
            "high shelf boost on the new voice"
        );
    }

    #[test]
    fn a_strip_vocal_chain_shapes_what_is_heard_recorded_and_stemmed() {
        let (mut e, mut h) = Engine::new(SR);
        e.apply(Command::SetStems(true));
        e.apply(Command::SetInputStrip(
            0,
            InputStrip {
                on: true,
                monitor: true,
                vocal: vocal::VocalParams {
                    comp: 1.0,
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        let ch = 2 + STEM_CHANNELS;
        let mut out = vec![0.0; 256 * ch];
        let mut peak_out = 0.0f32;
        for b in 0..80 {
            for i in 0..256 {
                let x =
                    0.9 * (2.0 * std::f32::consts::PI * 200.0 * (b * 256 + i) as f32 / SR).sin();
                h.input.push(frame8(x, x)).unwrap();
            }
            e.process_interleaved(&mut out, ch);
            if b > 60 {
                peak_out = out
                    .chunks(ch)
                    .fold(peak_out, |a, f| a.max(f[2 + 2 * 7].abs()));
            }
        }
        // −1 dB in, compressed hard: well below on the input stem (17–18)…
        assert!(peak_out < 0.6 && peak_out > 0.05, "compressed: {peak_out}");
        // …and the strip reports how much.
        let gr = h.status.take_input_reduction()[0];
        assert!(gr > 6.0, "reduction {gr} dB");
        assert_eq!(
            h.status.take_input_reduction()[1],
            0.0,
            "other strips: none"
        );
    }

    #[test]
    fn a_ducking_pad_pushes_the_others_down_but_not_itself() {
        let (mut e, _h) = Engine::new(SR);
        // A2: a steady loop. A1: a short hit that ducks by 80%.
        e.apply(Command::SetSample(
            1,
            Some(Arc::new(Sample::mono("Pad", SR, vec![0.5; 48_000]))),
        ));
        e.apply(Command::SetMode(1, PadMode::Loop));
        e.apply(Command::SetSample(
            0,
            Some(Arc::new(Sample::mono("Kick", SR, vec![0.0; 480]))),
        ));
        e.apply(Command::SetPad(0, PadParam::Duck, 0.8));
        e.apply(Command::SetBpm(120.0));
        e.apply(Command::PadDown(1));
        let steady = render(&mut e, 2400)[4000];
        e.apply(Command::PadDown(0));
        let out = render(&mut e, 14_000);
        let at = |f: usize| out[f * 2];
        assert!(
            (at(200) - steady * 0.2).abs() < 0.01,
            "ducked to 20%: {} vs {}",
            at(200),
            steady
        );
        assert!(at(6000) > at(200) && at(6000) < steady, "coming back");
        assert!((at(13_000) - steady).abs() < 1e-4, "back after half a beat");
        // The ducking pad itself isn't ducked.
        e.apply(Command::SetPad(1, PadParam::Duck, 0.5));
        e.apply(Command::PadDown(0));
        let out = render(&mut e, 400);
        assert!(
            (out[300 * 2] - steady).abs() < 1e-4,
            "A2 ducks now, so it isn't ducked"
        );
    }

    #[test]
    fn pan_is_smooth_and_unity_at_the_centre() {
        let close =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        assert!(
            close(pan_gains(0.0), (1.0, 1.0)),
            "centre: as loud as before"
        );
        assert!(close(pan_gains(-1.0), (1.0, 0.0)) && close(pan_gains(1.0), (0.0, 1.0)));
        let (l, r) = pan_gains(0.5);
        assert!(
            r == 1.0 && l > 0.5 && l < 0.6,
            "half right: left eased down ({l})"
        );
        assert_eq!(pan_gains(7.0), pan_gains(1.0), "kept in range");
    }

    #[test]
    fn a_panned_pad_moves_across_the_stereo_field() {
        let (mut e, _h) = Engine::new(SR);
        e.apply(Command::SetSample(
            0,
            Some(Arc::new(Sample::mono("s", SR, vec![0.5; 4000]))),
        ));
        let at = |e: &mut Engine, pan: f32| {
            e.apply(Command::SetPad(0, PadParam::Pan, pan));
            e.apply(Command::PadDown(0));
            let out = render(e, 2000);
            (out[1500 * 2], out[1500 * 2 + 1])
        };
        let (cl, cr) = at(&mut e, 0.0);
        assert!(cl > 0.1 && (cl - cr).abs() < 1e-6, "centre: equal");
        let (l, r) = at(&mut e, -1.0);
        assert!(
            (l - cl).abs() < 1e-6 && r == 0.0,
            "hard left: right silent, left unchanged"
        );
        let (l, r) = at(&mut e, 0.5);
        assert!((r - cr).abs() < 1e-6 && l < cl * 0.6, "half right");
    }

    #[test]
    fn a_32_step_pad_plays_its_second_bar_on_odd_bars() {
        let (mut e, _h) = kit_engine();
        // Only step 21 (bar 2, beat 2).
        e.apply(Command::SetSteps(
            0,
            Steps {
                bits: 1 << 20,
                len: 32,
                ..Steps::default()
            },
        ));
        e.apply(Command::Play);
        let mut per_bar = Vec::new();
        for _ in 0..4 {
            let before = e.triggers();
            run_frames(&mut e, BAR, 256);
            per_bar.push(e.triggers() - before);
        }
        assert_eq!(per_bar, vec![0, 1, 0, 1]);
        // The same bits with 16 steps: step 21 doesn't exist, so nothing plays.
        e.apply(Command::SetSteps(
            0,
            Steps {
                bits: 1 << 20,
                len: 16,
                ..Steps::default()
            },
        ));
        assert_eq!(e.steps(0).bits, 0, "steps past the length are cleared");
    }

    #[test]
    fn step_velocity_and_hit_velocity_set_the_loudness() {
        let peak_of = |out: &[f32]| out.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        // Step velocity: step 1 full, step 9 at level 5 (half).
        let (mut e, _h) = kit_engine();
        let mut st = Steps::bar(1 | 1 << 8);
        st.vel[8] = 5;
        e.apply(Command::SetSteps(0, st));
        e.apply(Command::Play);
        let out = render(&mut e, BAR);
        let full = peak_of(&out[..2 * 1500]);
        let half = peak_of(&out[2 * (BAR / 2)..2 * (BAR / 2 + 1500)]);
        assert!(
            (half / full - 0.5).abs() < 0.01,
            "level 5 = half: {half} vs {full}"
        );
        // MIDI-style hit velocity.
        let (mut e, _h) = kit_engine();
        e.apply(Command::PadDown(0));
        let full = peak_of(&render(&mut e, 1500));
        render(&mut e, 4000);
        e.apply(Command::PadHit {
            pad: 0,
            velocity: 0.25,
        });
        let soft = peak_of(&render(&mut e, 1500));
        assert!(
            (soft / full - 0.25).abs() < 0.01,
            "velocity 0.25: {soft} vs {full}"
        );
        // Velocity in code.
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetProgram(Some(Box::new(
            pattern::compile("$: \"A1 A1:0.4\"").unwrap(),
        ))));
        e.apply(Command::Play);
        let out = render(&mut e, BAR);
        let full = peak_of(&out[..2 * 1500]);
        let soft = peak_of(&out[2 * (BAR / 2)..2 * (BAR / 2 + 1500)]);
        assert!((soft / full - 0.4).abs() < 0.01, "A1:0.4: {soft} vs {full}");
    }

    #[test]
    fn step_recording_on_a_32_step_pad_lands_in_the_right_bar() {
        let (mut e, _h) = kit_engine();
        e.apply(Command::SetSteps(
            2,
            Steps {
                len: 32,
                ..Steps::default()
            },
        ));
        e.apply(Command::Play);
        run_frames(&mut e, BAR + BAR / 4, 128); // bar 2, beat 2
        e.apply(Command::RecordHit(2));
        assert_eq!(e.steps(2).bits, 1 << 20, "step 21 of 32");
    }
}
