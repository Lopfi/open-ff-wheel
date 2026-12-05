//! `ffwheel`: command-line access to an Open-FF-Wheel device.

mod cli;

use std::io::Write;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::Parser;
use postcard_rpc::host_client::MultiSubRxError;
use protocol::{
    params::ParamInfo, CommandResult, FaultLogRequest, ParamId, ScopeBatch, ScopeConfig,
};

use cli::{Cli, Command};
use ffwheel_tools::device::Device;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Params { markdown } = cli.command {
        if markdown {
            print!("{}", ffwheel_tools::docs::settings_reference_markdown());
        } else {
            print_params();
        }
        return Ok(());
    }
    let dev = Device::connect(cli.serial.as_deref(), Duration::from_millis(cli.timeout_ms))?;
    run(&dev, cli.command).await
}

fn print_params() {
    for &id in ParamId::ALL {
        let ParamInfo {
            name,
            kind,
            min,
            max,
            description,
        } = id.info();
        match kind {
            protocol::ParamKind::Bool => println!("{name:<36} bool            {description}"),
            _ => println!(
                "{name:<36} {:<15} {description}",
                format!("{kind:?} {min}..{max}").to_lowercase()
            ),
        }
    }
}

fn command_ok(name: &str, r: CommandResult) -> Result<()> {
    r.with_context(|| format!("{name} refused"))?;
    println!("ok");
    Ok(())
}

async fn run(dev: &Device, cmd: Command) -> Result<()> {
    use protocol::*;

    if let Command::Info = cmd {
        let info = dev.call::<GetDeviceInfo>(&()).await?;
        let f = info.firmware;
        println!("board:     {}", info.board);
        println!("serial:    {}", info.serial);
        println!("firmware:  {}.{}.{}", f.major, f.minor, f.patch);
        println!("protocol:  {}.{}", info.protocol.major, info.protocol.minor);
        println!("settings:  v{}", info.settings_version);
        if let Err(e) = check_compatibility(info.protocol, PROTOCOL_VERSION) {
            println!("WARNING:   {e}");
        }
        return Ok(());
    }
    dev.info_checked().await?;

    match cmd {
        Command::Info | Command::Params { .. } => unreachable!("handled above"),
        Command::Get { param } => {
            let v = dev.call::<GetParam>(&param).await?;
            println!("{} = {v}", param.name());
        }
        Command::Set { param, value } => {
            let value = cli::parse_value(param, &value).map_err(anyhow::Error::msg)?;
            dev.call::<SetParam>(&SetParamRequest { id: param, value })
                .await??;
            println!("{} = {value}", param.name());
        }
        Command::Dump => {
            let s = dev.call::<GetSettings>(&()).await?;
            for &id in ParamId::ALL {
                println!("{} = {}", id.name(), s.get(id));
            }
        }
        Command::Save => command_ok("save", dev.call::<SaveSettings>(&()).await?)?,
        Command::Defaults => command_ok("defaults", dev.call::<LoadDefaults>(&()).await?)?,
        Command::Arm => command_ok("arm", dev.call::<Arm>(&()).await?)?,
        Command::Disarm => command_ok("disarm", dev.call::<Disarm>(&()).await?)?,
        Command::ClearFaults => command_ok("clear-faults", dev.call::<ClearFaults>(&()).await?)?,
        Command::Calibrate { which } => command_ok(
            "calibrate",
            dev.call::<StartCalibration>(&which.into()).await?,
        )?,
        Command::Recenter => command_ok("recenter", dev.call::<Recenter>(&()).await?)?,
        Command::Dfu => command_ok("dfu", dev.call::<RebootToDfu>(&()).await?)?,
        Command::Faults => print_fault_log(dev).await?,
        Command::Status => stream_status(dev).await?,
        Command::Scope {
            channels,
            decimation,
            csv,
        } => {
            let config = ScopeConfig {
                channels: channels.iter().copied().collect(),
                decimation,
            };
            let out: Box<dyn Write> = match &csv {
                Some(path) => Box::new(std::io::BufWriter::new(
                    std::fs::File::create(path)
                        .with_context(|| format!("creating {}", path.display()))?,
                )),
                None => Box::new(std::io::stdout().lock()),
            };
            stream_scope(dev, config, out).await?;
        }
    }
    Ok(())
}

