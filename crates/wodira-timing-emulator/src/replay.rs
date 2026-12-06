//! File replay (RF-EMU-02): re-emit recorded reads keeping their original
//! spacing, through any output.

use anyhow::{Context, bail};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use wodira_timing_protocols::delimited::{DelimitedConfig, DelimitedParser, LineOutcome, RawTimestamp};
use wodira_timing_protocols::impinj::ImpinjMessage;
use wodira_timing_protocols::race_result::{DecoderLine, Passing};

use crate::i18n::{t, tf};
use crate::simulate::{Crossing, CrossingKind, Simulation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ReplayFormat {
    /// Standard CSV (`bib,tag,timestamp,antenna,rssi_dbm`).
    Csv,
    /// RACE RESULT passing records (with or without `#P;`).
    Rr,
    /// Impinj IoT events, one JSON per line.
    Jsonl,
}

pub struct ReplayOptions {
    pub format: ReplayFormat,
    pub timing_point: String,
    pub zone: Tz,
    /// Date for RACE RESULT records without GPS (`0000-00-0N`).
    pub race_date: NaiveDate,
    /// Re-base timestamps so the first read happens now.
    pub shift_to_now: bool,
}

pub fn load(text: &str, o: &ReplayOptions) -> anyhow::Result<Simulation> {
    let mut reads: Vec<(DateTime<Utc>, String, String, u32, f64)> = Vec::new(); // ts, bib, chip, antenna, rssi
    let mut skipped = 0usize;
    match o.format {
        ReplayFormat::Csv => {
            let mut parser = DelimitedParser::new(DelimitedConfig::standard_csv());
            for line in text.lines() {
                match parser.parse_line(line) {
                    Ok(LineOutcome::Record(r)) => {
                        let ts = match r.timestamp {
                            RawTimestamp::Utc(t) => t,
                            other => other.resolve(&o.zone, o.race_date).with_context(|| t("err.unresolvable_time"))?,
                        };
                        let chip = r.tag.clone().or(r.bib.clone()).unwrap_or_default();
                        let antenna = r.antenna.and_then(|a| a.parse().ok()).unwrap_or(1);
                        reads.push((ts, r.bib.unwrap_or_default(), chip, antenna, r.rssi_dbm.unwrap_or(-60.0)));
                    }
                    Ok(LineOutcome::Skipped) => {}
                    Err(_) => skipped += 1,
                }
            }
        }
        ReplayFormat::Rr => {
            for line in text.lines() {
                let passing = match DecoderLine::parse(line) {
                    Ok(DecoderLine::Passing(p) | DecoderLine::PushedPassing(p)) => p,
                    Ok(_) => continue,
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                };
                let p: Passing = passing;
                let local = p.date.resolve(o.race_date).and_time(p.time);
                let ts = o.zone.from_local_datetime(&local).earliest().with_context(|| t("err.unresolvable_time"))?;
                let bib = if p.code_looks_like_bib() { p.code.clone() } else { String::new() };
                let antenna = p.antenna().and_then(|a| a.parse().ok()).unwrap_or(1);
                reads.push((ts.with_timezone(&Utc), bib, p.code.clone(), antenna, p.max_rssi.unwrap_or(-60.0)));
            }
        }
        ReplayFormat::Jsonl => {
            for line in text.lines() {
                match ImpinjMessage::parse(line) {
                    Ok(ImpinjMessage::TagInventory { event, tag }) => {
                        let Some(epc) = tag.epc_hex() else {
                            skipped += 1;
                            continue;
                        };
                        let ts = tag.last_seen_time.unwrap_or(event.timestamp);
                        reads.push((
                            ts,
                            String::new(),
                            epc,
                            tag.antenna_port.unwrap_or(1),
                            tag.peak_rssi_dbm().unwrap_or(-60.0),
                        ));
                    }
                    Ok(_) => {}
                    Err(_) => skipped += 1,
                }
            }
        }
    }
    if reads.is_empty() {
        bail!(tf("err.no_reads", &[&skipped]));
    }
    if skipped > 0 {
        tracing::warn!(skipped, "replay input lines skipped");
    }
    reads.sort_by_key(|r| r.0);
    let first = reads[0].0;
    let start = if o.shift_to_now { Utc::now() } else { first };
    let crossings = reads
        .into_iter()
        .map(|(ts, bib, chip, antenna, rssi_dbm)| Crossing {
            t_ms: (ts - first).num_milliseconds(),
            bib,
            chip,
            timing_point: o.timing_point.clone(),
            split_id: String::new(),
            antenna,
            rssi_dbm,
            kind: CrossingKind::Passing,
        })
        .collect();
    Ok(Simulation { start, participants: Vec::new(), crossings })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(format: ReplayFormat) -> ReplayOptions {
        ReplayOptions {
            format,
            timing_point: "FINISH".into(),
            zone: chrono_tz::Europe::Madrid,
            race_date: NaiveDate::from_ymd_opt(2026, 12, 5).unwrap(),
            shift_to_now: false,
        }
    }

    #[test]
    fn replays_rr_and_keeps_spacing() {
        let text = "1;999;0000-00-00;12:30:45.492;888;4;-65.430000;c23fef;0;;;;;;;;D-4476\r\n\
                    #P;2;1000;0000-00-00;12:30:47.000;888;4;-60.000000;c23fef;0;;;;;;;;D-4476\r\n\
                    garbage\r\n";
        let sim = load(text, &opts(ReplayFormat::Rr)).unwrap();
        assert_eq!(sim.crossings.len(), 2);
        assert_eq!(sim.crossings[1].t_ms, 1508);
        assert_eq!(sim.start.to_rfc3339(), "2026-12-05T11:30:45.492+00:00");
    }

    #[test]
    fn replays_csv_and_jsonl() {
        let csv = "bib,tag,timestamp,antenna,rssi_dbm\n1,,2026-12-05T10:00:00.000Z,1,-50\n,ABCD,2026-12-05T10:00:02.500Z,2,-61.5\n";
        let sim = load(csv, &opts(ReplayFormat::Csv)).unwrap();
        assert_eq!(sim.crossings[1].chip, "ABCD");
        assert_eq!(sim.crossings[1].t_ms, 2500);
        let jsonl = r#"{"timestamp":"2026-02-26T17:13:37.432087177Z","eventType":"tagInventory","tagInventoryEvent":{"epc":"ikUCJA==","antennaPort":3,"peakRssiCdbm":-7400}}"#;
        let sim = load(jsonl, &opts(ReplayFormat::Jsonl)).unwrap();
        assert_eq!(sim.crossings[0].chip, "8A450224");
        assert!(load("", &opts(ReplayFormat::Jsonl)).is_err());
    }
}
