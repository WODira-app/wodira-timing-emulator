//! RACE RESULT System Decoder emulation over TCP (RF-EMU-05).
//!
//! Server mode listens like a decoder (default port 3601). Client mode
//! mimics the decoder's "client mode" (protocol ≥ 1.5), connecting out to the
//! host's listener. Both speak the same command set: GETPROTOCOL,
//! SETPROTOCOL, GETMODE, START/STOPOPERATION, GETTIME, PASSINGS, `<n>`,
//! `<s>:<c>`, PING and SETPUSHPASSINGS (push lines prefixed `#P;`).
//!
//! Passings are stored even while network faults drop the TCP sessions, as a
//! real decoder does, so a client can catch up with `<s>:<c>` after
//! reconnecting.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};
use wodira_timing_protocols::race_result::{
    CRLF, Command, MAX_SUPPORTED_PROTOCOL, PUSH_PASSING_PREFIX, Passing, ProtocolVersion,
};

use super::{DeviceProfile, Fault, OutputEvent, malformed_race_result, to_race_result};

pub type Now = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Clone)]
pub struct DecoderConfig {
    pub listen: Option<String>,
    /// Client mode: connect to this `host:port` instead of listening.
    pub connect: Option<String>,
    pub device: DeviceProfile,
    pub max_protocol: ProtocolVersion,
    /// Real decoders boot in test mode (passings not stored); the emulator
    /// defaults to operation mode so a race can start immediately.
    pub start_in_operation: bool,
    pub latency: Duration,
    pub now: Now,
}

// Short-lived channel messages; boxing would only add allocations.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
enum Push {
    Passing(Passing),
    Raw(String),
    Close,
}

struct Decoder {
    passings: Vec<Passing>,
    operation: bool,
    down_until: Option<Instant>,
}

impl Decoder {
    fn is_down(&self) -> bool {
        self.down_until.is_some_and(|t| Instant::now() < t)
    }
}

