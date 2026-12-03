//! TI DRV8301 three-phase smart gate driver.
//!
//! Register map and frame format verified against the TI datasheet
//! SLOS719F (rev. January 2016), sections 7.5–7.6.
//!
//! # SPI frames
//!
//! Input word (SDI): bit 15 = W0 (`1` = read, `0` = write), bits 14:11 =
//! address, bits 10:0 = data. Output word (SDO): bit 15 = frame fault,
//! bits 14:11 = address, bits 10:0 = data. The response to frame *N* is
//! shifted out during frame *N + 1*; a write returns Status Register 1 in
//! the next frame. SPI mode 1, ≥ 100 ns clock period (≤ 10 MHz).
//!
//! # EN_GATE
//!
//! SPI only works while EN_GATE is high, and only [`SPI_READY_DELAY_MS`]
//! after the low → high transition. A full EN_GATE reset (low > 20 µs) and a
//! PVDD under-voltage both revert the control registers to their defaults,
//! so the configuration must be written again after every enable.
//! Pulses of 10–20 µs on EN_GATE must be avoided (datasheet 7.4.1).

use drive_hal::{GateDriver, GateFault};
use embedded_hal::delay::DelayNs;
use embedded_hal::digital::OutputPin;
use embedded_hal::spi::SpiDevice;

/// Worst-case time from EN_GATE going high until SPI is ready
/// (datasheet t_SPI_READY: 5 ms typ, 10 ms max, with PVDD > 6 V).
pub const SPI_READY_DELAY_MS: u32 = 10;

/// Mask of the 11 data bits of a frame.
pub const DATA_MASK: u16 = 0x07FF;

const READ_BIT: u16 = 1 << 15;
const FRAME_FAULT_BIT: u16 = 1 << 15;
const GATE_RESET_BIT: u16 = 1 << 2;

/// DRV8301 register addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Register {
    /// Status Register 1 (faults), read-only.
    Status1 = 0x0,
    /// Status Register 2 (GVDD_OV, device ID), read-only.
    Status2 = 0x1,
    /// Control Register 1 (gate drive, PWM mode, OCP).
    Control1 = 0x2,
    /// Control Register 2 (OCTW mode, shunt amplifiers).
    Control2 = 0x3,
}

impl Register {
    fn from_addr(addr: u8) -> Option<Self> {
        match addr {
            0 => Some(Self::Status1),
            1 => Some(Self::Status2),
            2 => Some(Self::Control1),
            3 => Some(Self::Control2),
            _ => None,
        }
    }
}

/// Encode a read command frame for `reg`.
pub const fn read_frame(reg: Register) -> u16 {
    READ_BIT | ((reg as u16) << 11)
}

/// Encode a write command frame (`data` is truncated to 11 bits).
pub const fn write_frame(reg: Register, data: u16) -> u16 {
    ((reg as u16) << 11) | (data & DATA_MASK)
}

/// A decoded SDO response frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    /// Frame fault bit: the previous input frame was invalid.
    pub frame_fault: bool,
    /// Register address (bits 14:11).
    pub addr: u8,
    /// 11 data bits.
    pub data: u16,
}

impl Response {
    /// Decode a raw 16-bit SDO word.
    pub const fn decode(word: u16) -> Self {
        Self {
            frame_fault: word & FRAME_FAULT_BIT != 0,
            addr: ((word >> 11) & 0xF) as u8,
            data: word & DATA_MASK,
        }
    }
}

/// Peak gate drive current (Control 1, D1:0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateCurrent {
    /// 1.7 A (reset default).
    A1_7 = 0b00,
    /// 0.7 A.
    A0_7 = 0b01,
    /// 0.25 A.
    A0_25 = 0b10,
}

/// PWM input mode (Control 1, D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PwmMode {
    /// Six independent PWM inputs (reset default).
    SixPwm = 0,
    /// Three PWM inputs (INH_x only).
    ThreePwm = 1,
}

/// Over-current protection mode (Control 1, D5:4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcpMode {
    /// Current limit (cycle-by-cycle or off-time, see [`OcToff`]); reset default.
    CurrentLimit = 0b00,
    /// Latch all FETs off on OC; needs GATE_RESET or EN_GATE toggle.
    LatchShutdown = 0b01,
    /// Report only, no protective action.
    ReportOnly = 0b10,
    /// OC detection disabled.
    Disabled = 0b11,
}

