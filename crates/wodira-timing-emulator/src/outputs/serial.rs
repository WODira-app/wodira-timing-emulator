//! Serial outputs: a reader or decoder on a USB/RS-232 serial port, one
//! record per line (Ipico `aa…` lines, RACE RESULT passings, CSV).
//!
//! Target `auto` creates a **pseudo-terminal** (Linux/macOS) and prints the
//! path of its device end (`/dev/pts/7`), which a timing agent opens as if a
//! USB-serial adapter had been plugged in. Any other target is the path of
//! an existing serial device (`/dev/ttyUSB0`, `COM5`, a `socat` pty), opened
//! for writing with its current line settings.
//!
//! Like a real serial line without flow control, lines written while nobody
//! reads are buffered by the OS and dropped once the buffer is full.

use std::io::Write;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;
use wodira_timing_protocols::delimited::{DelimitedConfig, format_standard_csv};
use wodira_timing_protocols::ipico;
use wodira_timing_protocols::race_result::{CRLF, MAX_SUPPORTED_PROTOCOL};

use super::{DeviceProfile, Fault, OutputEvent, malformed_race_result, to_ipico, to_race_result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialFormat {
    /// Ipico Lite/Elite serial tag lines.
    Ipico,
    /// RACE RESULT passing records.
    RaceResult,
    /// `bib,tag,timestamp,antenna,rssi_dbm`, header first.
    Csv,
}

/// The serial line the output writes to.
pub struct SerialTarget {
    writer: std::fs::File,
    path: String,
    /// Device end of a pseudo-terminal, kept open so the line never hangs
    /// up between two readers.
    _device: Option<std::fs::File>,
}

impl SerialTarget {
    /// `auto` → new pseudo-terminal; anything else → that device path.
    pub fn open(target: &str) -> anyhow::Result<Self> {
        if target == "auto" {
            return pty::open();
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK);
        }
        let writer = options.open(target).map_err(|e| anyhow::anyhow!("{target}: {e}"))?;
        Ok(Self { writer, path: target.to_string(), _device: None })
    }

    /// Path a reader opens (`/dev/pts/7`).
    pub fn path(&self) -> &str {
        &self.path
    }
}

#[cfg(unix)]
mod pty {
    use std::ffi::CStr;
    use std::os::fd::FromRawFd;

    use super::SerialTarget;

    pub fn open() -> anyhow::Result<SerialTarget> {
        let (mut master, mut device) = (-1, -1);
        // SAFETY: openpty writes two descriptors; null name/termios/winsize
        // are allowed.
        let rc = unsafe {
            libc::openpty(&mut master, &mut device, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if rc != 0 {
            anyhow::bail!("openpty: {}", std::io::Error::last_os_error());
        }
        // SAFETY: both descriptors were just returned by openpty and are owned
        // by these files from here on.
        let (master_file, device_file) =
            unsafe { (std::fs::File::from_raw_fd(master), std::fs::File::from_raw_fd(device)) };
        let mut name = [0 as libc::c_char; 256];
        // SAFETY: the buffer outlives the call and its length is passed.
        let rc = unsafe { libc::ttyname_r(device, name.as_mut_ptr(), name.len()) };
        if rc != 0 {
            anyhow::bail!("ttyname_r: {}", std::io::Error::from_raw_os_error(rc));
        }
        // SAFETY: ttyname_r succeeded, so the buffer holds a NUL-terminated string.
        let path = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().into_owned();
        // Raw mode on the device end (no echo, no CR/LF translation), and a
        // non-blocking master so a full buffer drops lines instead of
        // stalling the emulator.
        // SAFETY: plain termios/fcntl calls on descriptors we own.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(device, &mut t) == 0 {
                libc::cfmakeraw(&mut t);
                libc::tcsetattr(device, libc::TCSANOW, &t);
            }
            let flags = libc::fcntl(master, libc::F_GETFL);
            libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        Ok(SerialTarget { writer: master_file, path, _device: Some(device_file) })
    }
}

#[cfg(not(unix))]
mod pty {
    use super::SerialTarget;

    pub fn open() -> anyhow::Result<SerialTarget> {
        anyhow::bail!(
            "`auto` creates a pseudo-terminal, available on Linux and macOS only; pass a serial port instead (e.g. COM5 \
             with a com0com pair)"
        )
    }
}

#[derive(Debug, Clone)]
pub struct SerialConfig {
    pub format: SerialFormat,
    pub device: DeviceProfile,
}

impl SerialConfig {
    fn eol(&self) -> &'static str {
        match self.format {
            SerialFormat::Ipico | SerialFormat::RaceResult => CRLF,
            SerialFormat::Csv => "\n",
        }
    }
}

