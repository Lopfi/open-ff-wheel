//! USB HID report descriptor and HID PID (force feedback) report handling.
//!
//! One HID interface exposes both the wheel (64 buttons, eight 16-bit axes —
//! X is steering, the rest are spare for CAN extensions) and a single-axis
//! USB HID PID 1.0 force-feedback device. The descriptor follows
//! OpenFFBoard's so DirectInput accepts it; see [`descriptor`].
//!
//! `no_std`, allocation-free, host-testable. The board crate owns the other
//! USB descriptors (VID/PID, endpoints with `bInterval = 1`).
#![no_std]
#![deny(missing_docs)]

pub mod descriptor;
pub mod reports;
pub mod steering;

pub use descriptor::REPORT_DESCRIPTOR;
pub use reports::*;
pub use steering::{axis_from_normalized, normalized_position, steering_axis};

/// Number of effect blocks the device advertises (OpenFFBoard uses 40).
pub const MAX_EFFECTS: u8 = 40;

/// Report IDs. Input, output and feature reports have separate ID spaces, so
/// e.g. ID 1 is both the gamepad input report and the Set Effect output report.
pub mod report_id {
    /// INPUT: gamepad / wheel state.
    pub const GAMEPAD: u8 = 0x01;
    /// INPUT: PID State.
    pub const PID_STATE: u8 = 0x02;

    /// OUTPUT: Set Effect.
    pub const SET_EFFECT: u8 = 0x01;
    /// OUTPUT: Set Envelope.
    pub const SET_ENVELOPE: u8 = 0x02;
    /// OUTPUT: Set Condition.
    pub const SET_CONDITION: u8 = 0x03;
    /// OUTPUT: Set Periodic.
    pub const SET_PERIODIC: u8 = 0x04;
    /// OUTPUT: Set Constant Force.
    pub const SET_CONSTANT_FORCE: u8 = 0x05;
    /// OUTPUT: Set Ramp Force.
    pub const SET_RAMP_FORCE: u8 = 0x06;
    /// OUTPUT: Effect Operation.
    pub const EFFECT_OPERATION: u8 = 0x0A;
    /// OUTPUT: PID Block Free.
    pub const BLOCK_FREE: u8 = 0x0B;
    /// OUTPUT: PID Device Control.
    pub const DEVICE_CONTROL: u8 = 0x0C;
    /// OUTPUT: Device Gain.
    pub const DEVICE_GAIN: u8 = 0x0D;

    /// FEATURE (SET): Create New Effect.
    pub const CREATE_NEW_EFFECT: u8 = 0x11;
    /// FEATURE (GET): PID Block Load.
    pub const BLOCK_LOAD: u8 = 0x12;
    /// FEATURE (GET): PID Pool.
    pub const POOL: u8 = 0x13;
}

/// PID effect types, numbered by their index in the descriptor's Effect Type
/// collection (1-based), which is what the host sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectType {
    /// Constant force.
    Constant = 1,
    /// Ramp.
    Ramp = 2,
    /// Square wave.
    Square = 3,
    /// Sine wave.
    Sine = 4,
    /// Triangle wave.
    Triangle = 5,
    /// Sawtooth up.
    SawtoothUp = 6,
    /// Sawtooth down.
    SawtoothDown = 7,
    /// Spring condition (position).
    Spring = 8,
    /// Damper condition (velocity).
    Damper = 9,
    /// Inertia condition (acceleration).
    Inertia = 10,
    /// Friction condition (velocity sign).
    Friction = 11,
}

impl EffectType {
    /// Decode the wire value; `None` for unknown types.
    pub fn from_u8(v: u8) -> Option<Self> {
        use EffectType::*;
        Some(match v {
            1 => Constant,
            2 => Ramp,
            3 => Square,
            4 => Sine,
            5 => Triangle,
            6 => SawtoothUp,
            7 => SawtoothDown,
            8 => Spring,
            9 => Damper,
            10 => Inertia,
            11 => Friction,
            _ => return None,
        })
    }

    /// True for periodic waveforms.
    pub fn is_periodic(self) -> bool {
        matches!(
            self,
            Self::Square | Self::Sine | Self::Triangle | Self::SawtoothUp | Self::SawtoothDown
        )
    }

    /// True for condition effects (spring, damper, inertia, friction).
    pub fn is_condition(self) -> bool {
        matches!(
            self,
            Self::Spring | Self::Damper | Self::Inertia | Self::Friction
        )
    }
}

#[cfg(test)]
mod descriptor_tests {
    //! Walks [`REPORT_DESCRIPTOR`] with a minimal HID item parser and checks
    //! that every report's size matches the Rust layouts.
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Kind {
        Input,
        Output,
        Feature,
    }

    struct Walk {
        /// Bits per (kind, report id), excluding the ID byte.
        bits: [[u32; 256]; 3],
        max_depth: usize,
        items: usize,
    }

