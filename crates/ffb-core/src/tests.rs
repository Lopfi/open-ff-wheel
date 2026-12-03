//! Host tests for the full pipeline, driven by raw HID reports.

use super::*;
use hid_pid::{BlockLoadStatus, EffectType};

const MS: u64 = 1000;

/// Config with everything local and filtering turned off, so game effects
/// show up unmodified in the output.
fn raw_cfg() -> FfbConfig {
    FfbConfig {
        idle_spring_per_deg: 0.0,
        user_damper_per_dps: 0.0,
        user_friction: 0.0,
        user_inertia_per_dps2: 0.0,
        lowpass: None,
        notch: None,
        slew_rate_per_s: 0.0,
        ..Default::default()
    }
}

fn ffb() -> Ffb<40> {
    Ffb::new(raw_cfg())
}

fn send(f: &mut Ffb<40>, bytes: &[u8], now: u64) {
    let r = OutputReport::parse(bytes).expect("parse");
    f.apply(&r, now).expect("apply");
}

fn create(f: &mut Ffb<40>, t: EffectType) -> u8 {
    let bl = f.engine.handle_create_new_effect(&[0x11, t as u8, 0, 0]);
    assert_eq!(bl.status, BlockLoadStatus::Success);
    bl.block_index
}

#[derive(Clone, Copy)]
struct Fx {
    duration_ms: u16,
    sample_ms: u16,
    delay_ms: u16,
    gain: u8,
    flags: u8,
    direction: u16,
}

/// Polar direction 90° (DirectInput "east"): projection +1 on X.
const EAST: Fx = Fx {
    duration_ms: 0xFFFF,
    sample_ms: 0,
    delay_ms: 0,
    gain: 255,
    flags: 0x03,
    direction: 9000,
};

fn set_effect(f: &mut Ffb<40>, b: u8, t: EffectType, fx: Fx) {
    let d = fx.duration_ms.to_le_bytes();
    let s = fx.sample_ms.to_le_bytes();
    let dl = fx.delay_ms.to_le_bytes();
    let dir = fx.direction.to_le_bytes();
    let r = [
        1, b, t as u8, d[0], d[1], 0, 0, s[0], s[1], dl[0], dl[1], fx.gain, 0, fx.flags, dir[0],
        dir[1], 0, 0,
    ];
    send(f, &r, 0);
}

fn op(f: &mut Ffb<40>, b: u8, op: u8, loops: u8, now: u64) {
    send(f, &[0x0A, b, op, loops], now);
}

fn constant(f: &mut Ffb<40>, b: u8, mag: i16) {
    let m = mag.to_le_bytes();
    send(f, &[5, b, m[0], m[1]], 0);
}

fn periodic(f: &mut Ffb<40>, b: u8, mag: u16, offset: i16, phase: u16, period_ms: u32) {
    let m = mag.to_le_bytes();
    let o = offset.to_le_bytes();
    let p = phase.to_le_bytes();
    let t = period_ms.to_le_bytes();
    send(
        f,
        &[
            4, b, m[0], m[1], o[0], o[1], p[0], p[1], t[0], t[1], t[2], t[3],
        ],
        0,
    );
}

#[allow(clippy::too_many_arguments)]
fn condition(f: &mut Ffb<40>, b: u8, cp: i16, pc: i16, nc: i16, ps: u16, ns: u16, db: u16) {
    let mut r = [3u8, b, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    r[3..5].copy_from_slice(&cp.to_le_bytes());
    r[5..7].copy_from_slice(&pc.to_le_bytes());
    r[7..9].copy_from_slice(&nc.to_le_bytes());
    r[9..11].copy_from_slice(&ps.to_le_bytes());
    r[11..13].copy_from_slice(&ns.to_le_bytes());
    r[13..15].copy_from_slice(&db.to_le_bytes());
    send(f, &r, 0);
}

fn at(pos: f32) -> WheelState {
    WheelState {
        position: pos,
        position_deg: pos * 450.0,
        ..Default::default()
    }
}

fn force(f: &mut Ffb<40>, now: u64, s: &WheelState) -> f32 {
    f.compute(now, s).force
}

fn close(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b) = ($a, $b);
        assert!(close(a, b, $tol), "{} = {a}, expected {b}", stringify!($a));
    }};
    ($a:expr, $b:expr) => {
        assert_close!($a, $b, 1e-3)
    };
}

/// One constant force effect at half magnitude, started at t = 0.
fn half_constant(fx: Fx) -> (Ffb<40>, u8) {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Constant);
    set_effect(&mut f, b, EffectType::Constant, fx);
    constant(&mut f, b, 16384);
    op(&mut f, b, 1, 1, 0);
    (f, b)
}

