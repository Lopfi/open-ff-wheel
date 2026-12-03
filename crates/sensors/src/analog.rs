//! Pure analog conversion functions. Board-specific values (reference
//! voltage, divider ratios, shunt, gain, thermistor) are parameters.
//!
//! MKS XDrive Mini values (from the pin map, 🔍 unverified on hardware):
//! Vref = 3.3 V, Vbus divider ratio 19 (18 k / 1 k), NTC 10 k from AVCC with
//! 3.3 k to GND (β unknown 🔍), shunts 0.5 mΩ, DRV8301 REF = 3.3 V.

/// Full-scale count of a 12-bit ADC.
pub const ADC_MAX_12BIT: u16 = 4095;

/// 0 °C in kelvin.
pub const ZERO_CELSIUS_K: f32 = 273.15;

/// ADC counts (12-bit) to volts. `vref` is the ADC reference (count 4095 =
/// `vref`, per the STM32 reference manual convention).
pub fn adc_to_volts(counts: u16, vref: f32) -> f32 {
    counts as f32 * (vref / ADC_MAX_12BIT as f32)
}

/// DC bus voltage from the ADC pin voltage and the divider ratio
/// `(R_top + R_bottom) / R_bottom` (19.0 on the XDrive Mini).
pub fn bus_voltage(v_adc: f32, divider_ratio: f32) -> f32 {
    v_adc * divider_ratio
}

/// NTC thermistor on the high side of a divider: `V_supply → NTC → ADC node
/// → R_fixed → GND`, so `V = V_supply · R_fixed / (R_fixed + R_ntc)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NtcDivider {
    /// Divider supply in volts (AVCC).
    pub v_supply: f32,
    /// Fixed low-side resistor in ohms.
    pub r_fixed: f32,
    /// NTC nominal resistance at `t0_c`, ohms.
    pub r0: f32,
    /// Nominal temperature in °C (usually 25).
    pub t0_c: f32,
    /// β constant in kelvin.
    pub beta: f32,
}

impl NtcDivider {
    /// NTC resistance in ohms. `None` if `v` is outside `(0, v_supply)`
    /// (open or shorted thermistor).
    pub fn resistance(&self, v: f32) -> Option<f32> {
        if !(v > 0.0 && v < self.v_supply) {
            return None;
        }
        Some(self.r_fixed * (self.v_supply - v) / v)
    }

    /// Temperature in °C from the divider voltage using the β equation
    /// `1/T = 1/T0 + ln(R/R0)/β`. `None` on an open or shorted sensor.
    pub fn temperature(&self, v: f32) -> Option<f32> {
        let r = self.resistance(v)?;
        let t0 = self.t0_c + ZERO_CELSIUS_K;
        let inv_t = 1.0 / t0 + libm::logf(r / self.r0) / self.beta;
        Some(1.0 / inv_t - ZERO_CELSIUS_K)
    }
}

/// DRV8301 current shunt amplifier on a low-side shunt.
///
/// Datasheet (SLOS719F eq. 1): `V_O = V_REF/2 − G·(SN − SP)`, with SP
/// recommended on the ground side of the shunt. Then SN sits on the FET
/// side, and current flowing *into the motor* (up from GND through the
/// shunt and low FET into the phase) makes SN < SP, so `V_O > V_REF/2`:
///
/// `I_into_motor = (V_O − V_REF/2) / (G · R_shunt)`
///
/// 🔍 Assumes the board wires SP to the ground side as recommended (ODrive
/// v3.x firmware uses the same sign). Confirm on hardware: drive a known
/// positive current into one phase and check the sign; flip `inverted` if
/// needed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShuntAmp {
    /// Shunt resistance in ohms.
    pub shunt_ohms: f32,
    /// Amplifier gain in V/V.
    pub gain: f32,
    /// DRV8301 REF pin voltage (zero-current output is `v_ref / 2`).
    pub v_ref: f32,
    /// Flip the sign (board wired SP/SN the other way).
    pub inverted: bool,
}

impl ShuntAmp {
    /// Nominal amplifier output at zero current (`v_ref / 2`).
    pub fn nominal_zero(&self) -> f32 {
        self.v_ref * 0.5
    }

