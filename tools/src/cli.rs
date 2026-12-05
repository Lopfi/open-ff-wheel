//! Command-line definition and argument parsing helpers.

use clap::{Parser, Subcommand, ValueEnum};
use protocol::{CalibrationKind, ParamId, ParamValue, ScopeChannel};

/// Open-FF-Wheel device tool (talks to the vendor USB interface).
#[derive(Debug, Parser)]
#[command(name = "ffwheel", version)]
pub struct Cli {
    /// Only connect to the device with this USB serial number.
    #[arg(long, global = true)]
    pub serial: Option<String>,

    /// Request timeout in milliseconds.
    #[arg(long, global = true, default_value_t = 2000)]
    pub timeout_ms: u64,

    #[command(subcommand)]
    pub command: Command,
}

/// Subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Show firmware/protocol version, board and serial.
    Info,
    /// List all parameter names with type, range and description (offline).
    Params {
        /// Print the Markdown tables used in docs/settings-reference.md.
        #[arg(long)]
        markdown: bool,
    },
    /// Read one parameter.
    Get {
        /// Parameter name, e.g. `wheel.rotation_range_deg`.
        #[arg(value_parser = parse_param)]
        param: ParamId,
    },
    /// Write one parameter (RAM only; use `save` to persist).
    Set {
        /// Parameter name, e.g. `wheel.rotation_range_deg`.
        #[arg(value_parser = parse_param)]
        param: ParamId,
        /// New value (number, or true/false for flags).
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Print all settings.
    Dump,
    /// Write the current settings to flash (device must be disarmed).
    Save,
    /// Load default settings into RAM (use `save` to persist).
    Defaults,
    /// Enable motor output.
    Arm,
    /// Disable motor output.
    Disarm,
    /// Clear latched faults.
    ClearFaults,
    /// Run a motor calibration routine.
    Calibrate {
        /// Which routine.
        which: Calibration,
    },
    /// Set the current wheel position as center.
    Recenter,
    /// Reboot into the STM32 DFU bootloader.
    Dfu,
    /// Print the fault log.
    Faults,
    /// Stream the status topic until Ctrl-C.
    Status,
    /// Stream scope channels until Ctrl-C.
    Scope {
        /// Channels to capture (up to 8), e.g. `iq iq_ref vbus`.
        #[arg(required = true, num_args = 1..=protocol::scope::MAX_SCOPE_CHANNELS, value_parser = parse_channel)]
        channels: Vec<ScopeChannel>,
        /// Keep every Nth control-loop sample.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u16).range(1..))]
        decimation: u16,
        /// Write samples to this CSV file instead of stdout.
        #[arg(long)]
        csv: Option<std::path::PathBuf>,
    },
}

/// Calibration routines (CLI names).
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Calibration {
    /// Phase resistance.
    Resistance,
    /// Phase inductance.
    Inductance,
    /// Encoder offset, direction and pole pairs.
    Encoder,
    /// Everything in sequence.
    All,
    /// Anticogging table (wheel must be free; ≈ 3.5 min).
    Anticogging,
}

impl From<Calibration> for CalibrationKind {
    fn from(c: Calibration) -> Self {
        match c {
            Calibration::Resistance => Self::Resistance,
            Calibration::Inductance => Self::Inductance,
            Calibration::Encoder => Self::Encoder,
            Calibration::All => Self::All,
            Calibration::Anticogging => Self::Anticogging,
        }
    }
}

/// Look up a parameter by dotted name.
pub fn parse_param(s: &str) -> Result<ParamId, String> {
    ParamId::from_name(s).ok_or_else(|| {
        let close: Vec<_> = ParamId::ALL
            .iter()
            .map(|p| p.name())
            .filter(|n| n.contains(s) || n.rsplit('.').next() == Some(s))
            .collect();
        if close.is_empty() {
            format!("unknown parameter `{s}` (see `ffwheel params`)")
        } else {
            format!(
                "unknown parameter `{s}`, did you mean: {}",
                close.join(", ")
            )
        }
    })
}

