/// Decoded audio, stored as one `Vec<f32>` per channel (mono stays mono to save memory).
///
/// Samples are shared with the audio thread through `Arc<Sample>`. The audio thread never
/// drops the last reference: replaced samples are sent back on the engine's trash queue
/// so they are freed on a non-real-time thread.
#[derive(Debug)]
pub struct Sample {
    pub name: String,
    pub sample_rate: f32,
    channels: Vec<Vec<f32>>,
}

impl Sample {
    pub fn mono(name: impl Into<String>, sample_rate: f32, data: Vec<f32>) -> Self {
        Self {
            name: name.into(),
            sample_rate,
            channels: vec![data],
        }
    }

    pub fn stereo(
        name: impl Into<String>,
        sample_rate: f32,
        left: Vec<f32>,
        right: Vec<f32>,
    ) -> Self {
        assert_eq!(
            left.len(),
            right.len(),
            "stereo channels must have the same length"
        );
        Self {
            name: name.into(),
            sample_rate,
            channels: vec![left, right],
        }
    }

    /// Frames per channel.
    pub fn len(&self) -> usize {
        self.channels[0].len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// Channel `i`, or the last channel if `i` is out of range (so mono reads as both sides).
    #[inline]
    pub fn channel(&self, i: usize) -> &[f32] {
        &self.channels[i.min(self.channels.len() - 1)]
    }

    pub fn duration(&self) -> f32 {
        self.len() as f32 / self.sample_rate
    }

    pub fn peak(&self) -> f32 {
        self.channels
            .iter()
            .flatten()
            .fold(0.0f32, |m, x| m.max(x.abs()))
    }

    /// Bytes of audio data held in memory.
    pub fn memory_bytes(&self) -> usize {
        self.channels
            .iter()
            .map(|c| c.len() * std::mem::size_of::<f32>())
            .sum()
    }
}