async fn print_fault_log(dev: &Device) -> Result<()> {
    let mut start = 0u16;
    loop {
        let page = dev
            .call::<protocol::ReadFaultLog>(&FaultLogRequest { start })
            .await?;
        if start == 0 {
            println!("{} entries (newest first)", page.total);
        }
        for (i, r) in page.entries.iter().enumerate() {
            let names: Vec<_> = r.faults.names().collect();
            println!(
                "#{:<4} boot {:<5} t={:>10.3}s  vbus {:5.1} V  fet {:5.1} °C  {}",
                start as usize + i,
                r.boot,
                r.uptime_ms as f64 / 1000.0,
                r.vbus_v,
                r.fet_temp_c,
                names.join(",")
            );
        }
        start = start.saturating_add(page.entries.len() as u16);
        if page.entries.is_empty() || start >= page.total {
            return Ok(());
        }
    }
}

async fn stream_status(dev: &Device) -> Result<()> {
    let mut sub = dev.subscribe::<protocol::StatusTopic>().await?;
    loop {
        let s = tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            s = sub.recv() => s,
        };
        match s {
            Ok(s) => {
                let faults: Vec<_> = s.faults.names().collect();
                let motor = s
                    .motor_temp_c
                    .map_or_else(|| "--".into(), |t| format!("{t:.1}"));
                println!(
                    "{:?}{} vbus {:5.1} V  fet {:5.1} °C  motor {motor} °C  pos {:8.2}°  vel {:8.1}°/s  τ {:6.2} N·m  iq {:6.2} A  faults [{}]",
                    s.state,
                    if s.armed { " ARMED" } else { "" },
                    s.vbus_v,
                    s.fet_temp_c,
                    s.position_deg,
                    s.velocity_deg_s,
                    s.torque_nm,
                    s.iq_a,
                    faults.join(",")
                );
            }
            Err(MultiSubRxError::Lagged(n)) => eprintln!("(dropped {n} status messages)"),
            Err(MultiSubRxError::IoClosed) => bail!("connection closed"),
        }
    }
}

/// Write the CSV header for `channels`.
fn write_csv_header(out: &mut dyn Write, channels: &[protocol::ScopeChannel]) -> Result<()> {
    write!(out, "time_s")?;
    for c in channels {
        write!(out, ",{} [{}]", c.name(), c.unit())?;
    }
    writeln!(out)?;
    Ok(())
}

/// Write all frames of `batch` as CSV rows.
fn write_csv_batch(out: &mut dyn Write, batch: &ScopeBatch) -> Result<()> {
    let dt = if batch.sample_rate_hz > 0.0 {
        1.0 / batch.sample_rate_hz as f64
    } else {
        0.0
    };
    for (i, frame) in batch.frames().enumerate() {
        write!(out, "{:.6}", (batch.first_frame as f64 + i as f64) * dt)?;
        for x in frame {
            write!(out, ",{x}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

async fn stream_scope(dev: &Device, config: ScopeConfig, mut out: Box<dyn Write>) -> Result<()> {
    let mut sub = dev.subscribe::<protocol::ScopeTopic>().await?;
    dev.call::<protocol::SetScopeConfig>(&config)
        .await?
        .map_err(|e| anyhow::anyhow!("scope config refused: {e:?}"))?;
    write_csv_header(&mut out, &config.channels)?;
    let mut next_frame = None;
    let result = loop {
        let b = tokio::select! {
            _ = tokio::signal::ctrl_c() => break Ok(()),
            b = sub.recv() => b,
        };
        match b {
            // Ignore batches still in flight from a previous configuration.
            Ok(b) if b.channels != config.channels => {}
            Ok(b) => {
                if let Some(n) = next_frame {
                    if b.first_frame != n {
                        eprintln!("(gap: expected frame {n}, got {})", b.first_frame);
                    }
                }
                next_frame = Some(b.first_frame.wrapping_add(b.frame_count() as u32));
                if let Err(e) = write_csv_batch(&mut out, &b) {
                    break Err(e);
                }
            }
            Err(MultiSubRxError::Lagged(n)) => eprintln!("(host dropped {n} scope batches)"),
            Err(MultiSubRxError::IoClosed) => break Err(anyhow::anyhow!("connection closed")),
        }
    };
    out.flush()?;
    // Stop the stream; ignore errors if the device is gone.
    let _ = dev
        .call::<protocol::SetScopeConfig>(&ScopeConfig::default())
        .await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::ScopeChannel;

    #[test]
    fn csv_output() {
        let ch = [ScopeChannel::Iq, ScopeChannel::Vbus];
        let mut b = ScopeBatch::new(&ch, 10, 1000.0);
        b.push_frame(&[1.5, 24.0]);
        b.push_frame(&[-2.0, 23.5]);
        let mut out = Vec::new();
        write_csv_header(&mut out, &ch).unwrap();
        write_csv_batch(&mut out, &b).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "time_s,iq [A],vbus [V]\n0.010000,1.5,24\n0.011000,-2,23.5\n"
        );
    }
}
