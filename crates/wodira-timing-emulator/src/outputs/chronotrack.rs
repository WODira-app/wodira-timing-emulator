//! ChronoTrack client emulation (Socket Protocol 1, CTP01).
//!
//! Plays the ChronoTrack software, which is the TCP **client**: connects to
//! the third-party server (default port 61611), greets with
//! `<program>~<version>~CTP01`, reads the server's header and request lines
//! and obeys them (push or pull, time format, gun times, new locations).
//!
//! Every observation is stored per location with its own sequence number
//! (starting at 1), as the real software keeps them, so a server that
//! reconnects can resume with `start~<location>~<sequence>` (push) or
//! `getdata~<max>~<location>~<sequence>` (pull). The emulator treats the
//! sequence as inclusive (the spec does not say). Observations made while
//! disconnected are kept and served after reconnecting.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, Utc};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc;
use tokio::time::Instant;
use wodira_timing_protocols::chronotrack::{
    self as ct, Authentication, ClientGreeting, CtTime, GUNTIME_TAG, NEWLOCATION_TAG, ServerCommand, ServerHeader,
    Settings, StreamMode, TAG_EVENT_FORMAT, TagObservation,
};

use super::{DeviceProfile, Fault, OutputEvent};

/// Program name and version of the greeting.
pub const PROGRAM: &str = "ChronoTrackEmulator";
pub const VERSION: &str = "1.0";

#[derive(Debug, Clone)]
pub struct ChronotrackConfig {
    /// Server to connect to (`host:port`).
    pub connect: String,
    /// Location for every read; `None` = the crossing's timing point.
    pub location: Option<String>,
    pub device: DeviceProfile,
    /// Gun times reported (when the server asks `guntimes=true`) at
    /// `gun_location`, before any read.
    pub gun_times: Vec<DateTime<Utc>>,
    pub gun_location: String,
}

/// An observation as stored; the time is rendered per connection.
#[derive(Debug, Clone)]
struct Stored {
    sequence: u64,
    tag: String,
    local: NaiveDateTime,
    utc: DateTime<Utc>,
    reader_id: String,
    lap: u32,
}

impl Stored {
    fn line(&self, location: &str, settings: &Settings) -> String {
        TagObservation {
            format: TAG_EVENT_FORMAT.into(),
            sequence: self.sequence,
            location: location.into(),
            tag: self.tag.clone(),
            time: CtTime::from_instant(self.local, self.utc, settings.time_format),
            gator: 0,
            reader_id: self.reader_id.clone(),
            lap: self.lap,
        }
        .to_line_as(settings.time_format)
    }

    fn visible(&self, settings: &Settings) -> bool {
        self.tag != GUNTIME_TAG || settings.guntimes
    }
}

#[derive(Default)]
struct Store {
    locations: BTreeMap<String, Vec<Stored>>,
    /// Laps per (location, tag).
    laps: BTreeMap<(String, String), u32>,
}

impl Store {
    fn push(
        &mut self,
        location: &str,
        tag: String,
        local: NaiveDateTime,
        utc: DateTime<Utc>,
        reader_id: String,
    ) -> bool {
        let new_location = !self.locations.contains_key(location);
        let lap = if tag == GUNTIME_TAG {
            0
        } else {
            let lap = self.laps.entry((location.to_string(), tag.clone())).or_insert(0);
            *lap += 1;
            *lap
        };
        let list = self.locations.entry(location.to_string()).or_default();
        list.push(Stored { sequence: list.len() as u64 + 1, tag, local, utc, reader_id, lap });
        new_location
    }

    fn from(&self, location: &str, sequence: u64) -> impl Iterator<Item = &Stored> {
        self.locations.get(location).into_iter().flatten().filter(move |o| o.sequence >= sequence)
    }
}

enum Phase {
    Header,
    Requests(usize),
    Ready,
}