/// What the nOCTW pin reports (Control 2, D1:0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OctwMode {
    /// Over-temperature and over-current (reset default).
    OtAndOc = 0b00,
    /// Over-temperature only.
    OtOnly = 0b01,
    /// Over-current only.
    OcOnly = 0b10,
}

/// Current shunt amplifier gain (Control 2, D3:2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShuntGain {
    /// 10 V/V (reset default).
    G10 = 0b00,
    /// 20 V/V.
    G20 = 0b01,
    /// 40 V/V.
    G40 = 0b10,
    /// 80 V/V.
    G80 = 0b11,
}

impl ShuntGain {
    /// Nominal gain in V/V.
    pub const fn gain(self) -> f32 {
        match self {
            Self::G10 => 10.0,
            Self::G20 => 20.0,
            Self::G40 => 40.0,
            Self::G80 => 80.0,
        }
    }
}

/// Current-limit behaviour in [`OcpMode::CurrentLimit`] (Control 2, D6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcToff {
    /// Cycle-by-cycle (reset default).
    CycleByCycle = 0,
    /// Off-time control (64 µs off after an OC event).
    OffTime = 1,
}

/// VDS over-current trip threshold code (OC_ADJ_SET, Control 1 D10:6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OcAdjSet(u8);

/// VDS trip voltage per OC_ADJ_SET code (datasheet Table 13).
const OC_ADJ_VDS: [f32; 32] = [
    0.060, 0.068, 0.076, 0.086, 0.097, 0.109, 0.123, 0.138, 0.155, 0.175, 0.197, 0.222, 0.250,
    0.282, 0.317, 0.358, 0.403, 0.454, 0.511, 0.576, 0.648, 0.730, 0.822, 0.926, 1.043, 1.175,
    1.324, 1.491, 1.679, 1.892, 2.131, 2.400,
];

impl OcAdjSet {
    /// Threshold code, `None` if `code > 31`. Codes 28–31 must not be used
    /// if PVDD can be in the 6–8 V range.
    pub const fn new(code: u8) -> Option<Self> {
        if code < 32 {
            Some(Self(code))
        } else {
            None
        }
    }

    /// Largest code whose VDS threshold is `<= vds` volts (code 0 if below
    /// the smallest threshold).
    pub fn at_most_vds(vds: f32) -> Self {
        let mut code = 0;
        for (i, v) in OC_ADJ_VDS.iter().enumerate() {
            if *v <= vds {
                code = i as u8;
            }
        }
        Self(code)
    }

    /// Raw code (0..=31).
    pub const fn code(self) -> u8 {
        self.0
    }

    /// VDS trip voltage in volts.
    pub fn vds(self) -> f32 {
        OC_ADJ_VDS[self.0 as usize]
    }

    /// Approximate trip current in amps for a FET with on-resistance `rds_on` (Ω).
    pub fn trip_current(self, rds_on: f32) -> f32 {
        self.vds() / rds_on
    }
}

/// Complete DRV8301 configuration (Control Registers 1 and 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Peak gate drive current.
    pub gate_current: GateCurrent,
    /// PWM input mode.
    pub pwm_mode: PwmMode,
    /// Over-current protection mode.
    pub ocp_mode: OcpMode,
    /// VDS over-current threshold.
    pub oc_adj: OcAdjSet,
    /// nOCTW pin reporting mode.
    pub octw_mode: OctwMode,
    /// Shunt amplifier gain (both channels).
    pub gain: ShuntGain,
    /// Short shunt amplifier 1 inputs for offset calibration.
    pub dc_cal_ch1: bool,
    /// Short shunt amplifier 2 inputs for offset calibration.
    pub dc_cal_ch2: bool,
    /// Current-limit mode behaviour.
    pub oc_toff: OcToff,
}

impl Config {
    /// Power-on defaults of the chip. 🔍 The datasheet marks defaults for
    /// every field except OC_ADJ_SET; code 0 is assumed.
    pub const RESET: Self = Self {
        gate_current: GateCurrent::A1_7,
        pwm_mode: PwmMode::SixPwm,
        ocp_mode: OcpMode::CurrentLimit,
        oc_adj: OcAdjSet(0),
        octw_mode: OctwMode::OtAndOc,
        gain: ShuntGain::G10,
        dc_cal_ch1: false,
        dc_cal_ch2: false,
        oc_toff: OcToff::CycleByCycle,
    };