// ---------------------------------------------------------------- pool

#[test]
fn pool_alloc_free_full() {
    let mut f = Ffb::<3>::new(raw_cfg());
    let e = &mut f.engine;
    let pool = e.pool();
    assert_eq!(pool.max_simultaneous_effects, 3);
    assert!(pool.device_managed_pool);
    let full = 3 * hid_pid::POOL_BYTES_PER_EFFECT;
    assert_eq!(pool.ram_pool_size, full);
    let mk = |e: &mut EffectEngine<3>| e.handle_create_new_effect(&[0x11, 1, 0, 0]);
    assert_eq!(mk(e).block_index, 1);
    assert_eq!(mk(e).block_index, 2);
    let third = mk(e);
    assert_eq!(
        (third.block_index, third.status),
        (3, BlockLoadStatus::Success)
    );
    assert_eq!(third.ram_pool_available, 0);
    assert_eq!(e.block_load(), third);
    let fourth = mk(e);
    assert_eq!(fourth.status, BlockLoadStatus::Full);
    assert_eq!(e.block_load().status, BlockLoadStatus::Full);
    // Free block 2 and reuse it.
    let r = OutputReport::parse(&[0x0B, 2]).unwrap();
    e.apply(&r, 0).unwrap();
    assert_eq!(e.allocated(), 2);
    assert!(e.effect(2).is_none());
    assert_eq!(mk(e).block_index, 2);
    // Invalid request → Error.
    assert_eq!(
        e.handle_create_new_effect(&[0x11, 99, 0, 0]).status,
        BlockLoadStatus::Error
    );
    assert_eq!(
        e.handle_create_new_effect(&[0x11]).status,
        BlockLoadStatus::Error
    );
}

#[test]
fn reports_for_unallocated_blocks_are_rejected() {
    let mut f = ffb();
    let r = OutputReport::parse(&[5, 3, 0, 0x40]).unwrap();
    assert_eq!(f.apply(&r, 0), Err(ApplyError::NotAllocated(3)));
    // Beyond the engine's pool size (descriptor allows up to 40).
    let mut small = Ffb::<2>::new(raw_cfg());
    let r = OutputReport::parse(&[0x0B, 3]).unwrap();
    assert_eq!(small.apply(&r, 0), Err(ApplyError::NotAllocated(3)));
}

#[test]
fn created_effect_has_spec_defaults() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Spring);
    let e = f.engine.effect(b).unwrap();
    assert_eq!(e.effect_type, EffectType::Spring);
    assert_eq!(e.duration_us, None);
    assert_eq!(e.gain, 1.0);
    assert!(!e.playing);
}

// ---------------------------------------------------------- constant/dir

#[test]
fn constant_force_and_direction() {
    let s = at(0.0);
    // Polar 90° → DirectInput force "from the east" → negative on wheel.
    let (mut f, _) = half_constant(EAST);
    let out = f.compute(MS, &s);
    assert_close!(out.force, -0.5, 1e-3);
    assert_close!(out.contributions.constant, -0.5, 1e-3);
    assert_eq!(out.active_effects, 1);

    let (mut f, _) = half_constant(Fx {
        direction: 27000,
        ..EAST
    });
    assert_close!(force(&mut f, MS, &s), 0.5);

    // Polar 0° / 180° have no X component.
    let (mut f, _) = half_constant(Fx {
        direction: 0,
        ..EAST
    });
    assert_close!(force(&mut f, MS, &s), 0.0);

    // Axis enable without direction enable: linear 0..36000 → −1..1.
    let (mut f, _) = half_constant(Fx {
        flags: 0x01,
        direction: 36000,
        ..EAST
    });
    assert_close!(force(&mut f, MS, &s), -0.5);
    let (mut f, _) = half_constant(Fx {
        flags: 0x01,
        direction: 0,
        ..EAST
    });
    assert_close!(force(&mut f, MS, &s), 0.5);

    // Neither axis nor direction enabled → no force.
    let (mut f, _) = half_constant(Fx { flags: 0, ..EAST });
    assert_close!(force(&mut f, MS, &s), 0.0);
}

#[test]
fn magnitude_update_while_playing() {
    let (mut f, b) = half_constant(EAST);
    assert_close!(force(&mut f, MS, &at(0.0)), -0.5);
    constant(&mut f, b, -32767);
    assert_close!(force(&mut f, 2 * MS, &at(0.0)), 1.0);
}

