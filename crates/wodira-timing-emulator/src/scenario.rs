//! Race scenarios: course (timing points, splits, legs), field (categories,
//! waves) and behaviour knobs. Built-in profiles cover the usual event types;
//! anything else can be described in a TOML file.

use std::collections::BTreeMap;

use anyhow::{Context, bail};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Discipline {
    /// Road running: mass start, km splits.
    Road,
    /// Trail/ultra: aid stations, slow variable pace, DNFs, cut-offs.
    Trail,
    /// Cycling circuit: laps over one line, bunch finishes.
    Cycling,
    /// Hybrid fitness race (HYROX-style format): 8 × (1 km run + station),
    /// heats, roxzone mats crossed repeatedly.
    Hybrid,
    /// Swim / T1 / bike / T2 / run.
    Triathlon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegKind {
    Run,
    Bike,
    Swim,
    /// Fixed-effort workout station (time-based).
    Station,
    Transition,
}

/// Effort leading to a split.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leg {
    pub kind: LegKind,
    #[serde(default)]
    pub distance_m: Option<u32>,
    /// Typical duration for an average participant (stations, transitions).
    #[serde(default)]
    pub nominal_secs: Option<u32>,
    /// Positive elevation (trail): slows the leg.
    #[serde(default)]
    pub elevation_gain_m: Option<u32>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitKind {
    Start,
    Split,
    Finish,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimingPoint {
    pub id: String,
    pub name: String,
    /// Antennas/mats at this point (reads report one of them).
    #[serde(default = "two")]
    pub antennas: u32,
}

fn two() -> u32 {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Split {
    pub id: String,
    pub name: String,
    pub timing_point: String,
    #[serde(default = "one")]
    pub lap: u32,
    pub kind: SplitKind,
    #[serde(default)]
    pub distance_m: Option<u32>,
    /// Leg from the previous split to this one (none for the start).
    #[serde(default)]
    pub leg: Option<Leg>,
    /// Participants still on course later than this (seconds after their
    /// gun) are pulled out (trail cut-off).
    #[serde(default)]
    pub cutoff_secs: Option<u32>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    #[serde(default)]
    pub gender: Option<String>,
    /// Share of the field (weights, normalised).
    pub share: f64,
    /// Time multiplier: 1.0 average, < 1 faster.
    #[serde(default = "unit_f64")]
    pub pace_factor: f64,
    /// Members per entry (2 for doubles/pairs; they share one chip/bib).
    #[serde(default)]
    pub team_size: Option<u32>,
}

fn unit_f64() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    pub id: String,
    /// Gun time offset from the scenario start.
    pub offset_secs: u32,
    /// Seconds for the whole wave to cross the start mat.
    #[serde(default)]
    pub crossing_spread_secs: u32,
    /// Categories in this wave; empty = assigned round-robin by capacity.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Maximum entries (heats); `None` = unlimited.
    #[serde(default)]
    pub capacity: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ChipFormat {
    /// 96-bit EPC (UHF passive, Impinj readers), hex.
    Epc,
    /// Reusable RACE RESULT-style alphanumeric transponder code.
    Transponder,
    /// Disposable tag programmed with the bib number.
    Bib,
    /// MYLAPS ProChip/BibTag code: two letters + five digits (7 characters).
    Mylaps,
    /// Ipico tag id: 12 hex digits (`058000…`).
    Ipico,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Behaviour {
    /// Extra reads of the same crossing (bounces), probability per crossing.
    #[serde(default = "d_bounce")]
    pub bounce_rate: f64,
    #[serde(default = "d_dns")]
    pub dns_rate: f64,
    #[serde(default = "d_dnf")]
    pub dnf_rate: f64,
    /// Missed reads (participant crosses, nothing is read).
    #[serde(default = "d_miss")]
    pub miss_rate: f64,
    /// Unregistered chips crossing ("ghosts"), per crossing.
    #[serde(default)]
    pub ghost_rate: f64,
    /// Standard deviation of participant ability (time multiplier).
    #[serde(default = "d_spread")]
    pub ability_sd: f64,
    /// Cycling: riders arriving within this many seconds of a group's head
    /// are absorbed into the bunch (drafting).
    #[serde(default)]
    pub bunch_gap_secs: Option<f64>,
}

fn d_bounce() -> f64 {
    0.25
}
fn d_dns() -> f64 {
    0.02
}
fn d_dnf() -> f64 {
    0.01
}
fn d_miss() -> f64 {
    0.002
}
fn d_spread() -> f64 {
    0.12
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            bounce_rate: d_bounce(),
            dns_rate: d_dns(),
            dnf_rate: d_dnf(),
            miss_rate: d_miss(),
            ghost_rate: 0.0,
            ability_sd: d_spread(),
            bunch_gap_secs: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub discipline: Discipline,
    /// IANA zone of the timing equipment clocks.
    pub timezone: String,
    /// Local start of the first wave (`YYYY-MM-DDTHH:MM:SS`). Default: now.
    #[serde(default)]
    pub start: Option<String>,
    pub participants: u32,
    #[serde(default = "d_seed")]
    pub seed: u64,
    pub chip_format: ChipFormat,
    pub timing_points: Vec<TimingPoint>,
    pub splits: Vec<Split>,
    pub categories: Vec<Category>,
    pub waves: Vec<Wave>,
    #[serde(default)]
    pub behaviour: Behaviour,
    /// Minimum seconds between two laps on the same mat (setup export).
    #[serde(default = "d_min_lap")]
    pub min_lap_secs: u32,
}

fn d_seed() -> u64 {
    42
}
fn d_min_lap() -> u32 {
    10
}

impl Scenario {
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        let s: Scenario = toml::from_str(text).with_context(|| t("err.invalid_toml"))?;
        s.validate()?;
        Ok(s)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.splits.is_empty() {
            bail!(t("err.no_splits"));
        }
        for s in &self.splits {
            if !self.timing_points.iter().any(|t| t.id == s.timing_point) {
                bail!(tf("err.unknown_tp", &[&s.id, &s.timing_point]));
            }
        }
        if self.splits.first().map(|s| s.kind) != Some(SplitKind::Start) {
            bail!(t("err.first_split"));
        }
        if self.splits.last().map(|s| s.kind) != Some(SplitKind::Finish) {
            bail!(t("err.last_split"));
        }
        if self.splits.iter().skip(1).any(|s| s.leg.is_none()) {
            bail!(t("err.leg_needed"));
        }
        if self.categories.is_empty() || self.waves.is_empty() {
            bail!(t("err.need_cat_wave"));
        }
        self.zone()?;
        Ok(())
    }

    pub fn zone(&self) -> anyhow::Result<Tz> {
        self.timezone.parse::<Tz>().map_err(|_| anyhow::anyhow!(tf("err.timezone", &[&self.timezone])))
    }

    /// UTC instant of the scenario start (first wave gun at offset 0).
    pub fn start_utc(&self) -> anyhow::Result<DateTime<Utc>> {
        match &self.start {
            None => {
                let now = Utc::now();
                // Round to the next whole second for readable times.
                Ok(DateTime::from_timestamp(now.timestamp() + 1, 0).unwrap_or(now))
            }
            Some(local) => {
                let naive = NaiveDateTime::parse_from_str(local, "%Y-%m-%dT%H:%M:%S")
                    .with_context(|| tf("err.start_format", &[&local]))?;
                self.zone()?
                    .from_local_datetime(&naive)
                    .earliest()
                    .map(|t| t.with_timezone(&Utc))
                    .with_context(|| t("err.dst_gap"))
            }
        }
    }

    /// Course + gun times as JSON, the neutral "race setup" document the
    /// emulator shares with consumers (timing points, ordered splits, gun
    /// times per wave).
    pub fn setup_json(&self, start: DateTime<Utc>) -> serde_json::Value {
        let gun_times: BTreeMap<String, String> = self
            .waves
            .iter()
            .map(|w| {
                let t = start + chrono::Duration::seconds(i64::from(w.offset_secs));
                (w.id.clone(), t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            })
            .collect();
        serde_json::json!({
            "name": self.name,
            "discipline": self.discipline,
            "timing_points": self.timing_points.iter().map(|t| serde_json::json!({"id": t.id, "name": t.name})).collect::<Vec<_>>(),
            "splits": self.splits.iter().map(|s| serde_json::json!({
                "id": s.id, "name": s.name, "timing_point": s.timing_point, "lap": s.lap,
                "kind": s.kind, "distance_m": s.distance_m,
            })).collect::<Vec<_>>(),
            "gun_times": gun_times,
            "timing_mode": if matches!(self.discipline, Discipline::Road | Discipline::Trail) { "gun" } else { "chip" },
            "min_lap_secs": self.min_lap_secs,
        })
    }
}

/// Knobs for built-in profiles.
#[derive(Debug, Clone)]
pub struct ProfileOptions {
    pub participants: Option<u32>,
    /// Main distance in km (road/trail), circuit length (cycling).
    pub distance_km: Option<f64>,
    pub laps: Option<u32>,
    pub seed: u64,
    pub timezone: String,
    pub start: Option<String>,
    pub chip_format: Option<ChipFormat>,
}

impl Default for ProfileOptions {
    fn default() -> Self {
        Self {
            participants: None,
            distance_km: None,
            laps: None,
            seed: 42,
            timezone: "Europe/Madrid".into(),
            start: None,
            chip_format: None,
        }
    }
}

fn tp(id: &str, name: &str, antennas: u32) -> TimingPoint {
    TimingPoint { id: id.into(), name: name.into(), antennas }
}

fn leg(kind: LegKind, distance_m: Option<u32>, nominal_secs: Option<u32>) -> Option<Leg> {
    Some(Leg { kind, distance_m, nominal_secs, elevation_gain_m: None, label: None })
}

fn cat(id: &str, gender: &str, share: f64, pace: f64) -> Category {
    Category { id: id.into(), gender: Some(gender.into()), share, pace_factor: pace, team_size: None }
}

fn age_groups() -> Vec<Category> {
    vec![
        cat("SEN-M", "M", 0.22, 0.97),
        cat("SEN-F", "F", 0.14, 1.08),
        cat("M40", "M", 0.20, 1.00),
        cat("F40", "F", 0.12, 1.10),
        cat("M50", "M", 0.12, 1.07),
        cat("F50", "F", 0.07, 1.17),
        cat("M60", "M", 0.05, 1.18),
        cat("F60", "F", 0.03, 1.28),
        cat("JUN-M", "M", 0.03, 0.99),
        cat("JUN-F", "F", 0.02, 1.09),
    ]
}

pub fn builtin(discipline: Discipline, o: &ProfileOptions) -> Scenario {
    let start = |kind| Split {
        id: "START".into(),
        name: "Salida".into(),
        timing_point: "START".into(),
        lap: 1,
        kind,
        distance_m: Some(0),
        leg: None,
        cutoff_secs: None,
    };
    let mut s = match discipline {
        Discipline::Road => {
            let km = o.distance_km.unwrap_or(10.0);
            let total = (km * 1000.0).round() as u32;
            let mut timing_points = vec![tp("START", "Salida", 2)];
            let mut splits = vec![start(SplitKind::Start)];
            let step = if km > 10.0 { 5000 } else { (total / 2).max(1000) };
            let mut d = step;
            while d < total {
                let id = format!("KM{}", d / 1000);
                timing_points.push(tp(&id, &format!("Km {}", d / 1000), 2));
                splits.push(Split {
                    id: id.clone(),
                    name: format!("Km {}", d / 1000),
                    timing_point: id,
                    lap: 1,
                    kind: SplitKind::Split,
                    distance_m: Some(d),
                    leg: leg(LegKind::Run, Some(step), None),
                    cutoff_secs: None,
                });
                d += step;
            }
            let last_leg = total - (d - step);
            timing_points.push(tp("FINISH", "Meta", 4));
            splits.push(Split {
                id: "FINISH".into(),
                name: "Meta".into(),
                timing_point: "FINISH".into(),
                lap: 1,
                kind: SplitKind::Finish,
                distance_m: Some(total),
                leg: leg(LegKind::Run, Some(last_leg), None),
                cutoff_secs: None,
            });
            let n = o.participants.unwrap_or(1500);
            Scenario {
                name: format!("Carrera {km} km"),
                discipline,
                timezone: o.timezone.clone(),
                start: o.start.clone(),
                participants: n,
                seed: o.seed,
                chip_format: o.chip_format.unwrap_or(ChipFormat::Bib),
                timing_points,
                splits,
                categories: age_groups(),
                waves: vec![
                    Wave {
                        id: "A".into(),
                        offset_secs: 0,
                        crossing_spread_secs: (n / 6).max(10),
                        categories: vec![],
                        capacity: Some(n / 2),
                    },
                    Wave {
                        id: "B".into(),
                        offset_secs: 300,
                        crossing_spread_secs: (n / 6).max(10),
                        categories: vec![],
                        capacity: None,
                    },
                ],
                behaviour: Behaviour::default(),
                min_lap_secs: 10,
            }
        }
        Discipline::Trail => {
            let km = o.distance_km.unwrap_or(42.0);
            let total = (km * 1000.0).round() as u32;
            let stations = 4u32;
            let mut timing_points = vec![tp("START", "Salida", 2)];
            let mut splits = vec![start(SplitKind::Start)];
            let names = ["Collado", "Refugio", "Pico", "Barranco", "Fuente", "Ermita"];
            for i in 1..=stations {
                let d = total * i / (stations + 1);
                let id = format!("AV{i}");
                let name = format!("Avituallamiento {} ({})", i, names[(i as usize - 1) % names.len()]);
                timing_points.push(tp(&id, &name, 1));
                splits.push(Split {
                    id: id.clone(),
                    name,
                    timing_point: id,
                    lap: 1,
                    kind: SplitKind::Split,
                    distance_m: Some(d),
                    leg: Some(Leg {
                        kind: LegKind::Run,
                        distance_m: Some(total / (stations + 1)),
                        nominal_secs: None,
                        elevation_gain_m: Some(if i % 2 == 1 { 700 } else { 250 }),
                        label: None,
                    }),
                    // Generous cut-off: 1 h per 6 km + 1 h.
                    cutoff_secs: Some(3600 + d * 600 / 1000),
                });
            }
            timing_points.push(tp("FINISH", "Meta", 2));
            splits.push(Split {
                id: "FINISH".into(),
                name: "Meta".into(),
                timing_point: "FINISH".into(),
                lap: 1,
                kind: SplitKind::Finish,
                distance_m: Some(total),
                leg: Some(Leg {
                    kind: LegKind::Run,
                    distance_m: Some(total / (stations + 1)),
                    nominal_secs: None,
                    elevation_gain_m: Some(150),
                    label: None,
                }),
                cutoff_secs: None,
            });
            Scenario {
                name: format!("Trail {km} km"),
                discipline,
                timezone: o.timezone.clone(),
                start: o.start.clone(),
                participants: o.participants.unwrap_or(400),
                seed: o.seed,
                chip_format: o.chip_format.unwrap_or(ChipFormat::Transponder),
                timing_points,
                splits,
                categories: age_groups(),
                waves: vec![Wave {
                    id: "A".into(),
                    offset_secs: 0,
                    crossing_spread_secs: 40,
                    categories: vec![],
                    capacity: None,
                }],
                behaviour: Behaviour { dnf_rate: 0.08, ability_sd: 0.18, ..Behaviour::default() },
                min_lap_secs: 10,
            }
        }
        Discipline::Cycling => {
            let circuit_m = (o.distance_km.unwrap_or(6.0) * 1000.0).round() as u32;
            let laps = o.laps.unwrap_or(10).max(1);
            let mut splits = vec![Split {
                id: "START".into(),
                name: "Salida".into(),
                timing_point: "LINE".into(),
                lap: 1,
                kind: SplitKind::Start,
                distance_m: Some(0),
                leg: None,
                cutoff_secs: None,
            }];
            for lap in 1..=laps {
                splits.push(Split {
                    id: format!("LAP{lap}"),
                    name: if lap == laps { "Meta".into() } else { format!("Vuelta {lap}") },
                    timing_point: "LINE".into(),
                    lap: lap + 1,
                    kind: if lap == laps { SplitKind::Finish } else { SplitKind::Split },
                    distance_m: Some(circuit_m * lap),
                    leg: leg(LegKind::Bike, Some(circuit_m), None),
                    cutoff_secs: None,
                });
            }
            Scenario {
                name: format!("Criterium {laps} × {:.1} km", f64::from(circuit_m) / 1000.0),
                discipline,
                timezone: o.timezone.clone(),
                start: o.start.clone(),
                participants: o.participants.unwrap_or(120),
                seed: o.seed,
                chip_format: o.chip_format.unwrap_or(ChipFormat::Transponder),
                timing_points: vec![tp("LINE", "Línea de meta", 2)],
                splits,
                categories: vec![
                    cat("ELITE", "M", 0.35, 0.94),
                    cat("SUB23", "M", 0.20, 0.97),
                    cat("MASTER30", "M", 0.20, 1.00),
                    cat("MASTER40", "M", 0.15, 1.03),
                    cat("FEMENINA", "F", 0.10, 1.08),
                ],
                waves: vec![Wave {
                    id: "A".into(),
                    offset_secs: 0,
                    crossing_spread_secs: 8,
                    categories: vec![],
                    capacity: None,
                }],
                behaviour: Behaviour {
                    dns_rate: 0.03,
                    dnf_rate: 0.10,
                    ability_sd: 0.05,
                    bunch_gap_secs: Some(12.0),
                    ..Behaviour::default()
                },
                min_lap_secs: 60,
            }
        }
        Discipline::Hybrid => {
            // 8 × (1 km run → roxzone in → station → roxzone out), finish
            // after the last station. Mats: START, ROXIN, ROXOUT, FINISH.
            let stations: [(&str, u32); 8] = [
                ("SkiErg 1000 m", 270),
                ("Sled push 50 m", 210),
                ("Sled pull 50 m", 300),
                ("Burpee broad jumps 80 m", 330),
                ("Row 1000 m", 280),
                ("Farmers carry 200 m", 130),
                ("Sandbag lunges 100 m", 300),
                ("Wall balls 100", 360),
            ];
            let mut splits = vec![start(SplitKind::Start)];
            for (i, (station, secs)) in stations.iter().enumerate() {
                let n = i as u32 + 1;
                splits.push(Split {
                    id: format!("RUN{n}"),
                    name: format!("Run {n}"),
                    timing_point: "ROXIN".into(),
                    lap: n,
                    kind: SplitKind::Split,
                    distance_m: Some(1000 * n),
                    leg: leg(LegKind::Run, Some(1000), None),
                    cutoff_secs: None,
                });
                let last = n == 8;
                splits.push(Split {
                    id: if last { "FINISH".into() } else { format!("ST{n}") },
                    name: if last { format!("Meta ({station})") } else { (*station).into() },
                    timing_point: if last { "FINISH".into() } else { "ROXOUT".into() },
                    lap: if last { 1 } else { n },
                    kind: if last { SplitKind::Finish } else { SplitKind::Split },
                    distance_m: None,
                    leg: Some(Leg {
                        kind: LegKind::Station,
                        distance_m: None,
                        nominal_secs: Some(*secs + 25),
                        elevation_gain_m: None,
                        label: Some((*station).into()),
                    }),
                    cutoff_secs: None,
                });
            }
            let n = o.participants.unwrap_or(240);
            let heat = 20;
            let heats = n.div_ceil(heat);
            Scenario {
                name: "Hybrid race (8 × 1 km + 8 estaciones)".into(),
                discipline,
                timezone: o.timezone.clone(),
                start: o.start.clone(),
                participants: n,
                seed: o.seed,
                chip_format: o.chip_format.unwrap_or(ChipFormat::Epc),
                timing_points: vec![
                    tp("START", "Salida", 1),
                    tp("ROXIN", "Roxzone entrada", 2),
                    tp("ROXOUT", "Roxzone salida", 2),
                    tp("FINISH", "Meta", 2),
                ],
                splits,
                categories: vec![
                    cat("OPEN-M", "M", 0.34, 1.00),
                    cat("OPEN-F", "F", 0.26, 1.12),
                    cat("PRO-M", "M", 0.08, 0.82),
                    cat("PRO-F", "F", 0.05, 0.92),
                    Category { team_size: Some(2), ..cat("DOUBLES-MIX", "X", 0.17, 0.95) },
                    Category { team_size: Some(2), ..cat("DOUBLES-M", "M", 0.10, 0.90) },
                ],
                waves: (0..heats)
                    .map(|h| Wave {
                        id: format!("H{:02}", h + 1),
                        offset_secs: h * 600,
                        crossing_spread_secs: 5,
                        categories: vec![],
                        capacity: Some(heat),
                    })
                    .collect(),
                behaviour: Behaviour { dns_rate: 0.01, dnf_rate: 0.01, ability_sd: 0.14, ..Behaviour::default() },
                min_lap_secs: 30,
            }
        }
        Discipline::Triathlon => {
            let points = vec![
                tp("START", "Salida natación", 1),
                tp("T1IN", "T1 entrada", 2),
                tp("T1OUT", "T1 salida", 2),
                tp("T2IN", "T2 entrada", 2),
                tp("T2OUT", "T2 salida", 2),
                tp("FINISH", "Meta", 2),
            ];
            let mk = |id: &str, name: &str, kind: SplitKind, l: Option<Leg>, d: u32| Split {
                id: id.into(),
                name: name.into(),
                timing_point: id.into(),
                lap: 1,
                kind,
                distance_m: Some(d),
                leg: l,
                cutoff_secs: None,
            };
            let splits = vec![
                start(SplitKind::Start),
                mk("T1IN", "Fin natación", SplitKind::Split, leg(LegKind::Swim, Some(1500), None), 1500),
                mk("T1OUT", "Salida T1", SplitKind::Split, leg(LegKind::Transition, None, Some(120)), 1500),
                mk("T2IN", "Fin ciclismo", SplitKind::Split, leg(LegKind::Bike, Some(40_000), None), 41_500),
                mk("T2OUT", "Salida T2", SplitKind::Split, leg(LegKind::Transition, None, Some(75)), 41_500),
                mk("FINISH", "Meta", SplitKind::Finish, leg(LegKind::Run, Some(10_000), None), 51_500),
            ];
            Scenario {
                name: "Triatlón olímpico".into(),
                discipline,
                timezone: o.timezone.clone(),
                start: o.start.clone(),
                participants: o.participants.unwrap_or(300),
                seed: o.seed,
                chip_format: o.chip_format.unwrap_or(ChipFormat::Transponder),
                timing_points: points,
                splits,
                categories: age_groups(),
                waves: vec![
                    Wave {
                        id: "M".into(),
                        offset_secs: 0,
                        crossing_spread_secs: 20,
                        categories: vec!["SEN-M".into(), "M40".into(), "M50".into(), "M60".into(), "JUN-M".into()],
                        capacity: None,
                    },
                    Wave {
                        id: "F".into(),
                        offset_secs: 600,
                        crossing_spread_secs: 20,
                        categories: vec!["SEN-F".into(), "F40".into(), "F50".into(), "F60".into(), "JUN-F".into()],
                        capacity: None,
                    },
                ],
                behaviour: Behaviour { dnf_rate: 0.03, ..Behaviour::default() },
                min_lap_secs: 20,
            }
        }
    };
    if let Some(n) = o.participants {
        s.participants = n;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_profile_is_valid() {
        for d in [Discipline::Road, Discipline::Trail, Discipline::Cycling, Discipline::Hybrid, Discipline::Triathlon] {
            let s = builtin(d, &ProfileOptions::default());
            s.validate().unwrap_or_else(|e| panic!("{d:?}: {e}"));
        }
    }

    #[test]
    fn hybrid_reuses_roxzone_mats_with_laps() {
        let s = builtin(Discipline::Hybrid, &ProfileOptions::default());
        let roxin: Vec<u32> = s.splits.iter().filter(|x| x.timing_point == "ROXIN").map(|x| x.lap).collect();
        assert_eq!(roxin, (1..=8).collect::<Vec<_>>());
        assert_eq!(s.splits.len(), 1 + 16);
        assert_eq!(s.waves.len(), 12, "240 athletes in heats of 20");
    }

    #[test]
    fn bundled_example_scenario_is_valid() {
        let s = Scenario::from_toml(include_str!("../scenarios/club-5k.toml")).unwrap();
        assert_eq!((s.name.as_str(), s.seed, s.splits.len()), ("Club 5K", 7, 3));
    }

    #[test]
    fn toml_round_trip() {
        let s = builtin(Discipline::Road, &ProfileOptions { distance_km: Some(21.0975), ..Default::default() });
        let text = toml::to_string(&s).unwrap();
        assert_eq!(Scenario::from_toml(&text).unwrap(), s);
    }

    #[test]
    fn setup_json_has_gun_times() {
        let s = builtin(
            Discipline::Road,
            &ProfileOptions { start: Some("2026-12-05T09:00:00".into()), ..Default::default() },
        );
        let start = s.start_utc().unwrap();
        let json = s.setup_json(start);
        assert_eq!(json["gun_times"]["A"], "2026-12-05T08:00:00.000Z");
        assert_eq!(json["gun_times"]["B"], "2026-12-05T08:05:00.000Z");
        assert_eq!(json["splits"].as_array().unwrap().last().unwrap()["kind"], "finish");
    }
}