    /// Control Register 1 value (GATE_RESET = 0).
    pub const fn control1(&self) -> u16 {
        (self.gate_current as u16)
            | ((self.pwm_mode as u16) << 3)
            | ((self.ocp_mode as u16) << 4)
            | ((self.oc_adj.0 as u16) << 6)
    }

    /// Control Register 2 value.
    pub const fn control2(&self) -> u16 {
        (self.octw_mode as u16)
            | ((self.gain as u16) << 2)
            | ((self.dc_cal_ch1 as u16) << 4)
            | ((self.dc_cal_ch2 as u16) << 5)
            | ((self.oc_toff as u16) << 6)
    }

    /// Decode register values. `None` if a reserved encoding is present.
    pub fn from_registers(control1: u16, control2: u16) -> Option<Self> {
        let gate_current = match control1 & 0b11 {
            0b00 => GateCurrent::A1_7,
            0b01 => GateCurrent::A0_7,
            0b10 => GateCurrent::A0_25,
            _ => return None,
        };
        let pwm_mode = if control1 & (1 << 3) != 0 {
            PwmMode::ThreePwm
        } else {
            PwmMode::SixPwm
        };
        let ocp_mode = match (control1 >> 4) & 0b11 {
            0b00 => OcpMode::CurrentLimit,
            0b01 => OcpMode::LatchShutdown,
            0b10 => OcpMode::ReportOnly,
            _ => OcpMode::Disabled,
        };
        let oc_adj = OcAdjSet(((control1 >> 6) & 0x1F) as u8);
        let octw_mode = match control2 & 0b11 {
            0b00 => OctwMode::OtAndOc,
            0b01 => OctwMode::OtOnly,
            0b10 => OctwMode::OcOnly,
            _ => return None,
        };
        let gain = match (control2 >> 2) & 0b11 {
            0b00 => ShuntGain::G10,
            0b01 => ShuntGain::G20,
            0b10 => ShuntGain::G40,
            _ => ShuntGain::G80,
        };
        Some(Self {
            gate_current,
            pwm_mode,
            ocp_mode,
            oc_adj,
            octw_mode,
            gain,
            dc_cal_ch1: control2 & (1 << 4) != 0,
            dc_cal_ch2: control2 & (1 << 5) != 0,
            oc_toff: if control2 & (1 << 6) != 0 {
                OcToff::OffTime
            } else {
                OcToff::CycleByCycle
            },
        })
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::RESET
    }
}

/// Status Register 1 (0x00).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status1(pub u16);

impl Status1 {
    /// FAULT (D10): any latched fault, mirrors nFAULT.
    pub const fn fault(self) -> bool {
        self.0 & (1 << 10) != 0
    }
    /// GVDD_UV (D9): gate drive supply under-voltage.
    pub const fn gvdd_uv(self) -> bool {
        self.0 & (1 << 9) != 0
    }
    /// PVDD_UV (D8): power supply under-voltage (registers revert to defaults).
    pub const fn pvdd_uv(self) -> bool {
        self.0 & (1 << 8) != 0
    }
    /// OTSD (D7): over-temperature shutdown.
    pub const fn otsd(self) -> bool {
        self.0 & (1 << 7) != 0
    }
    /// OTW (D6): over-temperature warning.
    pub const fn otw(self) -> bool {
        self.0 & (1 << 6) != 0
    }
    /// Per-FET over-current bits (D5:0): FETHA, FETLA, FETHB, FETLB, FETHC, FETLC
    /// from bit 5 down to bit 0.
    pub const fn fet_oc(self) -> u8 {
        (self.0 & 0x3F) as u8
    }
    /// FETHA_OC (D5).
    pub const fn fetha_oc(self) -> bool {
        self.0 & (1 << 5) != 0
    }
    /// FETLA_OC (D4).
    pub const fn fetla_oc(self) -> bool {
        self.0 & (1 << 4) != 0
    }
    /// FETHB_OC (D3).
    pub const fn fethb_oc(self) -> bool {
        self.0 & (1 << 3) != 0
    }
    /// FETLB_OC (D2).
    pub const fn fetlb_oc(self) -> bool {
        self.0 & (1 << 2) != 0
    }
    /// FETHC_OC (D1).
    pub const fn fethc_oc(self) -> bool {
        self.0 & (1 << 1) != 0
    }
    /// FETLC_OC (D0).
    pub const fn fetlc_oc(self) -> bool {
        self.0 & 1 != 0
    }
}