#[test]
fn effect_and_device_gain() {
    let (mut f, _) = half_constant(Fx { gain: 51, ..EAST }); // 20 %
    assert_close!(force(&mut f, MS, &at(0.0)), -0.1);
    send(&mut f, &[0x0D, 128], MS);
    assert_close!(force(&mut f, 2 * MS, &at(0.0)), -0.1 * 128.0 / 255.0);
    send(&mut f, &[0x0D, 0], MS);
    assert_close!(force(&mut f, 3 * MS, &at(0.0)), 0.0);
}

#[test]
fn per_type_and_global_gain() {
    let (mut f, _) = half_constant(EAST);
    let mut cfg = raw_cfg();
    cfg.effect_gains.constant = 0.5;
    cfg.effect_gains.spring = 0.0;
    f.set_config(cfg);
    assert_close!(force(&mut f, MS, &at(0.0)), -0.25);
    cfg.global_gain = 0.5;
    f.set_config(cfg);
    assert_close!(force(&mut f, 2 * MS, &at(0.0)), -0.125);
}

// --------------------------------------------------------------- timing

#[test]
fn duration_and_infinite() {
    let (mut f, b) = half_constant(Fx {
        duration_ms: 100,
        ..EAST
    });
    assert_close!(force(&mut f, 99 * MS, &at(0.0)), -0.5);
    assert_close!(force(&mut f, 100 * MS, &at(0.0)), 0.0);
    assert!(!f.engine.effect(b).unwrap().playing);
    assert!(!f.engine.pid_state(true).effect_playing);

    // 0xFFFF and 0 both mean infinite.
    for d in [0xFFFF, 0] {
        let (mut f, _) = half_constant(Fx {
            duration_ms: d,
            ..EAST
        });
        assert_close!(force(&mut f, 3_600_000 * MS, &at(0.0)), -0.5);
    }
}

#[test]
fn start_delay() {
    let (mut f, _) = half_constant(Fx {
        delay_ms: 50,
        duration_ms: 100,
        ..EAST
    });
    assert_close!(force(&mut f, 49 * MS, &at(0.0)), 0.0);
    assert_close!(force(&mut f, 50 * MS, &at(0.0)), -0.5);
    assert_close!(force(&mut f, 149 * MS, &at(0.0)), -0.5);
    assert_close!(force(&mut f, 150 * MS, &at(0.0)), 0.0);
}

#[test]
fn loop_count() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Ramp);
    set_effect(
        &mut f,
        b,
        EffectType::Ramp,
        Fx {
            duration_ms: 100,
            ..EAST
        },
    );
    send(&mut f, &[6, b, 0, 0, 0xFF, 0x7F], 0); // ramp 0 → 1
    op(&mut f, b, 1, 2, 0);
    // Ramp restarts every loop.
    assert_close!(force(&mut f, 50 * MS, &at(0.0)), -0.5);
    assert_close!(force(&mut f, 150 * MS, &at(0.0)), -0.5);
    assert_close!(force(&mut f, 200 * MS, &at(0.0)), 0.0);
    // 255 = loop forever.
    op(&mut f, b, 1, 255, 1_000 * MS);
    assert_close!(force(&mut f, 1_000_000 * MS + 1_050 * MS, &at(0.0)), -0.5);
}

#[test]
fn sample_period_holds_value() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::SawtoothUp);
    set_effect(
        &mut f,
        b,
        EffectType::SawtoothUp,
        Fx {
            sample_ms: 10,
            ..EAST
        },
    );
    periodic(&mut f, b, 32767, 0, 0, 100);
    op(&mut f, b, 1, 1, 0);
    let v0 = force(&mut f, 0, &at(0.0));
    assert_close!(v0, 1.0); // saw up starts at −1, negated by direction
    assert_close!(force(&mut f, 9 * MS, &at(0.0)), v0);
    assert_close!(force(&mut f, 10 * MS, &at(0.0)), -(-1.0 + 0.2));
}

#[test]
fn stop_and_start_solo() {
    let mut f = ffb();
    let a = create(&mut f, EffectType::Constant);
    let b = create(&mut f, EffectType::Constant);
    for x in [a, b] {
        set_effect(&mut f, x, EffectType::Constant, EAST);
        constant(&mut f, x, 8192);
        op(&mut f, x, 1, 1, 0);
    }
    assert_close!(force(&mut f, MS, &at(0.0)), -0.5, 2e-3);
    op(&mut f, a, 3, 0, MS);
    assert_close!(force(&mut f, 2 * MS, &at(0.0)), -0.25, 2e-3);
    op(&mut f, a, 2, 1, 2 * MS);
    assert!(!f.engine.effect(b).unwrap().playing);
    assert!(f.engine.effect(a).unwrap().playing);
    assert_close!(force(&mut f, 3 * MS, &at(0.0)), -0.25, 2e-3);
}

