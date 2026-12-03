//! ams AS5047P 14-bit magnetic rotary position sensor (SPI).
//!
//! Frame format and register map verified against the ams datasheet
//! DS000324 v1-00 (2014-10-31), "SPI Interface" and register tables.
//!
//! # SPI frames
//!
//! Command (MOSI): bit 15 = PARC (even parity over the whole 16-bit frame),
//! bit 14 = R/W (`1` = read), bits 13:0 = address. Read data (MISO): bit 15
//! = PARD (even parity), bit 14 = EF (error in the *previous* command
//! frame), bits 13:0 = data. The data for a read command comes in the next
//! frame. SPI mode 1, ≤ 10 MHz, ≥ 350 ns CS high between frames and
//! ≥ 350 ns from CS low to the first clock edge.
//!
//! On the MKS XDrive Mini the CS line has an RC filter (τ ≈ 330 ns): give
//! the shared-bus `SpiDevice` ≥ 1 µs CS setup/hold.
//!
//! # Sample timing
//!
//! The angle is latched at the end of the read command frame (CS rising
//! edge). [`As5047p::read_register`] therefore returns a fresh value;
//! [`As5047p::angle_pipelined`] returns the value latched at the end of the
//! *previous* call (one call period old) but needs only one frame.

use drive_hal::{AngleError, AngleSensor};
use embedded_hal::spi::SpiDevice;

/// Register addresses (volatile registers).
pub mod reg {
    /// No operation.
    pub const NOP: u16 = 0x0000;
    /// Error flags, cleared on read.
    pub const ERRFL: u16 = 0x0001;
    /// OTP programming control.
    pub const PROG: u16 = 0x0003;
    /// Diagnostics and AGC.
    pub const DIAAGC: u16 = 0x3FFC;
    /// CORDIC magnitude.
    pub const MAG: u16 = 0x3FFD;
    /// Angle without dynamic angle error compensation.
    pub const ANGLEUNC: u16 = 0x3FFE;
    /// Angle with dynamic angle error compensation.
    pub const ANGLECOM: u16 = 0x3FFF;
}

/// Counts per revolution (14 bit).
pub const COUNTS_PER_REV: u32 = 16384;

const DATA_MASK: u16 = 0x3FFF;
const RW_BIT: u16 = 1 << 14;
const EF_BIT: u16 = 1 << 14;
const PARITY_BIT: u16 = 1 << 15;

/// True if `word` has even parity over all 16 bits (bit 15 is the parity bit).
pub const fn parity_ok(word: u16) -> bool {
    word.count_ones() % 2 == 0
}

/// Set bit 15 so that the frame has even parity.
pub const fn with_parity(word: u16) -> u16 {
    let w = word & !PARITY_BIT;
    if w.count_ones() % 2 == 1 {
        w | PARITY_BIT
    } else {
        w
    }
}

/// Encode a read command for `addr` (e.g. ANGLECOM → `0xFFFF`).
pub const fn read_command(addr: u16) -> u16 {
    with_parity(RW_BIT | (addr & DATA_MASK))
}

/// ERRFL register (0x0001).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Errfl(pub u16);

impl Errfl {
    /// PARERR (bit 2): parity error in a command frame.
    pub const fn parerr(self) -> bool {
        self.0 & (1 << 2) != 0
    }
    /// INVCOMM (bit 1): invalid register address.
    pub const fn invcomm(self) -> bool {
        self.0 & (1 << 1) != 0
    }
    /// FRERR (bit 0): framing error.
    pub const fn frerr(self) -> bool {
        self.0 & 1 != 0
    }
}

/// DIAAGC register (0x3FFC).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Diaagc(pub u16);

impl Diaagc {
    /// MAGH (bit 11): magnetic field out of range. 🔍 The datasheet
    /// contradicts itself on whether MAGH means "too high" or "too low"
    /// (register table vs. diagnostics text). Treat MAGH/MAGL only as
    /// "field out of range" and use [`Self::agc`] for the direction
    /// (AGC = 255 → weak field / magnet too far, AGC = 0 → field too strong).
    pub const fn magh(self) -> bool {
        self.0 & (1 << 11) != 0
    }
    /// MAGL (bit 10): magnetic field out of range (see [`Self::magh`]).
    pub const fn magl(self) -> bool {
        self.0 & (1 << 10) != 0
    }
    /// COF (bit 9): CORDIC overflow, angle not reliable.
    pub const fn cof(self) -> bool {
        self.0 & (1 << 9) != 0
    }
    /// LF (bit 8): offset compensation loops finished (set after power-up).
    pub const fn lf(self) -> bool {
        self.0 & (1 << 8) != 0
    }
    /// AGC value (bits 7:0). High = weak field, low = strong field.
    pub const fn agc(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
    /// Field out of range (MAGH or MAGL).
    pub const fn field_error(self) -> bool {
        self.magh() || self.magl()
    }
}

/// AS5047P driver error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// SPI bus error.
    Spi(E),
    /// Parity mismatch in the received frame.
    Parity,
    /// EF set: the sensor saw an error in the previous command frame.
    /// Read [`As5047p::read_errfl`] to see (and clear) it.
    ErrorFlag,
    /// Magnetic field out of range (MAGH/MAGL).
    MagnetField(Diaagc),
    /// CORDIC overflow or offset loop not finished.
    Cordic(Diaagc),
}

