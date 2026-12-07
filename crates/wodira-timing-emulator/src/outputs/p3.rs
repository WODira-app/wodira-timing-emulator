//! AMB/MYLAPS P3 decoder emulation.
//!
//! The decoder is the TCP **server** (default port 5403) and accepts at most
//! [`p3::MAX_CONNECTIONS`] clients; further connections are closed at once.
//! Every connected client receives a PASSING record per read (incrementing
//! passing number, `DECODER_ID`, `UTC_TIME` and `RTC_TIME`) and a STATUS
//! record every `status_every` (noise, loop triggers, GPS, voltage,
//! temperature). Live only: passings made while nobody is connected are not
//! replayed (the emulator does not implement RESEND, whose request format we
//! could not confirm).
//!
//! `RTC_TIME` is written as the decoder's local wall clock (microseconds
//! since the epoch in the device zone) — an assumption, see
//! `wodira_timing_protocols::p3`.

use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::Instant;
use wodira_timing_protocols::p3;

use super::{DeviceProfile, EmittedRead, Fault, OutputEvent};

#[derive(Debug, Clone)]
pub struct P3Config {
    pub listen: String,
    pub decoder_id: u32,
    pub device: DeviceProfile,
    /// STATUS period (real decoders: about 5 s).
    pub status_every: Duration,
}

/// Transponder number of a chip: numeric chips as they are, anything else
/// hashed to a stable 7-digit number.
pub fn transponder(chip: &str) -> u64 {
    match chip.parse::<u64>() {
        Ok(n) if !chip.is_empty() && chip.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => 1_000_000 + super::stable_hash(chip) % 9_000_000,
    }
}

/// PASSING record for a read.
pub fn to_p3(read: &EmittedRead, passing_number: u64, decoder_id: u32, device: &DeviceProfile) -> p3::Passing {
    let c = &read.crossing;
    let h = super::stable_hash(&format!("{}{}", c.chip, c.t_ms));
    let local = read.timestamp.with_timezone(&device.zone).naive_local();
    p3::Passing {
        passing_number: Some(passing_number),
        transponder: Some(transponder(&c.chip)),
        rtc_time_us: Some(local.and_utc().timestamp_micros().max(0) as u64),
        utc_time_us: Some(read.timestamp.timestamp_micros().max(0) as u64),
        // Unitless decoder strength; derived from the simulated RSSI.
        strength: Some((c.rssi_dbm + 160.0).clamp(0.0, 255.0).round() as u64),
        hits: Some(5 + h % 40),
        flags: Some(0),
        decoder_id: Some(u64::from(decoder_id)),
        ..Default::default()
    }
}

pub async fn run(config: P3Config, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let listener = TcpListener::bind(&config.listen).await?;
    tracing::info!(addr = %listener.local_addr()?, "P3 decoder listening");
    let (frames, _) = broadcast::channel::<Vec<u8>>(65_536);
    let (cut, _) = watch::channel(0u64);
    let (down_tx, down) = watch::channel::<Option<Instant>>(None);
    let (clients_tx, clients) = watch::channel(0usize);

    let accept_frames = frames.clone();
    let accept_cut = cut.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, peer)) = super::accept(&listener).await else { continue };
            let busy = *clients.borrow() >= p3::MAX_CONNECTIONS;
            if busy || down.borrow().is_some_and(|t| Instant::now() < t) {
                let _ = stream.shutdown().await;
                drop(stream);
                continue;
            }
            let _ = stream.set_nodelay(true);
            tracing::info!(%peer, "P3 client connected");
            clients_tx.send_modify(|n| *n += 1);
            let mut frames = accept_frames.subscribe();
            let mut cut = accept_cut.subscribe();
            cut.mark_unchanged();
            let clients_tx = clients_tx.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        frame = frames.recv() => match frame {
                            Ok(frame) => {
                                if stream.write_all(&frame).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        },
                        _ = cut.changed() => break,
                    }
                }
                clients_tx.send_modify(|n| *n = n.saturating_sub(1));
            });
        }
    });

    let mut passing_number = 0u64;
    let mut loop_triggers = 0u64;
    let mut status = tokio::time::interval(config.status_every.max(Duration::from_millis(50)));
    let mut noise_seed = u64::from(config.decoder_id);
    loop {
        tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { return Ok(()) };
                match event {
                    OutputEvent::Read(read) => {
                        passing_number += 1;
                        loop_triggers += 1;
                        let p = to_p3(&read, passing_number, config.decoder_id, &config.device);
                        let _ = frames.send(p.to_record().encode());
                    }
                    OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                        let _ = down_tx.send(Some(Instant::now() + Duration::from_millis(for_ms)));
                        cut.send_modify(|g| *g += 1);
                    }
                    OutputEvent::Fault(Fault::Malformed) => {
                        // Truncated header followed by a TLV running past the end.
                        let _ = frames.send(vec![p3::SOR, 0x02, 0x30, 0x00, 0x01, 0x09, 0x20, 0x01, p3::EOR]);
                    }
                }
            }
            _ = status.tick() => {
                noise_seed = noise_seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let s = p3::Status {
                    noise: Some(8 + (noise_seed >> 59)),
                    gps: Some(1),
                    temperature: Some(24),
                    sat_in_use: Some(9),
                    loop_triggers: Some(loop_triggers),
                    input_voltage: Some(124),
                    decoder_id: Some(u64::from(config.decoder_id)),
                    unknown: Vec::new(),
                };
                loop_triggers = 0;
                let _ = frames.send(s.to_record().encode());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulate::{Crossing, CrossingKind};
    use chrono::{NaiveDate, TimeZone, Utc};

    #[test]
    fn numeric_chips_keep_their_number() {
        assert_eq!(transponder("4123001"), 4_123_001);
        let hashed = transponder("E2801160600002");
        assert!((1_000_000..10_000_000).contains(&hashed));
        assert_eq!(hashed, transponder("E2801160600002"));
    }

    #[test]
    fn passing_carries_utc_and_local_rtc() {
        let device = DeviceProfile {
            zone: chrono_tz::Europe::Madrid,
            power_on_date: NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
            gps: true,
            box_name: "D-1".into(),
            hostname: "p3".into(),
            impinj_epc_hex: false,
            impinj_last_seen: false,
        };
        let t = Utc.with_ymd_and_hms(2026, 12, 6, 9, 0, 0).unwrap();
        let read = EmittedRead {
            crossing: Crossing {
                t_ms: 0,
                bib: "1".into(),
                chip: "77".into(),
                timing_point: "FINISH".into(),
                split_id: "FINISH".into(),
                antenna: 1,
                rssi_dbm: -60.0,
                kind: CrossingKind::Passing,
            },
            timestamp: t,
        };
        let p = to_p3(&read, 5, 9, &device);
        assert_eq!(p.utc_time_us, Some(t.timestamp_micros() as u64));
        assert_eq!(p.rtc_time_us, Some((t.timestamp_micros() + 3_600_000_000) as u64));
        assert_eq!((p.passing_number, p.transponder, p.strength), (Some(5), Some(77), Some(100)));
    }
}