// ------------------------------------------------------------- envelope

#[test]
fn envelope_attack_and_fade() {
    let (mut f, b) = half_constant(Fx {
        duration_ms: 1000,
        ..EAST
    });
    // attack level 0 over 100 ms, fade to 0 over the last 200 ms
    let mut r = [2u8, b, 0, 0, 0, 0, 100, 0, 0, 0, 200, 0, 0, 0];
    send(&mut f, &r, 0);
    let s = at(0.0);
    assert_close!(force(&mut f, 0, &s), 0.0);
    assert_close!(force(&mut f, 50 * MS, &s), -0.25);
    assert_close!(force(&mut f, 500 * MS, &s), -0.5);
    assert_close!(force(&mut f, 900 * MS, &s), -0.25);
    assert_close!(force(&mut f, 999 * MS, &s), -0.0025);

    // Attack level above the sustain level, negative magnitude keeps sign.
    constant(&mut f, b, -16384);
    r[2..4].copy_from_slice(&32767u16.to_le_bytes());
    send(&mut f, &r, 0);
    op(&mut f, b, 1, 1, 0);
    assert_close!(force(&mut f, 0, &s), 1.0);
    assert_close!(force(&mut f, 50 * MS, &s), 0.75);
}

#[test]
fn envelope_on_infinite_effect_only_attacks() {
    let (mut f, b) = half_constant(EAST);
    send(&mut f, &[2, b, 0, 0, 0, 0, 100, 0, 0, 0, 200, 0, 0, 0], 0);
    assert_close!(force(&mut f, 50 * MS, &at(0.0)), -0.25);
    assert_close!(force(&mut f, 10_000 * MS, &at(0.0)), -0.5);
}

#[test]
fn envelope_on_periodic_scales_magnitude_not_offset() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Square);
    set_effect(
        &mut f,
        b,
        EffectType::Square,
        Fx {
            duration_ms: 1000,
            ..EAST
        },
    );
    periodic(&mut f, b, 16384, 8192, 0, 100);
    send(&mut f, &[2, b, 0, 0, 0, 0, 100, 0, 0, 0, 0, 0, 0, 0], 0);
    op(&mut f, b, 1, 1, 0);
    // At t=0 magnitude is 0 → only the offset remains (negated).
    assert_close!(force(&mut f, 0, &at(0.0)), -0.25);
}

// ---------------------------------------------------------------- ramp

#[test]
fn ramp() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Ramp);
    set_effect(
        &mut f,
        b,
        EffectType::Ramp,
        Fx {
            duration_ms: 1000,
            ..EAST
        },
    );
    send(&mut f, &[6, b, 0x01, 0x80, 0xFF, 0x7F], 0); // −1 → +1
    op(&mut f, b, 1, 1, 0);
    let s = at(0.0);
    assert_close!(force(&mut f, 0, &s), 1.0);
    assert_close!(force(&mut f, 250 * MS, &s), 0.5);
    assert_close!(force(&mut f, 500 * MS, &s), 0.0);
    assert_close!(force(&mut f, 750 * MS, &s), -0.5);
    let out = f.compute(800 * MS, &s);
    assert_close!(out.contributions.ramp, -0.6);
}

// ------------------------------------------------------------- periodic

fn periodic_effect(t: EffectType, mag: u16, offset: i16, phase: u16) -> Ffb<40> {
    let mut f = ffb();
    let b = create(&mut f, t);
    set_effect(&mut f, b, t, EAST);
    periodic(&mut f, b, mag, offset, phase, 100);
    op(&mut f, b, 1, 1, 0);
    f
}

/// Waveform value (before the DirectInput sign flip) at `ms`.
fn wave(f: &mut Ffb<40>, ms: u64) -> f32 {
    -f.compute(ms * MS, &at(0.0)).force
}

#[test]
fn sine() {
    let mut f = periodic_effect(EffectType::Sine, 32767, 0, 0);
    assert_close!(wave(&mut f, 0), 0.0);
    assert_close!(wave(&mut f, 25), 1.0);
    assert_close!(wave(&mut f, 50), 0.0);
    assert_close!(wave(&mut f, 75), -1.0);
    assert_close!(wave(&mut f, 125), 1.0);
    let out = f.compute(25 * MS, &at(0.0));
    assert_close!(out.contributions.periodic, -1.0);
}

