//! Wire outputs. Each output serves one timing point (or `*` for all) and
//! receives the reads produced there.

pub mod chronotrack;
pub mod file;
pub mod impinj_http;
pub mod impinj_mqtt;
pub mod llrp;
pub mod mylaps;
pub mod p3;
pub mod race_result;
pub mod serial;
pub mod stream;
pub mod ubidium;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use wodira_timing_protocols::impinj::{ReaderEvent, TagInventoryEvent, epc_base64_from_hex};
use wodira_timing_protocols::race_result::{DecoderDate, Passing};
use wodira_timing_protocols::{ipico, mylaps as ml, timingsense, ubidium as ubi};

use crate::simulate::Crossing;

/// A read ready to leave through an output: crossing + device timestamp.
#[derive(Debug, Clone)]
pub struct EmittedRead {
    pub crossing: Crossing,
    /// Device clock time (scenario start + offset + device drift).
    pub timestamp: DateTime<Utc>,
}

/// Faults injected into an output (RF-EMU-09).
#[derive(Debug, Clone, PartialEq)]
pub enum Fault {
    /// Abruptly close every connection and refuse new ones for a while
    /// (power cut, cable pulled, Wi-Fi loss).
    Disconnect { for_ms: u64 },
    /// Send one corrupt record.
    Malformed,
}

#[derive(Debug, Clone)]
pub enum OutputEvent {
    Read(EmittedRead),
    Fault(Fault),
}

/// Device settings shared by the protocol encoders.
#[derive(Debug, Clone)]
pub struct DeviceProfile {
    pub zone: Tz,
    /// Local date of the scenario start, for decoders without GPS.
    pub power_on_date: chrono::NaiveDate,
    /// RACE RESULT decoder synced by GPS (calendar dates) or not (`0000-00-0N`).
    pub gps: bool,
    pub box_name: String,
    pub hostname: String,
    pub impinj_epc_hex: bool,
    pub impinj_last_seen: bool,
}

fn stable_hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// RACE RESULT passing record for a read.
pub fn to_race_result(read: &EmittedRead, passing_no: u64, device: &DeviceProfile) -> Passing {
    let local = read.timestamp.with_timezone(&device.zone);
    let date = if device.gps {
        DecoderDate::Calendar(local.date_naive())
    } else {
        DecoderDate::DaysSinceStart((local.date_naive() - device.power_on_date).num_days().max(0) as u32)
    };
    let c = &read.crossing;
    let digits_only = !c.chip.is_empty() && c.chip.bytes().all(|b| b.is_ascii_digit());
    let h = stable_hash(&format!("{}{}", c.chip, c.t_ms));
    let box_id = device.box_name.trim_start_matches("D-").to_string();
    Passing {
        passing_no,
        code: c.chip.clone(),
        date,
        time: local.time(),
        // Disposable (bib-programmed) tags carry an event id; reusable ones 0.
        event_id: Some(if digits_only { "1".into() } else { "0".into() }),
        hits: Some(2 + (h % 12) as u32),
        max_rssi: Some(c.rssi_dbm),
        internal_data: Some(format!("{:06x}", h & 0xFF_FFFF)),
        is_active: Some(false),
        channel: None,
        loop_id: None,
        loop_only: None,
        wakeup_counter: None,
        battery: None,
        temperature: None,
        internal_active_data: None,
        box_name: Some(device.box_name.clone()),
        file_number: Some(1),
        max_rssi_antenna: Some(c.antenna.to_string()),
        box_id: Some(box_id),
    }
}

/// EPC hex for a chip: hex chips as-is, anything else (bib numbers,
/// transponder codes) encoded as ASCII bytes right-aligned in 96 bits.
pub fn chip_epc_hex(chip: &str) -> String {
    let is_hex = !chip.is_empty() && chip.len().is_multiple_of(2) && chip.bytes().all(|b| b.is_ascii_hexdigit());
    if is_hex && chip.len() >= 16 {
        return chip.to_ascii_uppercase();
    }
    let hex: String = chip.bytes().map(|b| format!("{b:02X}")).collect();
    format!("{hex:0>24}")
}

