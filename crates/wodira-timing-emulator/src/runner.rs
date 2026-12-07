//! Plays a [`Simulation`] against the configured outputs on the virtual
//! clock, injecting scheduled and interactive faults.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use tokio::sync::mpsc;

use crate::clock::VirtualClock;
use crate::outputs::{self, DeviceProfile, EmittedRead, Fault, OutputEvent};
use crate::prng::Prng;
use crate::simulate::{Crossing, CrossingKind, Simulation};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    /// RACE RESULT decoder, server mode (`rr-tcp:FINISH=0.0.0.0:3601`).
    RrTcp,
    /// RACE RESULT decoder, client mode (`rr-tcp-client:FINISH=127.0.0.1:3700`).
    RrTcpClient,
    /// Impinj HTTP stream (`impinj-http:KM5=0.0.0.0:8080`).
    ImpinjHttp,
    /// Impinj MQTT (`impinj-mqtt:START=mqtt://127.0.0.1:1883/readers/start`).
    ImpinjMqtt,
    /// Appended CSV file (`file-csv:FINISH=/tmp/finish.csv`).
    FileCsv,
    /// Appended RACE RESULT passing file (`file-rr:FINISH=/tmp/finish.txt`).
    FileRr,
    /// Appended Impinj JSON lines (`file-jsonl:FINISH=/tmp/finish.jsonl`).
    FileJsonl,
    /// MYLAPS T&S exporter, connects to the host (`mylaps-client:FINISH=127.0.0.1:3097`).
    MylapsClient,
    /// Ipico reader raw stream (`ipico:FINISH=0.0.0.0:10000`).
    Ipico,
    /// timingsense TSConnector TsV1 socket export (`timingsense:FINISH=0.0.0.0:2020`).
    Timingsense,
    /// RACE RESULT Ubidium gRPC passing stream, h2c (`ubidium:FINISH=0.0.0.0:50051`).
    Ubidium,
    /// RACE RESULT Ubidium that connects out to a `TimingServer`, h2c
    /// (`ubidium-client:FINISH=127.0.0.1:8443`).
    UbidiumClient,
    /// Generic UHF reader speaking EPCglobal LLRP, TCP server (`llrp:FINISH=0.0.0.0:5084`).
    Llrp,
    /// ChronoTrack software (CTP01), connects to the host's server
    /// (`chronotrack-client:FINISH=127.0.0.1:61611`).
    ChronotrackClient,
    /// AMB/MYLAPS P3 decoder, TCP server (`p3:FINISH=0.0.0.0:5403`).
    P3,
    /// Ipico reader on a serial line; `auto` creates a pseudo-terminal
    /// (`serial-ipico:FINISH=auto`, or a device path).
    SerialIpico,
    /// RACE RESULT passings on a serial line (`serial-rr:FINISH=auto`).
    SerialRr,
    /// CSV lines on a serial line (`serial-csv:FINISH=auto`).
    SerialCsv,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSpec {
    pub kind: OutputKind,
    /// Timing point id, or `*` for every point.
    pub timing_point: String,
    pub target: String,
}

impl FromStr for OutputSpec {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> anyhow::Result<Self> {
        let (kind, rest) = s.split_once(':').context("expected kind:TIMING_POINT=target")?;
        let (timing_point, target) = rest.split_once('=').context("expected kind:TIMING_POINT=target")?;
        let kind = match kind {
            "rr-tcp" => OutputKind::RrTcp,
            "rr-tcp-client" => OutputKind::RrTcpClient,
            "impinj-http" => OutputKind::ImpinjHttp,
            "impinj-mqtt" => OutputKind::ImpinjMqtt,
            "file-csv" => OutputKind::FileCsv,
            "file-rr" => OutputKind::FileRr,
            "file-jsonl" => OutputKind::FileJsonl,
            "mylaps-client" => OutputKind::MylapsClient,
            "ipico" => OutputKind::Ipico,
            "timingsense" => OutputKind::Timingsense,
            "ubidium" => OutputKind::Ubidium,
            "ubidium-client" => OutputKind::UbidiumClient,
            "llrp" => OutputKind::Llrp,
            "chronotrack-client" => OutputKind::ChronotrackClient,
            "p3" => OutputKind::P3,
            "serial-ipico" => OutputKind::SerialIpico,
            "serial-rr" => OutputKind::SerialRr,
            "serial-csv" => OutputKind::SerialCsv,
            other => bail!("unknown output kind {other:?}"),
        };
        if timing_point.is_empty() || target.is_empty() {
            bail!("empty timing point or target in {s:?}");
        }
        Ok(Self { kind, timing_point: timing_point.into(), target: target.into() })
    }
}