#[test]
fn sine_with_phase_offset_and_magnitude() {
    // 90° phase → cosine; offset 0.25, magnitude 0.5.
    let mut f = periodic_effect(EffectType::Sine, 16384, 8192, 9000);
    assert_close!(wave(&mut f, 0), 0.75);
    assert_close!(wave(&mut f, 25), 0.25);
    assert_close!(wave(&mut f, 50), -0.25);
}

#[test]
fn square() {
    let mut f = periodic_effect(EffectType::Square, 32767, 0, 0);
    assert_close!(wave(&mut f, 10), 1.0);
    assert_close!(wave(&mut f, 60), -1.0);
    let mut f = periodic_effect(EffectType::Square, 32767, 0, 18000);
    assert_close!(wave(&mut f, 10), -1.0);
}

#[test]
fn triangle() {
    let mut f = periodic_effect(EffectType::Triangle, 32767, 0, 0);
    assert_close!(wave(&mut f, 0), -1.0);
    assert_close!(wave(&mut f, 25), 0.0);
    assert_close!(wave(&mut f, 50), 1.0);
    assert_close!(wave(&mut f, 75), 0.0);
}

#[test]
fn sawtooth_up_and_down() {
    let mut f = periodic_effect(EffectType::SawtoothUp, 32767, 0, 0);
    assert_close!(wave(&mut f, 0), -1.0);
    assert_close!(wave(&mut f, 50), 0.0);
    assert_close!(wave(&mut f, 99), 0.98);
    let mut f = periodic_effect(EffectType::SawtoothDown, 32767, 0, 0);
    assert_close!(wave(&mut f, 0), 1.0);
    assert_close!(wave(&mut f, 50), 0.0);
    assert_close!(wave(&mut f, 75), -0.5);
}

#[test]
fn periodic_period_is_never_zero() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Sine);
    set_effect(&mut f, b, EffectType::Sine, EAST);
    periodic(&mut f, b, 32767, 0, 0, 0);
    op(&mut f, b, 1, 1, 0);
    assert!(force(&mut f, 1234, &at(0.0)).is_finite());
    assert_eq!(f.engine.effect(b).unwrap().period_us, 1000);
}

// ----------------------------------------------------------- conditions

fn cond_effect(t: EffectType) -> (Ffb<40>, u8) {
    let mut f = ffb();
    let b = create(&mut f, t);
    // Conditions ignore the direction on a single-axis device.
    set_effect(
        &mut f,
        b,
        t,
        Fx {
            direction: 0,
            ..EAST
        },
    );
    op(&mut f, b, 1, 1, 0);
    (f, b)
}

#[test]
fn spring_pulls_to_center() {
    let (mut f, b) = cond_effect(EffectType::Spring);
    condition(&mut f, b, 0, 32767, 32767, 32767, 32767, 0);
    assert_close!(force(&mut f, MS, &at(0.0)), 0.0);
    assert_close!(force(&mut f, MS, &at(0.5)), -0.5);
    assert_close!(force(&mut f, MS, &at(-0.25)), 0.25);
    assert_close!(f.compute(MS, &at(0.5)).contributions.spring, -0.5);
}

#[test]
fn spring_center_deadband_saturation_and_asymmetry() {
    let (mut f, b) = cond_effect(EffectType::Spring);
    // cp +0.25, dead band 0.125, pos coef 1, neg coef 0.5, pos sat 0.2, neg sat 1.
    condition(&mut f, b, 8192, 32767, 16384, 6553, 32767, 4096);
    assert_close!(force(&mut f, MS, &at(0.25)), 0.0);
    assert_close!(force(&mut f, MS, &at(0.37)), 0.0); // inside dead band
    assert_close!(force(&mut f, MS, &at(0.425)), -0.05); // 1·(0.425−0.375)
    assert_close!(force(&mut f, MS, &at(0.9)), -0.2); // saturated
    assert_close!(force(&mut f, MS, &at(-0.875)), 0.5); // 0.5·(−0.875−0.125)
}

#[test]
fn negative_coefficient_pushes_away() {
    let (mut f, b) = cond_effect(EffectType::Spring);
    condition(&mut f, b, 0, -32767, -32767, 32767, 32767, 0);
    assert_close!(force(&mut f, MS, &at(0.5)), 0.5);
}