    fn walk(desc: &[u8]) -> Walk {
        let mut w = Walk {
            bits: [[0; 256]; 3],
            max_depth: 0,
            items: 0,
        };
        // Global state: report size, count, id. Push/pop stack.
        let (mut size, mut count, mut id) = (0u32, 0u32, 0u8);
        let mut stack: [(u32, u32, u8); 4] = [(0, 0, 0); 4];
        let mut sp = 0;
        let mut depth = 0usize;
        let mut i = 0;
        while i < desc.len() {
            let prefix = desc[i];
            assert_ne!(prefix, 0xFE, "long items not supported");
            let len = match prefix & 0x03 {
                3 => 4,
                n => n as usize,
            };
            assert!(i + 1 + len <= desc.len(), "truncated item at {i}");
            let data = &desc[i + 1..i + 1 + len];
            let mut val = 0u32;
            for (k, b) in data.iter().enumerate() {
                val |= (*b as u32) << (8 * k);
            }
            let typ = (prefix >> 2) & 0x03;
            let tag = prefix >> 4;
            match (typ, tag) {
                // Main items
                (0, 0x8) => w.bits[Kind::Input as usize][id as usize] += size * count,
                (0, 0x9) => w.bits[Kind::Output as usize][id as usize] += size * count,
                (0, 0xB) => w.bits[Kind::Feature as usize][id as usize] += size * count,
                (0, 0xA) => {
                    depth += 1;
                    w.max_depth = w.max_depth.max(depth);
                }
                (0, 0xC) => {
                    assert!(depth > 0, "End Collection without Collection at {i}");
                    depth -= 1;
                }
                // Global items
                (1, 0x7) => size = val,
                (1, 0x9) => count = val,
                (1, 0x8) => {
                    assert!(val > 0 && val < 256);
                    id = val as u8;
                }
                (1, 0xA) => {
                    stack[sp] = (size, count, id);
                    sp += 1;
                }
                (1, 0xB) => {
                    sp -= 1;
                    (size, count, id) = stack[sp];
                }
                (1, _) | (2, _) => {}
                _ => panic!("unexpected item {prefix:#04x} at {i}"),
            }
            w.items += 1;
            i += 1 + len;
        }
        assert_eq!(depth, 0, "unbalanced collections");
        assert_eq!(sp, 0, "unbalanced push/pop");
        w
    }

    fn bytes(w: &Walk, k: Kind, id: u8) -> usize {
        let b = w.bits[k as usize][id as usize];
        assert_eq!(b % 8, 0, "{k:?} report {id} is not byte aligned ({b} bits)");
        1 + b as usize / 8
    }

    #[test]
    fn collections_balanced_and_parsable() {
        let w = walk(REPORT_DESCRIPTOR);
        assert!(w.max_depth >= 3);
        assert!(w.items > 300);
        // wDescriptorLength is u16; keep it well within control-transfer reach.
        assert!(REPORT_DESCRIPTOR.len() < 2048);
    }

    #[test]
    fn report_sizes_match_layouts() {
        let w = walk(REPORT_DESCRIPTOR);
        use report_id as id;
        use Kind::*;
        assert_eq!(bytes(&w, Input, id::GAMEPAD), GamepadReport::LEN);
        assert_eq!(bytes(&w, Input, id::PID_STATE), PidState::LEN);
        assert_eq!(bytes(&w, Output, id::SET_EFFECT), SetEffect::LEN);
        assert_eq!(bytes(&w, Output, id::SET_ENVELOPE), SetEnvelope::LEN);
        assert_eq!(bytes(&w, Output, id::SET_CONDITION), SetCondition::LEN);
        assert_eq!(bytes(&w, Output, id::SET_PERIODIC), SetPeriodic::LEN);
        assert_eq!(
            bytes(&w, Output, id::SET_CONSTANT_FORCE),
            SetConstantForce::LEN
        );
        assert_eq!(bytes(&w, Output, id::SET_RAMP_FORCE), SetRampForce::LEN);
        assert_eq!(
            bytes(&w, Output, id::EFFECT_OPERATION),
            EffectOperation::LEN
        );
        assert_eq!(bytes(&w, Output, id::BLOCK_FREE), BlockFree::LEN);
        assert_eq!(bytes(&w, Output, id::DEVICE_CONTROL), DeviceControl::LEN);
        assert_eq!(bytes(&w, Output, id::DEVICE_GAIN), DeviceGain::LEN);
        assert_eq!(
            bytes(&w, Feature, id::CREATE_NEW_EFFECT),
            CreateNewEffect::LEN
        );
        assert_eq!(bytes(&w, Feature, id::BLOCK_LOAD), BlockLoad::LEN);
        assert_eq!(bytes(&w, Feature, id::POOL), PidPool::LEN);
    }

    #[test]
    fn no_undeclared_reports() {
        let w = walk(REPORT_DESCRIPTOR);
        let expect = |k: Kind, ids: &[u8]| {
            for (rid, bits) in w.bits[k as usize].iter().enumerate() {
                assert_eq!(*bits != 0, ids.contains(&(rid as u8)), "{k:?} report {rid}");
            }
        };
        use report_id as id;
        expect(Kind::Input, &[id::GAMEPAD, id::PID_STATE]);
        expect(
            Kind::Output,
            &[
                id::SET_EFFECT,
                id::SET_ENVELOPE,
                id::SET_CONDITION,
                id::SET_PERIODIC,
                id::SET_CONSTANT_FORCE,
                id::SET_RAMP_FORCE,
                id::EFFECT_OPERATION,
                id::BLOCK_FREE,
                id::DEVICE_CONTROL,
                id::DEVICE_GAIN,
            ],
        );
        expect(
            Kind::Feature,
            &[id::CREATE_NEW_EFFECT, id::BLOCK_LOAD, id::POOL],
        );
    }

    #[test]
    fn effect_type_numbering() {
        for v in 1..=11 {
            assert_eq!(EffectType::from_u8(v).unwrap() as u8, v);
        }
        assert!(EffectType::from_u8(0).is_none());
        assert!(EffectType::from_u8(12).is_none());
        assert!(EffectType::Sine.is_periodic() && !EffectType::Sine.is_condition());
        assert!(EffectType::Friction.is_condition());
    }
}
