//! TIM1 three-phase PWM, synchronised current sampling (ADC2/ADC3 injected),
//! and the brake chopper on TIM2.
//!
//! Timing (centre-aligned, PWM mode 1, high side on while `CNT < CCR`):
//!
//! ```text
//!  CNT   0 ───────────/‾‾‾‾‾‾ ARR (peak) ‾‾‾‾‾‾\─────────── 0
//!  high  ███████ on ─┐                         ┌─ on ███████
//!  low               └──── on (all phases) ────┘
//!                         ▲ OC4REF rises at ARR − LEAD → TRGO → ADC2+ADC3 JSTART
//! ```
//!
//! The low-side shunts carry phase current only while the low FETs are on,
//! so the injected conversions are triggered just before the counter peak.
//! New duties are preloaded and take effect at the next update event
//! (counter underflow), i.e. ~½ period after sampling — the current loop's
//! `output_delay_periods` accounts for this.
//!
//! 🧪 Not yet verified on hardware: scope the trigger against the PWM edges.

use drive_hal::{BrakeChopper, Phases, PwmStage};
use embassy_stm32::adc::{Adc, AdcChannel, InjectedAdc, SampleTime};
use embassy_stm32::gpio::{Level, Output, OutputType, Speed};
use embassy_stm32::pac;
use embassy_stm32::pac::adc::vals::Exten;
use embassy_stm32::pac::timer::vals::{Cms, Mms, Ocm};
use embassy_stm32::peripherals::{
    ADC2, ADC3, PA10, PA8, PA9, PB10, PB11, PB13, PB14, PB15, PC0, PC1, TIM1, TIM2,
};
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::complementary_pwm::{ComplementaryPwm, ComplementaryPwmPin};
use embassy_stm32::timer::low_level::CountingMode;
use embassy_stm32::timer::simple_pwm::{PwmPin, SimplePwm};
use embassy_stm32::timer::Channel;
use embassy_stm32::triggers::TIM1_TRGO;
use embassy_stm32::Peri;

/// TIM1 kernel clock (APB2 timers ×2).
pub const TIM1_CLK_HZ: u32 = 168_000_000;
/// PWM / current-loop frequency (decision D3, proposed).
pub const PWM_HZ: u32 = 20_000;
/// Auto-reload value for centre-aligned mode: f = clk / (2·ARR).
pub const PWM_ARR: u16 = (TIM1_CLK_HZ / (2 * PWM_HZ)) as u16;
/// MCU dead time in timer clocks (20 → 119 ns, as ODrive). The DRV8301
/// adds its own dead time (DTC resistor) on top.
pub const DEADTIME_CLOCKS: u8 = 20;
/// ADC trigger lead before the counter peak, in timer clocks. The sampling
/// window (15 ADC cycles at 21 MHz ≈ 0.71 µs ≈ 120 timer clocks) is
/// roughly centred on the peak.
pub const ADC_TRIGGER_LEAD: u16 = 60;
/// Largest duty that still leaves the low side on for ≥ 3 µs around the
/// peak (shunt amplifier settling + sampling).
pub const MAX_DUTY: f32 = 1.0 - 3.0e-6 * PWM_HZ as f32;

/// Pins for the motor power stage.
pub struct PowerStagePins {
    /// TIM1
    pub tim: Peri<'static, TIM1>,
    /// M0_AH
    pub ah: Peri<'static, PA8>,
    /// M0_BH
    pub bh: Peri<'static, PA9>,
    /// M0_CH
    pub ch: Peri<'static, PA10>,
    /// M0_AL
    pub al: Peri<'static, PB13>,
    /// M0_BL
    pub bl: Peri<'static, PB14>,
    /// M0_CL
    pub cl: Peri<'static, PB15>,
}

/// TIM1 complementary PWM implementing [`PwmStage`].
pub struct PowerStage {
    _pwm: ComplementaryPwm<'static, TIM1>,
    enabled: bool,
}

impl PowerStage {
    /// Configure TIM1. Outputs start disabled (MOE = 0, pins high-Z, the
    /// DRV8301 inputs' pull-downs keep all FETs off).
    pub fn new(p: PowerStagePins) -> Self {
        let ot = OutputType::PushPull;
        let mut pwm = ComplementaryPwm::new(
            p.tim,
            Some(PwmPin::new(p.ah, ot)),
            Some(ComplementaryPwmPin::new(p.al, ot)),
            Some(PwmPin::new(p.bh, ot)),
            Some(ComplementaryPwmPin::new(p.bl, ot)),
            Some(PwmPin::new(p.ch, ot)),
            Some(ComplementaryPwmPin::new(p.cl, ot)),
            None,
            None,
            Hertz(PWM_HZ),
            CountingMode::CenterAlignedDownInterrupts,
        );
        pwm.set_master_output_enable(false);
        for ch in [Channel::Ch1, Channel::Ch2, Channel::Ch3] {
            pwm.enable(ch);
        }

        let t = pac::TIM1;
        // Exact timing, independent of embassy's frequency rounding.
        t.cr1().modify(|w| w.set_cen(false));
        t.cr1().modify(|w| w.set_cms(Cms::CENTER_ALIGNED1));
        t.psc().write_value(0);
        t.arr().write(|w| w.set_arr(PWM_ARR));
        t.rcr().write(|w| w.set_rep(0));
        // 50 % on all phases = zero voltage.
        for n in 0..3 {
            t.ccr(n).write(|w| w.set_ccr(PWM_ARR / 2));
        }
        // CH4: internal only, OC4REF high near the peak → TRGO → ADC.
        t.ccmr_output(1).modify(|w| {
            w.set_ocm(1, Ocm::PWM_MODE2);
            w.set_ocpe(1, true);
        });
        t.ccr(3).write(|w| w.set_ccr(PWM_ARR - ADC_TRIGGER_LEAD));
        t.cr2().modify(|w| w.set_mms(Mms::COMPARE_OC4));
        t.bdtr().modify(|w| {
            w.set_dtg(DEADTIME_CLOCKS);
            w.set_moe(false);
        });
        t.egr().write(|w| w.set_ug(true));
        t.cr1().modify(|w| w.set_cen(true));

        Self {
            _pwm: pwm,
            enabled: false,
        }
    }