/// Impinj IoT Device Interface `tagInventory` event for a read.
pub fn to_impinj(read: &EmittedRead, device: &DeviceProfile) -> ReaderEvent {
    let c = &read.crossing;
    let epc_hex = chip_epc_hex(&c.chip);
    let h = stable_hash(&format!("{}{}", c.chip, c.t_ms));
    // ETSI EN 302 208 channels (865.7–867.5 MHz, 600 kHz spacing).
    let frequency = 865_700 + 600 * (h % 4) as u32;
    // Event processed/queued a few ms after the tag was seen.
    let queued = read.timestamp + chrono::Duration::microseconds(1_500 + (h % 4_000) as i64);
    ReaderEvent {
        timestamp: queued,
        hostname: Some(device.hostname.clone()),
        event_type: "tagInventory".into(),
        tag_inventory_event: Some(TagInventoryEvent {
            epc: epc_base64_from_hex(&epc_hex),
            epc_hex: device.impinj_epc_hex.then(|| epc_hex.clone()),
            tid: None,
            tid_hex: None,
            pc: None,
            antenna_port: Some(c.antenna),
            antenna_name: None,
            peak_rssi_cdbm: Some((c.rssi_dbm * 100.0).round() as i32),
            frequency: Some(frequency),
            transmit_power_cdbm: Some(3000),
            last_seen_time: device.impinj_last_seen.then_some(read.timestamp),
            phase_angle: None,
        }),
        other: Default::default(),
    }
}

/// MYLAPS T&S V2 passing record (local wall clock of the T&S computer).
pub fn to_mylaps(read: &EmittedRead, device: &DeviceProfile) -> ml::V2Passing {
    let c = &read.crossing;
    let local = read.timestamp.with_timezone(&device.zone).naive_local();
    let h = stable_hash(&format!("{}{}", c.chip, c.t_ms));
    ml::V2Passing {
        chip: c.chip.clone(),
        chip_type: Some("ChipX".into()),
        time: local.time(),
        date: Some(local.date()),
        lap: None,
        device: Some(1),
        reader: Some(1),
        antenna: Some(c.antenna.to_string()),
        group: None,
        bib: Some(c.bib.clone()).filter(|b| !b.is_empty()),
        bib_text: None,
        hits: Some(2 + (h % 12) as u32),
        amplitude_dbm: Some(c.rssi_dbm.round()),
    }
}

/// V1 "ReadLite" form of a passing (for T&S servers that did not ask for V2).
pub fn to_read_lite(p: &ml::V2Passing, sequence: u32) -> ml::ReadLite {
    ml::ReadLite {
        chip: p.chip.chars().take(7).collect(),
        time: p.time,
        device: p.device.map(|d| d as u16),
        reader: p.reader.map(|r| r as u16),
        antenna_or_hits: p.antenna.as_deref().and_then(|a| a.parse().ok()).unwrap_or(1),
        lap: p.lap,
        sequence: Some(sequence),
        date: p.date.unwrap_or_default(),
    }
}

/// Ipico tag id: 12 lower-case hex digits. Hex chips keep their last 12
/// digits; anything else goes through [`chip_epc_hex`].
pub fn ipico_tag_id(chip: &str) -> String {
    let hex = if chip.bytes().all(|b| b.is_ascii_hexdigit()) && !chip.is_empty() {
        chip.to_string()
    } else {
        chip_epc_hex(chip)
    };
    let hex = hex.to_ascii_lowercase();
    format!("{:0>12}", &hex[hex.len().saturating_sub(12)..])
}

/// Ipico raw tag line (reader local wall clock, hundredths).
pub fn to_ipico(read: &EmittedRead, device: &DeviceProfile) -> ipico::TagRead {
    let c = &read.crossing;
    let h = stable_hash(&format!("{}{}", c.chip, c.t_ms));
    ipico::TagRead {
        reader_id: c.antenna.min(255) as u8,
        tag_id: ipico_tag_id(&c.chip),
        i_counter: (h & 0xff) as u8,
        q_counter: ((h >> 8) & 0xff) as u8,
        timestamp: read.timestamp.with_timezone(&device.zone).naive_local(),
        tto: None,
        seen: None,
    }
}

