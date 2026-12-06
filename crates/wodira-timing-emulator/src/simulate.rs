//! Deterministic race generation: participants and every mat crossing.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};

use crate::prng::Prng;
use crate::scenario::{ChipFormat, Discipline, LegKind, Scenario};

#[derive(Debug, Clone, PartialEq)]
pub struct SimParticipant {
    pub bib: String,
    pub chip: String,
    pub name: String,
    pub category: String,
    pub gender: Option<String>,
    pub wave: String,
    /// Time multiplier actually used (lower = faster).
    pub ability: f64,
    pub dns: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossingKind {
    /// First read of a real crossing.
    Passing,
    /// Extra read of the same crossing (chip bounce).
    Bounce,
    /// Chip not in the start list.
    Ghost,
    /// Injected by hand from the console.
    Manual,
}

/// One read produced at a timing point.
#[derive(Debug, Clone, PartialEq)]
pub struct Crossing {
    /// Milliseconds since the scenario start.
    pub t_ms: i64,
    pub bib: String,
    pub chip: String,
    pub timing_point: String,
    /// Split this crossing realises (empty for ghosts/bounces it repeats).
    pub split_id: String,
    pub antenna: u32,
    pub rssi_dbm: f64,
    pub kind: CrossingKind,
}

#[derive(Debug, Clone)]
pub struct Simulation {
    pub start: DateTime<Utc>,
    pub participants: Vec<SimParticipant>,
    /// Sorted by `t_ms`.
    pub crossings: Vec<Crossing>,
}

impl Simulation {
    /// Participants list CSV: `bib,chips,name,category,gender,wave`.
    pub fn participants_csv(&self) -> String {
        let mut out = String::from("bib,chips,name,category,gender,wave\n");
        for p in &self.participants {
            let name = if p.name.contains(',') { format!("\"{}\"", p.name) } else { p.name.clone() };
            out.push_str(&format!(
                "{},{},{},{},{},{}\n",
                p.bib,
                p.chip,
                name,
                p.category,
                p.gender.clone().unwrap_or_default(),
                p.wave
            ));
        }
        out
    }

    pub fn duration_ms(&self) -> i64 {
        self.crossings.last().map_or(0, |c| c.t_ms)
    }