    /// Current into the motor (A) from the amplifier output `v_out`, with
    /// a measured zero point `v_zero` (use [`Self::nominal_zero`] before
    /// calibration).
    pub fn amps(&self, v_out: f32, v_zero: f32) -> f32 {
        let i = (v_out - v_zero) / (self.gain * self.shunt_ohms);
        if self.inverted {
            -i
        } else {
            i
        }
    }

    /// Current from raw 12-bit ADC counts and the ADC reference voltage,
    /// using the nominal zero point.
    pub fn amps_from_counts(&self, counts: u16, adc_vref: f32) -> f32 {
        self.amps(adc_to_volts(counts, adc_vref), self.nominal_zero())
    }

    /// Largest measurable current magnitude (A) for a symmetric output swing
    /// around the zero point up to `v_ref / 2`.
    pub fn range(&self) -> f32 {
        self.nominal_zero() / (self.gain * self.shunt_ohms)
    }
}

/// Reconstruct the unmeasured phase from the other two (`Ia = −(Ib + Ic)`).
pub fn reconstruct_third_phase(i1: f32, i2: f32) -> f32 {
    -(i1 + i2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn adc_volts() {
        assert_eq!(adc_to_volts(0, 3.3), 0.0);
        assert!(close(adc_to_volts(4095, 3.3), 3.3, 1e-6));
        // 2048 · 3.3 / 4095 = 1.650403
        assert!(close(adc_to_volts(2048, 3.3), 1.650_403, 1e-5));
    }

    #[test]
    fn vbus() {
        assert!(close(bus_voltage(1.0, 19.0), 19.0, 1e-6));
        // 1263 counts → 1.017802 V → 19.338 V
        assert!(close(
            bus_voltage(adc_to_volts(1263, 3.3), 19.0),
            19.338,
            1e-3
        ));
    }

    const NTC: NtcDivider = NtcDivider {
        v_supply: 3.3,
        r_fixed: 3300.0,
        r0: 10_000.0,
        t0_c: 25.0,
        beta: 3435.0,
    };

    #[test]
    fn ntc() {
        // R = 10k: V = 3.3·3.3/13.3 = 0.818797 V → 25 °C.
        assert!(close(NTC.resistance(0.818_797).unwrap(), 10_000.0, 0.1));
        assert!(close(NTC.temperature(0.818_797).unwrap(), 25.0, 0.01));
        // R = 3.3k: V = 1.65 V; 1/T = 1/298.15 + ln(0.33)/3435 → 56.746 °C.
        assert!(close(NTC.temperature(1.65).unwrap(), 56.746, 0.02));
        // R = 30k: V = 0.327027 V → −0.956 °C.
        assert!(close(NTC.temperature(0.327_027).unwrap(), -0.956, 0.02));
        // Hotter → lower resistance → higher voltage.
        assert!(NTC.temperature(2.0).unwrap() > NTC.temperature(1.0).unwrap());
        assert_eq!(NTC.temperature(0.0), None);
        assert_eq!(NTC.temperature(3.3), None);
        assert_eq!(NTC.temperature(f32::NAN), None);
    }

    const AMP: ShuntAmp = ShuntAmp {
        shunt_ohms: 0.0005,
        gain: 40.0,
        v_ref: 3.3,
        inverted: false,
    };

    #[test]
    fn shunt() {
        // 0.2 V above zero / (40 · 0.5 mΩ = 20 mV/A) = 10 A.
        assert!(close(AMP.amps(1.85, 1.65), 10.0, 1e-4));
        assert!(close(AMP.amps(1.45, 1.65), -10.0, 1e-4));
        assert!(close(AMP.amps(1.70, 1.66), 2.0, 1e-4));
        let inv = ShuntAmp {
            inverted: true,
            ..AMP
        };
        assert!(close(inv.amps(1.85, 1.65), -10.0, 1e-4));
        // 2048 counts → 1.650403 V → 0.0201 A.
        assert!(close(AMP.amps_from_counts(2048, 3.3), 0.020_15, 1e-4));
        assert!(close(AMP.range(), 82.5, 1e-3));
        let g80 = ShuntAmp { gain: 80.0, ..AMP };
        assert!(close(g80.range(), 41.25, 1e-3));
    }

    #[test]
    fn third_phase() {
        assert_eq!(reconstruct_third_phase(1.5, -0.5), -1.0);
        assert_eq!(reconstruct_third_phase(0.0, 0.0), 0.0);
    }
}