impl<E> Error<E> {
    /// Map to the hardware-independent angle error.
    pub fn to_angle_error(&self) -> AngleError {
        match self {
            Self::Spi(_) | Self::Parity => AngleError::Communication,
            Self::ErrorFlag | Self::Cordic(_) => AngleError::Sensor,
            Self::MagnetField(_) => AngleError::MagnetField,
        }
    }
}

/// Decode a read-data frame: check parity and EF, return the 14 data bits.
pub fn decode_read<E>(word: u16) -> Result<u16, Error<E>> {
    if !parity_ok(word) {
        return Err(Error::Parity);
    }
    if word & EF_BIT != 0 {
        return Err(Error::ErrorFlag);
    }
    Ok(word & DATA_MASK)
}

/// Convert raw counts (0..16384) to radians (`0..TAU`).
pub fn counts_to_radians(counts: u16) -> f32 {
    (counts & DATA_MASK) as f32 * (core::f32::consts::TAU / COUNTS_PER_REV as f32)
}

/// AS5047P driver over an `SpiDevice<u8>`.
pub struct As5047p<SPI> {
    spi: SPI,
    /// Address of the read command whose answer is in flight, if any.
    in_flight: Option<u16>,
}

impl<SPI: SpiDevice<u8>> As5047p<SPI> {
    /// Create the driver.
    pub fn new(spi: SPI) -> Self {
        Self {
            spi,
            in_flight: None,
        }
    }

    /// Release the SPI device.
    pub fn release(self) -> SPI {
        self.spi
    }

    fn frame(&mut self, word: u16) -> Result<u16, Error<SPI::Error>> {
        crate::transfer_word(&mut self.spi, word).map_err(Error::Spi)
    }

    /// Read a register (two frames: read command, then NOP). Fresh value.
    pub fn read_register(&mut self, addr: u16) -> Result<u16, Error<SPI::Error>> {
        self.in_flight = None;
        self.frame(read_command(addr))?;
        let resp = self.frame(read_command(reg::NOP))?;
        decode_read(resp)
    }

    /// Raw compensated angle (ANGLECOM), 0..16384, fresh.
    pub fn angle_counts(&mut self) -> Result<u16, Error<SPI::Error>> {
        self.read_register(reg::ANGLECOM)
    }

    /// Pipelined fast read for the FOC ISR: one frame per call. Sends the
    /// next ANGLECOM read while receiving the result of the previous one.
    /// The returned angle was latched at the end of the previous call. The
    /// first call (or the first after any other access) primes the pipeline
    /// with an extra frame.
    pub fn angle_pipelined(&mut self) -> Result<u16, Error<SPI::Error>> {
        let cmd = read_command(reg::ANGLECOM);
        if self.in_flight != Some(reg::ANGLECOM) {
            self.in_flight = None;
            self.frame(cmd)?;
        }
        // Any error leaves the pipeline in an unknown state; re-prime next time.
        self.in_flight = None;
        let resp = self.frame(cmd)?;
        let counts = decode_read(resp)?;
        self.in_flight = Some(reg::ANGLECOM);
        Ok(counts)
    }

    /// Read and clear the error flags.
    pub fn read_errfl(&mut self) -> Result<Errfl, Error<SPI::Error>> {
        self.read_register(reg::ERRFL).map(Errfl)
    }

    /// Read the diagnostics / AGC register.
    pub fn read_diaagc(&mut self) -> Result<Diaagc, Error<SPI::Error>> {
        self.read_register(reg::DIAAGC).map(Diaagc)
    }

    /// Read DIAAGC and fail if the magnet field is out of range, the CORDIC
    /// overflowed or the offset loop has not finished.
    pub fn check_magnet(&mut self) -> Result<Diaagc, Error<SPI::Error>> {
        let d = self.read_diaagc()?;
        if d.field_error() {
            Err(Error::MagnetField(d))
        } else if d.cof() || !d.lf() {
            Err(Error::Cordic(d))
        } else {
            Ok(d)
        }
    }
}

impl<SPI: SpiDevice<u8>> AngleSensor for As5047p<SPI> {
    /// Fresh two-frame ANGLECOM read. On EF, ERRFL is read (and cleared)
    /// before returning [`AngleError::Sensor`].
    fn angle(&mut self) -> Result<f32, AngleError> {
        match self.angle_counts() {
            Ok(c) => Ok(counts_to_radians(c)),
            Err(e) => {
                if matches!(e, Error::ErrorFlag) {
                    let _ = self.read_errfl();
                }
                Err(e.to_angle_error())
            }
        }
    }

