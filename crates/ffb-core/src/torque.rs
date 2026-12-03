//! ⚠️ Normalised force → q-axis current setpoint.

/// Convert a normalised force (`-1.0..=1.0`, fraction of `max_torque_nm`) to
/// a q-axis current in A, using the motor torque constant `kt_nm_per_a`.
///
/// The force is clamped to ±1 and the result to ±`max_current_a`. NaN
/// inputs, a non-positive/non-finite `kt` or torque limit give 0 A.
/// Positive force → positive Iq → positive torque; the board/motor setup
/// must make positive torque turn the wheel towards positive position.
pub fn force_to_iq(force: f32, max_torque_nm: f32, kt_nm_per_a: f32, max_current_a: f32) -> f32 {
    let ok = |v: f32| v.is_finite() && v > 0.0;
    if force.is_nan() || !ok(kt_nm_per_a) || !ok(max_torque_nm) || !ok(max_current_a) {
        return 0.0;
    }
    let torque = force.clamp(-1.0, 1.0) * max_torque_nm;
    (torque / kt_nm_per_a).clamp(-max_current_a, max_current_a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_and_clamps() {
        // 10 N·m max, Kt 0.5 N·m/A → 20 A at full force.
        assert!((force_to_iq(1.0, 10.0, 0.5, 30.0) - 20.0).abs() < 1e-5);
        assert!((force_to_iq(-0.25, 10.0, 0.5, 30.0) + 5.0).abs() < 1e-5);
        // Current clamp.
        assert_eq!(force_to_iq(1.0, 10.0, 0.5, 15.0), 15.0);
        assert_eq!(force_to_iq(-1.0, 10.0, 0.5, 15.0), -15.0);
        // Force clamp.
        assert!((force_to_iq(3.0, 10.0, 0.5, 30.0) - 20.0).abs() < 1e-5);
    }

    #[test]
    fn invalid_inputs_give_zero() {
        assert_eq!(force_to_iq(f32::NAN, 10.0, 0.5, 30.0), 0.0);
        assert_eq!(force_to_iq(1.0, 10.0, 0.0, 30.0), 0.0);
        assert_eq!(force_to_iq(1.0, 10.0, -0.5, 30.0), 0.0);
        assert_eq!(force_to_iq(1.0, f32::INFINITY, 0.5, 30.0), 0.0);
        assert_eq!(force_to_iq(1.0, 10.0, 0.5, f32::NAN), 0.0);
        assert_eq!(force_to_iq(1.0, 10.0, 0.5, 0.0), 0.0);
    }
}