/// Status Register 2 (0x01).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status2(pub u16);

impl Status2 {
    /// GVDD_OV (D7): gate drive supply over-voltage. Needs a full EN_GATE
    /// reset (low > 20 µs) to clear.
    pub const fn gvdd_ov(self) -> bool {
        self.0 & (1 << 7) != 0
    }
    /// Device ID (D3:0). 🔍 The datasheet does not give the expected value.
    pub const fn device_id(self) -> u8 {
        (self.0 & 0xF) as u8
    }
}

/// Both status registers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Status Register 1.
    pub status1: Status1,
    /// Status Register 2.
    pub status2: Status2,
}

impl Status {
    /// Map to the hardware-independent fault summary.
    ///
    /// `raw` = Status 1 in bits 10:0, Status 2 in bits 26:16.
    pub fn to_gate_fault(self) -> GateFault {
        let s1 = self.status1;
        let s2 = self.status2;
        let overcurrent = s1.fet_oc() != 0;
        let overtemperature = s1.otw() || s1.otsd();
        let undervoltage = s1.pvdd_uv() || s1.gvdd_uv();
        // FAULT with no other explanation is reported as a gate drive fault
        // so it is never lost.
        let unexplained = s1.fault() && !overcurrent && !overtemperature && !undervoltage;
        GateFault {
            overcurrent,
            overtemperature,
            undervoltage,
            gate_drive: s2.gvdd_ov() || unexplained,
            raw: (s1.0 as u32) | ((s2.0 as u32) << 16),
        }
    }
}

/// DRV8301 driver error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<SpiE, PinE> {
    /// SPI bus error.
    Spi(SpiE),
    /// EN_GATE pin error.
    Pin(PinE),
    /// The device reported a frame fault for the previous frame.
    FrameFault,
    /// The response carried a different register address than requested
    /// (no device, wrong SPI mode or garbled bus).
    AddressMismatch {
        /// Address that was read.
        expected: u8,
        /// Address in the response.
        got: u8,
    },
    /// A control register read back differently from what was written.
    Verify {
        /// Register that mismatched.
        register: Register,
        /// Value written.
        expected: u16,
        /// Value read back.
        actual: u16,
    },
    /// EN_GATE is low, SPI is not available.
    NotEnabled,
}

/// DRV8301 driver. Owns the SPI device, the EN_GATE pin and a delay.
pub struct Drv8301<SPI, EN, D> {
    spi: SPI,
    en_gate: EN,
    delay: D,
    config: Config,
    enabled: bool,
    /// Registers may have reverted to defaults (re-enable, PVDD_UV).
    config_dirty: bool,
}

