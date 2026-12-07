//! Generic UHF reader speaking EPCglobal **LLRP** 1.0.1 (Impinj Speedway,
//! Zebra FX, ThingMagic… in LLRP mode).
//!
//! * The reader is the TCP server (5084). On accept it sends a
//!   `READER_EVENT_NOTIFICATION` with `ConnectionAttemptEvent` = success. A
//!   second client while one is connected gets status 2 (client-initiated
//!   connection already exists) and is closed, like a real reader.
//! * It answers `GET_READER_CAPABILITIES` (status only, no capability
//!   parameters), `SET_READER_CONFIG` (keepalive spec, factory reset),
//!   `ADD/DELETE/ENABLE/DISABLE/START/STOP_ROSPEC` and `CLOSE_CONNECTION`
//!   with an `LLRPStatus`; unknown messages get an `ERROR_MESSAGE`.
//! * ROSpecs live in the reader, not in the connection: they survive a
//!   reconnect, as on Impinj readers.
//! * While a ROSpec is active, every read on one of its antennas leaves as an
//!   `RO_ACCESS_REPORT` with one `TagReportData`, carrying the fields its
//!   `TagReportContentSelector` asks for. EPC as in the other UHF outputs
//!   ([`chip_epc_hex`]).
//! * Live only: reads made while nobody is connected or no ROSpec is active
//!   are not buffered (real readers can buffer reports; not emulated).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::Instant;
use wodira_timing_protocols::llrp::{
    self, Frame, Framer, LlrpStatus, Message, ReaderEventNotificationData, RoSpec, TagReportContentSelector,
    TagReportData, connection_attempt, status,
};

use super::{DeviceProfile, EmittedRead, Fault, OutputEvent, chip_epc_hex, stable_hash};

#[derive(Debug, Clone)]
pub struct LlrpConfig {
    pub listen: String,
    pub device: DeviceProfile,
}

/// ROSpecs with their current state (`llrp::ROSPEC_*`).
type RoSpecs = BTreeMap<u32, (RoSpec, u8)>;

#[derive(Debug, Clone)]
enum Live {
    Read(EmittedRead),
    Malformed,
}

struct Reader {
    rospecs: Mutex<RoSpecs>,
    busy: AtomicBool,
}

/// `TagReportData` for a read, with the fields `content` enables.
pub fn to_tag_report(read: &EmittedRead, rospec_id: u32, content: &TagReportContentSelector) -> TagReportData {
    let c = &read.crossing;
    let epc_hex = chip_epc_hex(&c.chip);
    let epc: Vec<u8> =
        (0..epc_hex.len() / 2).filter_map(|i| u8::from_str_radix(&epc_hex[2 * i..2 * i + 2], 16).ok()).collect();
    let h = stable_hash(&format!("{}{}", c.chip, c.t_ms));
    let first = llrp::micros_from_utc(read.timestamp);
    let antenna = u16::try_from(c.antenna).unwrap_or(u16::MAX);
    TagReportData {
        epc_bits: (epc.len() * 8) as u16,
        epc,
        rospec_id: content.rospec_id.then_some(rospec_id),
        spec_index: content.spec_index.then_some(1),
        inventory_parameter_spec_id: content.inventory_parameter_spec_id.then_some(1),
        antenna_id: content.antenna_id.then_some(antenna),
        peak_rssi: content.peak_rssi.then_some(c.rssi_dbm.round().clamp(-128.0, 127.0) as i8),
        channel_index: content.channel_index.then_some(1 + (h % 4) as u16),
        first_seen_utc_us: content.first_seen_timestamp.then_some(first),
        last_seen_utc_us: content.last_seen_timestamp.then_some(first + 2_000 + h % 40_000),
        tag_seen_count: content.tag_seen_count.then_some(2 + (h % 12) as u16),
        ..TagReportData::default()
    }
}

