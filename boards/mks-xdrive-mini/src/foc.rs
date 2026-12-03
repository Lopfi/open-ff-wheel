//! The current-loop interrupt (ADC end of injected conversion, highest
//! priority) and its mailboxes to the rest of the firmware.
//!
//! Per PWM period: read phase currents (ADC2/ADC3) and Vbus/temperatures
//! (ADC1), read the encoder (pipelined SPI frame), run
//! [`foc_core::MotorController`], apply duties, run the brake chopper.
//! All logic lives in host-tested crates; this file is glue.
//!
//! 🧪 Not yet run on hardware. Measure the ISR time (`isr_cycles` in the
//! telemetry) and scope the PWM before connecting a motor.

use core::cell::{Cell, RefCell};

use drive_hal::{AngleError, BrakeChopper, Phases, PwmStage};
use embassy_stm32::adc::{Adc, AdcChannel, InjectedAdc, SampleTime};
use embassy_stm32::interrupt;
use embassy_stm32::pac::adc::vals::Exten;
use embassy_stm32::peripherals::{ADC1, PA5, PA6, PC5};
use embassy_stm32::triggers::TIM1_TRGO;
use embassy_stm32::Peri;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::blocking_mutex::Mutex;
use foc_core::controller::{CalibrationResult, Inputs};
use foc_core::{Command, MotorConfig, MotorController, Turns};
use safety::{BrakeConfig, BrakeController};
use sensors::analog::{adc_to_volts, bus_voltage, NtcDivider, ShuntAmp};
use sensors::as5047::{counts_to_radians, As5047p};

use crate::board;
use crate::power_stage::{self, Brake, CurrentAdc, PowerStage};
use crate::spi_bus::CsDevice;

/// ADC reference (AVCC).
const VREF: f32 = 3.3;

/// Snapshot published by the ISR every period.
#[derive(Clone, Copy, Debug, Default)]
pub struct Telemetry {
    /// Offset-corrected phase currents (A).
    pub currents: Phases<f32>,
    /// d/q current (A).
    pub id: f32,
    /// q current (A).
    pub iq: f32,
    /// d voltage (V).
    pub vd: f32,
    /// q voltage (V).
    pub vq: f32,
    /// Bus voltage (V).
    pub vbus: f32,
    /// FET temperature (°C); NaN if the thermistor reads open/short.
    pub fet_temp: f32,
    /// Multi-turn position.
    pub position: Turns,
    /// Velocity (turns/s).
    pub velocity: f32,
    /// Encoder error count since boot.
    pub encoder_errors: u32,
    /// Last encoder error, cleared by the consumer.
    pub last_encoder_error: Option<AngleError>,
    /// ISR overran (next conversion already done before we finished).
    pub overrun: bool,
    /// ISR duration in CPU cycles (last period).
    pub isr_cycles: u32,
    /// Power stage enabled.
    pub stage_enabled: bool,
    /// Brake hard-overvoltage disabled the gates.
    pub brake_tripped: bool,
}

struct Foc {
    ctrl: MotorController,
    pwm: PowerStage,
    currents: CurrentAdc,
    slow: InjectedAdc<'static, ADC1, 2>,
    encoder: As5047p<CsDevice>,
    brake: Brake,
    brake_ctl: BrakeController,
    amp: ShuntAmp,
    ntc: NtcDivider,
    telemetry: Telemetry,
    /// Torque output allowed (set by the supervisor); otherwise force idle.
    allow_output: bool,
}

static FOC: Mutex<CriticalSectionRawMutex, RefCell<Option<Foc>>> = Mutex::new(RefCell::new(None));
static TELEMETRY: Mutex<CriticalSectionRawMutex, Cell<Telemetry>> =
    Mutex::new(Cell::new(Telemetry {
        currents: Phases {
            a: 0.0,
            b: 0.0,
            c: 0.0,
        },
        id: 0.0,
        iq: 0.0,
        vd: 0.0,
        vq: 0.0,
        vbus: 0.0,
        fet_temp: 0.0,
        position: Turns {
            turns: 0,
            frac: 0.0,
        },
        velocity: 0.0,
        encoder_errors: 0,
        last_encoder_error: None,
        overrun: false,
        isr_cycles: 0,
        stage_enabled: false,
        brake_tripped: false,
    }));
static RESULT: Mutex<CriticalSectionRawMutex, Cell<Option<CalibrationResult>>> =
    Mutex::new(Cell::new(None));

/// Peripherals for the FOC loop.
pub struct FocParts {
    /// TIM1 power stage.
    pub pwm: PowerStage,
    /// ADC2/ADC3 current sampling.
    pub currents: CurrentAdc,
    /// ADC1 for Vbus / FET temperature.
    pub adc1: Peri<'static, ADC1>,
    /// VBUS_S
    pub vbus_pin: Peri<'static, PA6>,
    /// M0_TEMP
    pub fet_temp_pin: Peri<'static, PC5>,
    /// AUX_TEMP (unused for now, reserved)
    pub _aux_temp_pin: Peri<'static, PA5>,
    /// Encoder on the shared SPI bus.
    pub encoder: As5047p<CsDevice>,
    /// Brake chopper.
    pub brake: Brake,
}

