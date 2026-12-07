//! Impinj IoT Device Interface HTTP stream emulation (RF-EMU-06).
//!
//! Serves `GET /api/v1/data/stream`: chunked HTTP/1.1 body with one JSON
//! event per line and a bare CR-LF keep-alive when idle. Also accepts the
//! profile start/stop calls (`POST /api/v1/profiles/inventory/presets/{id}/start`,
//! `POST /api/v1/profiles/stop`); events are only streamed while an
//! inventory is running, as on the reader. `GET /api/v1/status` reports
//! `running`/`idle`, the reader clock and a serial number.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};

use super::{DeviceProfile, Fault, OutputEvent, malformed_json, to_impinj};

#[derive(Clone)]
pub struct HttpStreamConfig {
    pub listen: String,
    pub device: DeviceProfile,
    /// `user:password` for HTTP Basic auth (R700 default account is `root`).
    pub basic_auth: Option<String>,
    pub keepalive: Duration,
    pub autostart: bool,
    pub latency: Duration,
}

#[derive(Clone, Debug)]
enum Msg {
    Line(String),
    Close,
}

struct Reader {
    running: bool,
    down_until: Option<Instant>,
}

pub async fn run(config: HttpStreamConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let listener = TcpListener::bind(&config.listen).await?;
    tracing::info!(addr = %listener.local_addr()?, "Impinj IoT HTTP stream listening");
    let state = Arc::new(Mutex::new(Reader { running: config.autostart, down_until: None }));
    let (tx, _) = broadcast::channel::<Msg>(65_536);
    {
        let (state, tx, config) = (state.clone(), tx.clone(), config.clone());
        tokio::spawn(async move {
            loop {
                let Ok((stream, peer)) = super::accept(&listener).await else { continue };
                if state.lock().unwrap().down_until.is_some_and(|t| Instant::now() < t) {
                    drop(stream);
                    continue;
                }
                let (state, rx, config) = (state.clone(), tx.subscribe(), config.clone());
                tokio::spawn(async move {
                    if let Err(e) = handle(stream, state, rx, &config).await {
                        tracing::debug!(%peer, error = %e, "impinj http connection ended");
                    }
                });
            }
        });
    }
    while let Some(event) = rx.recv().await {
        match event {
            OutputEvent::Read(read) => {
                if state.lock().unwrap().running {
                    let json = serde_json::to_string(&to_impinj(&read, &config.device))?;
                    let _ = tx.send(Msg::Line(json));
                }
            }
            OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                state.lock().unwrap().down_until = Some(Instant::now() + Duration::from_millis(for_ms));
                let _ = tx.send(Msg::Close);
            }
            OutputEvent::Fault(Fault::Malformed) => {
                let _ = tx.send(Msg::Line(malformed_json()));
            }
        }
    }
    Ok(())
}

async fn handle(
    mut stream: TcpStream,
    state: Arc<Mutex<Reader>>,
    mut rx: broadcast::Receiver<Msg>,
    config: &HttpStreamConfig,
) -> anyhow::Result<()> {
    let mut reader = BufReader::new(&mut stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut authorization = None;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).await? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.trim().eq_ignore_ascii_case("authorization")
        {
            authorization = Some(v.trim().to_string());
        }
    }
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));

    if let Some(creds) = &config.basic_auth {
        let expected = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(creds));
        if authorization.as_deref() != Some(expected.as_str()) {
            stream
                .write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"impinj\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
            return Ok(());
        }
    }

    let empty = |status: &str| format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    match (method, path) {
        ("GET", "/api/v1/data/stream") => {}
        ("GET", "/api/v1/status") => {
            let running = state.lock().unwrap().running;
            let body = serde_json::json!({
                "status": if running { "running" } else { "idle" },
                "time": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "serialNumber": format!("370-00-00-{:04}", config.device.hostname.len()),
            })
            .to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(format!("{head}{body}").as_bytes()).await?;
            return Ok(());
        }
        ("POST", "/api/v1/profiles/stop") => {
            state.lock().unwrap().running = false;
            stream.write_all(empty("204 No Content").as_bytes()).await?;
            return Ok(());
        }
        ("POST", p) if p.starts_with("/api/v1/profiles/inventory/presets/") && p.ends_with("/start") => {
            let was_running = std::mem::replace(&mut state.lock().unwrap().running, true);
            let status = if was_running { "409 Conflict" } else { "204 No Content" };
            stream.write_all(empty(status).as_bytes()).await?;
            return Ok(());
        }
        _ => {
            stream.write_all(empty("404 Not Found").as_bytes()).await?;
            return Ok(());
        }
    }

    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nCache-Control: no-cache\r\n\r\n")
        .await?;
    stream.flush().await?;
    let chunk = |data: &str| format!("{:X}\r\n{data}\r\n", data.len());
    let mut delayed = super::Delayed::new(config.latency);
    loop {
        let body = tokio::select! {
            text = delayed.due() => Some(text),
            msg = rx.recv() => match msg {
                Ok(Msg::Line(json)) => delayed.push(format!("{json}\r\n")),
                Ok(Msg::Close) | Err(broadcast::error::RecvError::Closed) => return Ok(()),
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(n, "impinj stream client lagged; closing it, as the reader does");
                    return Ok(());
                }
            },
            _ = tokio::time::sleep(config.keepalive) => delayed.push("\r\n".to_string()),
        };
        if delayed.len() > super::Delayed::MAX {
            return Ok(());
        }
        if let Some(body) = body {
            stream.write_all(chunk(&body).as_bytes()).await?;
            stream.flush().await?;
        }
    }
}