struct Link {
    generation: u64,
    writer: OwnedWriteHalf,
    phase: Phase,
    settings: Settings,
    /// Push mode: started locations.
    started: BTreeSet<String>,
    /// Pull mode: next sequence per location.
    pull_next: BTreeMap<String, u64>,
}

impl Link {
    async fn send(&mut self, text: &str) {
        if self.writer.write_all(text.as_bytes()).await.is_err() {
            tracing::debug!("ChronoTrack write failed");
        }
    }
}

enum Inbound {
    Line(u64, String),
    Closed(u64),
}

const RECONNECT: Duration = Duration::from_millis(500);

pub async fn run(config: ChronotrackConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let mut store = Store::default();
    for gun in &config.gun_times {
        let local = gun.with_timezone(&config.device.zone).naive_local();
        store.push(&config.gun_location, GUNTIME_TAG.into(), local, *gun, controller_id(&config.device));
    }
    let mut link: Option<Link> = None;
    let mut generation = 0u64;
    let mut down_until: Option<Instant> = None;
    let (inbound_tx, mut inbound) = mpsc::channel::<Inbound>(1024);
    let mut reconnect = tokio::time::interval(RECONNECT);

    loop {
        tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { return Ok(()) };
                match event {
                    OutputEvent::Read(read) => {
                        let c = &read.crossing;
                        let location = config.location.clone().unwrap_or_else(|| c.timing_point.clone());
                        let local = read.timestamp.with_timezone(&config.device.zone).naive_local();
                        let reader_id = format!("{:06X}", (super::stable_hash(&config.device.box_name) as u32 & 0xFF_FFF0) | c.antenna.min(15));
                        let new_location = store.push(&location, c.chip.clone(), local, read.timestamp, reader_id);
                        if let Some(l) = link.as_mut().filter(|l| matches!(l.phase, Phase::Ready)) {
                            if new_location && l.settings.newlocations && l.settings.stream_mode == StreamMode::Push {
                                let notice = Stored { sequence: 0, tag: NEWLOCATION_TAG.into(), local, utc: read.timestamp, reader_id: controller_id(&config.device), lap: 0 };
                                let line = notice.line(&location, &l.settings);
                                l.send(&line).await;
                            }
                            if l.settings.stream_mode == StreamMode::Push && l.started.contains(&location) {
                                let stored = store.locations[&location].last().cloned();
                                if let Some(o) = stored {
                                    let line = o.line(&location, &l.settings);
                                    l.send(&line).await;
                                }
                            }
                        }
                    }
                    OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                        link = None;
                        down_until = Some(Instant::now() + Duration::from_millis(for_ms));
                    }
                    OutputEvent::Fault(Fault::Malformed) => {
                        if let Some(l) = link.as_mut() {
                            l.send("CT01_33~x~broken~~99:99~\r\n").await;
                        }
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
                    Inbound::Line(g, line) => {
                        let Some(l) = link.as_mut().filter(|l| l.generation == g) else { continue };
                        handle_line(l, &line, &store).await;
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
                let (reader, mut writer) = stream.into_split();
                if writer.write_all(ClientGreeting::new(PROGRAM, VERSION).to_line().as_bytes()).await.is_err() {
                    continue;
                }
                tracing::info!(server = %config.connect, "ChronoTrack client connected");
                let tx = inbound_tx.clone();
                let g = generation;
                tokio::spawn(async move {
                    let mut lines = BufReader::new(reader).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if tx.send(Inbound::Line(g, line)).await.is_err() {
                            return;
                        }
                    }
                    let _ = tx.send(Inbound::Closed(g)).await;
                });
                link = Some(Link {
                    generation,
                    writer,
                    phase: Phase::Header,
                    settings: Settings::default(),
                    started: BTreeSet::new(),
                    pull_next: BTreeMap::new(),
                });
            }
        }
    }
}

/// Reader id field of gun times and new locations: the controller id.
fn controller_id(device: &DeviceProfile) -> String {
    format!("{:06X}", super::stable_hash(&device.hostname) as u32 & 0xFF_FFFF)
}

