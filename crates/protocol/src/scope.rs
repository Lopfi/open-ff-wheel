//! High-rate "scope" telemetry: channel selection and sample batches.

use heapless::Vec;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// Maximum channels captured at once.
pub const MAX_SCOPE_CHANNELS: usize = 8;
/// Maximum `f32` samples in one [`ScopeBatch`] (frames × channels).
pub const MAX_SCOPE_SAMPLES: usize = 128;

macro_rules! channels {
    ($( $id:ident = $name:literal, $unit:literal, $doc:literal; )*) => {
        /// A signal the scope can capture. Append-only (wire order).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
        pub enum ScopeChannel {
            $( #[doc = $doc] $id, )*
        }

        impl ScopeChannel {
            /// Every channel, in wire order.
            pub const ALL: &'static [ScopeChannel] = &[$(ScopeChannel::$id),*];

            /// Short name, e.g. `iq_ref`.
            pub const fn name(self) -> &'static str {
                match self { $(ScopeChannel::$id => $name,)* }
            }

            /// Unit of the samples, e.g. `A`.
            pub const fn unit(self) -> &'static str {
                match self { $(ScopeChannel::$id => $unit,)* }
            }
        }
    };
}

channels! {
    Id = "id", "A", "Measured d-axis current.";
    Iq = "iq", "A", "Measured q-axis current.";
    IdRef = "id_ref", "A", "d-axis current setpoint.";
    IqRef = "iq_ref", "A", "q-axis current setpoint.";
    Vd = "vd", "V", "d-axis voltage command.";
    Vq = "vq", "V", "q-axis voltage command.";
    Vbus = "vbus", "V", "Bus voltage.";
    FetTemp = "fet_temp", "°C", "FET temperature.";
    Position = "position", "°", "Wheel position.";
    Velocity = "velocity", "°/s", "Wheel velocity.";
    FfbTotal = "ffb_total", "N·m", "Total FFB torque command.";
    FfbConstant = "ffb_constant", "N·m", "Constant-force contribution.";
    FfbRamp = "ffb_ramp", "N·m", "Ramp contribution.";
    FfbPeriodic = "ffb_periodic", "N·m", "Periodic effects contribution.";
    FfbSpring = "ffb_spring", "N·m", "Spring contribution (game + idle).";
    FfbDamper = "ffb_damper", "N·m", "Damper contribution (game + idle).";
    FfbInertia = "ffb_inertia", "N·m", "Inertia contribution (game + idle).";
    FfbFriction = "ffb_friction", "N·m", "Friction contribution (game + idle).";
    FfbEndstop = "ffb_endstop", "N·m", "Endstop contribution.";
}

impl ScopeChannel {
    /// Look a channel up by [`name`](Self::name).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.name() == name)
    }
}

/// Scope configuration (set via the `scope/config/set` endpoint).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct ScopeConfig {
    /// Channels to capture, in frame order. Empty stops the stream.
    pub channels: Vec<ScopeChannel, MAX_SCOPE_CHANNELS>,
    /// Keep one sample out of every `decimation` control-loop cycles (≥ 1).
    pub decimation: u16,
}

/// Why a [`ScopeConfig`] was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum ScopeError {
    /// `decimation` was 0.
    ZeroDecimation,
    /// The device cannot sustain this rate for this many channels.
    RateTooHigh,
    /// The channel is not available on this board.
    Unsupported(ScopeChannel),
}

/// A batch of scope frames. Samples are interleaved:
/// `[f0c0, f0c1, …, f1c0, f1c1, …]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct ScopeBatch {
    /// Index of the first frame since the stream (re)started; gaps reveal
    /// dropped batches.
    pub first_frame: u32,
    /// Frame rate after decimation (Hz).
    pub sample_rate_hz: f32,
    /// Channels in each frame, in order.
    pub channels: Vec<ScopeChannel, MAX_SCOPE_CHANNELS>,
    /// Interleaved samples; length is a multiple of `channels.len()`.
    pub samples: Vec<f32, MAX_SCOPE_SAMPLES>,
}

impl ScopeBatch {
    /// Empty batch for `channels`.
    pub fn new(channels: &[ScopeChannel], first_frame: u32, sample_rate_hz: f32) -> Self {
        let mut ch = Vec::new();
        for &c in channels.iter().take(MAX_SCOPE_CHANNELS) {
            // Cannot fail: at most MAX_SCOPE_CHANNELS elements.
            let _ = ch.push(c);
        }
        Self {
            first_frame,
            sample_rate_hz,
            channels: ch,
            samples: Vec::new(),
        }
    }

    /// Frames that fit in one batch for this channel count.
    pub fn capacity_frames(&self) -> usize {
        MAX_SCOPE_SAMPLES / self.channels.len().max(1)
    }

    /// Append one frame (`frame.len()` must equal the channel count).
    /// Returns `false` if the batch is full or the frame has the wrong length.
    pub fn push_frame(&mut self, frame: &[f32]) -> bool {
        if frame.len() != self.channels.len()
            || frame.is_empty()
            || self.samples.len() + frame.len() > MAX_SCOPE_SAMPLES
        {
            return false;
        }
        self.samples.extend_from_slice(frame).is_ok()
    }

    /// `true` when another frame would not fit.
    pub fn is_full(&self) -> bool {
        self.samples.len() + self.channels.len() > MAX_SCOPE_SAMPLES
    }

    /// Number of complete frames.
    pub fn frame_count(&self) -> usize {
        self.samples
            .len()
            .checked_div(self.channels.len())
            .unwrap_or(0)
    }

    /// Iterate over frames (one slice of `channels.len()` samples each).
    pub fn frames(&self) -> impl Iterator<Item = &[f32]> {
        self.samples.chunks_exact(self.channels.len().max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for &c in ScopeChannel::ALL {
            assert_eq!(ScopeChannel::from_name(c.name()), Some(c));
        }
        assert_eq!(ScopeChannel::from_name("x"), None);
    }

    #[test]
    fn batch_fill() {
        let ch = [ScopeChannel::Iq, ScopeChannel::IqRef, ScopeChannel::Vbus];
        let mut b = ScopeBatch::new(&ch, 100, 1000.0);
        assert_eq!(b.capacity_frames(), 42);
        assert!(!b.push_frame(&[1.0, 2.0]));
        let mut n = 0;
        while !b.is_full() {
            assert!(b.push_frame(&[n as f32, 0.0, 24.0]));
            n += 1;
        }
        assert_eq!(n, 42);
        assert!(!b.push_frame(&[0.0, 0.0, 0.0]));
        assert_eq!(b.frame_count(), 42);
        assert_eq!(b.frames().nth(5), Some(&[5.0, 0.0, 24.0][..]));
    }

    #[test]
    fn empty_channel_batch() {
        let b = ScopeBatch::new(&[], 0, 0.0);
        assert_eq!(b.frame_count(), 0);
        assert_eq!(b.frames().count(), 0);
    }
}
