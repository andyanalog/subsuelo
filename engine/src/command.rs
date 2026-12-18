use std::sync::Arc;

use crate::pattern::Program;
use crate::Sample;

/// How a pad responds to being pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadMode {
    /// Plays to the end of the region.
    #[default]
    OneShot,
    /// Plays while held.
    Gate,
    /// Loops until pressed again.
    Loop,
}

impl PadMode {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "oneshot" => Some(Self::OneShot),
            "gate" => Some(Self::Gate),
            "loop" => Some(Self::Loop),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::OneShot => "oneshot",
            Self::Gate => "gate",
            Self::Loop => "loop",
        }
    }
}

/// Per-pad settings that can change while sounds play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadParam {
    /// 0..1
    Level,
    /// Semitones, -24..24
    Pitch,
    /// 0..1
    Drive,
    /// Send to the delay, 0..1
    DelaySend,
    /// Send to the reverb, 0..1
    ReverbSend,
    /// > 0.5 = reversed
    Reverse,
    /// > 0.5 = muted
    Mute,
    /// Region start, 0..1 of the sample
    Start,
    /// Region end, 0..1 of the sample
    End,
    /// DJ filter 0..1 (0.5 = off, below = low-pass, above = high-pass)
    Filter,
    /// EQ bands in dB, -24..12 (0 = flat)
    Low,
    Mid,
    High,
    /// Sidechain: a hit on this pad ducks everything else by this much, 0..1 (0 = off)
    Duck,
    /// Stereo position, -1 (left) … 0 (centre) … 1 (right)
    Pan,
}

impl PadParam {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "level" => Self::Level,
            "pitch" => Self::Pitch,
            "drive" => Self::Drive,
            "delay" => Self::DelaySend,
            "reverb" => Self::ReverbSend,
            "reverse" => Self::Reverse,
            "mute" => Self::Mute,
            "start" => Self::Start,
            "end" => Self::End,
            "filter" => Self::Filter,
            "low" => Self::Low,
            "mid" => Self::Mid,
            "high" => Self::High,
            "duck" => Self::Duck,
            "pan" => Self::Pan,
            _ => return None,
        })
    }
}

/// Master section settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MasterParam {
    /// 0..1: below 0.47 low-pass, above 0.53 high-pass, between = off
    Filter,
    /// 0..1: 0 = off, 1 = 3 bits
    Crush,
    /// Delay return level, 0..1
    DelayReturn,
    /// Reverb return level, 0..1
    ReverbReturn,
    /// Delay feedback, 0..0.9
    Feedback,
    /// Output volume, 0..1
    Volume,
}

impl MasterParam {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "filter" => Self::Filter,
            "crush" => Self::Crush,
            "delay" => Self::DelayReturn,
            "reverb" => Self::ReverbReturn,
            "feedback" => Self::Feedback,
            "volume" => Self::Volume,
            _ => return None,
        })
    }
}

/// Messages from the control side to the audio thread, sent through a lock-free queue.
/// Pads are numbered 0..64 (bank A = 0..16, B = 16..32, ...).
#[derive(Debug)]
pub enum Command {
    PadDown(u8),
    /// A hit with a velocity, 0..1 (MIDI notes).
    PadHit {
        pad: u8,
        velocity: f32,
    },
    PadUp(u8),
    SetPad(u8, PadParam, f32),
    SetMode(u8, PadMode),
    SetMaster(MasterParam, f32),
    SetBpm(f32),
    /// Replace a pad's sample. The previous one comes back on the trash queue.
    SetSample(u8, Option<Arc<Sample>>),
    /// Replace a pad's sample with one of the same length (an overdub) without stopping the
    /// voices playing it. A different length behaves like `SetSample`.
    SwapSample(u8, Arc<Sample>),
    /// Fade out every voice.
    StopAll,
    /// Start the transport from bar 1.
    Play,
    /// Stop the transport and fade out every voice.
    Stop,
    /// 0..1: how late odd 16th steps land.
    SetSwing(f32),
    SetMetronome(bool),
    /// A pad's step pattern: 16 steps (one bar) or 32 (two bars), with a velocity per step.
    SetSteps(u8, Steps),
    /// New patterns. While playing they start on the next bar line; `None` silences them.
    SetProgram(Option<Box<Program>>),
    /// A live hit that is also written into the step sequencer (quantized to the nearest 16th).
    RecordHit(u8),
    /// What the engine sends to MIDI: pad notes, and clock + start/stop.
    SetMidiOut {
        notes: bool,
        clock: bool,
    },
    /// Stem outputs on channels 3–16 (see [`crate::STEM_LAYOUT`]); off = stereo master only.
    SetStems(bool),
    /// Configure one of the live input strips (0..INPUT_STRIPS).
    SetInputStrip(u8, InputStrip),
    /// Which input strip REC records.
    SetRecSource(u8),
    /// The synth's sound.
    SetSynth(crate::synth::SynthParams),
    /// Play / release a synth note (MIDI note number, velocity 1–127).
    NoteOn {
        note: u8,
        velocity: u8,
    },
    NoteOff(u8),
}