#[test]
fn damper_opposes_velocity() {
    let (mut f, b) = cond_effect(EffectType::Damper);
    condition(&mut f, b, 0, 32767, 32767, 32767, 32767, 0);
    let fs = f.config().condition_scaling.damper_full_scale_dps;
    let s = WheelState {
        velocity_dps: 0.5 * fs,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &s), -0.5);
    let s = WheelState {
        velocity_dps: -2.0 * fs,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &s), 1.0); // saturated
    assert_close!(f.compute(MS, &s).contributions.damper, 1.0);
}

#[test]
fn inertia_opposes_acceleration() {
    let (mut f, b) = cond_effect(EffectType::Inertia);
    condition(&mut f, b, 0, 32767, 32767, 16384, 16384, 0);
    let fs = f.config().condition_scaling.inertia_full_scale_dps2;
    let s = WheelState {
        acceleration_dps2: 0.25 * fs,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &s), -0.25);
    let s = WheelState {
        acceleration_dps2: -fs,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &s), 0.5);
}

#[test]
fn friction_constant_against_motion_with_rampup() {
    let (mut f, b) = cond_effect(EffectType::Friction);
    condition(&mut f, b, 0, 16384, 16384, 32767, 32767, 0);
    let sc = f.config().condition_scaling;
    let v = |n: f32| WheelState {
        velocity_dps: n * sc.friction_full_scale_dps,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &v(0.0)), 0.0);
    // Half-way through the ramp-up → half force.
    assert_close!(force(&mut f, MS, &v(sc.friction_rampup / 2.0)), -0.25);
    assert_close!(force(&mut f, MS, &v(0.5)), -0.5);
    assert_close!(force(&mut f, MS, &v(0.9)), -0.5);
    assert_close!(force(&mut f, MS, &v(-0.9)), 0.5);
    assert_close!(f.compute(MS, &v(-0.9)).contributions.friction, 0.5);
}

#[test]
fn condition_for_other_axis_is_ignored() {
    let (mut f, b) = cond_effect(EffectType::Spring);
    let mut r = [
        3u8, b, 1, 0, 0, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0, 0,
    ];
    send(&mut f, &r, 0);
    assert_close!(force(&mut f, MS, &at(0.5)), 0.0);
    r[2] = 0;
    send(&mut f, &r, 0);
    assert_close!(force(&mut f, MS, &at(0.5)), -0.5);
}

#[test]
fn effect_gain_applies_to_conditions() {
    let mut f = ffb();
    let b = create(&mut f, EffectType::Spring);
    set_effect(&mut f, b, EffectType::Spring, Fx { gain: 51, ..EAST });
    condition(&mut f, b, 0, 32767, 32767, 32767, 32767, 0);
    op(&mut f, b, 1, 1, 0);
    assert_close!(force(&mut f, MS, &at(1.0)), -0.2);
}

// ------------------------------------------------------- device control

#[test]
fn device_control_enable_disable_stop_reset() {
    let (mut f, b) = half_constant(EAST);
    assert!(f.engine.actuators_enabled()); // enabled by Set Effect
    send(&mut f, &[0x0C, 0x02], MS); // disable
    assert_close!(force(&mut f, 2 * MS, &at(0.0)), 0.0);
    let st = f.engine.pid_state(true);
    assert!(!st.actuators_enabled && st.effect_playing && st.actuator_power);
    send(&mut f, &[0x0C, 0x01], MS); // enable
    assert_close!(force(&mut f, 3 * MS, &at(0.0)), -0.5);
    send(&mut f, &[0x0C, 0x04], MS); // stop all
    assert_close!(force(&mut f, 4 * MS, &at(0.0)), 0.0);
    assert!(f.engine.effect(b).is_some());
    send(&mut f, &[0x0D, 10], MS);
    send(&mut f, &[0x0C, 0x08], MS); // reset
    assert_eq!(f.engine.allocated(), 0);
    assert!(f.engine.actuators_enabled());
    assert_eq!(f.engine.device_gain(), 1.0);
}

#[test]
fn pause_freezes_time_and_continue_resumes() {
    let (mut f, b) = half_constant(Fx {
        duration_ms: 100,
        ..EAST
    });
    assert_close!(force(&mut f, 50 * MS, &at(0.0)), -0.5);
    send(&mut f, &[0x0C, 0x10], 50 * MS); // pause
    assert!(f.engine.paused());
    assert!(f.engine.pid_state(true).device_paused);
    assert_close!(force(&mut f, 500 * MS, &at(0.0)), 0.0);
    send(&mut f, &[0x0C, 0x20], 1_000 * MS); // continue
    assert!(!f.engine.paused());
    // 50 ms of the effect remain.
    assert_close!(force(&mut f, 1_049 * MS, &at(0.0)), -0.5);
    assert_close!(force(&mut f, 1_050 * MS, &at(0.0)), 0.0);
    assert!(!f.engine.effect(b).unwrap().playing);
}