/// Parse a value for `param` according to its kind.
pub fn parse_value(param: ParamId, s: &str) -> Result<ParamValue, String> {
    let info = param.info();
    let v = ParamValue::parse(info.kind, s)
        .ok_or_else(|| format!("`{s}` is not a valid {:?} for {}", info.kind, info.name))?;
    param.validate(v).map_err(|e| e.to_string())?;
    Ok(v)
}

/// Look up a scope channel by name.
pub fn parse_channel(s: &str) -> Result<ScopeChannel, String> {
    ScopeChannel::from_name(s).ok_or_else(|| {
        let all: Vec<_> = ScopeChannel::ALL.iter().map(|c| c.name()).collect();
        format!("unknown channel `{s}`, expected one of: {}", all.join(", "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("ffwheel").chain(args.iter().copied()))
    }

    #[test]
    fn cli_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn get_and_set() {
        let cli = parse(&["get", "wheel.rotation_range_deg"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Get {
                param: ParamId::RotationRange
            }
        ));
        let cli = parse(&["set", "wheel.center_offset_deg", "-12.5"]).unwrap();
        let Command::Set { param, value } = cli.command else {
            panic!()
        };
        assert_eq!(param, ParamId::CenterOffset);
        assert_eq!(parse_value(param, &value), Ok(ParamValue::F32(-12.5)));
        assert!(parse(&["get", "wheel.nope"]).is_err());
        assert!(parse(&["set", "wheel.rotation_range_deg"]).is_err());
    }

    #[test]
    fn param_lookup() {
        for &p in ParamId::ALL {
            assert_eq!(parse_param(p.name()), Ok(p));
        }
        let err = parse_param("rotation_range_deg").unwrap_err();
        assert!(err.contains("wheel.rotation_range_deg"), "{err}");
        assert!(parse_param("zzz").unwrap_err().contains("ffwheel params"));
    }

    #[test]
    fn value_parsing() {
        assert_eq!(
            parse_value(ParamId::MotorPolePairs, "15"),
            Ok(ParamValue::U32(15))
        );
        assert!(parse_value(ParamId::MotorPolePairs, "1.5").is_err());
        assert!(parse_value(ParamId::RotationRange, "50").is_err());
        assert_eq!(
            parse_value(ParamId::MotorDirectionInverted, "on"),
            Ok(ParamValue::Bool(true))
        );
        assert!(parse_value(ParamId::MotorDirectionInverted, "2").is_err());
    }

    #[test]
    fn calibrate() {
        let cli = parse(&["calibrate", "encoder"]).unwrap();
        let Command::Calibrate { which } = cli.command else {
            panic!()
        };
        assert_eq!(CalibrationKind::from(which), CalibrationKind::Encoder);
        assert!(parse(&["calibrate", "magic"]).is_err());
    }

    #[test]
    fn scope_args() {
        let cli = parse(&[
            "scope",
            "iq",
            "iq_ref",
            "--csv",
            "out.csv",
            "--decimation",
            "4",
        ])
        .unwrap();
        let Command::Scope {
            channels,
            decimation,
            csv,
        } = cli.command
        else {
            panic!()
        };
        assert_eq!(channels, [ScopeChannel::Iq, ScopeChannel::IqRef]);
        assert_eq!(decimation, 4);
        assert_eq!(csv.unwrap().to_str(), Some("out.csv"));
        assert!(parse(&["scope"]).is_err());
        assert!(parse(&["scope", "iq", "--decimation", "0"]).is_err());
        assert!(parse(&["scope", "torque"]).is_err());
        let nine = ["iq"; 9];
        let mut args = vec!["scope"];
        args.extend(nine);
        assert!(parse(&args).is_err());
    }

    #[test]
    fn global_options() {
        let cli = parse(&["status", "--serial", "ABC", "--timeout-ms", "50"]).unwrap();
        assert_eq!(cli.serial.as_deref(), Some("ABC"));
        assert_eq!(cli.timeout_ms, 50);
    }
}
