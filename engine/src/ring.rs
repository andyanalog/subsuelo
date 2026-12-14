//! Capture rings: the last N seconds of stereo audio, stamped with the engine's frame clock.
//!
//! The audio thread writes (wait-free, no allocation); control threads copy ranges out for
//! RESAMPLE, REC and SKIP BACK. Samples are stored as atomics (plain loads and stores on
//! every CPU we target), so reading while the audio thread writes is never undefined
//! behaviour, and a read that the writer lapped is detected and refused.

use std::sync::atomic::{
    AtomicU32, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release,
};

pub struct CaptureRing {
    /// Interleaved L/R.
    data: Box<[AtomicU32]>,
    frames: usize,
    /// One past the last frame written (engine frame numbers).
    written: AtomicU64,
    /// First frame ever written, or u64::MAX before any.
    first: AtomicU64,
}

impl CaptureRing {
    pub fn new(frames: usize) -> Self {
        let frames = frames.max(1);
        Self {
            data: (0..frames * 2).map(|_| AtomicU32::new(0)).collect(),
            frames,
            written: AtomicU64::new(0),
            first: AtomicU64::new(u64::MAX),
        }
    }

    pub fn capacity(&self) -> usize {
        self.frames
    }

    /// One past the newest frame available.
    pub fn written(&self) -> u64 {
        self.written.load(Acquire)
    }

    /// Oldest frame still held.
    pub fn oldest(&self) -> u64 {
        let w = self.written();
        w.saturating_sub(self.frames as u64)
            .max(self.first.load(Acquire).min(w))
    }

    /// Audio thread: write one frame at engine frame `at`. Frames should arrive in order;
    /// a jump forward leaves a gap that reads back as whatever was there (silence at first).
    #[inline]
    pub fn write(&self, at: u64, l: f32, r: f32) {
        let k = (at % self.frames as u64) as usize * 2;
        self.data[k].store(l.to_bits(), Relaxed);
        self.data[k + 1].store(r.to_bits(), Relaxed);
        if self.first.load(Relaxed) == u64::MAX {
            self.first.store(at, Relaxed);
        }
        if at + 1 > self.written.load(Relaxed) {
            self.written.store(at + 1, Release);
        }
    }

    /// Audio thread: write a block starting at engine frame `at` (one index computation, one
    /// publish for the whole block: cheaper than frame by frame).
    #[inline]
    pub fn write_block(&self, at: u64, l: &[f32], r: &[f32]) {
        let n = l.len().min(r.len());
        if n == 0 {
            return;
        }
        let mut k = (at % self.frames as u64) as usize;
        for i in 0..n {
            self.data[2 * k].store(l[i].to_bits(), Relaxed);
            self.data[2 * k + 1].store(r[i].to_bits(), Relaxed);
            k += 1;
            if k == self.frames {
                k = 0;
            }
        }
        if self.first.load(Relaxed) == u64::MAX {
            self.first.store(at, Relaxed);
        }
        let end = at + n as u64;
        if end > self.written.load(Relaxed) {
            self.written.store(end, Release);
        }
    }

    /// Copy frames `[from, to)`. `None` if they aren't all held (not written yet, or already
    /// overwritten, including while this copy ran).
    pub fn read(&self, from: u64, to: u64) -> Option<(Vec<f32>, Vec<f32>)> {
        if to <= from || to > self.written() || from < self.oldest() {
            return None;
        }
        let n = (to - from) as usize;
        let (mut l, mut r) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for f in from..to {
            let k = (f % self.frames as u64) as usize * 2;
            l.push(f32::from_bits(self.data[k].load(Relaxed)));
            r.push(f32::from_bits(self.data[k + 1].load(Relaxed)));
        }
        // The writer may have lapped us during the copy.
        if from < self.written().saturating_sub(self.frames as u64) {
            return None;
        }
        Some((l, r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_was_written() {
        let ring = CaptureRing::new(100);
        for f in 1000..1050 {
            ring.write(f, f as f32, -(f as f32));
        }
        assert_eq!(ring.written(), 1050);
        assert_eq!(ring.oldest(), 1000);
        let (l, r) = ring.read(1010, 1013).unwrap();
        assert_eq!(l, vec![1010.0, 1011.0, 1012.0]);
        assert_eq!(r, vec![-1010.0, -1011.0, -1012.0]);
        assert!(ring.read(1040, 1051).is_none(), "not written yet");
        assert!(ring.read(990, 1001).is_none(), "before the first frame");
    }

    #[test]
    fn old_frames_fall_off_the_end() {
        let ring = CaptureRing::new(100);
        for f in 0..250 {
            ring.write(f, f as f32, 0.0);
        }
        assert_eq!(ring.oldest(), 150);
        assert!(ring.read(149, 160).is_none());
        assert_eq!(ring.read(150, 152).unwrap().0, vec![150.0, 151.0]);
    }

    #[test]
    fn block_writes_wrap_and_match_frame_writes() {
        let a = CaptureRing::new(10);
        let b = CaptureRing::new(10);
        let l: Vec<f32> = (0..7).map(|i| i as f32).collect();
        let r: Vec<f32> = l.iter().map(|x| -x).collect();
        for start in [5u64, 12, 19] {
            a.write_block(start, &l, &r);
            for i in 0..7 {
                b.write(start + i as u64, l[i], r[i]);
            }
        }
        assert_eq!(a.written(), b.written());
        assert_eq!(a.read(16, 26), b.read(16, 26));
        assert_eq!(a.read(23, 26).unwrap().0, vec![4.0, 5.0, 6.0]);
    }
}