// --------------------------------------------------------- local effects

#[test]
fn endstop_always_applies() {
    let mut cfg = raw_cfg();
    cfg.global_gain = 0.0;
    cfg.endstop_stiffness_per_deg = 0.1;
    cfg.endstop_damping_per_dps = 0.0;
    let mut f = Ffb::<40>::new(cfg);
    // Actuators never enabled, no game, zero gain: endstop still works.
    let beyond = |deg: f32| WheelState {
        position: (450.0 + deg) / 450.0,
        position_deg: 450.0 + deg,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &at(0.99)), 0.0);
    assert_close!(force(&mut f, MS, &beyond(2.0)), -0.2);
    let neg = WheelState {
        position: -1.05,
        position_deg: -472.5,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &neg), 1.0); // 22.5° · 0.1, clamped
                                                 // Paused + disabled game also doesn't matter.
    send(&mut f, &[0x0C, 0x12], MS);
    let out = f.compute(MS, &beyond(5.0));
    assert_close!(out.force, -0.5);
    assert_close!(out.contributions.endstop, -0.5);
}

#[test]
fn endstop_damping_never_pushes_outward() {
    let mut cfg = raw_cfg();
    cfg.endstop_stiffness_per_deg = 0.01;
    cfg.endstop_damping_per_dps = 0.01;
    let mut f = Ffb::<40>::new(cfg);
    let s = |vel: f32| WheelState {
        position: 1.01,
        position_deg: 454.5,
        velocity_dps: vel,
        ..Default::default()
    };
    // Moving further out: spring + damping.
    assert_close!(force(&mut f, MS, &s(10.0)), -(0.045 + 0.1));
    // Moving back in fast: damping would exceed the spring → clamp at 0.
    assert_close!(force(&mut f, MS, &s(-100.0)), 0.0);
}

#[test]
fn endstop_overrides_game_force() {
    let (mut f, _) = half_constant(Fx {
        direction: 27000,
        ..EAST
    }); // +0.5 towards positive lock
    let s = WheelState {
        position: 1.1,
        position_deg: 495.0,
        ..Default::default()
    };
    let out = f.compute(MS, &s);
    assert_close!(out.contributions.constant, 0.5);
    // Endstop 45° · 0.1 → clamped to −1, plus the +0.5 game force.
    assert_close!(out.force, -0.5);
}

#[test]
fn idle_spring_only_without_game_effects() {
    let mut cfg = raw_cfg();
    cfg.idle_spring_per_deg = 0.01;
    cfg.idle_spring_max = 0.3;
    let mut f = Ffb::<40>::new(cfg);
    let s = WheelState {
        position: 0.02,
        position_deg: 9.0,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &s), -0.09);
    assert_close!(force(&mut f, MS, &at(0.5)), -0.3); // limited
    let b = create(&mut f, EffectType::Constant);
    set_effect(&mut f, b, EffectType::Constant, EAST);
    constant(&mut f, b, 0);
    op(&mut f, b, 1, 1, MS);
    let out = f.compute(2 * MS, &s);
    assert_eq!(out.contributions.idle_spring, 0.0);
    assert_close!(out.force, 0.0);
    // Disabling actuators brings the idle spring back.
    send(&mut f, &[0x0C, 0x02], 2 * MS);
    assert_close!(force(&mut f, 3 * MS, &s), -0.09);
}

#[test]
fn user_damper_friction_inertia() {
    let mut cfg = raw_cfg();
    cfg.user_damper_per_dps = 0.001;
    let mut f = Ffb::<40>::new(cfg);
    let s = WheelState {
        velocity_dps: 100.0,
        acceleration_dps2: 1000.0,
        ..Default::default()
    };
    let out = f.compute(MS, &s);
    assert_close!(out.force, -0.1);
    assert_close!(out.contributions.user_damper, -0.1);

    cfg.user_damper_per_dps = 0.0;
    cfg.user_friction = 0.05;
    cfg.user_friction_rampup_dps = 10.0;
    f.set_config(cfg);
    assert_close!(force(&mut f, MS, &s), -0.05);
    let slow = WheelState {
        velocity_dps: -5.0,
        ..Default::default()
    };
    assert_close!(force(&mut f, MS, &slow), 0.025);
    assert_close!(force(&mut f, MS, &WheelState::default()), 0.0);

    cfg.user_friction = 0.0;
    cfg.user_inertia_per_dps2 = 0.0001;
    f.set_config(cfg);
    let out = f.compute(MS, &s);
    assert_close!(out.force, -0.1);
    assert_close!(out.contributions.user_inertia, -0.1);
}

