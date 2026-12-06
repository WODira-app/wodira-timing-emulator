//! MYLAPS Timing & Scoring TCP/IP exporter emulation.
//!
//! Plays T&S: connects out to the host's server (default port 3097), says
//! `Pong`, switches to V2 when the server answers `AckPong@Version2.1`
//! (otherwise V1 `Store` records), and pushes `Passing` messages. Every
//! message stays queued and is resent periodically until the server sends
//! the matching `AckPassing`/`AckStore`, so passings survive server restarts
//! and network faults, as with the real exporter.

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc;
use tokio::time::Instant;
use wodira_timing_protocols::mylaps::{Framer, Message, V2Passing, VERSION_2, client, parse_message};

use super::{DeviceProfile, Fault, OutputEvent, to_mylaps, to_read_lite};

#[derive(Debug, Clone)]
pub struct MylapsConfig {
    /// Server to connect to (`host:port`).
    pub connect: String,
    /// T&S location name (the first field of every message).
    pub location: String,
    pub device: DeviceProfile,
    /// Resend period for unacknowledged messages (T&S: 20 s).
    pub resend: Duration,
    pub passings_per_message: usize,
}

enum Inbound {
    Message(u64, Message),
    Closed(u64),
}

struct Link {
    generation: u64,
    writer: OwnedWriteHalf,
    /// `Some(v2)` once the server answered the `Pong`.
    version: Option<bool>,
}

const RECONNECT: Duration = Duration::from_millis(500);

pub async fn run(config: MylapsConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let per_message = config.passings_per_message.max(1);
    let mut unacked: BTreeMap<u64, Vec<V2Passing>> = BTreeMap::new();
    let mut next_number = 1u64;
    let mut link: Option<Link> = None;
    let mut generation = 0u64;
    let mut down_until: Option<Instant> = None;
    let (inbound_tx, mut inbound) = mpsc::channel::<Inbound>(256);
    let mut resend = tokio::time::interval(config.resend);
    let mut reconnect = tokio::time::interval(RECONNECT);

    loop {
        tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { return Ok(()) };
                let mut batch = Vec::new();
                let mut next = Some(event);
                while let Some(event) = next.take() {
                    match event {
                        OutputEvent::Read(read) => batch.push(to_mylaps(&read, &config.device)),
                        OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                            link = None;
                            down_until = Some(Instant::now() + Duration::from_millis(for_ms));
                        }
                        OutputEvent::Fault(Fault::Malformed) => {
                            if let Some(l) = link.as_mut() {
                                let _ = l.writer.write_all(format!("{}@Passing@c=|t=99:99@0@$\r\n", config.location).as_bytes()).await;
                            }
                        }
                    }
                    if batch.len() < per_message * 32 {
                        next = rx.try_recv().ok();
                    }
                }
                for chunk in batch.chunks(per_message) {
                    let number = next_number;
                    next_number += 1;
                    unacked.insert(number, chunk.to_vec());
                    if let Some(l) = link.as_mut() {
                        send_message(l, &config.location, number, chunk).await;
                    }
                }
            }
            Some(message) = inbound.recv() => {
                match message {
                    Inbound::Closed(g) => {
                        if link.as_ref().is_some_and(|l| l.generation == g) {
                            link = None;
                        }
                    }
                    Inbound::Message(g, message) => {
                        let Some(l) = link.as_mut().filter(|l| l.generation == g) else { continue };
                        match message {
                            Message::Other { function, data, .. } if function == "AckPong" => {
                                l.version = Some(data.first().is_some_and(|v| v == VERSION_2));
                                for (number, records) in &unacked {
                                    send_message(l, &config.location, *number, records).await;
                                }
                            }
                            Message::Other { function, data, .. }
                                if function == "AckPassing" || function == "AckStore" =>
                            {
                                for number in data.iter().filter_map(|d| d.trim().parse::<u64>().ok()) {
                                    unacked.remove(&number);
                                }
                            }
                            Message::Ping { .. } => {
                                let _ = l.writer.write_all(client::ack_ping(&config.location).as_bytes()).await;
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ = resend.tick() => {
                if let Some(l) = link.as_mut().filter(|l| l.version.is_some()) {
                    for (number, records) in &unacked {
                        send_message(l, &config.location, *number, records).await;
                    }
                }
            }
            _ = reconnect.tick() => {
                if link.is_some() || down_until.is_some_and(|t| Instant::now() < t) {
                    continue;
                }
                let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(&config.connect)).await else {
                    continue;
                };
                let _ = stream.set_nodelay(true);
                generation += 1;
                let (mut reader, mut writer) = stream.into_split();
                if writer.write_all(client::pong(&config.location).as_bytes()).await.is_err() {
                    continue;
                }
                tracing::info!(server = %config.connect, "T&S exporter connected");
                let tx = inbound_tx.clone();
                let g = generation;
                tokio::spawn(async move {
                    let mut framer = Framer::new();
                    let mut buf = vec![0u8; 8192];
                    loop {
                        match reader.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                for raw in framer.push(&buf[..n]) {
                                    if let Ok(m) = parse_message(&raw)
                                        && tx.send(Inbound::Message(g, m)).await.is_err()
                                    {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    let _ = tx.send(Inbound::Closed(g)).await;
                });
                link = Some(Link { generation, writer, version: None });
            }
        }
    }
}

async fn send_message(link: &mut Link, location: &str, number: u64, records: &[V2Passing]) {
    let wire = match link.version {
        None => return,
        Some(true) => client::passing(location, records, number),
        Some(false) => {
            let lite: Vec<_> = records.iter().map(|p| to_read_lite(p, number as u32)).collect();
            client::store(location, &lite, number)
        }
    };
    if link.writer.write_all(wire.as_bytes()).await.is_err() {
        // The reader task reports the close; resends cover the gap.
        tracing::debug!("T&S write failed");
    }
}