/// A framing-valid `RO_ACCESS_REPORT` whose `EPCData` claims 96 bits but
/// carries two bytes.
pub fn malformed_report(message_id: u32) -> Vec<u8> {
    Frame {
        version: llrp::VERSION_1_0_1,
        message_type: llrp::msg::RO_ACCESS_REPORT,
        message_id,
        body: vec![0x00, 0xF0, 0x00, 0x0C, 0x00, 0xF1, 0x00, 0x08, 0x00, 0x60, 0xE2, 0x80],
    }
    .encode()
}

pub async fn run(config: LlrpConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let listener = TcpListener::bind(&config.listen).await?;
    tracing::info!(addr = %listener.local_addr()?, "LLRP reader listening");
    let reader = Arc::new(Reader { rospecs: Mutex::new(RoSpecs::new()), busy: AtomicBool::new(false) });
    let (live, _) = broadcast::channel::<Live>(65_536);
    // Bumped on every disconnect fault; open sessions end.
    let (cut, _) = watch::channel(0u64);
    let (down_tx, down) = watch::channel::<Option<Instant>>(None);

    let accept_live = live.clone();
    let accept_cut = cut.clone();
    let accept_reader = reader.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, peer)) = super::accept(&listener).await else { continue };
            if down.borrow().is_some_and(|t| Instant::now() < t) {
                drop(stream);
                continue;
            }
            let _ = stream.set_nodelay(true);
            if accept_reader.busy.swap(true, Ordering::SeqCst) {
                tracing::info!(%peer, "LLRP client rejected: another client is connected");
                let event = ReaderEventNotificationData::connection_attempt(
                    connection_attempt::FAILED_CLIENT_INITIATED_CONNECTION_EXISTS,
                    now_us(),
                );
                let _ = stream.write_all(&Message::ReaderEventNotification(event).encode(0)).await;
                let _ = stream.shutdown().await;
                continue;
            }
            tracing::info!(%peer, "LLRP client connected");
            let live = accept_live.subscribe();
            let mut cut = accept_cut.subscribe();
            cut.mark_unchanged();
            let reader = accept_reader.clone();
            tokio::spawn(async move {
                if let Err(e) = session(stream, &reader, live, cut).await {
                    tracing::info!(%peer, error = %e, "LLRP session ended");
                }
                reader.busy.store(false, Ordering::SeqCst);
            });
        }
    });

    while let Some(event) = rx.recv().await {
        match event {
            OutputEvent::Read(read) => {
                let _ = live.send(Live::Read(read));
            }
            OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                let _ = down_tx.send(Some(Instant::now() + Duration::from_millis(for_ms)));
                cut.send_modify(|g| *g += 1);
            }
            OutputEvent::Fault(Fault::Malformed) => {
                let _ = live.send(Live::Malformed);
            }
        }
    }
    Ok(())
}

fn now_us() -> u64 {
    llrp::micros_from_utc(chrono::Utc::now())
}

/// What the session does after handling a client message.
enum Next {
    Continue,
    Close,
}

struct Session<'a> {
    reader: &'a Reader,
    keepalive: Option<Duration>,
}