async fn handle_line(l: &mut Link, line: &str, store: &Store) {
    let line = line.trim_end_matches('\r');
    match l.phase {
        Phase::Header => match ServerHeader::parse(line) {
            Ok(h) if h.request_count == 0 => l.phase = Phase::Ready,
            Ok(h) => l.phase = Phase::Requests(h.request_count),
            Err(_) => l.send(&ct::err("", "expected server header")).await,
        },
        Phase::Requests(left) => {
            if let Err(e) = l.settings.apply_request(line) {
                tracing::warn!(%line, error = %e, "ChronoTrack: bad request line");
            }
            if left <= 1 {
                l.phase = Phase::Ready;
                if l.settings.authentication != Authentication::None {
                    // The emulator has no credentials to offer: it sends an
                    // empty plaintext authorisation and lets the server decide.
                    l.send(&ct::authorize("emulator", "")).await;
                }
            } else {
                l.phase = Phase::Requests(left - 1);
            }
        }
        Phase::Ready => {
            if line.starts_with("ack~") || line.starts_with("err~") || line.is_empty() {
                return;
            }
            command(l, ServerCommand::parse(line), store).await;
        }
    }
}

async fn command(l: &mut Link, cmd: ServerCommand, store: &Store) {
    let name = cmd.name().to_string();
    match cmd {
        ServerCommand::Ping => l.send(&ct::ack("ping", &[])).await,
        ServerCommand::GetEventInfo => {
            l.send(&ct::ack("geteventinfo", &["Emulated race".into(), "1".into(), "Timing emulator".into()])).await
        }
        ServerCommand::GetLocations => {
            let names: Vec<String> = store.locations.keys().cloned().collect();
            l.send(&ct::ack("getlocations", &names)).await
        }
        ServerCommand::GetConnectionId => {
            let id = l.generation.to_string();
            l.send(&ct::ack("getconnectionid", &[id])).await
        }
        ServerCommand::Start { location, sequence } => {
            let locations: Vec<String> = match location {
                Some(loc) => vec![loc],
                None => store.locations.keys().cloned().collect(),
            };
            for loc in locations {
                l.started.insert(loc.clone());
                if l.settings.pushmode_ack {
                    l.send(&ct::ack("start", std::slice::from_ref(&loc))).await;
                }
                let lines: Vec<String> = store
                    .from(&loc, sequence.unwrap_or(1))
                    .filter(|o| o.visible(&l.settings))
                    .map(|o| o.line(&loc, &l.settings))
                    .collect();
                for line in lines {
                    l.send(&line).await;
                }
            }
        }
        ServerCommand::Stop { location } => {
            match location {
                Some(loc) => {
                    if !l.started.remove(&loc) && l.settings.pushmode_ack {
                        l.send(&ct::err("stop", "location not started")).await;
                        return;
                    }
                }
                None => l.started.clear(),
            }
            if l.settings.pushmode_ack {
                l.send(&ct::ack("stop", &[])).await;
            }
        }
        ServerCommand::GetData { max_items, location, sequence } => {
            let locations: Vec<String> = match &location {
                Some(loc) => vec![loc.clone()],
                None => store.locations.keys().cloned().collect(),
            };
            let mut lines = Vec::new();
            for loc in locations {
                let from = sequence.filter(|_| location.is_some()).or(l.pull_next.get(&loc).copied()).unwrap_or(1);
                for o in store.from(&loc, from) {
                    if lines.len() >= max_items as usize {
                        break;
                    }
                    l.pull_next.insert(loc.clone(), o.sequence + 1);
                    if o.visible(&l.settings) {
                        lines.push(o.line(&loc, &l.settings));
                    }
                }
            }
            let mut out = ct::ack("getdata", &[lines.len().to_string()]);
            out.extend(lines.iter().map(String::as_str));
            l.send(&out).await;
        }
        ServerCommand::Other { .. } => l.send(&ct::err(&name, "unknown command")).await,
    }
}