/// A live input: one interface channel (mono: left == right) or a pair, through gain and
/// drive, to the master (when monitored), the delay/reverb sends and the input stem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InputStrip {
    pub on: bool,
    /// Interface channels, 0-based (0..INPUT_CHANNELS).
    pub left: u8,
    pub right: u8,
    pub gain: f32,
    /// Hear it through Subsuelo's master.
    pub monitor: bool,
    /// How much of it goes to the master and the delay/reverb sends (after everything else;
    /// 1 = as is, up to 2 = +6 dB). The input stem, REC and the meter don't change with it.
    pub out: f32,
    pub drive: f32,
    pub delay: f32,
    pub reverb: f32,
    /// Gate, filter/EQ, compressor, de-esser (all off by default).
    pub vocal: crate::vocal::VocalParams,
    /// Hard tune, harmonizer, vocoder (all off by default).
    pub voice: crate::voicefx::VoiceParams,
}

impl Default for InputStrip {
    fn default() -> Self {
        Self {
            on: false,
            left: 0,
            right: 1,
            gain: 1.0,
            monitor: false,
            out: 1.0,
            drive: 0.0,
            delay: 0.0,
            reverb: 0.0,
            vocal: crate::vocal::VocalParams::default(),
            voice: crate::voicefx::VoiceParams::default(),
        }
    }
}

/// Most steps a pad can have (two bars of 16ths).
pub const MAX_STEPS: usize = 32;

/// A pad's step pattern: which steps play, how many there are (16 = one bar, repeating;
/// 32 = two bars) and each step's velocity level, 1..=10 (10 = full, 5 = half).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Steps {
    pub bits: u32,
    pub len: u8,
    pub vel: [u8; MAX_STEPS],
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            bits: 0,
            len: 16,
            vel: [Steps::FULL; MAX_STEPS],
        }
    }
}

impl Steps {
    pub const FULL: u8 = 10;

    /// One bar of steps at full velocity (bit 0 = step 1).
    pub fn bar(bits: u16) -> Self {
        Self {
            bits: bits as u32,
            ..Self::default()
        }
    }

    /// Length kept to 16 or 32, steps past it cleared, velocities in 1..=10.
    pub fn normalized(mut self) -> Self {
        self.len = if self.len > 16 { 32 } else { 16 };
        if self.len == 16 {
            self.bits &= 0xFFFF;
        }
        for v in &mut self.vel {
            *v = (*v).clamp(1, Self::FULL);
        }
        self
    }

    pub fn on(&self, step: usize) -> bool {
        step < self.len as usize && self.bits & (1 << step) != 0
    }

    /// Velocity of a step, 0.1..=1.
    pub fn velocity(&self, step: usize) -> f32 {
        self.vel
            .get(step)
            .copied()
            .unwrap_or(Self::FULL)
            .clamp(1, Self::FULL) as f32
            / Self::FULL as f32
    }

    /// Turn a step on at `level` (1..=10) or off (0).
    pub fn set(&mut self, step: usize, level: u8) {
        if step >= MAX_STEPS {
            return;
        }
        if level == 0 {
            self.bits &= !(1 << step);
        } else {
            self.bits |= 1 << step;
            self.vel[step] = level.min(Self::FULL);
        }
    }

    /// The step for a 16th-note index counted from the song start (handles the second bar).
    pub fn index(&self, sixteenth: i64) -> usize {
        sixteenth.rem_euclid(self.len as i64) as usize
    }
}