#[derive(Debug, Clone, Default)]
pub struct FaultPlan {
    /// Cut every output's link every N simulated seconds...
    pub disconnect_every_secs: Option<u64>,
    /// ...for this many real seconds.
    pub disconnect_for_secs: u64,
    /// Probability of a corrupt record after each read.
    pub malformed_rate: f64,
    /// Artificial latency on every network write.
    pub latency_ms: u64,
    /// Device clock drift per timing point (ms, `*` = all).
    pub drift_ms: BTreeMap<String, i64>,
}

#[derive(Debug, Clone)]
pub struct DeviceOptions {
    pub gps: bool,
    pub decoder_test_mode: bool,
    pub impinj_epc_hex: bool,
    pub impinj_last_seen: bool,
    pub impinj_basic_auth: Option<String>,
    pub impinj_keepalive_secs: u64,
    pub impinj_autostart: bool,
    pub mqtt_qos: u8,
    pub split_file_writes: bool,
}

impl Default for DeviceOptions {
    fn default() -> Self {
        Self {
            gps: true,
            decoder_test_mode: false,
            impinj_epc_hex: false,
            impinj_last_seen: false,
            impinj_basic_auth: None,
            impinj_keepalive_secs: 30,
            impinj_autostart: true,
            mqtt_qos: 1,
            split_file_writes: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub speed: f64,
    pub zone: Tz,
    pub outputs: Vec<OutputSpec>,
    pub faults: FaultPlan,
    pub devices: DeviceOptions,
    pub seed: u64,
    /// Stop once every crossing was emitted (otherwise keep serving).
    pub exit_when_done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConsoleCommand {
    Pause,
    Resume,
    Speed(f64),
    /// Advance simulated time by this many ms.
    Step(i64),
    /// Read a bib/chip at a timing point now.
    Fire {
        who: String,
        timing_point: String,
    },
    /// `count` participants cross a timing point within one second.
    Burst {
        count: u32,
        timing_point: String,
    },
    /// Unregistered chip at a timing point.
    Ghost {
        timing_point: String,
    },
    Disconnect {
        timing_point: String,
        secs: u64,
    },
    Malformed {
        timing_point: String,
    },
    Status,
    Quit,
}

impl ConsoleCommand {
    /// English console help (see [`ConsoleCommand::help`] for the localized one).
    pub const HELP: &'static str = "commands: pause | resume | speed <x> | step <secs> | fire <bib|chip> <tp> | \
         burst <n> <tp> | ghost <tp> | disconnect <tp|*> [secs] | malformed <tp|*> | status | quit";

    /// Console help in the current UI language. Command words stay English.
    pub fn help() -> String {
        crate::i18n::t("console.help")
    }

    /// Parses a console line. The error is a localized message followed by
    /// the console help.
    pub fn parse(line: &str) -> Result<Self, String> {
        use crate::i18n::{t, tf};
        let with_help = |msg: String| format!("{msg}\n{}", Self::help());
        let w: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| -> Result<f64, String> {
            let v = w.get(i).ok_or_else(|| with_help(t("console.missing_number")))?;
            v.parse::<f64>().map_err(|_| with_help(tf("console.bad_number", &[v])))
        };
        let word = |i: usize| -> Result<String, String> {
            w.get(i).map(|s| s.to_string()).ok_or_else(|| with_help(t("console.missing_argument")))
        };
        Ok(match w.first().copied() {
            Some("pause" | "p") => Self::Pause,
            Some("resume" | "r") => Self::Resume,
            Some("speed") => Self::Speed(num(1)?),
            Some("step") => Self::Step((num(1)? * 1000.0) as i64),
            Some("fire") => Self::Fire { who: word(1)?, timing_point: word(2)? },
            Some("burst") => Self::Burst { count: num(1)? as u32, timing_point: word(2)? },
            Some("ghost") => Self::Ghost { timing_point: word(1)? },
            Some("disconnect") => Self::Disconnect {
                timing_point: word(1).unwrap_or_else(|_| "*".into()),
                secs: w.get(2).and_then(|s| s.parse().ok()).unwrap_or(10),
            },
            Some("malformed") => Self::Malformed { timing_point: word(1).unwrap_or_else(|_| "*".into()) },
            Some("status" | "s") => Self::Status,
            Some("quit" | "q" | "exit") => Self::Quit,
            _ => return Err(with_help(tf("console.unknown", &[&line.trim()]))),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunSummary {
    pub emitted: u64,
    pub manual: u64,
    pub faults: u64,
    /// Events dropped by outputs that stopped keeping up (see [`STALL`]).
    pub dropped: u64,
}

/// An output whose queue stays full this long (a client that stopped
/// reading) is skipped until it catches up, instead of freezing the race.
const STALL: Duration = Duration::from_secs(2);

struct Output {
    spec: OutputSpec,
    label: String,
    tx: mpsc::Sender<OutputEvent>,
    /// Finishes when the output has consumed its queue (after `tx` drops).
    task: tokio::task::JoinHandle<()>,
    stalled: std::sync::atomic::AtomicBool,
    dropped: std::sync::atomic::AtomicU64,
}

impl Output {
    /// Queues one event. A full queue is waited on, so a run faster than
    /// its outputs slows down rather than losing reads; but an output that
    /// frees no room for [`STALL`] is marked stalled and its events are
    /// dropped (counted, logged) until it has room again, so one stuck link
    /// never stops the others nor the race.
    async fn deliver(&self, event: OutputEvent) {
        use std::sync::atomic::Ordering::Relaxed;
        use tokio::sync::mpsc::error::TrySendError;
        if self.stalled.load(Relaxed) {
            // Back only once half the queue is free: a stuck link that
            // frees a slot now and then must not cost STALL per read.
            if self.tx.capacity() * 2 < self.tx.max_capacity() {
                self.dropped.fetch_add(1, Relaxed);
                return;
            }
            self.stalled.store(false, Relaxed);
            tracing::warn!(output = %self.label, dropped = self.dropped.load(Relaxed), "output caught up");
        }
        let event = match self.tx.try_send(event) {
            Ok(()) | Err(TrySendError::Closed(_)) => return,
            Err(TrySendError::Full(event)) => event,
        };
        if tokio::time::timeout(STALL, self.tx.send(event)).await.is_ok() {
            return;
        }
        self.stalled.store(true, Relaxed);
        tracing::warn!(output = %self.label, "output not keeping up (stuck client?): dropping its reads until it catches up");
        self.dropped.fetch_add(1, Relaxed);
    }

    fn serves(&self, timing_point: &str) -> bool {
        self.spec.timing_point == "*" || self.spec.timing_point == timing_point || timing_point == "*"
    }
}

async fn spawn_outputs(sim: &Simulation, opts: &RunOptions, clock: Arc<VirtualClock>) -> anyhow::Result<Vec<Output>> {
    let mut outputs = Vec::new();
    let power_on_date = sim.start.with_timezone(&opts.zone).date_naive();
    let latency = Duration::from_millis(opts.faults.latency_ms);
    for (i, spec) in opts.outputs.iter().enumerate() {
        let device = DeviceProfile {
            zone: opts.zone,
            power_on_date,
            gps: opts.devices.gps,
            box_name: format!("D-{}", 4476 + i),
            hostname: format!("impinj-{}", spec.timing_point.to_ascii_lowercase()),
            impinj_epc_hex: opts.devices.impinj_epc_hex,
            impinj_last_seen: opts.devices.impinj_last_seen,
        };
        let (tx, rx) = mpsc::channel(100_000);
        let start = sim.start;
        let clock = clock.clone();
        let now: outputs::race_result::Now = Arc::new(move || start + chrono::Duration::milliseconds(clock.now_ms()));
        let task = match spec.kind {
            OutputKind::RrTcp | OutputKind::RrTcpClient => {
                let client = spec.kind == OutputKind::RrTcpClient;
                tokio::spawn(outputs::race_result::run(
                    outputs::race_result::DecoderConfig {
                        listen: (!client).then(|| spec.target.clone()),
                        connect: client.then(|| spec.target.clone()),
                        device,
                        max_protocol: outputs::race_result::max_protocol(),
                        start_in_operation: !opts.devices.decoder_test_mode,
                        latency,
                        now,
                    },
                    rx,
                ))
            }
            OutputKind::ImpinjHttp => tokio::spawn(outputs::impinj_http::run(
                outputs::impinj_http::HttpStreamConfig {
                    listen: spec.target.clone(),
                    device,
                    basic_auth: opts.devices.impinj_basic_auth.clone(),
                    keepalive: Duration::from_secs(opts.devices.impinj_keepalive_secs.max(1)),
                    autostart: opts.devices.impinj_autostart,
                    latency,
                },
                rx,
            )),
            OutputKind::ImpinjMqtt => {
                let (broker_host, broker_port, event_topic) = outputs::impinj_mqtt::parse_target(&spec.target)?;
                tokio::spawn(outputs::impinj_mqtt::run(
                    outputs::impinj_mqtt::MqttConfig {
                        broker_host,
                        broker_port,
                        client_id: format!("wodiraemu{i}"),
                        event_topic,
                        qos: opts.devices.mqtt_qos,
                        device,
                    },
                    rx,
                ))
            }
            OutputKind::FileCsv | OutputKind::FileRr | OutputKind::FileJsonl => tokio::spawn(outputs::file::run(
                outputs::file::FileConfig {
                    path: spec.target.clone().into(),
                    format: match spec.kind {
                        OutputKind::FileCsv => outputs::file::FileFormat::Csv,
                        OutputKind::FileRr => outputs::file::FileFormat::RaceResult,
                        _ => outputs::file::FileFormat::Jsonl,
                    },
                    device,
                    split_writes: opts.devices.split_file_writes,
                },
                rx,
            )),
            OutputKind::MylapsClient => tokio::spawn(outputs::mylaps::run(
                outputs::mylaps::MylapsConfig {
                    connect: spec.target.clone(),
                    location: spec.timing_point.clone(),
                    device,
                    resend: Duration::from_secs(20),
                    passings_per_message: 10,
                },
                rx,
            )),
            OutputKind::Ipico | OutputKind::Timingsense => tokio::spawn(outputs::stream::run(
                outputs::stream::StreamConfig {
                    listen: spec.target.clone(),
                    format: if spec.kind == OutputKind::Ipico {
                        outputs::stream::StreamFormat::Ipico
                    } else {
                        outputs::stream::StreamFormat::TimingsenseTsv1
                    },
                    device,
                },
                rx,
            )),
            OutputKind::Ubidium => tokio::spawn(outputs::ubidium::run(
                outputs::ubidium::UbidiumConfig::from_target(&spec.target, format!("u-{}", 40153 + i), device),
                rx,
            )),
            OutputKind::UbidiumClient => tokio::spawn(outputs::ubidium::run_client(
                outputs::ubidium::UbidiumConfig::from_target(&spec.target, format!("u-{}", 40153 + i), device),
                rx,
            )),
            OutputKind::Llrp => {
                tokio::spawn(outputs::llrp::run(outputs::llrp::LlrpConfig { listen: spec.target.clone(), device }, rx))
            }
            OutputKind::ChronotrackClient => tokio::spawn(outputs::chronotrack::run(
                outputs::chronotrack::ChronotrackConfig {
                    connect: spec.target.clone(),
                    location: None,
                    device,
                    // The scenario start is the first wave's gun.
                    gun_times: vec![sim.start],
                    gun_location: if spec.timing_point == "*" {
                        sim.crossings.first().map_or_else(|| "START".to_string(), |c| c.timing_point.clone())
                    } else {
                        spec.timing_point.clone()
                    },
                },
                rx,
            )),
            OutputKind::P3 => tokio::spawn(outputs::p3::run(
                outputs::p3::P3Config {
                    listen: spec.target.clone(),
                    decoder_id: 0x0009_0A1B + i as u32,
                    device,
                    status_every: Duration::from_secs(5),
                },
                rx,
            )),
            OutputKind::SerialIpico | OutputKind::SerialRr | OutputKind::SerialCsv => {
                let target = outputs::serial::SerialTarget::open(&spec.target)?;
                // Printed (not only logged) so it can be pasted into the agent.
                println!("serial {}:{} -> {}", serial_kind_name(spec.kind), spec.timing_point, target.path());
                let format = match spec.kind {
                    OutputKind::SerialIpico => outputs::serial::SerialFormat::Ipico,
                    OutputKind::SerialRr => outputs::serial::SerialFormat::RaceResult,
                    _ => outputs::serial::SerialFormat::Csv,
                };
                tokio::spawn(outputs::serial::run(target, outputs::serial::SerialConfig { format, device }, rx))
            }
        };
        let label = format!("{:?}:{}={}", spec.kind, spec.timing_point, spec.target);
        let output_label = label.clone();
        let task = tokio::spawn(async move {
            match task.await {
                Ok(Err(e)) => tracing::error!(output = %label, error = %e, "output stopped"),
                Err(e) => tracing::error!(output = %label, error = %e, "output panicked"),
                Ok(Ok(())) => {}
            }
        });
        outputs.push(Output {
            spec: spec.clone(),
            label: output_label,
            tx,
            task,
            stalled: Default::default(),
            dropped: Default::default(),
        });
    }
    // Give listeners a moment to bind before the race starts.
    tokio::time::sleep(Duration::from_millis(50)).await;
    Ok(outputs)
}

fn serial_kind_name(kind: OutputKind) -> &'static str {
    match kind {
        OutputKind::SerialIpico => "serial-ipico",
        OutputKind::SerialRr => "serial-rr",
        _ => "serial-csv",
    }
}

fn drift(opts: &RunOptions, timing_point: &str) -> i64 {
    opts.faults.drift_ms.get(timing_point).or_else(|| opts.faults.drift_ms.get("*")).copied().unwrap_or(0)
}

/// Runs until all crossings are emitted (when `exit_when_done`) or `Quit`.
pub async fn run(
    sim: Simulation,
    opts: RunOptions,
    commands: mpsc::Receiver<ConsoleCommand>,
    clock: Arc<VirtualClock>,
) -> anyhow::Result<RunSummary> {
    // `None` once the console closed: the run goes on unattended.
    let mut commands = Some(commands);
    // Bib or chip → participant, for console commands (`fire 1042`).
    let by_code: std::collections::HashMap<&str, usize> =
        sim.participants.iter().enumerate().flat_map(|(i, p)| [(p.chip.as_str(), i), (p.bib.as_str(), i)]).collect();
    let outputs = spawn_outputs(&sim, &opts, clock.clone()).await?;
    let mut rng = Prng::new(opts.seed).fork("faults");
    let mut summary = RunSummary::default();
    let mut next = 0usize;
    let mut next_disconnect = opts.faults.disconnect_every_secs.map(|s| (s * 1000) as i64);
    let mut last_status = std::time::Instant::now();

    loop {
        let target = sim.crossings.get(next).map(|c| c.t_ms);
        let target = match (target, next_disconnect) {
            (Some(t), Some(d)) => Some(t.min(d)),
            (t, None) => t,
            (None, Some(d)) if !opts.exit_when_done => Some(d),
            (None, Some(_)) => None,
        };
        if target.is_none() && opts.exit_when_done {
            break;
        }
        tokio::select! {
            _ = async {
                match target {
                    Some(t) => clock.sleep_until(t).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                let now = clock.now_ms();
                if next_disconnect.is_some_and(|d| d <= now) {
                    let for_ms = opts.faults.disconnect_for_secs.max(1) * 1000;
                    tracing::warn!(for_ms, "scheduled network cut on every output");
                    for o in &outputs {
                        o.deliver(OutputEvent::Fault(Fault::Disconnect { for_ms })).await;
                    }
                    summary.faults += 1;
                    next_disconnect = opts.faults.disconnect_every_secs.map(|s| now + (s * 1000) as i64);
                }
                while let Some(c) = sim.crossings.get(next).filter(|c| c.t_ms <= now) {
                    emit(c, &outputs, sim.start + chrono::Duration::milliseconds(c.t_ms), &opts, &mut rng, &mut summary).await;
                    next += 1;
                }
            }
            cmd = async {
                match commands.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                let Some(cmd) = cmd else {
                    commands = None;
                    continue;
                };
                let now = clock.now_ms();
                let at = sim.start + chrono::Duration::milliseconds(now);
                let manual = |who: &str, tp: &str, rng: &mut Prng, kind| {
                    let p = by_code.get(who).map(|i| &sim.participants[*i]);
                    Crossing {
                        t_ms: now,
                        bib: p.map(|p| p.bib.clone()).unwrap_or_default(),
                        chip: p.map(|p| p.chip.clone()).unwrap_or_else(|| who.to_string()),
                        timing_point: tp.to_string(),
                        split_id: String::new(),
                        antenna: 1 + rng.below(2) as u32,
                        rssi_dbm: (rng.normal(-58.0, 5.0) * 10.0).round() / 10.0,
                        kind,
                    }
                };
                match cmd {
                    ConsoleCommand::Pause => clock.pause(),
                    ConsoleCommand::Resume => clock.resume(),
                    ConsoleCommand::Speed(x) => clock.set_speed(x),
                    ConsoleCommand::Step(ms) => clock.advance(ms),
                    ConsoleCommand::Fire { who, timing_point } => {
                        let c = manual(&who, &timing_point, &mut rng, CrossingKind::Manual);
                        emit(&c, &outputs, at, &opts, &mut rng, &mut summary).await;
                        summary.manual += 1;
                    }
                    ConsoleCommand::Burst { count, timing_point } => {
                        for k in 0..count {
                            let who = if sim.participants.is_empty() {
                                format!("{}", 1 + k)
                            } else {
                                sim.participants[rng.below(sim.participants.len() as u64) as usize].bib.clone()
                            };
                            let mut c = manual(&who, &timing_point, &mut rng, CrossingKind::Manual);
                            let offset = (1000 * i64::from(k)) / i64::from(count.max(1));
                            c.t_ms += offset;
                            emit(&c, &outputs, at + chrono::Duration::milliseconds(offset), &opts, &mut rng, &mut summary).await;
                            summary.manual += 1;
                        }
                    }
                    ConsoleCommand::Ghost { timing_point } => {
                        let chip = format!("E28000{:02X}{:016X}", rng.below(256), rng.next_u64());
                        let c = manual(&chip, &timing_point, &mut rng, CrossingKind::Ghost);
                        emit(&c, &outputs, at, &opts, &mut rng, &mut summary).await;
                        summary.manual += 1;
                    }
                    ConsoleCommand::Disconnect { timing_point, secs } => {
                        for o in outputs.iter().filter(|o| o.serves(&timing_point)) {
                            o.deliver(OutputEvent::Fault(Fault::Disconnect { for_ms: secs * 1000 })).await;
                        }
                        summary.faults += 1;
                    }
                    ConsoleCommand::Malformed { timing_point } => {
                        for o in outputs.iter().filter(|o| o.serves(&timing_point)) {
                            o.deliver(OutputEvent::Fault(Fault::Malformed)).await;
                        }
                        summary.faults += 1;
                    }
                    ConsoleCommand::Status => print_status(&sim, &clock, next, &summary),
                    ConsoleCommand::Quit => break,
                }
            }
        }
        if last_status.elapsed() > Duration::from_secs(10) {
            last_status = std::time::Instant::now();
            print_status(&sim, &clock, next, &summary);
        }
    }
    summary.dropped = outputs.iter().map(|o| o.dropped.load(std::sync::atomic::Ordering::Relaxed)).sum();
    drain(outputs).await;
    Ok(summary)
}

/// Sends one crossing to every output serving its timing point. Waits for
/// room in a full queue rather than dropping reads: a run faster than its
/// outputs slows down instead of silently losing passings.
async fn emit(
    c: &Crossing,
    outputs: &[Output],
    at: DateTime<Utc>,
    opts: &RunOptions,
    rng: &mut Prng,
    summary: &mut RunSummary,
) {
    let read = EmittedRead {
        timestamp: at + chrono::Duration::milliseconds(drift(opts, &c.timing_point)),
        crossing: c.clone(),
    };
    for o in outputs.iter().filter(|o| o.serves(&c.timing_point)) {
        o.deliver(OutputEvent::Read(read.clone())).await;
        if opts.faults.malformed_rate > 0.0 && rng.chance(opts.faults.malformed_rate) {
            o.deliver(OutputEvent::Fault(Fault::Malformed)).await;
            summary.faults += 1;
        }
    }
    summary.emitted += 1;
}

/// How long the end of a run waits for outputs to write what is queued.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(120);

/// Closes every queue and waits until the outputs have consumed them, then
/// gives connected clients a moment to receive the last bytes.
async fn drain(outputs: Vec<Output>) {
    let pending: usize = outputs.iter().map(|o| o.tx.max_capacity() - o.tx.capacity()).sum();
    if pending > 0 {
        tracing::info!(pending, "waiting for outputs to send queued reads");
    }
    let mut tasks = Vec::new();
    for o in outputs {
        // A stuck output will not drain: don't wait for it.
        if o.stalled.load(std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(output = %o.label, "output still stuck at exit; its queued reads are not sent");
            o.task.abort();
        } else {
            tasks.push(o.task); // dropping `o` drops its sender
        }
    }
    let all = async {
        for t in tasks {
            let _ = t.await;
        }
    };
    if tokio::time::timeout(DRAIN_TIMEOUT, all).await.is_err() {
        tracing::warn!(secs = DRAIN_TIMEOUT.as_secs(), "outputs still busy at exit; some reads may be unsent");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}

fn print_status(sim: &Simulation, clock: &VirtualClock, next: usize, summary: &RunSummary) {
    let st = clock.status();
    let t = st.now_ms.max(0) / 1000;
    let state = crate::i18n::t(if st.paused { "msg.paused" } else { "msg.running" });
    eprintln!(
        "{}",
        crate::i18n::tf(
            "msg.status",
            &[
                &format!("{}:{:02}:{:02}", t / 3600, (t / 60) % 60, t % 60),
                &st.speed,
                &state,
                &summary.emitted,
                &sim.crossings.len().saturating_sub(next),
                &summary.manual,
                &summary.faults,
            ],
        )
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_output_specs() {
        let o: OutputSpec = "rr-tcp:FINISH=0.0.0.0:3601".parse().unwrap();
        assert_eq!(
            o,
            OutputSpec { kind: OutputKind::RrTcp, timing_point: "FINISH".into(), target: "0.0.0.0:3601".into() }
        );
        let m: OutputSpec = "impinj-mqtt:*=mqtt://localhost:1883/a/b".parse().unwrap();
        assert_eq!((m.kind, m.timing_point.as_str()), (OutputKind::ImpinjMqtt, "*"));
        for (spec, kind) in [
            ("mylaps-client:FINISH=127.0.0.1:3097", OutputKind::MylapsClient),
            ("ipico:FINISH=0.0.0.0:10000", OutputKind::Ipico),
            ("timingsense:FINISH=0.0.0.0:2020", OutputKind::Timingsense),
            ("ubidium:FINISH=0.0.0.0:50051", OutputKind::Ubidium),
            ("ubidium-client:FINISH=127.0.0.1:8443", OutputKind::UbidiumClient),
            ("llrp:FINISH=0.0.0.0:5084", OutputKind::Llrp),
            ("chronotrack-client:FINISH=127.0.0.1:61611", OutputKind::ChronotrackClient),
            ("p3:FINISH=0.0.0.0:5403", OutputKind::P3),
            ("serial-ipico:FINISH=auto", OutputKind::SerialIpico),
            ("serial-rr:FINISH=/dev/ttyUSB0", OutputKind::SerialRr),
            ("serial-csv:START=auto", OutputKind::SerialCsv),
        ] {
            assert_eq!(spec.parse::<OutputSpec>().unwrap().kind, kind);
        }
        assert!("nope:X=y".parse::<OutputSpec>().is_err());
        assert!("rr-tcp:FINISH".parse::<OutputSpec>().is_err());
    }

    #[test]
    fn parses_console_commands() {
        assert_eq!(ConsoleCommand::parse("speed 20").unwrap(), ConsoleCommand::Speed(20.0));
        assert_eq!(ConsoleCommand::parse("step 1.5").unwrap(), ConsoleCommand::Step(1500));
        assert_eq!(
            ConsoleCommand::parse("fire 1042 FINISH").unwrap(),
            ConsoleCommand::Fire { who: "1042".into(), timing_point: "FINISH".into() }
        );
        assert_eq!(
            ConsoleCommand::parse("disconnect").unwrap(),
            ConsoleCommand::Disconnect { timing_point: "*".into(), secs: 10 }
        );
        assert!(ConsoleCommand::parse("dance").is_err());
    }
}
