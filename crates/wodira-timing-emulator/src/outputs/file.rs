//! Incremental file output (RF-EMU-07): appends one line per read, like
//! timing software exports or a decoder's passing file.

use std::path::PathBuf;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use wodira_timing_protocols::delimited::{DelimitedConfig, format_standard_csv};
use wodira_timing_protocols::race_result::{CRLF, MAX_SUPPORTED_PROTOCOL};

use super::{DeviceProfile, Fault, OutputEvent, malformed_json, malformed_race_result, to_impinj, to_race_result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    /// `bib,tag,timestamp,antenna,rssi_dbm` with header.
    Csv,
    /// RACE RESULT passing records, CRLF.
    RaceResult,
    /// Impinj IoT events, one JSON per line.
    Jsonl,
}

#[derive(Clone)]
pub struct FileConfig {
    pub path: PathBuf,
    pub format: FileFormat,
    pub device: DeviceProfile,
    /// Write each line in two flushes (tests readers that see half lines).
    pub split_writes: bool,
}

pub async fn run(config: FileConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let exists = tokio::fs::metadata(&config.path).await.map(|m| m.len() > 0).unwrap_or(false);
    let file = tokio::fs::OpenOptions::new().create(true).append(true).open(&config.path).await?;
    // Buffered: flushed whenever the queue is empty, so a live tail sees
    // each read at once while a fast run is not one syscall per line.
    let mut file = tokio::io::BufWriter::with_capacity(256 * 1024, file);
    if config.format == FileFormat::Csv && !exists {
        file.write_all(format!("{}\n", DelimitedConfig::STANDARD_CSV_HEADER).as_bytes()).await?;
    }
    tracing::info!(path = %config.path.display(), "appending reads to file");
    let mut passing_no = 0u64;
    let eol = if config.format == FileFormat::RaceResult { CRLF } else { "\n" };
    // Taken in batches: one wake-up per batch, not per read, when the
    // runner is far ahead (fast-forward).
    let mut batch = Vec::with_capacity(256);
    while rx.recv_many(&mut batch, 256).await > 0 {
        for event in batch.drain(..) {
            let line = match event {
                OutputEvent::Read(read) => match config.format {
                    FileFormat::Csv => {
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
                    FileFormat::RaceResult => {
                        passing_no += 1;
                        to_race_result(&read, passing_no, &config.device).to_line(MAX_SUPPORTED_PROTOCOL)
                    }
                    FileFormat::Jsonl => serde_json::to_string(&to_impinj(&read, &config.device))?,
                },
                OutputEvent::Fault(Fault::Malformed) => match config.format {
                    FileFormat::Csv => "1042,,yesterday-ish,1,loud".into(),
                    FileFormat::RaceResult => malformed_race_result().trim_start_matches("#P;").into(),
                    FileFormat::Jsonl => malformed_json(),
                },
                OutputEvent::Fault(Fault::Disconnect { .. }) => continue, // files have no link to cut
            };
            let full = format!("{line}{eol}");
            if config.split_writes && full.len() > 4 {
                let (a, b) = full.split_at(full.len() / 2);
                file.write_all(a.as_bytes()).await?;
                file.flush().await?;
                tokio::time::sleep(Duration::from_millis(150)).await;
                file.write_all(b.as_bytes()).await?;
            } else {
                file.write_all(full.as_bytes()).await?;
            }
        }
        if rx.is_empty() {
            file.flush().await?;
        }
    }
    file.flush().await?;
    Ok(())
}