    pub fn participant(&self, bib: &str) -> Option<&SimParticipant> {
        self.participants.iter().find(|p| p.bib == bib)
    }
}

const FIRST_M: &[&str] = &[
    "Alejandro",
    "Daniel",
    "Pablo",
    "Javier",
    "Sergio",
    "Carlos",
    "David",
    "Jorge",
    "Rubén",
    "Iván",
    "Marc",
    "Hugo",
    "Álvaro",
    "Diego",
    "Raúl",
    "Andrés",
    "Iker",
    "Unai",
    "Pau",
    "Miguel",
];
const FIRST_F: &[&str] = &[
    "Lucía", "María", "Laura", "Paula", "Marta", "Sara", "Ana", "Carmen", "Elena", "Irene", "Nerea", "Alba",
    "Cristina", "Julia", "Andrea", "Ainhoa", "Claudia", "Noelia", "Rocío", "Silvia",
];
const SURNAMES: &[&str] = &[
    "García",
    "Martínez",
    "López",
    "Sánchez",
    "Pérez",
    "Gómez",
    "Martín",
    "Jiménez",
    "Ruiz",
    "Hernández",
    "Díaz",
    "Moreno",
    "Muñoz",
    "Álvarez",
    "Romero",
    "Navarro",
    "Torres",
    "Domínguez",
    "Vázquez",
    "Ramos",
    "Gil",
    "Serrano",
    "Molina",
    "Ortega",
    "Castro",
    "Rubio",
    "Marín",
    "Sanz",
    "Iglesias",
    "Garrido",
];

fn person(rng: &mut Prng, gender: Option<&str>) -> String {
    let female = match gender {
        Some("F") => true,
        Some("M") => false,
        _ => rng.chance(0.5),
    };
    let first = if female { rng.pick(FIRST_F) } else { rng.pick(FIRST_M) };
    format!("{first} {} {}", rng.pick(SURNAMES), rng.pick(SURNAMES))
}

fn chip_for(format: ChipFormat, bib: u32, rng: &mut Prng, used: &mut HashSet<String>) -> String {
    loop {
        let chip = match format {
            // 96-bit EPC: Impinj Monza-style prefix + random serial.
            ChipFormat::Epc => format!("E280{:08X}{:012X}", rng.next_u64() as u32, rng.next_u64() & 0xFFFF_FFFF_FFFF),
            // Reusable transponder code: five letters + two digits.
            ChipFormat::Transponder => {
                let letters: String = (0..5).map(|_| (b'A' + rng.below(26) as u8) as char).collect();
                format!("{letters}{:02}", rng.below(100))
            }
            ChipFormat::Bib => bib.to_string(),
            ChipFormat::Mylaps => {
                let letters: String = (0..2).map(|_| (b'A' + rng.below(26) as u8) as char).collect();
                format!("{letters}{:05}", rng.below(100_000))
            }
            ChipFormat::Ipico => format!("058000{:06x}", rng.below(0x100_0000)),
        };
        if used.insert(chip.clone()) {
            return chip;
        }
    }
}

/// Seconds per km for an average participant, by leg type.
fn base_secs_per_km(discipline: Discipline, kind: LegKind) -> f64 {
    match (discipline, kind) {
        (Discipline::Trail, LegKind::Run) => 480.0,
        (Discipline::Hybrid, LegKind::Run) => 290.0,
        (Discipline::Triathlon, LegKind::Run) => 310.0,
        (_, LegKind::Run) => 300.0,
        (_, LegKind::Bike) => 3600.0 / 36.0,
        (_, LegKind::Swim) => 1050.0,
        (_, LegKind::Station | LegKind::Transition) => 0.0,
    }
}

pub fn simulate(s: &Scenario) -> anyhow::Result<Simulation> {
    s.validate()?;
    let start = s.start_utc()?;
    let root = Prng::new(s.seed);
    let mut rng_people = root.fork("participants");
    let mut rng_race = root.fork("race");
    let mut rng_reads = root.fork("reads");

    // --- Field -------------------------------------------------------------
    let shares: Vec<f64> = s.categories.iter().map(|c| c.share.max(0.0)).collect();
    let mut drafts: Vec<(usize, f64, String)> = Vec::new(); // category idx, ability, wave
    let mut wave_fill: BTreeMap<String, u32> = BTreeMap::new();
    for _ in 0..s.participants {
        let ci = rng_people.weighted(&shares);
        let category = &s.categories[ci];
        let ability = (rng_people.normal(1.0, s.behaviour.ability_sd).clamp(0.6, 1.9)) * category.pace_factor.max(0.1);
        let wave = s
            .waves
            .iter()
            .find(|w| w.categories.contains(&category.id))
            .or_else(|| {
                s.waves.iter().find(|w| {
                    w.categories.is_empty()
                        && w.capacity.is_none_or(|cap| wave_fill.get(&w.id).copied().unwrap_or(0) < cap)
                })
            })
            .unwrap_or_else(|| s.waves.last().expect("validated"));
        *wave_fill.entry(wave.id.clone()).or_default() += 1;
        drafts.push((ci, ability, wave.id.clone()));
    }
    // Bibs follow wave order, as on a real start list.
    let wave_order: Vec<&str> = s.waves.iter().map(|w| w.id.as_str()).collect();
    drafts.sort_by_key(|(_, _, w)| wave_order.iter().position(|x| x == w).unwrap_or(usize::MAX));
    let mut used_chips = HashSet::new();
    let participants: Vec<SimParticipant> = drafts
        .into_iter()
        .enumerate()
        .map(|(i, (ci, ability, wave))| {
            let category = &s.categories[ci];
            let bib = i as u32 + 1;
            let name = match category.team_size {
                Some(n) if n > 1 => {
                    (0..n).map(|_| person(&mut rng_people, category.gender.as_deref())).collect::<Vec<_>>().join(" / ")
                }
                _ => person(&mut rng_people, category.gender.as_deref()),
            };
            SimParticipant {
                bib: bib.to_string(),
                chip: chip_for(s.chip_format, bib, &mut rng_people, &mut used_chips),
                name,
                category: category.id.clone(),
                gender: category.gender.clone(),
                wave,
                ability,
                dns: rng_people.chance(s.behaviour.dns_rate),
            }
        })
        .collect();

    // --- Race ----------------------------------------------------------------
    // Start-mat crossing order inside each wave follows ability (fast at front).
    let mut at: Vec<Option<f64>> = vec![None; participants.len()]; // seconds since scenario start
    let mut gun: Vec<f64> = vec![0.0; participants.len()];
    let mut dnf_after: Vec<usize> = vec![usize::MAX; participants.len()];
    for w in &s.waves {
        let mut members: Vec<usize> =
            participants.iter().enumerate().filter(|(_, p)| p.wave == w.id && !p.dns).map(|(i, _)| i).collect();
        members.sort_by(|a, b| participants[*a].ability.total_cmp(&participants[*b].ability));
        let n = members.len().max(1) as f64;
        for (rank, i) in members.into_iter().enumerate() {
            let spread = f64::from(w.crossing_spread_secs);
            gun[i] = f64::from(w.offset_secs);
            at[i] = Some(gun[i] + spread * (rank as f64 / n) * 0.85 + rng_race.range(0.0, spread * 0.15 + 0.3));
            if rng_race.chance(s.behaviour.dnf_rate) {
                dnf_after[i] = 1 + rng_race.below((s.splits.len() - 1) as u64) as usize;
            }
        }
    }

    let mut crossings = Vec::new();
    let tps: BTreeMap<&str, u32> = s.timing_points.iter().map(|t| (t.id.as_str(), t.antennas.max(1))).collect();
    let emit = |i: usize, t: f64, split: &crate::scenario::Split, rng: &mut Prng, out: &mut Vec<Crossing>| {
        let p = &participants[i];
        if rng.chance(s.behaviour.miss_rate) {
            return;
        }
        let antennas = tps[split.timing_point.as_str()];
        let read_at = t + rng.range(0.0, 0.25);
        let mut push = |t: f64, kind: CrossingKind, rng: &mut Prng, chip: &str, bib: &str| {
            out.push(Crossing {
                t_ms: (t * 1000.0).round() as i64,
                bib: bib.to_string(),
                chip: chip.to_string(),
                timing_point: split.timing_point.clone(),
                split_id: split.id.clone(),
                antenna: 1 + rng.below(u64::from(antennas)) as u32,
                rssi_dbm: (rng.normal(-58.0, 6.0) * 10.0).round() / 10.0,
                kind,
            });
        };
        push(read_at, CrossingKind::Passing, rng, &p.chip, &p.bib);
        if rng.chance(s.behaviour.bounce_rate) {
            for _ in 0..1 + rng.below(3) {
                push(read_at + rng.range(0.1, 3.0), CrossingKind::Bounce, rng, &p.chip, &p.bib);
            }
        }
        if rng.chance(s.behaviour.ghost_rate) {
            let ghost = chip_for(s.chip_format, 90_000 + rng.below(9_999) as u32, rng, &mut HashSet::new());
            push(read_at + rng.range(0.0, 1.0), CrossingKind::Ghost, rng, &ghost, "");
        }
    };

    let total_distance: f64 =
        s.splits.iter().filter_map(|x| x.leg.as_ref().and_then(|l| l.distance_m)).map(f64::from).sum::<f64>().max(1.0);
    let mut covered = vec![0.0f64; participants.len()];
    for (si, split) in s.splits.iter().enumerate() {
        let mut arrivals: Vec<(usize, f64)> = Vec::new();
        for i in 0..participants.len() {
            let Some(prev) = at[i] else { continue };
            if si >= dnf_after[i] {
                at[i] = None;
                continue;
            }
            let t = match &split.leg {
                None => prev,
                Some(leg) => {
                    let ability = participants[i].ability;
                    let km = f64::from(leg.distance_m.unwrap_or(0)) / 1000.0;
                    let mut secs = km * base_secs_per_km(s.discipline, leg.kind);
                    secs += f64::from(leg.elevation_gain_m.unwrap_or(0)) * 0.9;
                    secs += f64::from(leg.nominal_secs.unwrap_or(0));
                    let fraction = covered[i] / total_distance;
                    let fatigue = if leg.kind == LegKind::Run { 1.0 + 0.10 * fraction * fraction } else { 1.0 };
                    covered[i] += f64::from(leg.distance_m.unwrap_or(0));
                    prev + secs * ability * fatigue * rng_race.normal(1.0, 0.035).clamp(0.85, 1.2)
                }
            };
            if split.cutoff_secs.is_some_and(|c| t - gun[i] > f64::from(c)) {
                at[i] = None;
                continue;
            }
            arrivals.push((i, t));
        }
        if let Some(window) =
            s.behaviour.bunch_gap_secs.filter(|_| split.leg.as_ref().is_some_and(|l| l.kind == LegKind::Bike))
        {
            // Drafting: riders who would arrive within `window` of a group's
            // head are absorbed and cross the line right behind each other.
            arrivals.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut head = f64::NEG_INFINITY;
            let mut last = f64::NEG_INFINITY;
            for (_, t) in arrivals.iter_mut() {
                if *t - head < window {
                    *t = last + rng_race.range(0.05, 0.45);
                } else {
                    head = *t;
                }
                last = *t;
            }
        }
        for (i, t) in arrivals {
            at[i] = Some(t);
            emit(i, t, split, &mut rng_reads, &mut crossings);
        }
    }
    crossings.sort_by(|a, b| a.t_ms.cmp(&b.t_ms).then_with(|| a.bib.cmp(&b.bib)));
    Ok(Simulation { start, participants, crossings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::{ProfileOptions, builtin};

    fn opts(n: u32) -> ProfileOptions {
        ProfileOptions { participants: Some(n), start: Some("2026-12-05T09:00:00".into()), ..Default::default() }
    }

    #[test]
    fn same_seed_same_race() {
        let s = builtin(Discipline::Road, &opts(300));
        let a = simulate(&s).unwrap();
        let b = simulate(&s).unwrap();
        assert_eq!(a.participants, b.participants);
        assert_eq!(a.crossings, b.crossings);
        let mut other = s.clone();
        other.seed = 7;
        assert_ne!(simulate(&other).unwrap().crossings, a.crossings);
    }

    #[test]
    fn road_10k_times_are_plausible() {
        let mut s = builtin(Discipline::Road, &opts(1500));
        s.behaviour.dns_rate = 0.0;
        s.behaviour.dnf_rate = 0.0;
        s.behaviour.miss_rate = 0.0;
        let sim = simulate(&s).unwrap();
        let finishes: Vec<i64> = sim
            .crossings
            .iter()
            .filter(|c| c.split_id == "FINISH" && c.kind == CrossingKind::Passing)
            .map(|c| c.t_ms)
            .collect();
        assert_eq!(finishes.len(), 1500);
        let first = *finishes.iter().min().unwrap() as f64 / 60_000.0;
        let last = *finishes.iter().max().unwrap() as f64 / 60_000.0;
        assert!((28.0..45.0).contains(&first), "winner {first} min");
        assert!((60.0..130.0).contains(&last), "last {last} min");
        assert!(sim.crossings.windows(2).all(|w| w[0].t_ms <= w[1].t_ms));
        // Unique chips/bibs.
        let bibs: HashSet<_> = sim.participants.iter().map(|p| &p.bib).collect();
        assert_eq!(bibs.len(), 1500);
    }

    #[test]
    fn cycling_produces_bunches_and_laps() {
        let s = builtin(Discipline::Cycling, &opts(100));
        let sim = simulate(&s).unwrap();
        let lap3: Vec<i64> = sim
            .crossings
            .iter()
            .filter(|c| c.split_id == "LAP3" && c.kind == CrossingKind::Passing)
            .map(|c| c.t_ms)
            .collect();
        let tight = lap3.windows(2).filter(|w| w[1] - w[0] < 1000).count();
        assert!(tight * 2 > lap3.len(), "most riders arrive within 1 s of the previous ({tight}/{})", lap3.len());
        assert!(sim.crossings.iter().all(|c| c.timing_point == "LINE"));
    }

    #[test]
    fn hybrid_heats_and_trail_dnfs() {
        let hybrid = simulate(&builtin(Discipline::Hybrid, &opts(60))).unwrap();
        let waves: HashSet<_> = hybrid.participants.iter().map(|p| p.wave.as_str()).collect();
        assert_eq!(waves.len(), 3);
        let doubles = hybrid.participants.iter().find(|p| p.category.starts_with("DOUBLES")).unwrap();
        assert!(doubles.name.contains(" / "));
        assert!(hybrid.participants.iter().all(|p| p.chip.len() == 24));

        let trail = simulate(&builtin(Discipline::Trail, &opts(400))).unwrap();
        let finished =
            trail.crossings.iter().filter(|c| c.split_id == "FINISH" && c.kind == CrossingKind::Passing).count();
        assert!(finished < 390, "trail has DNS/DNF/cut-offs: {finished}");
    }

    #[test]
    fn participants_csv_has_header_and_rows() {
        let sim = simulate(&builtin(Discipline::Triathlon, &opts(10))).unwrap();
        let csv = sim.participants_csv();
        assert!(csv.starts_with("bib,chips,name,category,gender,wave\n"));
        assert_eq!(csv.lines().count(), 11);
    }
}