    fn counts_per_rev(&self) -> u32 {
        COUNTS_PER_REV
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::As5047Model;
    use core::convert::Infallible;

    #[test]
    fn command_encoding_and_parity() {
        assert_eq!(read_command(reg::ANGLECOM), 0xFFFF);
        assert_eq!(read_command(reg::NOP), 0xC000);
        assert_eq!(read_command(reg::ERRFL), 0x4001);
        assert_eq!(read_command(reg::DIAAGC), 0xFFFC);
        assert_eq!(read_command(reg::ANGLEUNC), 0x7FFE);
        assert!(parity_ok(0xFFFF));
        assert!(!parity_ok(0x7FFF));
        assert_eq!(with_parity(0x0001), 0x8001);
        assert_eq!(with_parity(0x8003), 0x0003);
    }

    #[test]
    fn decode_read_frames() {
        assert_eq!(decode_read::<Infallible>(with_parity(0x1234)), Ok(0x1234));
        assert_eq!(
            decode_read::<Infallible>(with_parity(0x1234) ^ 0x0001),
            Err(Error::Parity)
        );
        assert_eq!(
            decode_read::<Infallible>(with_parity(EF_BIT | 0x0004)),
            Err(Error::ErrorFlag)
        );
    }

    #[test]
    fn fresh_read_is_two_frames() {
        let mut s = As5047p::new(As5047Model::with_angle(4096));
        assert_eq!(s.angle_counts(), Ok(4096));
        let m = s.release();
        assert_eq!(m.sent, [0xFFFF, 0xC000]);
    }

    #[test]
    fn angle_sensor_trait() {
        let mut s = As5047p::new(As5047Model::with_angle(8192));
        let a = s.angle().unwrap();
        assert!((a - core::f32::consts::PI).abs() < 1e-6);
        assert_eq!(s.counts_per_rev(), 16384);
    }

    #[test]
    fn pipelined_read_returns_previous_sample() {
        let mut s = As5047p::new(As5047Model::with_angle(100));
        // First call primes: two frames, value latched at the first frame.
        assert_eq!(s.angle_pipelined(), Ok(100));
        s.spi.angle = 200;
        // Value latched at the end of the previous call's last frame.
        assert_eq!(s.angle_pipelined(), Ok(100));
        s.spi.angle = 300;
        assert_eq!(s.angle_pipelined(), Ok(200));
        let m = s.release();
        assert_eq!(m.sent.len(), 4);
        assert!(m.sent.iter().all(|&w| w == 0xFFFF));
    }

    #[test]
    fn pipeline_reprimes_after_other_access() {
        let mut s = As5047p::new(As5047Model::with_angle(5));
        s.angle_pipelined().unwrap();
        s.read_diaagc().unwrap();
        s.spi.sent.clear();
        assert_eq!(s.angle_pipelined(), Ok(5));
        assert_eq!(s.spi.sent.len(), 2);
    }

    #[test]
    fn parity_error_maps_to_communication() {
        let mut m = As5047Model::with_angle(42);
        m.corrupt_parity = true;
        let mut s = As5047p::new(m);
        assert_eq!(s.angle(), Err(AngleError::Communication));
        assert_eq!(s.angle_pipelined(), Err(Error::Parity));
    }

    #[test]
    fn error_flag_maps_to_sensor_and_clears() {
        let mut m = As5047Model::with_angle(42);
        m.inject_error = 0b100; // next command frame "has a parity error"
        let mut s = As5047p::new(m);
        assert_eq!(s.angle(), Err(AngleError::Sensor));
        // ERRFL was read (and cleared) by angle(); next read is fine.
        assert_eq!(s.spi.errfl, 0);
        assert_eq!(s.angle_counts(), Ok(42));
    }

    #[test]
    fn errfl_and_diaagc_decoding() {
        let mut m = As5047Model::with_angle(0);
        m.inject_error = 0b101;
        let mut s = As5047p::new(m);
        assert_eq!(s.angle_counts(), Err(Error::ErrorFlag));
        let e = s.read_errfl().unwrap();
        assert!(e.parerr() && !e.invcomm() && e.frerr());
        assert_eq!(s.read_errfl(), Ok(Errfl(0)));

        s.spi.diaagc = 0x0180; // reset default: LF, AGC 0x80
        let d = s.check_magnet().unwrap();
        assert!(d.lf() && !d.cof() && d.agc() == 0x80);
        s.spi.diaagc = (1 << 11) | (1 << 8) | 0xFF;
        assert!(matches!(s.check_magnet(), Err(Error::MagnetField(_))));
        assert_eq!(
            Error::<Infallible>::MagnetField(Diaagc(0)).to_angle_error(),
            AngleError::MagnetField
        );
        s.spi.diaagc = (1 << 9) | (1 << 8);
        assert!(matches!(s.check_magnet(), Err(Error::Cordic(_))));
        s.spi.diaagc = 0x0080; // LF not yet set
        assert!(matches!(s.check_magnet(), Err(Error::Cordic(_))));
        let d = Diaagc((1 << 10) | 0x12);
        assert!(d.magl() && !d.magh() && d.field_error() && d.agc() == 0x12);
    }
}
