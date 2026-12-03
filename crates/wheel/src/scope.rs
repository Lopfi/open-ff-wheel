//! Scope sampling: picks the configured channels every `decimation` ticks
//! and packs complete frames into [`ScopeBatch`]es for the scope topic.

use crate::App;
use heapless::Deque;
use protocol::scope::{ScopeBatch, ScopeConfig, ScopeError, MAX_SCOPE_SAMPLES};

/// Samples buffered between batches (must hold at least one batch).
const BUF: usize = 1024;

/// Scope sampler.
pub struct ScopeSampler {
    cfg: ScopeConfig,
    rate_hz: f32,
    counter: u16,
    frame: u32,
    first_buffered: u32,
    buf: Deque<f32, BUF>,
    dropped: u32,
}

impl ScopeSampler {
    /// New, disabled sampler for a loop running at `rate_hz`.
    pub fn new(rate_hz: f32) -> Self {
        Self {
            cfg: ScopeConfig::default(),
            rate_hz,
            counter: 0,
            frame: 0,
            first_buffered: 0,
            buf: Deque::new(),
            dropped: 0,
        }
    }

    /// Current configuration.
    pub fn config(&self) -> &ScopeConfig {
        &self.cfg
    }

    /// Replace the configuration; restarts the stream.
    pub fn set_config(&mut self, cfg: ScopeConfig) -> Result<(), ScopeError> {
        if cfg.decimation == 0 {
            return Err(ScopeError::ZeroDecimation);
        }
        self.cfg = cfg;
        self.counter = 0;
        self.frame = 0;
        self.first_buffered = 0;
        self.buf.clear();
        Ok(())
    }

    /// Frames lost because the host didn't drain fast enough.
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Call once per control tick after [`App::tick`].
    pub fn sample(&mut self, app: &App) {
        let n = self.cfg.channels.len();
        if n == 0 {
            return;
        }
        self.counter += 1;
        if self.counter < self.cfg.decimation {
            return;
        }
        self.counter = 0;
        if self.buf.capacity() - self.buf.len() < n {
            self.dropped = self.dropped.wrapping_add(1);
            self.frame = self.frame.wrapping_add(1);
            return;
        }
        if self.buf.is_empty() {
            self.first_buffered = self.frame;
        }
        for ch in &self.cfg.channels {
            let _ = self.buf.push_back(app.scope_value(*ch));
        }
        self.frame = self.frame.wrapping_add(1);
    }

    /// Take a batch if one is full (or `flush` and at least one frame is
    /// buffered). Batches always contain whole frames.
    pub fn take_batch(&mut self, flush: bool) -> Option<ScopeBatch> {
        let n = self.cfg.channels.len();
        if n == 0 {
            return None;
        }
        let per_batch = (MAX_SCOPE_SAMPLES / n) * n;
        let avail = (self.buf.len() / n) * n;
        if avail == 0 || (avail < per_batch && !flush) {
            return None;
        }
        let take = avail.min(per_batch);
        let mut b = ScopeBatch {
            first_frame: self.first_buffered,
            sample_rate_hz: self.rate_hz / self.cfg.decimation as f32,
            channels: self.cfg.channels.clone(),
            samples: heapless::Vec::new(),
        };
        for _ in 0..take {
            let _ = b.samples.push(self.buf.pop_front().unwrap_or(0.0));
        }
        self.first_buffered = self.first_buffered.wrapping_add((take / n) as u32);
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Feedback;
    use protocol::{ScopeChannel, Settings};

    #[test]
    fn decimates_and_packs_whole_frames() {
        let mut app = App::new(Settings::default(), false, false, 2000.0, 0);
        let mut s = ScopeSampler::new(2000.0);
        assert_eq!(
            s.set_config(ScopeConfig {
                channels: heapless::Vec::new(),
                decimation: 0
            }),
            Err(ScopeError::ZeroDecimation)
        );
        let mut channels = heapless::Vec::new();
        for c in [ScopeChannel::Vbus, ScopeChannel::FetTemp, ScopeChannel::Iq] {
            channels.push(c).unwrap();
        }
        s.set_config(ScopeConfig {
            channels,
            decimation: 2,
        })
        .unwrap();
        for k in 0..200u64 {
            app.tick(&Feedback {
                now_us: k * 500,
                vbus: 24.0,
                fet_temp: 30.0 + k as f32,
                ..Default::default()
            });
            s.sample(&app);
        }
        // 100 frames × 3 = 300 samples; batches hold 42 frames (126 samples).
        let b = s.take_batch(false).unwrap();
        assert_eq!(b.samples.len(), 126);
        assert_eq!(b.first_frame, 0);
        assert_eq!(b.sample_rate_hz, 1000.0);
        assert_eq!(b.samples[0], 24.0);
        assert_eq!(b.samples[1], 31.0); // tick 1 is the first sampled
        let b = s.take_batch(false).unwrap();
        assert_eq!(b.first_frame, 42);
        assert!(s.take_batch(false).is_none());
        let b = s.take_batch(true).unwrap();
        assert_eq!(b.samples.len(), 16 * 3);
        assert!(s.take_batch(true).is_none());
    }
}