/// timingsense TsV1 read (local time, best seen).
pub fn to_timingsense(read: &EmittedRead, device: &DeviceProfile) -> timingsense::TsRead {
    let c = &read.crossing;
    timingsense::TsRead {
        chip: c.chip.clone(),
        moment: timingsense::Moment::Local(read.timestamp.with_timezone(&device.zone).naive_local()),
        timing_point: Some(c.timing_point.clone()),
        read_type: timingsense::ReadType::BestSeen,
        antenna: Some(c.antenna.to_string()),
        source: Some(device.hostname.clone()),
        rssi: None,
    }
}

/// Ubidium passing `id` (UTC on the wire).
pub fn to_ubidium(read: &EmittedRead, id: u64, device_id: &str, device: &DeviceProfile) -> ubi::Passing {
    use chrono::Offset;
    let c = &read.crossing;
    let h = stable_hash(&format!("{}{}", c.chip, c.t_ms));
    let offset = read.timestamp.with_timezone(&device.zone).offset().fix().local_minus_utc();
    ubi::Passing {
        id,
        no: Some(ubi::passing::No { file: 1, no: id as u32 }),
        src: Some(ubi::passing::Src {
            device_id: device_id.to_string(),
            device_name: device.box_name.clone(),
            input: c.antenna.to_string(),
            no: id as u32,
        }),
        transponder: Some(ubi::Transponder {
            id: c.chip.clone(),
            data: Some(ubi::transponder::Data::Passive(ubi::transponder::PassiveData { order_id: 0 })),
        }),
        time: Some(ubi::Time::from_utc(read.timestamp, offset)),
        received: Some(ubi::Time::from_utc(read.timestamp + chrono::Duration::milliseconds(3), offset)),
        hits: 2 + (h % 12) as u32,
        rssi: c.rssi_dbm.round() as i32,
        location: None,
        data: Some(ubi::passing::Data::Passive(ubi::passing::PassiveData {})),
    }
}

/// A deliberately corrupt record for each protocol (truncated / garbage).
pub fn malformed_race_result() -> String {
    "#P;12;;2026-13-45;99:99;;x".into()
}

pub fn malformed_json() -> String {
    r#"{"timestamp":"2026-12-05T10:00:00Z","eventType":"tagInventory","tagInventoryEvent":{"epc":"#.into()
}

/// Simulated link latency: every message leaves `latency` after it was
/// produced, without capping throughput (messages in flight overlap, as on
/// a slow link) — sleeping before each write would serialise them.
pub(crate) struct Delayed {
    latency: std::time::Duration,
    queue: std::collections::VecDeque<(tokio::time::Instant, String)>,
}

impl Delayed {
    /// Most messages in flight before a session is dropped as hopeless.
    pub(crate) const MAX: usize = 65_536;

    pub(crate) fn new(latency: std::time::Duration) -> Self {
        Self { latency, queue: Default::default() }
    }

    /// The text to write now (no latency), or `None` once queued.
    pub(crate) fn push(&mut self, text: String) -> Option<String> {
        if self.latency.is_zero() {
            return Some(text);
        }
        self.queue.push_back((tokio::time::Instant::now() + self.latency, text));
        None
    }

    pub(crate) fn len(&self) -> usize {
        self.queue.len()
    }

    /// Next message whose time has come; pending while there is none.
    /// Cancel-safe: nothing is taken until its deadline passed.
    pub(crate) async fn due(&mut self) -> String {
        match self.queue.front() {
            Some((at, _)) => {
                tokio::time::sleep_until(*at).await;
                self.queue.pop_front().map(|(_, t)| t).unwrap_or_default()
            }
            None => std::future::pending().await,
        }
    }
}

/// `accept` that backs off on errors (out of file descriptors…) instead of
/// spinning on them.
pub(crate) async fn accept(
    listener: &tokio::net::TcpListener,
) -> std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)> {
    let result = listener.accept().await;
    if let Err(e) = &result {
        tracing::warn!(error = %e, "accept failed");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    result
}
