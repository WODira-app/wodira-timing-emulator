//! Push-only text streams where the device is the TCP server and every
//! connected client receives each read as it happens:
//!
//! * **Ipico** Lite/Elite raw port (10000): one `aa…` tag line per read, CRLF.
//! * **timingsense TSConnector TsV1** socket export: a JSON array per read,
//!   terminated by `\r`.
//!
//! Live only, like the real raw streams: reads made while nobody is
//! connected are not replayed.

use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::Instant;
use wodira_timing_protocols::{ipico, timingsense};

use super::{DeviceProfile, EmittedRead, Fault, OutputEvent, to_ipico, to_timingsense};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamFormat {
    Ipico,
    TimingsenseTsv1,
}

impl StreamFormat {
    /// Ipico's raw port; TSConnector's export port is whatever the operator
    /// configures (no documented default).
    pub fn default_port(self) -> Option<u16> {
        match self {
            StreamFormat::Ipico => Some(ipico::DEFAULT_PORT),
            StreamFormat::TimingsenseTsv1 => None,
        }
    }

    fn encode(self, read: &EmittedRead, device: &DeviceProfile) -> String {
        match self {
            StreamFormat::Ipico => format!("{}\r\n", ipico::format_tag_read(&to_ipico(read, device))),
            StreamFormat::TimingsenseTsv1 => timingsense::format_frame(&[to_timingsense(read, device)]),
        }
    }

    fn malformed(self) -> &'static str {
        match self {
            StreamFormat::Ipico => "aa40000000012345zz\r\n",
            StreamFormat::TimingsenseTsv1 => "[{\"Chip\":\r",
        }
    }
}

#[derive(Debug, Clone)]
pub struct StreamConfig {
    pub listen: String,
    pub format: StreamFormat,
    pub device: DeviceProfile,
}

pub async fn run(config: StreamConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let listener = TcpListener::bind(&config.listen).await?;
    tracing::info!(addr = %listener.local_addr()?, format = ?config.format, "stream output listening");
    let (lines, _) = broadcast::channel::<String>(65_536);
    // Bumped on every disconnect fault; sessions of older generations end.
    let (cut, _) = watch::channel(0u64);
    let (down_tx, down) = watch::channel::<Option<Instant>>(None);

    let accept_lines = lines.clone();
    let accept_cut = cut.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, peer)) = super::accept(&listener).await else { continue };
            if down.borrow().is_some_and(|t| Instant::now() < t) {
                drop(stream);
                continue;
            }
            let _ = stream.set_nodelay(true);
            tracing::info!(%peer, "stream client connected");
            let mut lines = accept_lines.subscribe();
            let mut cut = accept_cut.subscribe();
            cut.mark_unchanged();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        line = lines.recv() => match line {
                            Ok(line) => {
                                if stream.write_all(line.as_bytes()).await.is_err() {
                                    return;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => return,
                        },
                        _ = cut.changed() => return,
                    }
                }
            });
        }
    });

    while let Some(event) = rx.recv().await {
        match event {
            OutputEvent::Read(read) => {
                let _ = lines.send(config.format.encode(&read, &config.device));
            }
            OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                let _ = down_tx.send(Some(Instant::now() + Duration::from_millis(for_ms)));
                cut.send_modify(|g| *g += 1);
            }
            OutputEvent::Fault(Fault::Malformed) => {
                let _ = lines.send(config.format.malformed().to_string());
            }
        }
    }
    Ok(())
}