/// Install the FOC state and unmask the ADC interrupt at the highest priority.
pub fn start(parts: FocParts, motor: MotorConfig, brake: BrakeConfig, shunt_gain: f32) {
    // Vbus and FET temperature, sampled together with the currents.
    let slow = Adc::new(parts.adc1).setup_injected_conversions(
        [
            (parts.vbus_pin.degrade_adc(), SampleTime::CYCLES15),
            (parts.fet_temp_pin.degrade_adc(), SampleTime::CYCLES15),
        ],
        TIM1_TRGO,
        Exten::RISING_EDGE,
        false,
    );
    let dt = parts.pwm.period();
    let foc = Foc {
        ctrl: MotorController::new(motor, dt),
        pwm: parts.pwm,
        currents: parts.currents,
        slow,
        encoder: parts.encoder,
        brake: parts.brake,
        brake_ctl: BrakeController::new(brake),
        amp: ShuntAmp {
            shunt_ohms: board::SHUNT_OHMS,
            gain: shunt_gain,
            v_ref: VREF,
            inverted: false,
        },
        ntc: NtcDivider {
            v_supply: VREF,
            r_fixed: board::NTC_PULLDOWN_OHMS,
            r0: board::NTC_R25_OHMS,
            t0_c: 25.0,
            beta: board::NTC_BETA,
        },
        telemetry: Telemetry::default(),
        allow_output: false,
    };
    FOC.lock(|f| f.replace(Some(foc)));

    use embassy_stm32::interrupt::{InterruptExt, Priority};
    interrupt::ADC.set_priority(Priority::P0);
    // SAFETY: the handler only touches state installed above.
    unsafe { interrupt::ADC.enable() };
}

/// Send a command to the motor controller (takes effect next period).
/// Output-producing commands are ignored unless output is allowed.
pub fn command(cmd: Command) {
    FOC.lock(|f| {
        if let Some(f) = f.borrow_mut().as_mut() {
            f.ctrl.command(cmd);
        }
    });
}

/// Allow or forbid the power stage (driven by the safety supervisor). On the
/// transition to forbidden the stage is disabled in the same call and the
/// controller idled. Commands that need no output (current-offset
/// measurement) keep running while forbidden.
pub fn set_output_allowed(allowed: bool) {
    FOC.lock(|f| {
        if let Some(f) = f.borrow_mut().as_mut() {
            if !allowed {
                f.pwm.disable();
                if f.allow_output {
                    f.ctrl.command(Command::Idle);
                }
            }
            f.allow_output = allowed;
        }
    });
}

/// Replace the motor configuration.
pub fn set_motor_config(cfg: MotorConfig) {
    FOC.lock(|f| {
        if let Some(f) = f.borrow_mut().as_mut() {
            f.ctrl.set_config(cfg);
        }
    });
}

/// Latest telemetry.
pub fn telemetry() -> Telemetry {
    TELEMETRY.lock(|t| t.get())
}

/// Take a finished calibration result, if any.
pub fn take_result() -> Option<CalibrationResult> {
    RESULT.lock(|r| r.take())
}

#[interrupt]
fn ADC() {
    let start = cortex_m::peripheral::DWT::cycle_count();
    FOC.lock(|f| {
        let mut f = f.borrow_mut();
        let Some(f) = f.as_mut() else { return };
        tick(f, start);
    });
}

#[inline(always)]
fn tick(f: &mut Foc, start: u32) {
    let (raw_b, raw_c) = f.currents.read();
    let [raw_vbus, raw_temp] = f.slow.read_injected_samples();

    let ib = f.amp.amps_from_counts(raw_b, VREF);
    let ic = f.amp.amps_from_counts(raw_c, VREF);
    let ia = -(ib + ic);
    let vbus = bus_voltage(adc_to_volts(raw_vbus, VREF), board::VBUS_DIVIDER);
    let fet_temp = f
        .ntc
        .temperature(adc_to_volts(raw_temp, VREF))
        .unwrap_or(f32::NAN);

    // Encoder: pipelined, returns the sample latched one period ago.
    let theta_m = match f.encoder.angle_pipelined() {
        Ok(c) => Ok(counts_to_radians(c)),
        Err(e) => Err(e.to_angle_error()),
    };

    let out = f.ctrl.tick(Inputs {
        currents: Phases::new(ia, ib, ic),
        theta_m,
        v_bus: vbus,
    });

    // Brake chopper runs regardless of the motor state.
    let brake = f.brake_ctl.update(vbus);
    f.brake.set_duty(brake.duty);

    match out.duties {
        Some(d) if f.allow_output && !brake.disable_gates => {
            f.pwm.set_duties(d);
            if !f.pwm.is_enabled() {
                f.pwm.enable();
            }
        }
        _ => {
            if f.pwm.is_enabled() {
                f.pwm.disable();
            }
        }
    }

    if let Some(r) = out.result {
        RESULT.lock(|c| c.set(Some(r)));
    }

    let t = &mut f.telemetry;
    t.currents = out.currents;
    t.id = out.i_dq.d;
    t.iq = out.i_dq.q;
    t.vd = out.v_dq.d;
    t.vq = out.v_dq.q;
    t.vbus = vbus;
    t.fet_temp = fet_temp;
    t.position = out.position;
    t.velocity = out.velocity;
    if let Some(e) = out.angle_error {
        t.encoder_errors = t.encoder_errors.wrapping_add(1);
        t.last_encoder_error = Some(e);
    }
    t.stage_enabled = f.pwm.is_enabled();
    t.brake_tripped = brake.disable_gates;
    // Overrun: the next conversion already finished while we were busy.
    t.overrun |= power_stage::conversion_pending();
    t.isr_cycles = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start);
    let snapshot = *t;
    TELEMETRY.lock(|c| c.set(snapshot));
}

/// Clear the latched overrun flag and last encoder error (after the
/// supervisor consumed them).
pub fn clear_events() {
    FOC.lock(|f| {
        if let Some(f) = f.borrow_mut().as_mut() {
            f.telemetry.overrun = false;
            f.telemetry.last_encoder_error = None;
        }
    });
}
