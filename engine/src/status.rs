use std::sync::atomic::{
    fence, AtomicU32, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release,
};

/// Lock-free numbers the audio thread publishes for the UI (meters, lights, load).
/// Written by the audio thread, read by anyone. Plain atomics: no locks, no allocation.
#[derive(Debug, Default)]
pub struct EngineStatus {
    active: AtomicU64,
    peak: AtomicU32,
    voices: AtomicU32,
    load: AtomicU32,
    load_max: AtomicU32,
    input_peaks: [AtomicU32; 4],
    input_reduction: [AtomicU32; 4],
    input_wait: AtomicU32,
    xruns: AtomicU32,
    playing: AtomicU32,
    position: AtomicU32,
    bpm: AtomicU32,
    song_start: AtomicU64,
    bar_frames: AtomicU64,
    // Clock reference written by the audio callback (seqlock-protected triple).
    timing_seq: AtomicU32,
    timing_frame: AtomicU64,
    timing_nanos: AtomicU64,
    timing_latency: AtomicU64,
}

/// Where the engine was at a known moment: lets other threads turn engine frames into time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timing {
    /// Engine frame at the start of the latest audio callback.
    pub frame: u64,
    /// Time of that callback, in nanoseconds since the host's reference instant.
    pub nanos: u64,
    /// How long until that callback's audio reaches the speakers, in nanoseconds.
    pub latency_nanos: u64,
}

impl EngineStatus {
    /// Bit `n` is set while pad `n` (0..64) is sounding.
    pub fn active_pads(&self) -> u64 {
        self.active.load(Relaxed)
    }

    pub(crate) fn set_active_pads(&self, mask: u64) {
        self.active.store(mask, Relaxed);
    }

    /// Highest output peak since the last call (0..1), then resets it.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }

    pub(crate) fn push_peak(&self, p: f32) {
        let old = f32::from_bits(self.peak.load(Relaxed));
        if p > old {
            self.peak.store(p.to_bits(), Relaxed);
        }
    }

    pub fn voices(&self) -> u32 {
        self.voices.load(Relaxed)
    }

    pub(crate) fn set_voices(&self, n: u32) {
        self.voices.store(n, Relaxed);
    }

    /// Fraction of the audio callback's time budget used by the last callback (1.0 = 100%).
    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Relaxed))
    }

    pub fn set_load(&self, load: f32) {
        // Smooth a little so the readout is steady.
        let old = self.load();
        self.load.store((old * 0.8 + load * 0.2).to_bits(), Relaxed);
        // Worst single block since the last read (positive floats order like their bits).
        self.load_max.fetch_max(load.max(0.0).to_bits(), Relaxed);
    }

    pub(crate) fn push_input_peak(&self, strip: usize, peak: f32) {
        if let Some(p) = self.input_peaks.get(strip) {
            p.fetch_max(peak.max(0.0).to_bits(), Relaxed);
        }
    }

    pub(crate) fn push_input_reduction(&self, strip: usize, db: f32) {
        if let Some(p) = self.input_reduction.get(strip) {
            p.fetch_max(db.max(0.0).to_bits(), Relaxed);
        }
    }

    /// Most gain reduction (dB) per input strip's vocal chain since the last call.
    pub fn take_input_reduction(&self) -> [f32; 4] {
        [0, 1, 2, 3].map(|i| f32::from_bits(self.input_reduction[i].swap(0, Relaxed)))
    }

    /// Loudest sample per input strip since the last call (0..1, can exceed 1 when clipping).
    pub fn take_input_peaks(&self) -> [f32; 4] {
        [0, 1, 2, 3].map(|i| f32::from_bits(self.input_peaks[i].swap(0, Relaxed)))
    }

    /// The heaviest audio block since the last call (the spikes that cause dropouts).
    pub fn take_load_max(&self) -> f32 {
        f32::from_bits(self.load_max.swap(0, Relaxed))
    }

    /// Buffer underruns/overruns reported by the audio driver.
    pub fn xruns(&self) -> u32 {
        self.xruns.load(Relaxed)
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Relaxed) != 0
    }

    /// Transport position in bars since play (0.0 = start of bar 1).
    pub fn position(&self) -> f32 {
        f32::from_bits(self.position.load(Relaxed))
    }

    /// Engine frame where bar 1 started (meaningful while playing; may be fractional).
    pub fn song_start(&self) -> f64 {
        f64::from_bits(self.song_start.load(Relaxed))
    }

    /// Length of one bar in frames at the current tempo.
    pub fn bar_frames(&self) -> f64 {
        f64::from_bits(self.bar_frames.load(Relaxed))
    }

    pub(crate) fn set_grid(&self, song_start: f64, bar_frames: f64) {
        self.song_start.store(song_start.to_bits(), Relaxed);
        self.bar_frames.store(bar_frames.to_bits(), Relaxed);
    }

    /// Current tempo, whoever set it (UI, MIDI clock or Link). 0 before the first block.
    pub fn bpm(&self) -> f32 {
        f32::from_bits(self.bpm.load(Relaxed))
    }

    pub(crate) fn set_transport(&self, playing: bool, position_bars: f32, bpm: f32) {
        self.playing.store(playing as u32, Relaxed);
        self.position.store(position_bars.to_bits(), Relaxed);
        self.bpm.store(bpm.to_bits(), Relaxed);
    }

    /// Called by the audio callback before rendering. Lock-free (a seqlock), no allocation.
    pub fn set_timing(&self, t: Timing) {
        let seq = self.timing_seq.load(Relaxed);
        self.timing_seq.store(seq.wrapping_add(1), Release);
        self.timing_frame.store(t.frame, Relaxed);
        self.timing_nanos.store(t.nanos, Relaxed);
        self.timing_latency.store(t.latency_nanos, Relaxed);
        self.timing_seq.store(seq.wrapping_add(2), Release);
    }

    /// Latest consistent clock reference (retries while the audio thread is writing it).
    pub fn timing(&self) -> Timing {
        loop {
            let a = self.timing_seq.load(Acquire);
            if a % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let t = Timing {
                frame: self.timing_frame.load(Relaxed),
                nanos: self.timing_nanos.load(Relaxed),
                latency_nanos: self.timing_latency.load(Relaxed),
            };
            fence(Acquire);
            if self.timing_seq.load(Relaxed) == a {
                return t;
            }
        }
    }

    /// Frames the live input waits in the queue beyond the block being played (smallest over
    /// the last quarter second): the part of the monitoring delay that isn't the drivers'.
    pub fn input_wait(&self) -> u32 {
        self.input_wait.load(Relaxed)
    }

    pub(crate) fn set_input_wait(&self, frames: u32) {
        self.input_wait.store(frames, Relaxed);
    }

    pub fn add_xrun(&self) {
        self.xruns.fetch_add(1, Relaxed);
    }
}
