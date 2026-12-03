//! Firmware flashing through an external `dfu-util` process.
//!
//! A native Rust DFU implementation (so no external tool is needed) is future
//! work; for now the app looks for `dfu-util` on `PATH` and streams its output.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

use anyhow::{bail, Context, Result};

/// STM32 ROM bootloader USB IDs.
pub const DFU_VID_PID: &str = "0483:df11";
/// Application flash start.
pub const FLASH_BASE: u32 = 0x0800_0000;
/// Application flash size (the last 256 KiB hold settings; see `memory.x`).
pub const FLASH_APP_SIZE: u64 = 768 * 1024;

/// Locate `dfu-util` on `PATH`.
pub fn find_dfu_util() -> Option<PathBuf> {
    find_in_path("dfu-util", std::env::var_os("PATH")?)
}

fn find_in_path(tool: &str, path: OsString) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_owned()
    };
    std::env::split_paths(&path)
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
}

/// Arguments for flashing `bin` to the application flash and leaving DFU.
pub fn flash_args(bin: &Path) -> Vec<OsString> {
    vec![
        "-d".into(),
        DFU_VID_PID.into(),
        "-a".into(),
        "0".into(),
        "-s".into(),
        format!("0x{FLASH_BASE:08X}:leave").into(),
        "-D".into(),
        bin.as_os_str().to_owned(),
    ]
}

/// Basic sanity checks on a firmware image before flashing.
pub fn check_image(bin: &Path) -> Result<u64> {
    if bin
        .extension()
        .is_none_or(|e| !e.eq_ignore_ascii_case("bin"))
    {
        bail!("expected a raw .bin image (cargo objcopy -- -O binary), not an ELF/hex");
    }
    let len = std::fs::metadata(bin)
        .with_context(|| format!("reading {}", bin.display()))?
        .len();
    if len == 0 {
        bail!("{} is empty", bin.display());
    }
    if len > FLASH_APP_SIZE {
        bail!(
            "image is {len} bytes, larger than the {} KiB application area (would overwrite settings)",
            FLASH_APP_SIZE / 1024
        );
    }
    Ok(len)
}

/// A running `dfu-util`.
pub struct DfuJob {
    child: Child,
    /// Output lines (`\r`-terminated progress updates count as lines).
    pub lines: Receiver<String>,
}

impl DfuJob {
    /// Spawn `tool` with `args`, streaming stdout and stderr.
    pub fn spawn(
        tool: &Path,
        args: &[OsString],
        notify: impl Fn() + Send + Clone + 'static,
    ) -> Result<Self> {
        let mut child = Command::new(tool)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", tool.display()))?;
        let (tx, rx) = channel();
        if let Some(s) = child.stdout.take() {
            pump(s, tx.clone(), notify.clone());
        }
        if let Some(s) = child.stderr.take() {
            pump(s, tx, notify);
        }
        Ok(Self { child, lines: rx })
    }

    /// Poll for exit: `Some(Ok(()))` on success.
    pub fn try_finish(&mut self) -> Option<Result<(), String>> {
        match self.child.try_wait() {
            Ok(Some(st)) if st.success() => Some(Ok(())),
            Ok(Some(st)) => Some(Err(format!("dfu-util failed ({st})"))),
            Ok(None) => None,
            Err(e) => Some(Err(e.to_string())),
        }
    }

    /// Kill the process.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn pump(
    mut r: impl Read + Send + 'static,
    tx: Sender<String>,
    notify: impl Fn() + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut splitter = LineSplitter::default();
        let mut buf = [0u8; 512];
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for line in splitter.feed(&buf[..n]) {
                if tx.send(line).is_err() {
                    return;
                }
            }
            notify();
        }
        if let Some(rest) = splitter.finish() {
            let _ = tx.send(rest);
        }
        notify();
    })
}

/// Splits a byte stream into lines on `\n` or `\r` (dfu-util redraws its
/// progress bar with `\r`). Empty lines are dropped.
#[derive(Default)]
pub struct LineSplitter {
    buf: Vec<u8>,
}

impl LineSplitter {
    /// Feed bytes; returns complete lines.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for &b in bytes {
            if b == b'\n' || b == b'\r' {
                if !self.buf.is_empty() {
                    lines.push(String::from_utf8_lossy(&self.buf).into_owned());
                    self.buf.clear();
                }
            } else {
                self.buf.push(b);
            }
        }
        lines
    }

    /// Remaining partial line.
    pub fn finish(&mut self) -> Option<String> {
        (!self.buf.is_empty())
            .then(|| String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_progress_lines() {
        let mut s = LineSplitter::default();
        assert_eq!(
            s.feed(b"Opening DFU\nDownload\t[==  ] 10%\r"),
            ["Opening DFU", "Download\t[==  ] 10%"]
        );
        assert!(s.feed(b"Download\t[====] 100").is_empty());
        assert_eq!(s.feed(b"%\r\n\ndone"), ["Download\t[====] 100%"]);
        assert_eq!(s.finish().as_deref(), Some("done"));
        assert_eq!(s.finish(), None);
    }

    #[test]
    fn args() {
        let a = flash_args(Path::new("fw.bin"));
        let a: Vec<_> = a.iter().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(
            a,
            [
                "-d",
                "0483:df11",
                "-a",
                "0",
                "-s",
                "0x08000000:leave",
                "-D",
                "fw.bin"
            ]
        );
    }

    #[test]
    fn image_checks() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("fw.bin");
        assert!(check_image(&bin).is_err());
        std::fs::write(&bin, []).unwrap();
        assert!(check_image(&bin).is_err());
        std::fs::write(&bin, [0u8; 100]).unwrap();
        assert_eq!(check_image(&bin).unwrap(), 100);
        std::fs::write(&bin, vec![0u8; FLASH_APP_SIZE as usize + 1]).unwrap();
        assert!(check_image(&bin).is_err());
        let elf = tmp.path().join("fw.elf");
        std::fs::write(&elf, [0u8; 10]).unwrap();
        assert!(check_image(&elf).is_err());
    }

    #[test]
    fn path_lookup() {
        let tmp = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) {
            "dfu-util.exe"
        } else {
            "dfu-util"
        };
        assert_eq!(
            find_in_path("dfu-util", tmp.path().as_os_str().to_owned()),
            None
        );
        std::fs::write(tmp.path().join(name), "").unwrap();
        assert_eq!(
            find_in_path("dfu-util", tmp.path().as_os_str().to_owned()),
            Some(tmp.path().join(name))
        );
    }

    #[cfg(unix)]
    #[test]
    fn streams_process_output() {
        let job = DfuJob::spawn(
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                "echo one; echo two >&2; printf 'p1\\rp2'".into(),
            ],
            || {},
        );
        let mut job = job.unwrap();
        let mut lines = Vec::new();
        let status = loop {
            while let Ok(l) = job.lines.try_recv() {
                lines.push(l);
            }
            if let Some(s) = job.try_finish() {
                break s;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        // Drain whatever the reader threads still deliver.
        std::thread::sleep(std::time::Duration::from_millis(50));
        while let Ok(l) = job.lines.try_recv() {
            lines.push(l);
        }
        assert_eq!(status, Ok(()));
        lines.sort();
        assert_eq!(lines, ["one", "p1", "p2", "two"]);
    }
}