    #[inline(always)]
    fn ccr(duty: f32) -> u16 {
        (duty.clamp(0.0, MAX_DUTY) * PWM_ARR as f32) as u16
    }
}

impl PwmStage for PowerStage {
    #[inline]
    fn set_duties(&mut self, d: Phases<f32>) {
        let t = pac::TIM1;
        t.ccr(0).write(|w| w.set_ccr(Self::ccr(d.a)));
        t.ccr(1).write(|w| w.set_ccr(Self::ccr(d.b)));
        t.ccr(2).write(|w| w.set_ccr(Self::ccr(d.c)));
    }

    fn enable(&mut self) {
        self.set_duties(Phases::new(0.5, 0.5, 0.5));
        pac::TIM1.bdtr().modify(|w| w.set_moe(true));
        self.enabled = true;
    }

    #[inline]
    fn disable(&mut self) {
        pac::TIM1.bdtr().modify(|w| w.set_moe(false));
        self.enabled = false;
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn max_duty(&self) -> f32 {
        MAX_DUTY
    }

    fn period(&self) -> f32 {
        1.0 / PWM_HZ as f32
    }
}

/// Immediately disable the TIM1 outputs from any context (fault ISR, panic).
#[inline(always)]
pub fn emergency_disable() {
    pac::TIM1.bdtr().modify(|w| w.set_moe(false));
}

/// Injected current sampling: ADC2 → phase B (PC0, IN10), ADC3 → phase C
/// (PC1, IN11), both started by TIM1 TRGO. ADC3 raises the JEOC interrupt.
pub struct CurrentAdc {
    b: InjectedAdc<'static, ADC2, 1>,
    c: InjectedAdc<'static, ADC3, 1>,
}

impl CurrentAdc {
    /// Configure both ADCs. Enables the `ADC` interrupt source on ADC3 only;
    /// the caller sets the NVIC priority and unmasks it.
    pub fn new(
        adc2: Peri<'static, ADC2>,
        adc3: Peri<'static, ADC3>,
        pc0: Peri<'static, PC0>,
        pc1: Peri<'static, PC1>,
    ) -> Self {
        let b = Adc::new(adc2).setup_injected_conversions(
            [(pc0.degrade_adc(), SampleTime::CYCLES15)],
            TIM1_TRGO,
            Exten::RISING_EDGE,
            false,
        );
        let c = Adc::new(adc3).setup_injected_conversions(
            [(pc1.degrade_adc(), SampleTime::CYCLES15)],
            TIM1_TRGO,
            Exten::RISING_EDGE,
            true,
        );
        Self { b, c }
    }

    /// Read raw counts `(phase B, phase C)` and clear the flags. Call from
    /// the ADC interrupt.
    #[inline(always)]
    pub fn read(&mut self) -> (u16, u16) {
        let [b] = self.b.read_injected_samples();
        let [c] = self.c.read_injected_samples();
        (b, c)
    }
}

/// Brake resistor chopper on AUX_L (PB10, TIM2_CH3).
///
/// 🔍 Only the low-side AUX FET is switched; AUX_H (PB11) is held low so the
/// resistor current freewheels through the high-side body diode. Verify the
/// AUX half-bridge wiring on the schematic before also driving the high side
/// (ODrive drives both with software dead time).
pub struct Brake {
    pwm: SimplePwm<'static, TIM2>,
    _aux_h: Output<'static>,
}

impl Brake {
    /// Configure TIM2 at the PWM frequency, duty 0.
    pub fn new(
        tim: Peri<'static, TIM2>,
        aux_l: Peri<'static, PB10>,
        aux_h: Peri<'static, PB11>,
    ) -> Self {
        let aux_h = Output::new(aux_h, Level::Low, Speed::Low);
        let mut pwm = SimplePwm::new(
            tim,
            None,
            None,
            Some(PwmPin::new(aux_l, OutputType::PushPull)),
            None,
            Hertz(PWM_HZ),
            CountingMode::EdgeAlignedUp,
        );
        {
            let mut ch = pwm.ch3();
            ch.set_duty_cycle_fully_off();
            ch.enable();
        }
        Self { pwm, _aux_h: aux_h }
    }
}

impl BrakeChopper for Brake {
    fn set_duty(&mut self, duty: f32) {
        let mut ch = self.pwm.ch3();
        let max = ch.max_duty_cycle() as f32;
        ch.set_duty_cycle((duty.clamp(0.0, 1.0) * max) as _);
    }
}

/// True if a new injected conversion finished since the last read — used to
/// detect an FOC interrupt overrun.
#[inline(always)]
pub fn conversion_pending() -> bool {
    pac::ADC3.sr().read().jeoc()
}
