//! Firmware-side ("local") effects that don't come from the game.

use crate::config::FfbConfig;
use crate::WheelState;
use core::f32::consts::PI;

/// ⚠️ Software endstop force: a stiff spring plus damping beyond the
/// rotation range (`|position| > 1`). Never pushes the wheel further out,
/// limited to `endstop_max`. Zero inside the range.
pub fn endstop(s: &WheelState, cfg: &FfbConfig) -> f32 {
    let p = s.position;
    if p.is_nan() || libm::fabsf(p) <= 1.0 {
        return 0.0;
    }
    // Half the rotation range in degrees, recovered from the two position
    // representations (well defined since |p| > 1).
    let half_range = libm::fabsf(s.position_deg / p);
    let excess_deg = (libm::fabsf(p) - 1.0) * half_range;
    let dir = -libm::copysignf(1.0, p); // towards the range
    let max = cfg.endstop_max.clamp(0.0, 1.0);
    // Clamp the spring *before* adding damping: otherwise a saturated spring
    // hides the damping term and the stored energy flings the wheel back out
    // of the endstop undamped (found in the end-to-end simulation).
    let spring = (dir * cfg.endstop_stiffness_per_deg * excess_deg).clamp(-max, max);
    let damping = -cfg.endstop_damping_per_dps * s.velocity_dps;
    let f = spring + damping;
    // Never push outward; at most endstop_max inward.
    let f = if dir > 0.0 {
        f.clamp(0.0, max)
    } else {
        f.clamp(-max, 0.0)
    };
    if f.is_finite() {
        f
    } else {
        // Non-finite config/state: still push back as hard as allowed.
        dir * max
    }
}

/// Idle spring towards center, limited to `idle_spring_max`.
pub fn idle_spring(s: &WheelState, cfg: &FfbConfig) -> f32 {
    let m = cfg.idle_spring_max.max(0.0);
    (-cfg.idle_spring_per_deg * s.position_deg).clamp(-m, m)
}

/// User damper: `−c · velocity`.
pub fn user_damper(s: &WheelState, cfg: &FfbConfig) -> f32 {
    -cfg.user_damper_per_dps * s.velocity_dps
}

/// User inertia: `−m · acceleration`.
pub fn user_inertia(s: &WheelState, cfg: &FfbConfig) -> f32 {
    -cfg.user_inertia_per_dps2 * s.acceleration_dps2
}

/// User friction: constant magnitude opposing motion, ramped in with a
/// half-sine over `user_friction_rampup_dps`.
pub fn user_friction(s: &WheelState, cfg: &FfbConfig) -> f32 {
    let v = s.velocity_dps;
    let r = cfg.user_friction_rampup_dps;
    let a = libm::fabsf(v);
    let ramp = if r > 0.0 && a < r {
        (1.0 + libm::sinf(PI * (a / r - 0.5))) * 0.5
    } else if a == 0.0 {
        0.0
    } else {
        1.0
    };
    -libm::copysignf(cfg.user_friction * ramp, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturated_endstop_still_damps_the_rebound() {
        let cfg = FfbConfig {
            endstop_stiffness_per_deg: 0.25,
            endstop_damping_per_dps: 0.005,
            ..FfbConfig::default()
        };
        // 100° past the −450° stop: spring alone is far beyond saturation.
        let deep = |v: f32| WheelState {
            position: -550.0 / 450.0,
            position_deg: -550.0,
            velocity_dps: v,
            acceleration_dps2: 0.0,
        };
        // Moving further out: full push back.
        assert_eq!(endstop(&deep(-300.0), &cfg), 1.0);
        // Moving back in fast: damping reduces the push instead of
        // flinging the wheel out.
        let f = endstop(&deep(150.0), &cfg);
        assert!(f < 0.5, "{f}");
        assert_eq!(endstop(&deep(1000.0), &cfg), 0.0);
    }
}
