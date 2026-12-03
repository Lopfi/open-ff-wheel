//! Rolling buffer for scope samples, plus CSV export.

use std::collections::VecDeque;
use std::io::Write;

use protocol::{ScopeBatch, ScopeChannel};

/// Rolling history of the frames of one scope configuration.
#[derive(Debug, Default)]
pub struct ScopeBuffer {
    channels: Vec<ScopeChannel>,
    /// Frame time (s since stream start).
    times: VecDeque<f64>,
    /// One column per channel.
    data: Vec<VecDeque<f32>>,
    capacity: usize,
    next_frame: Option<u32>,
    /// Frames lost (gaps in `first_frame`) since the last reset.
    pub dropped_frames: u64,
    /// Sample rate reported by the last batch (Hz).
    pub sample_rate_hz: f32,
}

impl ScopeBuffer {
    /// Empty buffer keeping at most `capacity` frames.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            ..Default::default()
        }
    }

    /// Drop all data and expect `channels` from now on.
    pub fn reset(&mut self, channels: &[ScopeChannel]) {
        self.channels = channels.to_vec();
        self.times.clear();
        self.data = vec![VecDeque::new(); channels.len()];
        self.next_frame = None;
        self.dropped_frames = 0;
    }

    /// Change the history length, dropping the oldest frames if needed.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        self.trim();
    }

    /// Channels currently held.
    pub fn channels(&self) -> &[ScopeChannel] {
        &self.channels
    }

    /// Number of frames held.
    pub fn len(&self) -> usize {
        self.times.len()
    }

    /// `true` if no frames are held.
    pub fn is_empty(&self) -> bool {
        self.times.is_empty()
    }

    fn trim(&mut self) {
        while self.times.len() > self.capacity {
            self.times.pop_front();
            for col in &mut self.data {
                col.pop_front();
            }
        }
    }

    /// Append a batch. Batches for a different channel set are ignored
    /// (stale batches still in flight after a reconfiguration) and return
    /// `false`. A frame counter going backwards means the stream restarted;
    /// the history is cleared.
    pub fn push(&mut self, batch: &ScopeBatch) -> bool {
        if batch.channels.as_slice() != self.channels.as_slice() || self.channels.is_empty() {
            return false;
        }
        if let Some(n) = self.next_frame {
            if batch.first_frame < n {
                let ch = self.channels.clone();
                self.reset(&ch);
            } else {
                self.dropped_frames += u64::from(batch.first_frame - n);
            }
        }
        self.sample_rate_hz = batch.sample_rate_hz;
        let dt = if batch.sample_rate_hz > 0.0 {
            1.0 / batch.sample_rate_hz as f64
        } else {
            0.0
        };
        for (i, frame) in batch.frames().enumerate() {
            self.times
                .push_back((batch.first_frame as f64 + i as f64) * dt);
            for (col, &x) in self.data.iter_mut().zip(frame) {
                col.push_back(x);
            }
        }
        self.next_frame = Some(batch.first_frame.wrapping_add(batch.frame_count() as u32));
        self.trim();
        true
    }

    /// Column index of `ch`, if captured.
    pub fn index_of(&self, ch: ScopeChannel) -> Option<usize> {
        self.channels.iter().position(|&c| c == ch)
    }

    /// `[t, value]` points of one column.
    pub fn points(&self, idx: usize) -> Vec<[f64; 2]> {
        let Some(col) = self.data.get(idx) else {
            return Vec::new();
        };
        self.times
            .iter()
            .zip(col)
            .map(|(&t, &v)| [t, v as f64])
            .collect()
    }

    /// Mean of the last `n` values of `ch` (smooths bar displays).
    pub fn recent_mean(&self, ch: ScopeChannel, n: usize) -> Option<f32> {
        let col = self.data.get(self.index_of(ch)?)?;
        let k = n.min(col.len());
        if k == 0 {
            return None;
        }
        Some(col.iter().rev().take(k).sum::<f32>() / k as f32)
    }

    /// Time of the newest frame.
    pub fn last_time(&self) -> Option<f64> {
        self.times.back().copied()
    }

    /// Write the whole buffer as CSV: `time_s,<name> [<unit>],…`.
    pub fn write_csv(&self, mut out: impl Write) -> std::io::Result<()> {
        write!(out, "time_s")?;
        for c in &self.channels {
            write!(out, ",{} [{}]", c.name(), c.unit())?;
        }
        writeln!(out)?;
        for (i, t) in self.times.iter().enumerate() {
            write!(out, "{t:.6}")?;
            for col in &self.data {
                write!(out, ",{}", col[i])?;
            }
            writeln!(out)?;
        }
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(ch: &[ScopeChannel], first: u32, n: usize) -> ScopeBatch {
        let mut b = ScopeBatch::new(ch, first, 1000.0);
        for i in 0..n {
            let frame: Vec<f32> = (0..ch.len())
                .map(|c| (first as usize + i) as f32 + c as f32 * 0.5)
                .collect();
            assert!(b.push_frame(&frame));
        }
        b
    }

    const CH: [ScopeChannel; 2] = [ScopeChannel::Iq, ScopeChannel::Vbus];

    #[test]
    fn rolls_and_tracks_gaps() {
        let mut s = ScopeBuffer::new(10);
        s.reset(&CH);
        assert!(s.push(&batch(&CH, 0, 4)));
        assert!(s.push(&batch(&CH, 4, 4)));
        assert_eq!(s.len(), 8);
        assert_eq!(s.dropped_frames, 0);
        assert!(s.push(&batch(&CH, 10, 4))); // frames 8, 9 lost
        assert_eq!(s.dropped_frames, 2);
        assert_eq!(s.len(), 10);
        assert_eq!(s.points(0)[0], [0.002, 2.0]);
        assert_eq!(s.recent_mean(ScopeChannel::Vbus, 1), Some(13.5));
        assert_eq!(s.recent_mean(ScopeChannel::Id, 1), None);
        assert_eq!(s.recent_mean(ScopeChannel::Iq, 2), Some(12.5));
        assert!((s.last_time().unwrap() - 0.013).abs() < 1e-9);
    }

    #[test]
    fn ignores_other_channel_sets_and_restarts() {
        let mut s = ScopeBuffer::new(100);
        s.reset(&CH);
        assert!(!s.push(&batch(&[ScopeChannel::Id], 0, 3)));
        assert!(s.is_empty());
        s.push(&batch(&CH, 50, 3));
        s.push(&batch(&CH, 0, 2)); // counter went backwards → restart
        assert_eq!(s.len(), 2);
        assert_eq!(s.dropped_frames, 0);
        s.set_capacity(1);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn csv_export() {
        let mut s = ScopeBuffer::new(100);
        s.reset(&CH);
        s.push(&batch(&CH, 10, 2));
        let mut out = Vec::new();
        s.write_csv(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "time_s,iq [A],vbus [V]\n0.010000,10,10.5\n0.011000,11,11.5\n"
        );
    }
}