impl<SPI, EN, D> Drv8301<SPI, EN, D>
where
    SPI: SpiDevice<u8>,
    EN: OutputPin,
    D: DelayNs,
{
    /// Create the driver. Does not touch the hardware; EN_GATE is assumed
    /// low (call [`Self::disable`] if unsure).
    pub fn new(spi: SPI, en_gate: EN, delay: D, config: Config) -> Self {
        Self {
            spi,
            en_gate,
            delay,
            config,
            enabled: false,
            config_dirty: true,
        }
    }

    /// The configuration this driver writes.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Change the configuration and write + verify it if the device is enabled.
    pub fn set_config(&mut self, config: Config) -> Result<(), Error<SPI::Error, EN::Error>> {
        self.config = config;
        self.config_dirty = true;
        if self.enabled {
            self.apply_config()?;
        }
        Ok(())
    }

    /// Whether EN_GATE is high.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Drive EN_GATE high and wait [`SPI_READY_DELAY_MS`] (blocking). The
    /// control registers hold their reset defaults afterwards.
    pub fn enable(&mut self) -> Result<(), Error<SPI::Error, EN::Error>> {
        self.en_gate.set_high().map_err(Error::Pin)?;
        if !self.enabled {
            self.delay.delay_ms(SPI_READY_DELAY_MS);
            self.config_dirty = true;
        }
        self.enabled = true;
        Ok(())
    }

    /// Drive EN_GATE low. All gate outputs go low; the registers revert to
    /// defaults if it stays low for more than 20 µs.
    pub fn disable(&mut self) -> Result<(), Error<SPI::Error, EN::Error>> {
        self.enabled = false;
        self.config_dirty = true;
        self.en_gate.set_low().map_err(Error::Pin)
    }

    fn check_enabled(&self) -> Result<(), Error<SPI::Error, EN::Error>> {
        if self.enabled {
            Ok(())
        } else {
            Err(Error::NotEnabled)
        }
    }

    fn frame(&mut self, word: u16) -> Result<u16, Error<SPI::Error, EN::Error>> {
        crate::transfer_word(&mut self.spi, word).map_err(Error::Spi)
    }

    /// Read a register (two frames; the second repeats the read so it has no
    /// side effects beyond the first).
    ///
    /// 🔍 The datasheet says latched OC status bits clear after "the next SPI
    /// read command"; it is unclear whether any read or only a Status 1 read
    /// clears them. Read Status 1 first when polling for faults.
    pub fn read_register(&mut self, reg: Register) -> Result<u16, Error<SPI::Error, EN::Error>> {
        self.check_enabled()?;
        let cmd = read_frame(reg);
        self.frame(cmd)?;
        let resp = Response::decode(self.frame(cmd)?);
        if resp.frame_fault {
            return Err(Error::FrameFault);
        }
        if resp.addr != reg as u8 {
            return Err(Error::AddressMismatch {
                expected: reg as u8,
                got: resp.addr,
            });
        }
        Ok(resp.data)
    }

    /// Write a register (one frame). Status/garbage returned by the device
    /// in this frame belongs to the previous command and is ignored.
    pub fn write_register(
        &mut self,
        reg: Register,
        data: u16,
    ) -> Result<(), Error<SPI::Error, EN::Error>> {
        self.check_enabled()?;
        self.frame(write_frame(reg, data))?;
        Ok(())
    }

    /// Write both control registers (no verification).
    pub fn write_config(&mut self) -> Result<(), Error<SPI::Error, EN::Error>> {
        let (c1, c2) = (self.config.control1(), self.config.control2());
        self.write_register(Register::Control1, c1)?;
        self.write_register(Register::Control2, c2)
    }

    /// Read both control registers back and compare with the configuration.
    pub fn verify_config(&mut self) -> Result<(), Error<SPI::Error, EN::Error>> {
        for (register, expected) in [
            (Register::Control1, self.config.control1()),
            (Register::Control2, self.config.control2()),
        ] {
            let actual = self.read_register(register)?;
            if actual != expected {
                return Err(Error::Verify {
                    register,
                    expected,
                    actual,
                });
            }
        }
        Ok(())
    }

    /// Write and verify the configuration.
    pub fn apply_config(&mut self) -> Result<(), Error<SPI::Error, EN::Error>> {
        self.write_config()?;
        self.verify_config()?;
        self.config_dirty = false;
        Ok(())
    }

    /// Read both status registers (Status 1 first).
    pub fn read_status(&mut self) -> Result<Status, Error<SPI::Error, EN::Error>> {
        let status1 = Status1(self.read_register(Register::Status1)?);
        let status2 = Status2(self.read_register(Register::Status2)?);
        if status1.pvdd_uv() {
            // Registers revert to defaults during PVDD_UV.
            self.config_dirty = true;
        }
        Ok(Status { status1, status2 })
    }

    /// Clear latched faults with the GATE_RESET bit (self-clearing). Does
    /// not clear GVDD_OV, which needs a full EN_GATE reset.
    pub fn gate_reset(&mut self) -> Result<(), Error<SPI::Error, EN::Error>> {
        let c1 = self.config.control1() | GATE_RESET_BIT;
        self.write_register(Register::Control1, c1)
    }

    /// Release the owned resources.
    pub fn release(self) -> (SPI, EN, D) {
        (self.spi, self.en_gate, self.delay)
    }
}

impl<SPI, EN, D> GateDriver for Drv8301<SPI, EN, D>
where
    SPI: SpiDevice<u8>,
    EN: OutputPin,
    D: DelayNs,
{
    type Error = Error<SPI::Error, EN::Error>;

    /// Enable EN_GATE (waiting for SPI ready if it was low), then write and
    /// verify the configuration.
    fn init(&mut self) -> Result<(), Self::Error> {
        self.enable()?;
        self.apply_config()
    }

    /// Enabling blocks for [`SPI_READY_DELAY_MS`] and then re-applies the
    /// configuration. A failure there is not reported here but on the next
    /// [`GateDriver::fault_status`] call.
    fn set_enabled(&mut self, enabled: bool) {
        if enabled {
            if self.enable().is_ok() {
                let _ = self.apply_config();
            }
        } else {
            let _ = self.disable();
        }
    }

    /// Read the status registers. Re-applies and verifies the configuration
    /// first if it may have been lost; returns [`Error::NotEnabled`] while
    /// EN_GATE is low.
    fn fault_status(&mut self) -> Result<GateFault, Self::Error> {
        if self.config_dirty {
            self.apply_config()?;
        }
        let status = self.read_status()?;
        if self.config_dirty {
            self.apply_config()?;
        }
        Ok(status.to_gate_fault())
    }
}

