//! Fixed-size fault log (ring buffer).

use crate::Fault;

/// One fault log entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaultRecord {
    /// Time of detection, µs since boot.
    pub timestamp_us: u64,
    /// Fault source.
    pub fault: Fault,
    /// Measured value that caused it (V, A, °C, rad/s, ms, encoder error code,
    /// raw gate driver status bits, or `1.0` for plain flags).
    pub value: f32,
}

impl FaultRecord {
    /// Size of [`FaultRecord::to_bytes`].
    pub const SERIALIZED_LEN: usize = 13;

    /// Serialise as `timestamp (u64 LE) | code (u8) | value (f32 LE)`.
    pub fn to_bytes(&self) -> [u8; Self::SERIALIZED_LEN] {
        let mut b = [0u8; Self::SERIALIZED_LEN];
        b[..8].copy_from_slice(&self.timestamp_us.to_le_bytes());
        b[8] = self.fault.code();
        b[9..].copy_from_slice(&self.value.to_le_bytes());
        b
    }

    /// Inverse of [`FaultRecord::to_bytes`]; `None` for an unknown fault code.
    pub fn from_bytes(b: &[u8; Self::SERIALIZED_LEN]) -> Option<Self> {
        let mut ts = [0u8; 8];
        ts.copy_from_slice(&b[..8]);
        let mut v = [0u8; 4];
        v.copy_from_slice(&b[9..]);
        Some(FaultRecord {
            timestamp_us: u64::from_le_bytes(ts),
            fault: Fault::from_code(b[8])?,
            value: f32::from_le_bytes(v),
        })
    }
}

const EMPTY: FaultRecord = FaultRecord {
    timestamp_us: 0,
    fault: Fault::GateDriverFault,
    value: 0.0,
};

/// Ring buffer of the last `N` [`FaultRecord`]s. When full, the oldest entry
/// is overwritten.
#[derive(Clone, Debug)]
pub struct FaultLog<const N: usize> {
    buf: [FaultRecord; N],
    /// Index of the oldest entry.
    start: usize,
    len: usize,
    total: u32,
}

impl<const N: usize> Default for FaultLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> FaultLog<N> {
    /// Empty log.
    pub const fn new() -> Self {
        FaultLog {
            buf: [EMPTY; N],
            start: 0,
            len: 0,
            total: 0,
        }
    }

    /// Capacity.
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Number of stored entries (`<= N`).
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True if nothing is stored.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Entries ever pushed since the last [`FaultLog::clear`] (saturating).
    pub const fn total_logged(&self) -> u32 {
        self.total
    }

    /// Entries lost to wrap-around since the last clear.
    pub fn overwritten(&self) -> u32 {
        self.total.saturating_sub(self.len as u32)
    }

    /// Append an entry, overwriting the oldest one if full.
    pub fn push(&mut self, record: FaultRecord) {
        self.total = self.total.saturating_add(1);
        if N == 0 {
            return;
        }
        if self.len < N {
            self.buf[(self.start + self.len) % N] = record;
            self.len += 1;
        } else {
            self.buf[self.start] = record;
            self.start = (self.start + 1) % N;
        }
    }

    /// Entry `i`, `0` = oldest.
    pub fn get(&self, i: usize) -> Option<FaultRecord> {
        (i < self.len).then(|| self.buf[(self.start + i) % N])
    }

    /// Most recent entry.
    pub fn latest(&self) -> Option<FaultRecord> {
        self.len.checked_sub(1).and_then(|i| self.get(i))
    }

    /// Iterate oldest → newest (`.rev()` for newest first).
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = FaultRecord> + ExactSizeIterator + '_ {
        (0..self.len).map(move |i| self.buf[(self.start + i) % N])
    }

    /// Remove all entries and reset the counters.
    pub fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
        self.total = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(t: u64) -> FaultRecord {
        FaultRecord {
            timestamp_us: t,
            fault: Fault::Overcurrent,
            value: t as f32,
        }
    }

    #[test]
    fn fills_then_wraps() {
        let mut log = FaultLog::<4>::new();
        assert!(log.is_empty());
        assert_eq!(log.latest(), None);
        for t in 0..3 {
            log.push(rec(t));
        }
        assert_eq!(log.len(), 3);
        let ts: [u64; 3] = core::array::from_fn(|i| log.get(i).unwrap().timestamp_us);
        assert_eq!(ts, [0, 1, 2]);
        assert!(log.iter().map(|r| r.timestamp_us).eq(0..3));
        for t in 3..10 {
            log.push(rec(t));
        }
        assert_eq!(log.len(), 4);
        assert_eq!(log.total_logged(), 10);
        assert_eq!(log.overwritten(), 6);
        let ts: [u64; 4] = core::array::from_fn(|i| log.get(i).unwrap().timestamp_us);
        assert_eq!(ts, [6, 7, 8, 9]);
        assert_eq!(log.iter().next_back().unwrap().timestamp_us, 9);
        assert_eq!(log.iter().len(), 4);
        assert_eq!(log.latest().unwrap().timestamp_us, 9);
        assert_eq!(log.get(4), None);
        log.clear();
        assert!(log.is_empty());
        assert_eq!(log.total_logged(), 0);
        log.push(rec(42));
        assert_eq!(log.get(0).unwrap().timestamp_us, 42);
    }

    #[test]
    fn zero_capacity_is_harmless() {
        let mut log = FaultLog::<0>::new();
        log.push(rec(1));
        assert_eq!(log.len(), 0);
        assert_eq!(log.iter().count(), 0);
        assert_eq!(log.total_logged(), 1);
    }

    #[test]
    fn record_bytes_roundtrip() {
        let r = FaultRecord {
            timestamp_us: 0x0123_4567_89AB_CDEF,
            fault: Fault::VelocityRunaway,
            value: -12.5,
        };
        assert_eq!(FaultRecord::from_bytes(&r.to_bytes()), Some(r));
        let mut b = r.to_bytes();
        b[8] = 200;
        assert_eq!(FaultRecord::from_bytes(&b), None);
    }
}
