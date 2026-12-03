//! Steering axis scaling (Phase 6).
//!
//! Convention: positive turns (as reported by the position tracker, after
//! any board-level direction inversion) map to positive axis values, i.e.
//! "wheel turned right" should be positive. The center offset is the
//! multi-turn position (in turns) that reads as 0.

/// Normalised steering position: `-1.0` at full left lock, `+1.0` at full
/// right lock, **not clamped** (values beyond ±1 are past the rotation range,
/// which the FFB endstops use).
///
/// `turns` is the multi-turn shaft position, `range_deg` the total lock-to-
/// lock rotation (e.g. 900), `center_turns` the position that reads as 0.
/// A non-positive or non-finite range yields 0.
pub fn normalized_position(turns: f32, range_deg: f32, center_turns: f32) -> f32 {
    if !(range_deg > 0.0 && range_deg.is_finite()) {
        return 0.0;
    }
    let deg = (turns - center_turns) * 360.0;
    let n = deg / (range_deg * 0.5);
    if n.is_finite() {
        n
    } else {
        0.0
    }
}

/// Convert a normalised position to the HID axis value, clamped to
/// `-32767..=32767` (the descriptor's logical range). NaN maps to 0.
pub fn axis_from_normalized(n: f32) -> i16 {
    if n.is_nan() {
        return 0;
    }
    let v = n.clamp(-1.0, 1.0) * 32767.0;
    libm::roundf(v) as i16
}

/// Steering axis value for the HID report: multi-turn position (turns) →
/// `-32767..=32767`, clamped outside the rotation range.
pub fn steering_axis(turns: f32, range_deg: f32, center_turns: f32) -> i16 {
    axis_from_normalized(normalized_position(turns, range_deg, center_turns))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_and_locks() {
        // 900°: lock at ±450° = ±1.25 turns.
        assert_eq!(steering_axis(0.0, 900.0, 0.0), 0);
        assert_eq!(steering_axis(1.25, 900.0, 0.0), 32767);
        assert_eq!(steering_axis(-1.25, 900.0, 0.0), -32767);
        assert_eq!(steering_axis(0.625, 900.0, 0.0), 16384);
    }

    #[test]
    fn clamps_beyond_range() {
        assert_eq!(steering_axis(3.0, 900.0, 0.0), 32767);
        assert_eq!(steering_axis(-3.0, 900.0, 0.0), -32767);
        assert!((normalized_position(2.5, 900.0, 0.0) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn center_offset() {
        assert_eq!(steering_axis(10.0, 900.0, 10.0), 0);
        assert_eq!(steering_axis(11.25, 900.0, 10.0), 32767);
        assert_eq!(steering_axis(9.0, 360.0, 10.0), -32767);
    }

    #[test]
    fn degenerate_inputs() {
        assert_eq!(steering_axis(1.0, 0.0, 0.0), 0);
        assert_eq!(steering_axis(1.0, -10.0, 0.0), 0);
        assert_eq!(steering_axis(f32::NAN, 900.0, 0.0), 0);
        assert_eq!(steering_axis(f32::INFINITY, 900.0, 0.0), 0);
        assert_eq!(axis_from_normalized(f32::INFINITY), 32767);
    }
}