impl Session<'_> {
    fn status(code: u16, text: &str) -> LlrpStatus {
        if code == status::M_SUCCESS { LlrpStatus::success() } else { LlrpStatus::new(code, text) }
    }

    /// Applies `f` to the ROSpec `id` (or all, when `id` is 0 and `all_ok`).
    fn with_rospecs(&self, id: u32, all_ok: bool, mut f: impl FnMut(&mut (RoSpec, u8))) -> LlrpStatus {
        let mut rospecs = self.reader.rospecs.lock().unwrap();
        if id == 0 && all_ok {
            rospecs.values_mut().for_each(&mut f);
            return LlrpStatus::success();
        }
        match rospecs.get_mut(&id) {
            Some(entry) => {
                f(entry);
                LlrpStatus::success()
            }
            None => Self::status(status::M_FIELD_ERROR, &format!("ROSpec {id} does not exist")),
        }
    }

    fn handle(&mut self, message: Message) -> (Option<Message>, Next) {
        let reply = match message {
            Message::GetReaderCapabilities { .. } => {
                Message::GetReaderCapabilitiesResponse { status: LlrpStatus::success() }
            }
            Message::SetReaderConfig(config) => {
                if config.reset_to_factory_default {
                    self.reader.rospecs.lock().unwrap().clear();
                    self.keepalive = None;
                }
                if let Some(k) = config.keepalive {
                    self.keepalive = (k.trigger == llrp::KEEPALIVE_PERIODIC && k.period_ms > 0)
                        .then(|| Duration::from_millis(u64::from(k.period_ms)));
                }
                Message::SetReaderConfigResponse { status: LlrpStatus::success() }
            }
            Message::AddRospec(spec) => {
                let mut rospecs = self.reader.rospecs.lock().unwrap();
                let status = if spec.rospec_id == 0 {
                    Self::status(status::M_FIELD_ERROR, "ROSpecID 0 is reserved")
                } else if spec.current_state != llrp::ROSPEC_DISABLED {
                    Self::status(status::M_FIELD_ERROR, "a new ROSpec must be Disabled")
                } else {
                    match rospecs.entry(spec.rospec_id) {
                        std::collections::btree_map::Entry::Occupied(_) => {
                            Self::status(status::M_FIELD_ERROR, &format!("ROSpec {} already exists", spec.rospec_id))
                        }
                        std::collections::btree_map::Entry::Vacant(slot) => {
                            slot.insert((spec, llrp::ROSPEC_DISABLED));
                            LlrpStatus::success()
                        }
                    }
                };
                Message::AddRospecResponse { status }
            }
            Message::DeleteRospec { rospec_id } => {
                let mut rospecs = self.reader.rospecs.lock().unwrap();
                let status = if rospec_id == 0 {
                    rospecs.clear();
                    LlrpStatus::success()
                } else if rospecs.remove(&rospec_id).is_some() {
                    LlrpStatus::success()
                } else {
                    Self::status(status::M_FIELD_ERROR, &format!("ROSpec {rospec_id} does not exist"))
                };
                Message::DeleteRospecResponse { status }
            }
            Message::EnableRospec { rospec_id } => Message::EnableRospecResponse {
                status: self.with_rospecs(rospec_id, true, |(spec, state)| {
                    if *state == llrp::ROSPEC_DISABLED {
                        *state = if spec.start_trigger == llrp::START_TRIGGER_IMMEDIATE {
                            llrp::ROSPEC_ACTIVE
                        } else {
                            llrp::ROSPEC_INACTIVE
                        };
                    }
                }),
            },
            Message::DisableRospec { rospec_id } => Message::DisableRospecResponse {
                status: self.with_rospecs(rospec_id, true, |(_, state)| *state = llrp::ROSPEC_DISABLED),
            },
            // Lenient: starting an already active ROSpec succeeds.
            Message::StartRospec { rospec_id } => {
                let mut disabled = false;
                let mut status = self.with_rospecs(rospec_id, false, |(_, state)| {
                    disabled = *state == llrp::ROSPEC_DISABLED;
                    if !disabled {
                        *state = llrp::ROSPEC_ACTIVE;
                    }
                });
                if disabled {
                    status = Self::status(status::M_FIELD_ERROR, "ROSpec is disabled");
                }
                Message::StartRospecResponse { status }
            }
            Message::StopRospec { rospec_id } => Message::StopRospecResponse {
                status: self.with_rospecs(rospec_id, false, |(_, state)| {
                    if *state == llrp::ROSPEC_ACTIVE {
                        *state = llrp::ROSPEC_INACTIVE;
                    }
                }),
            },
            Message::CloseConnection => {
                return (Some(Message::CloseConnectionResponse { status: LlrpStatus::success() }), Next::Close);
            }
            Message::KeepaliveAck | Message::EnableEventsAndReports | Message::Keepalive => {
                return (None, Next::Continue);
            }
            // Reader-to-client messages make no sense here: ignore them.
            Message::GetReaderCapabilitiesResponse { .. }
            | Message::SetReaderConfigResponse { .. }
            | Message::CloseConnectionResponse { .. }
            | Message::AddRospecResponse { .. }
            | Message::DeleteRospecResponse { .. }
            | Message::StartRospecResponse { .. }
            | Message::StopRospecResponse { .. }
            | Message::EnableRospecResponse { .. }
            | Message::DisableRospecResponse { .. }
            | Message::RoAccessReport { .. }
            | Message::ReaderEventNotification(_)
            | Message::ErrorMessage { .. } => return (None, Next::Continue),
            Message::Other { message_type, .. } => Message::ErrorMessage {
                status: Self::status(
                    status::M_UNSUPPORTED_MESSAGE,
                    &format!("message type {message_type} not emulated"),
                ),
            },
        };
        (Some(reply), Next::Continue)
    }

    /// The report for a read, if an active ROSpec covers its antenna.
    fn report(&self, read: &EmittedRead) -> Option<Message> {
        let rospecs = self.reader.rospecs.lock().unwrap();
        let (spec, _) = rospecs.values().find(|(spec, state)| {
            *state == llrp::ROSPEC_ACTIVE
                && spec
                    .ai_specs
                    .iter()
                    .any(|ai| ai.includes_antenna(u16::try_from(read.crossing.antenna).unwrap_or(u16::MAX)))
        })?;
        let content = spec.report.map(|r| r.content).unwrap_or_else(TagReportContentSelector::timing);
        Some(Message::RoAccessReport { tags: vec![to_tag_report(read, spec.rospec_id, &content)] })
    }
}

