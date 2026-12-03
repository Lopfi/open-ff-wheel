//! Fault sources and a compact fault set (bitflags without external crates).

/// A fault (or, for [`Fault::HostTimeout`], a non-latching event) source.
///
/// The numeric value is the stable wire/log code (see [`Fault::code`]); do not
/// reorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Fault {
    /// Gate driver reported a fault (DRV8301 nFAULT / fault status register).
    GateDriverFault = 0,
    /// Gate driver warning (DRV8301 OTW / OC report bits, read over SPI).
    GateDriverWarning = 1,
    /// Software overcurrent: phase current magnitude above the limit.
    Overcurrent = 2,
    /// DC bus overvoltage.
    Overvoltage = 3,
    /// DC bus undervoltage.
    Undervoltage = 4,
    /// Power stage (FET) overtemperature.
    FetOvertemperature = 5,
    /// Motor overtemperature.
    MotorOvertemperature = 6,
    /// Encoder communication, parity or magnet error.
    Encoder = 7,
    /// The control ISR overran its time budget.
    IsrOverrun = 8,
    /// The last reset was caused by the (independent) watchdog.
    WatchdogReset = 9,
    /// Wheel velocity above the runaway limit.
    VelocityRunaway = 10,
    /// No USB traffic from the host for too long. **Never latched**: it only
    /// fades torque out and is logged as an event.
    HostTimeout = 11,
}

impl Fault {
    /// All fault sources, in code order.
    pub const ALL: [Fault; 12] = [
        Fault::GateDriverFault,
        Fault::GateDriverWarning,
        Fault::Overcurrent,
        Fault::Overvoltage,
        Fault::Undervoltage,
        Fault::FetOvertemperature,
        Fault::MotorOvertemperature,
        Fault::Encoder,
        Fault::IsrOverrun,
        Fault::WatchdogReset,
        Fault::VelocityRunaway,
        Fault::HostTimeout,
    ];

    /// Stable numeric code (used in the fault log and on the wire).
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Inverse of [`Fault::code`].
    pub fn from_code(code: u8) -> Option<Fault> {
        Fault::ALL.get(code as usize).copied()
    }

    /// Bit of this fault in a [`FaultSet`].
    pub const fn bit(self) -> u16 {
        1 << (self as u8)
    }

    /// Whether this source latches (everything except [`Fault::HostTimeout`]).
    pub const fn is_latching(self) -> bool {
        !matches!(self, Fault::HostTimeout)
    }
}

/// Encoder error kinds reported in [`crate::Measurements::encoder_error`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EncoderError {
    /// SPI communication failure / no response / framing error.
    Communication = 1,
    /// Parity error in the received frame.
    Parity = 2,
    /// Magnet too weak / too strong (AS5047P MAGH / MAGL).
    Magnet = 3,
}

/// A set of [`Fault`]s, stored as a 16-bit mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FaultSet(u16);

const ALL_BITS: u16 = (1 << Fault::ALL.len()) - 1;

impl FaultSet {
    /// The empty set.
    pub const EMPTY: FaultSet = FaultSet(0);

    /// Set from a raw mask; unknown bits are dropped.
    pub const fn from_bits(bits: u16) -> Self {
        FaultSet(bits & ALL_BITS)
    }

    /// Raw mask.
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Set containing only `fault`.
    pub const fn single(fault: Fault) -> Self {
        FaultSet(fault.bit())
    }

    /// True if `fault` is in the set.
    pub const fn contains(self, fault: Fault) -> bool {
        self.0 & fault.bit() != 0
    }

    /// Add `fault`.
    pub fn insert(&mut self, fault: Fault) {
        self.0 |= fault.bit();
    }

    /// Remove `fault`.
    pub fn remove(&mut self, fault: Fault) {
        self.0 &= !fault.bit();
    }

    /// Add `fault` if `cond`.
    pub fn set(&mut self, fault: Fault, cond: bool) {
        if cond {
            self.insert(fault)
        } else {
            self.remove(fault)
        }
    }

    /// Union.
    pub const fn union(self, other: FaultSet) -> FaultSet {
        FaultSet(self.0 | other.0)
    }

    /// Intersection.
    pub const fn intersection(self, other: FaultSet) -> FaultSet {
        FaultSet(self.0 & other.0)
    }

    /// Elements of `self` not in `other`.
    pub const fn difference(self, other: FaultSet) -> FaultSet {
        FaultSet(self.0 & !other.0)
    }

    /// True if no fault is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Number of faults in the set.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Iterate the contained faults in code order.
    pub fn iter(self) -> impl Iterator<Item = Fault> {
        Fault::ALL.into_iter().filter(move |f| self.contains(*f))
    }
}

impl From<Fault> for FaultSet {
    fn from(f: Fault) -> Self {
        FaultSet::single(f)
    }
}

impl FromIterator<Fault> for FaultSet {
    fn from_iter<I: IntoIterator<Item = Fault>>(iter: I) -> Self {
        let mut s = FaultSet::EMPTY;
        for f in iter {
            s.insert(f);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_roundtrip() {
        for (i, f) in Fault::ALL.iter().enumerate() {
            assert_eq!(f.code() as usize, i);
            assert_eq!(Fault::from_code(f.code()), Some(*f));
        }
        assert_eq!(Fault::from_code(12), None);
        assert!(!Fault::HostTimeout.is_latching());
        assert!(Fault::Overvoltage.is_latching());
    }

    #[test]
    fn set_operations() {
        let mut s = FaultSet::EMPTY;
        assert!(s.is_empty());
        s.insert(Fault::Overcurrent);
        s.insert(Fault::Encoder);
        assert!(s.contains(Fault::Overcurrent) && s.contains(Fault::Encoder));
        assert_eq!(s.len(), 2);
        s.remove(Fault::Overcurrent);
        assert_eq!(s, FaultSet::single(Fault::Encoder));
        s.set(Fault::IsrOverrun, true);
        s.set(Fault::Encoder, false);
        assert_eq!(s.iter().collect::<FaultSet>(), Fault::IsrOverrun.into());
        let a: FaultSet = [Fault::Overvoltage, Fault::Undervoltage]
            .into_iter()
            .collect();
        let b = FaultSet::single(Fault::Undervoltage);
        assert_eq!(a.intersection(b), b);
        assert_eq!(a.difference(b), Fault::Overvoltage.into());
        assert_eq!(a.union(b), a);
        assert_eq!(FaultSet::from_bits(0xFFFF).len(), Fault::ALL.len());
    }
}