pub async fn run(
    target: SerialTarget,
    config: SerialConfig,
    mut rx: mpsc::Receiver<OutputEvent>,
) -> anyhow::Result<()> {
    let SerialTarget { mut writer, path, _device } = target;
    tracing::info!(%path, format = ?config.format, "serial output ready");
    let eol = config.eol();
    let mut passing_no = 0u64;
    let mut down_until: Option<Instant> = None;
    let mut dropped = 0u64;
    if config.format == SerialFormat::Csv {
        let _ = writer.write_all(format!("{}{eol}", DelimitedConfig::STANDARD_CSV_HEADER).as_bytes());
    }
    while let Some(event) = rx.recv().await {
        let line = match event {
            OutputEvent::Read(read) => match config.format {
                SerialFormat::Ipico => ipico::format_tag_read(&to_ipico(&read, &config.device)),
                SerialFormat::RaceResult => {
                    passing_no += 1;
                    to_race_result(&read, passing_no, &config.device).to_line(MAX_SUPPORTED_PROTOCOL)
                }
                SerialFormat::Csv => {
                    let c = &read.crossing;
                    let is_bib = !c.chip.is_empty() && c.chip == c.bib;
                    format_standard_csv(
                        is_bib.then_some(c.bib.as_str()),
                        (!is_bib).then_some(c.chip.as_str()),
                        read.timestamp,
                        Some(&c.antenna.to_string()),
                        Some(c.rssi_dbm),
                    )
                }
            },
            OutputEvent::Fault(Fault::Malformed) => match config.format {
                SerialFormat::Ipico => "aa40000000012345zz".into(),
                SerialFormat::RaceResult => malformed_race_result().trim_start_matches("#P;").into(),
                SerialFormat::Csv => "1042,,yesterday-ish,1,loud".into(),
            },
            OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                // Cable pulled: whatever is read meanwhile is lost.
                down_until = Some(Instant::now() + Duration::from_millis(for_ms));
                continue;
            }
        };
        if down_until.is_some_and(|t| Instant::now() < t) {
            continue;
        }
        match writer.write_all(format!("{line}{eol}").as_bytes()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                dropped += 1;
                if dropped == 1 || dropped.is_multiple_of(100) {
                    tracing::warn!(%path, dropped, "serial buffer full (nobody reading): lines dropped");
                }
            }
            Err(e) => return Err(anyhow::anyhow!("{path}: {e}")),
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Read;

    use chrono::{NaiveDate, TimeZone, Utc};

    use super::*;
    use crate::outputs::EmittedRead;
    use crate::simulate::{Crossing, CrossingKind};

    #[tokio::test]
    async fn pty_carries_ipico_lines() {
        let target = SerialTarget::open("auto").unwrap();
        let path = target.path().to_string();
        assert!(path.starts_with("/dev/"), "{path}");
        let mut reader = std::fs::OpenOptions::new().read(true).open(&path).unwrap();
        let device = DeviceProfile {
            zone: chrono_tz::Europe::Madrid,
            power_on_date: NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
            gps: true,
            box_name: "D-4476".into(),
            hostname: "reader".into(),
            impinj_epc_hex: false,
            impinj_last_seen: false,
        };
        let (tx, rx) = mpsc::channel(8);
        let task = tokio::spawn(run(target, SerialConfig { format: SerialFormat::Ipico, device }, rx));
        let crossing = Crossing {
            t_ms: 0,
            bib: "101".into(),
            chip: "058003a1b2c3".into(),
            timing_point: "FINISH".into(),
            split_id: "FINISH".into(),
            antenna: 1,
            rssi_dbm: -60.0,
            kind: CrossingKind::Passing,
        };
        let timestamp = Utc.with_ymd_and_hms(2026, 12, 6, 9, 0, 0).unwrap();
        tx.send(OutputEvent::Read(EmittedRead { crossing, timestamp })).await.unwrap();
        let line = tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let mut buf = [0u8; 64];
            while !out.ends_with(b"\r\n") {
                let n = reader.read(&mut buf).unwrap();
                out.extend_from_slice(&buf[..n]);
            }
            String::from_utf8(out).unwrap()
        })
        .await
        .unwrap();
        drop(tx);
        task.await.unwrap().unwrap();
        let line = line.trim_end();
        assert!(matches!(ipico::parse_line(line), Ok(ipico::Line::Tag(t)) if t.tag_id == "058003a1b2c3"), "{line:?}");
    }
}