// --------------------------------------------------------------- output

#[test]
fn output_clamped_to_max() {
    let mut f = ffb();
    for _ in 0..3 {
        let b = create(&mut f, EffectType::Constant);
        set_effect(&mut f, b, EffectType::Constant, EAST);
        constant(&mut f, b, -32767);
        op(&mut f, b, 1, 1, 0);
    }
    assert_close!(force(&mut f, MS, &at(0.0)), 1.0);
    let mut cfg = raw_cfg();
    cfg.max_output = 0.4;
    f.set_config(cfg);
    let out = f.compute(2 * MS, &at(0.0));
    assert_close!(out.force, 0.4);
    assert_close!(out.contributions.constant, 3.0);
}

#[test]
fn slew_rate_limits_steps() {
    let (mut f, _) = half_constant(EAST);
    let mut cfg = raw_cfg();
    cfg.slew_rate_per_s = 100.0; // 0.1 per ms
    f.set_config(cfg);
    let s = at(0.0);
    // First call: dt = 1/update_rate = 0.5 ms → step 0.05.
    assert_close!(force(&mut f, 1000 * MS, &s), -0.05, 1e-4);
    let mut last = 0.0;
    for i in 1..=10 {
        last = force(&mut f, 1000 * MS + i * MS, &s);
    }
    assert_close!(last, -0.5);
}

#[test]
fn lowpass_smooths_steps() {
    let (mut f, _) = half_constant(EAST);
    let mut cfg = raw_cfg();
    cfg.update_rate_hz = 1000.0;
    cfg.lowpass = Some(FilterConfig {
        freq_hz: 20.0,
        q: 0.707,
    });
    f.set_config(cfg);
    let s = at(0.0);
    let first = force(&mut f, MS, &s);
    assert!(first > -0.05 && first < 0.0, "{first}");
    let mut v = 0.0;
    for i in 2..500 {
        v = force(&mut f, i * MS, &s);
    }
    assert_close!(v, -0.5, 1e-3);
}

#[test]
fn notch_removes_resonance() {
    let mut f = periodic_effect(EffectType::Sine, 32767, 0, 0); // 10 Hz
    let mut cfg = raw_cfg();
    cfg.update_rate_hz = 1000.0;
    cfg.notch = Some(FilterConfig {
        freq_hz: 10.0,
        q: 1.0,
    });
    f.set_config(cfg);
    let mut peak: f32 = 0.0;
    for i in 0..3000u64 {
        let v = force(&mut f, i * MS, &at(0.0));
        if i > 2000 {
            peak = peak.max(v.abs());
        }
    }
    assert!(peak < 0.02, "{peak}");
}

#[test]
fn non_finite_input_is_safe() {
    let mut cfg = raw_cfg();
    cfg.user_damper_per_dps = 0.001;
    cfg.lowpass = Some(FilterConfig {
        freq_hz: 100.0,
        q: 0.7,
    });
    let mut f = Ffb::<40>::new(cfg);
    let bad = WheelState {
        velocity_dps: f32::NAN,
        ..Default::default()
    };
    assert_eq!(force(&mut f, MS, &bad), 0.0);
    // Filters recover afterwards.
    let ok = WheelState {
        velocity_dps: 100.0,
        ..Default::default()
    };
    let mut v = 0.0;
    for i in 2..200 {
        v = force(&mut f, i * MS, &ok);
    }
    assert_close!(v, -0.1);
    // Infinite position beyond the lock still gives a bounded endstop.
    let wild = WheelState {
        position: f32::INFINITY,
        position_deg: f32::INFINITY,
        ..Default::default()
    };
    let v = force(&mut f, 300 * MS, &wild);
    assert!(v.is_finite() && v <= 0.0);
}

#[test]
fn default_config_is_sane() {
    let mut f = Ffb::<40>::default();
    // At rest in the middle: nothing.
    assert_eq!(force(&mut f, MS, &at(0.0)), 0.0);
    // Idle spring pulls back towards center, within its limit.
    let mut v = 0.0;
    for i in 1..200 {
        v = force(&mut f, i * 500, &at(0.2));
    }
    assert!(v < 0.0 && v >= -f.config().idle_spring_max - 1e-6, "{v}");
}