async fn session(
    mut stream: TcpStream,
    reader: &Reader,
    mut live: broadcast::Receiver<Live>,
    mut cut: watch::Receiver<u64>,
) -> anyhow::Result<()> {
    let mut next_id = 1u32;
    let mut id = || {
        next_id = next_id.wrapping_add(1);
        next_id
    };
    let hello = ReaderEventNotificationData::connection_attempt(connection_attempt::SUCCESS, now_us());
    stream.write_all(&Message::ReaderEventNotification(hello).encode(id())).await?;

    let mut s = Session { reader, keepalive: None };
    let mut framer = Framer::default();
    let mut buf = vec![0u8; 8192];
    let far = || Instant::now() + Duration::from_secs(86_400);
    let mut keepalive_at = far();
    loop {
        tokio::select! {
            n = stream.read(&mut buf) => {
                let n = n?;
                if n == 0 {
                    return Ok(());
                }
                framer.push(&buf[..n]);
                while let Some(frame) = framer.next_frame()? {
                    let (reply, next) = match Message::decode(&frame) {
                        Ok(message) => s.handle(message),
                        Err(e) => (
                            Some(Message::ErrorMessage { status: LlrpStatus::new(status::M_PARAMETER_ERROR, e.to_string()) }),
                            Next::Continue,
                        ),
                    };
                    if let Some(reply) = reply {
                        let mut out = reply.to_frame(frame.message_id);
                        out.version = frame.version;
                        stream.write_all(&out.encode()).await?;
                    }
                    if matches!(next, Next::Close) {
                        let _ = stream.shutdown().await;
                        return Ok(());
                    }
                }
                keepalive_at = s.keepalive.map_or_else(far, |k| keepalive_at.min(Instant::now() + k));
            }
            event = live.recv() => match event {
                Ok(Live::Read(read)) => {
                    if let Some(report) = s.report(&read) {
                        stream.write_all(&report.encode(id())).await?;
                    }
                }
                Ok(Live::Malformed) => stream.write_all(&malformed_report(id())).await?,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
            _ = tokio::time::sleep_until(keepalive_at) => {
                stream.write_all(&Message::Keepalive.encode(id())).await?;
                keepalive_at = s.keepalive.map_or_else(far, |k| Instant::now() + k);
            }
            _ = cut.changed() => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::simulate::{Crossing, CrossingKind};

    fn device() -> DeviceProfile {
        DeviceProfile {
            zone: chrono_tz::Europe::Madrid,
            power_on_date: chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(),
            gps: true,
            box_name: "D-1".into(),
            hostname: "reader".into(),
            impinj_epc_hex: true,
            impinj_last_seen: true,
        }
    }

    fn read(chip: &str, antenna: u32) -> EmittedRead {
        EmittedRead {
            crossing: Crossing {
                t_ms: 1000,
                bib: "101".into(),
                chip: chip.into(),
                timing_point: "FINISH".into(),
                split_id: "FINISH".into(),
                antenna,
                rssi_dbm: -61.6,
                kind: CrossingKind::Passing,
            },
            timestamp: chrono::Utc.with_ymd_and_hms(2026, 12, 6, 9, 0, 1).unwrap(),
        }
    }

    struct Client {
        stream: TcpStream,
        framer: Framer,
        id: u32,
    }

    impl Client {
        async fn connect(addr: &str) -> Self {
            let stream = TcpStream::connect(addr).await.unwrap();
            Self { stream, framer: Framer::default(), id: 100 }
        }

        async fn recv(&mut self) -> Option<(u32, Message)> {
            loop {
                if let Some(frame) = self.framer.next_frame().unwrap() {
                    return Some((
                        frame.message_id,
                        Message::decode(&frame).unwrap_or(Message::Other { message_type: 0xFFFF, body: frame.body }),
                    ));
                }
                let mut buf = [0u8; 512];
                let n = tokio::time::timeout(Duration::from_secs(5), self.stream.read(&mut buf))
                    .await
                    .expect("reader silent")
                    .unwrap();
                if n == 0 {
                    return None;
                }
                self.framer.push(&buf[..n]);
            }
        }

        async fn call(&mut self, m: Message) -> Message {
            self.id += 1;
            self.stream.write_all(&m.encode(self.id)).await.unwrap();
            loop {
                let (id, reply) = self.recv().await.expect("closed");
                if id == self.id && llrp::response_type(m.message_type()) == Some(reply.message_type()) {
                    return reply;
                }
            }
        }
    }

    async fn reader() -> (String, mpsc::Sender<OutputEvent>) {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let addr = format!("127.0.0.1:{port}");
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(run(LlrpConfig { listen: addr.clone(), device: device() }, rx));
        tokio::time::sleep(Duration::from_millis(50)).await;
        (addr, tx)
    }

    fn connection_status(m: Message) -> Option<u16> {
        match m {
            Message::ReaderEventNotification(data) => data.connection_attempt,
            _ => None,
        }
    }

    #[tokio::test]
    async fn greets_configures_and_reports() {
        let (addr, tx) = reader().await;
        let mut c = Client::connect(&addr).await;
        let (_, hello) = c.recv().await.unwrap();
        assert_eq!(connection_status(hello), Some(connection_attempt::SUCCESS));

        assert!(c.call(Message::GetReaderCapabilities { requested_data: 0 }).await.status().unwrap().is_success());
        assert!(c.call(Message::DeleteRospec { rospec_id: 0 }).await.status().unwrap().is_success());
        assert!(c.call(Message::AddRospec(RoSpec::inventory(7, &[]))).await.status().unwrap().is_success());
        // Duplicate id and unknown id are refused.
        assert!(!c.call(Message::AddRospec(RoSpec::inventory(7, &[]))).await.status().unwrap().is_success());
        assert!(!c.call(Message::StartRospec { rospec_id: 8 }).await.status().unwrap().is_success());
        // Not reporting until the ROSpec runs.
        tx.send(OutputEvent::Read(read("E200001", 1))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(c.call(Message::EnableRospec { rospec_id: 7 }).await.status().unwrap().is_success());
        assert!(c.call(Message::StartRospec { rospec_id: 7 }).await.status().unwrap().is_success());

        tx.send(OutputEvent::Read(read("E2801160600002092D3A0001", 3))).await.unwrap();
        let (_, report) = c.recv().await.unwrap();
        let Message::RoAccessReport { tags } = report else { panic!("expected a report, got {report:?}") };
        let t = &tags[0];
        assert_eq!(t.epc_hex(), "E2801160600002092D3A0001");
        assert_eq!((t.antenna_id, t.peak_rssi, t.rospec_id), (Some(3), Some(-62), None));
        assert_eq!(t.first_seen(), Some(read("x", 1).timestamp));
        assert!(t.last_seen() > t.first_seen());

        // Unknown messages get an ERROR_MESSAGE with the same id.
        c.id += 1;
        let get_config =
            Frame { version: 1, message_type: llrp::msg::GET_READER_CONFIG, message_id: c.id, body: vec![] };
        c.stream.write_all(&get_config.encode()).await.unwrap();
        let (id, err) = c.recv().await.unwrap();
        assert_eq!((id, err.message_type()), (c.id, llrp::msg::ERROR_MESSAGE));

        assert!(c.call(Message::CloseConnection).await.status().unwrap().is_success());
        assert!(c.recv().await.is_none());
    }

    #[tokio::test]
    async fn one_client_at_a_time_and_rospecs_survive_reconnects() {
        let (addr, tx) = reader().await;
        let mut first = Client::connect(&addr).await;
        first.recv().await.unwrap();
        first.call(Message::AddRospec(RoSpec::inventory(1, &[2]))).await;
        first.call(Message::EnableRospec { rospec_id: 1 }).await;

        let mut second = Client::connect(&addr).await;
        let (_, hello) = second.recv().await.unwrap();
        assert_eq!(connection_status(hello), Some(connection_attempt::FAILED_CLIENT_INITIATED_CONNECTION_EXISTS));
        assert!(second.recv().await.is_none());

        drop(first);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut third = Client::connect(&addr).await;
        let (_, hello) = third.recv().await.unwrap();
        assert_eq!(connection_status(hello), Some(connection_attempt::SUCCESS));
        // The immediate ROSpec from the first session is still running (antenna 2 only).
        tx.send(OutputEvent::Read(read("E2000000000000000000AAAA", 1))).await.unwrap();
        tx.send(OutputEvent::Read(read("E2000000000000000000BBBB", 2))).await.unwrap();
        let (_, report) = third.recv().await.unwrap();
        let Message::RoAccessReport { tags } = report else { panic!() };
        assert_eq!(tags[0].epc_hex(), "E2000000000000000000BBBB");
    }

    #[tokio::test]
    async fn sends_keepalives_and_malformed_reports() {
        let (addr, tx) = reader().await;
        let mut c = Client::connect(&addr).await;
        c.recv().await.unwrap();
        let config = llrp::SetReaderConfig { keepalive: Some(llrp::KeepaliveSpec::periodic(50)), ..Default::default() };
        assert!(c.call(Message::SetReaderConfig(config)).await.status().unwrap().is_success());
        let (_, m) = c.recv().await.unwrap();
        assert_eq!(m, Message::Keepalive);

        tx.send(OutputEvent::Fault(Fault::Malformed)).await.unwrap();
        loop {
            let (_, m) = c.recv().await.unwrap();
            match m {
                Message::Keepalive => continue,
                Message::Other { message_type: 0xFFFF, .. } => break,
                other => panic!("expected the corrupt report, got {other:?}"),
            }
        }
        tx.send(OutputEvent::Fault(Fault::Disconnect { for_ms: 200 })).await.unwrap();
        while c.recv().await.is_some() {}
    }

    #[test]
    fn malformed_report_is_framed_but_undecodable() {
        let bytes = malformed_report(1);
        let frame = Frame::decode(&bytes).unwrap();
        assert!(Message::decode(&frame).is_err());
    }
}