/// Decode which register a raw response frame belongs to, if valid.
pub fn response_register(word: u16) -> Option<Register> {
    Register::from_addr(Response::decode(word).addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Drv8301Model, MockDelay, MockPin};

    fn driver(model: Drv8301Model, cfg: Config) -> Drv8301<Drv8301Model, MockPin, MockDelay> {
        Drv8301::new(model, MockPin::default(), MockDelay::default(), cfg)
    }

    fn board_config() -> Config {
        Config {
            ocp_mode: OcpMode::LatchShutdown,
            oc_adj: OcAdjSet::new(14).unwrap(),
            gain: ShuntGain::G40,
            octw_mode: OctwMode::OcOnly,
            oc_toff: OcToff::OffTime,
            ..Config::RESET
        }
    }

    #[test]
    fn frame_encoding() {
        assert_eq!(read_frame(Register::Status1), 0x8000);
        assert_eq!(read_frame(Register::Status2), 0x8800);
        assert_eq!(read_frame(Register::Control1), 0x9000);
        assert_eq!(read_frame(Register::Control2), 0x9800);
        assert_eq!(write_frame(Register::Control2, 0x0008), 0x1808);
        assert_eq!(write_frame(Register::Control1, 0xFFFF), 0x17FF);
        let r = Response::decode(0x9A55);
        assert!(r.frame_fault);
        assert_eq!(r.addr, 3);
        assert_eq!(r.data, 0x255);
        assert_eq!(response_register(0x1000), Some(Register::Control1));
    }

    #[test]
    fn config_bits() {
        assert_eq!(Config::RESET.control1(), 0);
        assert_eq!(Config::RESET.control2(), 0);
        let c = Config {
            gate_current: GateCurrent::A0_25,
            pwm_mode: PwmMode::ThreePwm,
            ocp_mode: OcpMode::ReportOnly,
            oc_adj: OcAdjSet::new(31).unwrap(),
            octw_mode: OctwMode::OtOnly,
            gain: ShuntGain::G80,
            dc_cal_ch1: true,
            dc_cal_ch2: false,
            oc_toff: OcToff::OffTime,
        };
        // 11111 10 1 0 10
        assert_eq!(c.control1(), 0b111_1110_1010); // OC_ADJ=31, OCP=10, 3-PWM, no reset, 0.25 A
                                                   // 1 0 1 11 01
        assert_eq!(c.control2(), 0b101_1101); // OC_TOFF, CH1 cal, G80, OT only
        assert_eq!(Config::from_registers(c.control1(), c.control2()), Some(c));
        assert_eq!(Config::from_registers(0b11, 0), None);
        assert_eq!(Config::from_registers(0, 0b11), None);
    }

    #[test]
    fn oc_adj_table() {
        assert!(OcAdjSet::new(32).is_none());
        assert_eq!(OcAdjSet::new(0).unwrap().vds(), 0.060);
        assert_eq!(OcAdjSet::new(31).unwrap().vds(), 2.400);
        assert_eq!(OcAdjSet::at_most_vds(0.3).code(), 13);
        assert_eq!(OcAdjSet::at_most_vds(0.01).code(), 0);
        let t = OcAdjSet::new(14).unwrap().trip_current(0.002);
        assert!((t - 158.5).abs() < 0.01);
    }

    #[test]
    fn init_writes_and_verifies() {
        let mut drv = driver(Drv8301Model::default(), board_config());
        drv.init().unwrap();
        let (model, pin, delay) = drv.release();
        assert!(pin.high);
        assert_eq!(delay.total_ns, SPI_READY_DELAY_MS as u64 * 1_000_000);
        assert_eq!(model.regs[2], board_config().control1());
        assert_eq!(model.regs[3], board_config().control2());
    }

    #[test]
    fn spi_refused_when_disabled() {
        let mut drv = driver(Drv8301Model::default(), board_config());
        assert_eq!(drv.read_register(Register::Status1), Err(Error::NotEnabled));
        assert_eq!(drv.fault_status(), Err(Error::NotEnabled));
    }

    #[test]
    fn verify_failure_reported() {
        let model = Drv8301Model {
            stuck_low: 1 << 3, // gain bit 0 in Control 2 stuck at 0
            ..Default::default()
        };
        let mut cfg = board_config();
        cfg.gain = ShuntGain::G80;
        let mut drv = driver(model, cfg);
        let err = drv.init().unwrap_err();
        assert_eq!(
            err,
            Error::Verify {
                register: Register::Control2,
                expected: cfg.control2(),
                actual: cfg.control2() & !(1 << 3),
            }
        );
    }

    #[test]
    fn frame_fault_and_address_checks() {
        let mut drv = driver(Drv8301Model::default(), board_config());
        drv.init().unwrap();
        let (mut model, pin, delay) = drv.release();
        model.force_frame_fault = true;
        let mut drv = Drv8301::new(model, pin, delay, board_config());
        drv.enabled = true;
        assert_eq!(drv.read_register(Register::Status1), Err(Error::FrameFault));
        let (mut model, pin, delay) = drv.release();
        model.force_frame_fault = false;
        model.dead = true; // MISO reads all zeros
        let mut drv = Drv8301::new(model, pin, delay, board_config());
        drv.enabled = true;
        assert_eq!(
            drv.read_register(Register::Control2),
            Err(Error::AddressMismatch {
                expected: 3,
                got: 0
            })
        );
    }

    #[test]
    fn status_decoding() {
        let mut drv = driver(Drv8301Model::default(), board_config());
        drv.init().unwrap();
        assert_eq!(drv.fault_status().unwrap(), GateFault::default());

        let (mut model, pin, delay) = drv.release();
        // FAULT + OTW + FETLB_OC, GVDD_OV + ID 1.
        model.regs[0] = (1 << 10) | (1 << 6) | (1 << 2);
        model.regs[1] = (1 << 7) | 1;
        let mut drv = Drv8301::new(model, pin, delay, board_config());
        drv.enabled = true;
        drv.config_dirty = false;
        let st = drv.read_status().unwrap();
        assert!(st.status1.fault() && st.status1.otw() && st.status1.fetlb_oc());
        assert!(!st.status1.fetha_oc() && !st.status1.otsd());
        assert_eq!(st.status2.device_id(), 1);
        let f = st.to_gate_fault();
        assert!(f.overcurrent && f.overtemperature && f.gate_drive && !f.undervoltage);
        assert_eq!(f.raw, 0x0444 | (0x81 << 16));

        // Unexplained FAULT still shows up.
        let only_fault = Status {
            status1: Status1(1 << 10),
            status2: Status2(0),
        };
        assert!(only_fault.to_gate_fault().gate_drive);
        let uv = Status {
            status1: Status1(1 << 9),
            status2: Status2(0),
        };
        assert!(uv.to_gate_fault().undervoltage);
    }

    #[test]
    fn pvdd_uv_triggers_reconfiguration() {
        let mut drv = driver(Drv8301Model::default(), board_config());
        drv.init().unwrap();
        let (mut model, pin, delay) = drv.release();
        // Simulate PVDD_UV: registers back to defaults.
        model.regs = [1 << 8, 0, 0, 0];
        let mut drv = Drv8301::new(model, pin, delay, board_config());
        drv.enabled = true;
        drv.config_dirty = false;
        let f = drv.fault_status().unwrap();
        assert!(f.undervoltage);
        let (model, _, _) = drv.release();
        assert_eq!(model.regs[2], board_config().control1());
        assert_eq!(model.regs[3], board_config().control2());
    }

    #[test]
    fn gate_reset_and_reenable() {
        let mut drv = driver(Drv8301Model::default(), board_config());
        drv.init().unwrap();
        drv.gate_reset().unwrap();
        drv.set_enabled(false);
        assert!(!drv.is_enabled());
        drv.set_enabled(true);
        assert!(drv.is_enabled());
        let (model, _, delay) = drv.release();
        assert_eq!(model.gate_resets, 1);
        // GATE_RESET self-clears; config still intact after re-enable.
        assert_eq!(model.regs[2], board_config().control1());
        assert_eq!(delay.total_ns, 2 * SPI_READY_DELAY_MS as u64 * 1_000_000);
    }
}