pub async fn run(config: DecoderConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let decoder =
        Arc::new(Mutex::new(Decoder { passings: Vec::new(), operation: config.start_in_operation, down_until: None }));
    let (push_tx, _) = broadcast::channel::<Push>(65_536);

    if let Some(listen) = config.listen.clone() {
        let listener = TcpListener::bind(&listen).await?;
        tracing::info!(addr = %listener.local_addr()?, "RACE RESULT decoder listening");
        let (decoder, push_tx, config) = (decoder.clone(), push_tx.clone(), config.clone());
        tokio::spawn(async move {
            loop {
                let Ok((stream, peer)) = super::accept(&listener).await else { continue };
                if decoder.lock().unwrap().is_down() {
                    drop(stream); // decoder unreachable
                    continue;
                }
                tracing::info!(%peer, "decoder client connected");
                let (decoder, rx, config) = (decoder.clone(), push_tx.subscribe(), config.clone());
                tokio::spawn(async move {
                    let (r, w) = stream.into_split();
                    if let Err(e) = session(r, w, decoder, rx, &config).await {
                        tracing::debug!(%peer, error = %e, "decoder session ended");
                    }
                });
            }
        });
    }
    if let Some(target) = config.connect.clone() {
        let (decoder, push_tx, config) = (decoder.clone(), push_tx.clone(), config.clone());
        tokio::spawn(async move {
            loop {
                if !decoder.lock().unwrap().is_down() {
                    match TcpStream::connect(&target).await {
                        Ok(stream) => {
                            tracing::info!(%target, "decoder connected out (client mode)");
                            let (r, w) = stream.into_split();
                            let _ = session(r, w, decoder.clone(), push_tx.subscribe(), &config).await;
                        }
                        Err(e) => tracing::debug!(%target, error = %e, "client mode connect failed"),
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    while let Some(event) = rx.recv().await {
        match event {
            OutputEvent::Read(read) => {
                let mut d = decoder.lock().unwrap();
                if !d.operation {
                    continue; // test mode: nothing stored or pushed
                }
                let passing = to_race_result(&read, d.passings.len() as u64 + 1, &config.device);
                d.passings.push(passing.clone());
                let _ = push_tx.send(Push::Passing(passing));
            }
            OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                decoder.lock().unwrap().down_until = Some(Instant::now() + Duration::from_millis(for_ms));
                let _ = push_tx.send(Push::Close);
                tracing::warn!(for_ms, "decoder network down");
            }
            OutputEvent::Fault(Fault::Malformed) => {
                let _ = push_tx.send(Push::Raw(malformed_race_result()));
            }
        }
    }
    Ok(())
}

fn fmt_now(config: &DecoderConfig) -> (String, String) {
    let local = (config.now)().with_timezone(&config.device.zone);
    let date = if config.device.gps {
        local.format("%Y-%m-%d").to_string()
    } else {
        let days = (local.date_naive() - config.device.power_on_date).num_days().max(0);
        format!("0000-{:02}-{:02}", days / 100, days % 100)
    };
    (date, local.format("%H:%M:%S%.3f").to_string())
}

async fn session<R, W>(
    reader: R,
    mut writer: W,
    decoder: Arc<Mutex<Decoder>>,
    mut pushes: broadcast::Receiver<Push>,
    config: &DecoderConfig,
) -> anyhow::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reader).lines();
    let mut protocol = config.max_protocol;
    let mut push = false;
    let mut delayed = super::Delayed::new(config.latency);
    loop {
        let mut out = String::new();
        let mut ready = None;
        tokio::select! {
            text = delayed.due() => ready = Some(text),
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                if line.trim().is_empty() { continue; }
                handle_command(&line, &mut protocol, &mut push, &decoder, config, &mut out);
            }
            msg = pushes.recv() => match msg {
                Ok(Push::Passing(p)) if push => {
                    out = format!("{PUSH_PASSING_PREFIX}{}{CRLF}", p.to_line(protocol));
                }
                Ok(Push::Raw(raw)) if push => out = format!("{raw}{CRLF}"),
                Ok(Push::Close) => return Ok(()),
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(n, "push subscriber lagged; closing session");
                    return Ok(());
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
        if !out.is_empty() {
            ready = delayed.push(out);
            if delayed.len() > super::Delayed::MAX {
                tracing::warn!("link latency backlog too long; closing session");
                return Ok(());
            }
        }
        if let Some(text) = ready {
            writer.write_all(text.as_bytes()).await?;
            writer.flush().await?;
        }
    }
}

fn handle_command(
    line: &str,
    protocol: &mut ProtocolVersion,
    push: &mut bool,
    decoder: &Arc<Mutex<Decoder>>,
    config: &DecoderConfig,
    out: &mut String,
) {
    let mut reply = |s: String| {
        out.push_str(&s);
        out.push_str(CRLF);
    };
    let min = ProtocolVersion::new(1, 0);
    match Command::parse(line) {
        Command::GetProtocol => reply(format!("GETPROTOCOL;{};{min};{}", protocol, config.max_protocol)),
        Command::SetProtocol(v) => {
            let wants_at_most = line.contains("<=");
            let chosen = if wants_at_most { v.min(config.max_protocol) } else { v };
            if chosen >= min && chosen <= config.max_protocol {
                *protocol = chosen;
                reply(format!("SETPROTOCOL;{chosen}"));
            } else {
                reply(format!("SETPROTOCOL;UNKNOWN_VERSION;{min};{}", config.max_protocol));
            }
        }
        Command::GetMode => {
            let op = decoder.lock().unwrap().operation;
            reply(format!("GETMODE;{}", if op { "OPERATION" } else { "TEST" }));
        }
        Command::StartOperation => {
            let mut d = decoder.lock().unwrap();
            if d.operation {
                reply("STARTOPERATION;OPERATIONMODE".into());
            } else {
                d.operation = true;
                let (date, time) = fmt_now(config);
                reply(format!("STARTOPERATION;OK;{date};{time}"));
            }
        }
        Command::StopOperation => {
            let mut d = decoder.lock().unwrap();
            if d.operation {
                d.operation = false;
                reply("STOPOPERATION;OK".into());
            } else {
                reply("STOPOPERATION;TESTMODE".into());
            }
        }
        Command::GetTime => {
            let (date, time) = fmt_now(config);
            reply(format!("GETTIME;{date};{time}"));
        }
        Command::Passings => {
            let n = decoder.lock().unwrap().passings.len();
            reply(format!("PASSINGS;{n};1"));
        }
        Command::Passing(n) => {
            let d = decoder.lock().unwrap();
            match d.passings.get((n as usize).wrapping_sub(1)) {
                Some(p) if n >= 1 => {
                    reply(p.to_line(*protocol));
                    reply(String::new());
                }
                _ => reply(format!("ONLY {}", d.passings.len())),
            }
        }
        Command::Range { start, count } => {
            let d = decoder.lock().unwrap();
            let total = d.passings.len() as u64;
            if start == 0 || start > total {
                reply(format!("ONLY {total}"));
            } else {
                let end = (start + count - 1).min(total);
                for p in &d.passings[(start - 1) as usize..end as usize] {
                    reply(p.to_line(*protocol));
                }
                reply(String::new());
            }
        }
        Command::Ping => reply("PING;PONG".into()),
        Command::SetPushPassings { enable, push_existing } => {
            *push = enable;
            reply(format!("SETPUSHPASSINGS;{};{}", u8::from(enable), u8::from(push_existing)));
            if enable && push_existing {
                for p in &decoder.lock().unwrap().passings {
                    reply(format!("{PUSH_PASSING_PREFIX}{}", p.to_line(*protocol)));
                }
            }
        }
        Command::Other(raw) => tracing::debug!(command = %raw, "unsupported decoder command ignored"),
    }
}

/// Default config helper.
pub fn max_protocol() -> ProtocolVersion {
    MAX_SUPPORTED_PROTOCOL
}
