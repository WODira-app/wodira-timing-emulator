use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use clap::builder::{EnumValueParser, PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Arg, ArgAction, Args, Command, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;
use wodira_timing_emulator::clock::VirtualClock;
use wodira_timing_emulator::i18n::{self, Lang, OUTPUT_KINDS, lookup, t, tf, tfl, tl};
use wodira_timing_emulator::replay::{self, ReplayFormat, ReplayOptions};
use wodira_timing_emulator::runner::{self, ConsoleCommand, DeviceOptions, FaultPlan, OutputSpec, RunOptions};
use wodira_timing_emulator::scenario::{ChipFormat, Discipline, ProfileOptions, Scenario, builtin};
use wodira_timing_emulator::simulate::{Simulation, simulate};

// Help texts live in `i18n::CATALOG` (English + Spanish), keyed by argument
// id; `localized_command` applies them before parsing.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[arg(long, global = true, value_parser = ["en", "es"])]
    lang: Option<String>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    Profiles,
    Scenario(#[command(flatten)] ScenarioArgs),
    Roster {
        #[command(flatten)]
        scenario: ScenarioArgs,
        #[arg(long, default_value = ".")]
        out_dir: PathBuf,
    },
    Run(RunArgs),
    Replay(ReplayArgs),
}

const DEFAULT_SEED: u64 = 42;
const DEFAULT_TIMEZONE: &str = "Europe/Madrid";

#[derive(Args, Clone)]
struct ScenarioArgs {
    #[arg(long, value_enum, default_value = "road", conflicts_with = "scenario")]
    profile: Discipline,
    #[arg(long)]
    scenario: Option<PathBuf>,
    #[arg(long)]
    participants: Option<u32>,
    #[arg(long)]
    distance_km: Option<f64>,
    #[arg(long)]
    laps: Option<u32>,
    // Optional so a scenario file keeps its own seed unless overridden.
    #[arg(long)]
    seed: Option<u64>,
    #[arg(long)]
    start: Option<String>,
    #[arg(long)]
    timezone: Option<String>,
    #[arg(long, value_enum)]
    chip_format: Option<ChipFormat>,
}

impl ScenarioArgs {
    fn load(&self) -> anyhow::Result<Scenario> {
        let s = match &self.scenario {
            Some(path) => {
                let text = std::fs::read_to_string(path).with_context(|| tf("err.read_file", &[&path.display()]))?;
                let mut s = Scenario::from_toml(&text)?;
                if let Some(n) = self.participants {
                    s.participants = n;
                }
                if self.start.is_some() {
                    s.start = self.start.clone();
                }
                if let Some(seed) = self.seed {
                    s.seed = seed;
                }
                if let Some(tz) = &self.timezone {
                    s.timezone = tz.clone();
                }
                s
            }
            None => builtin(
                self.profile,
                &ProfileOptions {
                    participants: self.participants,
                    distance_km: self.distance_km,
                    laps: self.laps,
                    seed: self.seed.unwrap_or(DEFAULT_SEED),
                    timezone: self.timezone.clone().unwrap_or_else(|| DEFAULT_TIMEZONE.into()),
                    start: self.start.clone(),
                    chip_format: self.chip_format,
                },
            ),
        };
        s.validate()?;
        Ok(s)
    }
}

/// A console command scheduled at a race time (`--at SECONDS=COMMAND`).
#[derive(Debug, Clone, PartialEq)]
struct ScheduledCommand {
    at_ms: i64,
    command: ConsoleCommand,
}

fn parse_at(s: &str) -> Result<ScheduledCommand, String> {
    let bad = || tf("err.at", &[&s]);
    let (secs, cmd) = s.split_once('=').ok_or_else(bad)?;
    let secs: f64 = secs.trim().parse().map_err(|_| bad())?;
    if !secs.is_finite() || secs < 0.0 {
        return Err(bad());
    }
    let command = ConsoleCommand::parse(cmd)?;
    Ok(ScheduledCommand { at_ms: (secs * 1000.0).round() as i64, command })
}

/// `--output` parser: validates the kind against the documented table
/// (localized errors), then defers to the runner.
fn parse_output(s: &str) -> Result<OutputSpec, String> {
    let Some((kind, rest)) = s.split_once(':') else {
        return Err(tf("err.output_format", &[&s]));
    };
    if !OUTPUT_KINDS.iter().any(|k| k.name == kind) {
        return Err(tf("err.output_kind", &[&kind, &i18n::output_kind_names()]));
    }
    match rest.split_once('=') {
        Some((tp, target)) if !tp.is_empty() && !target.is_empty() => {}
        _ => return Err(tf("err.output_format", &[&s])),
    }
    s.parse::<OutputSpec>().map_err(|e| format!("{e:#}"))
}

#[derive(Args)]
struct EmitArgs {
    #[arg(long = "output", short = 'o', required = true, value_parser = parse_output)]
    outputs: Vec<OutputSpec>,
    #[arg(long, default_value_t = 1.0)]
    speed: f64,
    #[arg(long)]
    interactive: bool,
    #[arg(long = "at", value_parser = parse_at)]
    at: Vec<ScheduledCommand>,
    #[arg(long)]
    keep_alive: bool,
    #[arg(long, default_value_t = 0.0)]
    malformed_rate: f64,
    #[arg(long, default_value_t = 0)]
    latency_ms: u64,
    #[arg(long = "drift")]
    drift: Vec<String>,
    #[arg(long)]
    disconnect_every: Option<u64>,
    #[arg(long, default_value_t = 10)]
    disconnect_for: u64,
    #[arg(long)]
    rr_no_gps: bool,
    #[arg(long)]
    rr_test_mode: bool,
    #[arg(long)]
    impinj_epc_hex: bool,
    #[arg(long)]
    impinj_last_seen: bool,
    #[arg(long)]
    impinj_auth: Option<String>,
    #[arg(long)]
    impinj_manual_start: bool,
    #[arg(long, default_value_t = 30)]
    impinj_keepalive_secs: u64,
    #[arg(long, default_value_t = 1)]
    mqtt_qos: u8,
    #[arg(long)]
    split_file_writes: bool,
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    scenario: ScenarioArgs,
    #[command(flatten)]
    emit: EmitArgs,
    #[arg(long)]
    write_setup: Option<PathBuf>,
    #[arg(long)]
    bounce_rate: Option<f64>,
    #[arg(long)]
    ghost_rate: Option<f64>,
    #[arg(long)]
    dnf_rate: Option<f64>,
}

#[derive(Args)]
struct ReplayArgs {
    #[arg(long)]
    input: PathBuf,
    #[arg(long, value_enum)]
    format: ReplayFormat,
    #[arg(long, default_value = "FINISH")]
    timing_point: String,
    #[arg(long, default_value = DEFAULT_TIMEZONE)]
    timezone: String,
    #[arg(long)]
    race_date: Option<chrono::NaiveDate>,
    #[arg(long)]
    keep_timestamps: bool,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    #[command(flatten)]
    emit: EmitArgs,
}

// --- Localized CLI -----------------------------------------------------------

/// Value parser for a `ValueEnum` whose possible values carry localized
/// descriptions (`val.<arg>.<value>`); parsing itself is clap's.
#[derive(Clone)]
struct LocalizedEnum<E> {
    lang: Lang,
    arg: String,
    _enum: PhantomData<E>,
}

impl<E: ValueEnum + Clone + Send + Sync + 'static> LocalizedEnum<E> {
    fn new(lang: Lang, arg: &str) -> Self {
        Self { lang, arg: arg.to_string(), _enum: PhantomData }
    }
}

impl<E: ValueEnum + Clone + Send + Sync + 'static> TypedValueParser for LocalizedEnum<E> {
    type Value = E;

    fn parse_ref(&self, cmd: &Command, arg: Option<&Arg>, value: &std::ffi::OsStr) -> Result<E, clap::Error> {
        EnumValueParser::<E>::new().parse_ref(cmd, arg, value)
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(E::value_variants().iter().filter_map(ValueEnum::to_possible_value).map(|pv| {
            match lookup(self.lang, &format!("val.{}.{}", self.arg, pv.get_name())) {
                Some(help) => pv.help(help),
                None => pv,
            }
        })))
    }
}

fn localize_arg(mut a: Arg, lang: Lang, sub: Option<&str>, heading: &'static str) -> Arg {
    let id = a.get_id().to_string();
    let help = sub.and_then(|s| lookup(lang, &format!("arg.{s}.{id}"))).or_else(|| lookup(lang, &format!("arg.{id}")));
    if let Some(help) = help {
        let help = help.replace("{kinds}", &i18n::output_kind_names());
        a = a.long_help(None);
        if id == "outputs" {
            a = a.long_help(format!("{help}\n\n{}\n{}", tl(lang, "long.arg.outputs"), i18n::output_kinds_long(lang)));
        }
        a = a.help(help);
    }
    if let Some(name) = lookup(lang, &format!("vn.{id}")) {
        a = a.value_name(name);
    }
    a = match id.as_str() {
        "profile" => a.value_parser(LocalizedEnum::<Discipline>::new(lang, "profile")),
        "chip_format" => a.value_parser(LocalizedEnum::<ChipFormat>::new(lang, "chip_format")),
        "format" => a.value_parser(LocalizedEnum::<ReplayFormat>::new(lang, "format")),
        "lang" => a.value_parser(PossibleValuesParser::new(
            Lang::ALL.map(|l| PossibleValue::new(l.code()).help(tl(lang, &format!("val.lang.{}", l.code())))),
        )),
        _ => a,
    };
    a.help_heading(heading)
}

fn static_text(lang: Lang, key: &str) -> &'static str {
    lookup(lang, key).unwrap_or_else(|| panic!("missing i18n key {key}"))
}

fn localize(mut cmd: Command, lang: Lang, sub: Option<&str>) -> Command {
    let about = sub.map_or_else(|| "about".to_string(), |s| format!("cmd.{s}"));
    if let Some(text) = lookup(lang, &about) {
        cmd = cmd.about(text).long_about(None);
    }
    cmd = cmd
        .subcommand_help_heading(static_text(lang, "heading.commands"))
        .disable_help_flag(true)
        .arg(Arg::new("help").short('h').long("help").action(ArgAction::Help).global(false));
    if sub.is_none() {
        cmd = cmd
            .disable_version_flag(true)
            .arg(Arg::new("version").short('V').long("version").action(ArgAction::Version));
    }
    let heading = static_text(lang, "heading.options");
    let ids: Vec<String> = cmd.get_arguments().map(|a| a.get_id().to_string()).collect();
    for id in ids {
        cmd = cmd.mut_arg(&id, |a| localize_arg(a, lang, sub, heading));
    }
    let subs: Vec<String> = cmd.get_subcommands().map(|s| s.get_name().to_string()).collect();
    for s in subs {
        cmd = cmd.mut_subcommand(&s, |c| localize(c, lang, Some(&s)));
    }
    cmd
}

/// The CLI with help texts in `lang`.
fn localized_command(lang: Lang) -> Command {
    localize(Cli::command(), lang, None)
}

/// clap's own fixed English labels in rendered help, in Spanish.
const CLAP_CHROME_ES: &[(&str, &str)] = &[
    ("Usage:", "Uso:"),
    ("[OPTIONS]", "[OPCIONES]"),
    ("<COMMAND>", "<COMANDO>"),
    ("[default: ", "[por defecto: "),
    ("[possible values: ", "[valores posibles: "),
    ("Possible values:", "Valores posibles:"),
    (
        "Print this message or the help of the given subcommand(s)",
        "Muestra esta ayuda o la de los subcomandos indicados",
    ),
    ("[COMMAND]...", "[COMANDO]..."),
];

fn translate_rendered(lang: Lang, text: String) -> String {
    match lang {
        Lang::En => text,
        Lang::Es => CLAP_CHROME_ES.iter().fold(text, |s, (en, es)| s.replace(en, es)),
    }
}

/// Rendered help of a (sub)command path, without colours.
#[cfg(test)]
fn render_help(lang: Lang, path: &[&str]) -> String {
    let mut args = vec!["wodira-timing-emulator"];
    args.extend_from_slice(path);
    args.push("--help");
    match localized_command(lang).try_get_matches_from(args) {
        Err(e) => translate_rendered(lang, e.render().to_string()),
        Ok(_) => unreachable!("--help always short-circuits"),
    }
}

fn clap_error_message(lang: Lang, e: &clap::Error) -> String {
    use clap::error::{ContextKind as C, ErrorKind as K};
    let ctx = |k: C| e.get(k).map(|v| v.to_string()).unwrap_or_default();
    match e.kind() {
        K::UnknownArgument => tfl(lang, "clap.unknown_argument", &[&ctx(C::InvalidArg)]),
        K::InvalidSubcommand => tfl(lang, "clap.invalid_subcommand", &[&ctx(C::InvalidSubcommand)]),
        K::InvalidValue if ctx(C::InvalidValue).is_empty() => tfl(lang, "clap.missing_value", &[&ctx(C::InvalidArg)]),
        K::InvalidValue => {
            let mut msg = tfl(lang, "clap.invalid_value", &[&ctx(C::InvalidValue), &ctx(C::InvalidArg)]);
            let valid = ctx(C::ValidValue);
            if !valid.is_empty() {
                msg = format!("{msg}; {}", tfl(lang, "clap.possible_values", &[&valid]));
            }
            msg
        }
        K::ValueValidation => {
            let source = std::error::Error::source(e).map(|s| s.to_string()).unwrap_or_default();
            tfl(lang, "clap.value_validation", &[&ctx(C::InvalidValue), &ctx(C::InvalidArg), &source])
        }
        K::MissingRequiredArgument => tfl(lang, "clap.missing_required", &[&ctx(C::InvalidArg)]),
        K::ArgumentConflict if ctx(C::PriorArg).is_empty() || ctx(C::PriorArg) == ctx(C::InvalidArg) => {
            tfl(lang, "clap.too_many", &[&ctx(C::InvalidArg)])
        }
        K::ArgumentConflict => tfl(lang, "clap.conflict", &[&ctx(C::InvalidArg), &ctx(C::PriorArg)]),
        K::NoEquals | K::TooFewValues | K::WrongNumberOfValues => {
            tfl(lang, "clap.missing_value", &[&ctx(C::InvalidArg)])
        }
        K::TooManyValues => tfl(lang, "clap.too_many", &[&ctx(C::InvalidArg)]),
        K::MissingSubcommand => tl(lang, "clap.missing_subcommand"),
        _ => tfl(lang, "clap.generic", &[&e.kind()]),
    }
}

/// Parses the command line in `lang`; help, version and errors are printed
/// here (exit code in `Err`).
fn parse_cli(lang: Lang, args: Vec<String>) -> Result<Cli, ExitCode> {
    use clap::error::ErrorKind as K;
    let matches = localized_command(lang).try_get_matches_from(args);
    let err = match matches.and_then(|m| Cli::from_arg_matches(&m)) {
        Ok(cli) => return Ok(cli),
        Err(e) => e,
    };
    match (lang, err.kind()) {
        (Lang::En, _) | (_, K::DisplayVersion) => {
            let _ = err.print();
            Err(ExitCode::from(err.exit_code() as u8))
        }
        (Lang::Es, K::DisplayHelp | K::DisplayHelpOnMissingArgumentOrSubcommand) => {
            let styled = err.render();
            let help_to_stdout = err.kind() == K::DisplayHelp;
            let tty = if help_to_stdout { std::io::stdout().is_terminal() } else { std::io::stderr().is_terminal() };
            let text = translate_rendered(lang, if tty { styled.ansi().to_string() } else { styled.to_string() });
            if help_to_stdout {
                print!("{text}");
            } else {
                eprint!("{text}");
            }
            Err(ExitCode::from(err.exit_code() as u8))
        }
        (Lang::Es, _) => {
            eprintln!("{}: {}\n\n{}", tl(lang, "err.prefix"), clap_error_message(lang, &err), tl(lang, "help.more"));
            Err(ExitCode::from(err.exit_code() as u8))
        }
    }
}

// --- Commands ---------------------------------------------------------------

fn write_setup(dir: &std::path::Path, scenario: &Scenario, sim: &Simulation) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("participants.csv"), sim.participants_csv())?;
    std::fs::write(dir.join("setup.json"), serde_json::to_string_pretty(&scenario.setup_json(sim.start))?)?;
    eprintln!("{}", tf("msg.wrote_setup", &[&dir.display()]));
    Ok(())
}

fn run_options(emit: &EmitArgs, zone: chrono_tz::Tz, seed: u64) -> anyhow::Result<RunOptions> {
    let mut drift_ms = BTreeMap::new();
    for d in &emit.drift {
        let bad = || anyhow::anyhow!(tf("err.drift", &[d]));
        let (tp, ms) = d.split_once('=').ok_or_else(bad)?;
        drift_ms.insert(tp.to_string(), ms.trim().parse::<i64>().map_err(|_| bad())?);
    }
    Ok(RunOptions {
        speed: emit.speed,
        zone,
        outputs: emit.outputs.clone(),
        faults: FaultPlan {
            disconnect_every_secs: emit.disconnect_every,
            disconnect_for_secs: emit.disconnect_for,
            malformed_rate: emit.malformed_rate,
            latency_ms: emit.latency_ms,
            drift_ms,
        },
        devices: DeviceOptions {
            gps: !emit.rr_no_gps,
            decoder_test_mode: emit.rr_test_mode,
            impinj_epc_hex: emit.impinj_epc_hex,
            impinj_last_seen: emit.impinj_last_seen,
            impinj_basic_auth: emit.impinj_auth.clone(),
            impinj_keepalive_secs: emit.impinj_keepalive_secs,
            impinj_autostart: !emit.impinj_manual_start,
            mqtt_qos: emit.mqtt_qos,
            split_file_writes: emit.split_file_writes,
        },
        seed,
        exit_when_done: !emit.keep_alive,
    })
}

async fn play(sim: Simulation, opts: RunOptions, emit: &EmitArgs) -> anyhow::Result<()> {
    let clock = Arc::new(VirtualClock::new(opts.speed, 0));
    let (tx, rx) = mpsc::channel(64);
    for scheduled in emit.at.iter().cloned() {
        let (tx, clock) = (tx.clone(), clock.clone());
        tokio::spawn(async move {
            clock.sleep_until(scheduled.at_ms).await;
            let _ = tx.send(scheduled.command).await;
        });
    }
    if emit.interactive {
        eprintln!("{}", ConsoleCommand::help());
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.trim().is_empty() {
                    continue;
                }
                match ConsoleCommand::parse(&line) {
                    Ok(cmd) => {
                        let quit = cmd == ConsoleCommand::Quit;
                        if tx.send(cmd).await.is_err() || quit {
                            break;
                        }
                    }
                    Err(help) => eprintln!("{help}"),
                }
            }
        });
    } else {
        // Ctrl-C ends the run cleanly.
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            let _ = tx.send(ConsoleCommand::Quit).await;
        });
    }
    let total = sim.crossings.len();
    let summary = runner::run(sim, opts, rx, clock).await?;
    eprintln!("{}", tf("msg.done", &[&summary.emitted, &total, &summary.manual, &summary.faults]));
    if summary.dropped > 0 {
        eprintln!("{}", tf("msg.dropped", &[&summary.dropped]));
    }
    Ok(())
}

fn print_profiles() {
    for d in Discipline::value_variants() {
        let Some(name) = d.to_possible_value().map(|pv| pv.get_name().to_string()) else { continue };
        let s = builtin(*d, &ProfileOptions::default());
        println!(
            "{name:<10} {}  {}",
            t(&format!("val.profile.{name}")),
            tf("profile.line", &[&s.participants, &s.timing_points.len(), &s.splits.len()])
        );
    }
}

async fn execute(command: Cmd) -> anyhow::Result<()> {
    match command {
        Cmd::Profiles => print_profiles(),
        Cmd::Scenario(args) => print!("{}", toml::to_string_pretty(&args.load()?)?),
        Cmd::Roster { scenario, out_dir } => {
            let s = scenario.load()?;
            let sim = simulate(&s)?;
            write_setup(&out_dir, &s, &sim)?;
        }
        Cmd::Run(args) => {
            let mut s = args.scenario.load()?;
            if let Some(v) = args.bounce_rate {
                s.behaviour.bounce_rate = v;
            }
            if let Some(v) = args.ghost_rate {
                s.behaviour.ghost_rate = v;
            }
            if let Some(v) = args.dnf_rate {
                s.behaviour.dnf_rate = v;
            }
            let sim = simulate(&s)?;
            if let Some(dir) = &args.write_setup {
                write_setup(dir, &s, &sim)?;
            }
            eprintln!(
                "{}",
                tf(
                    "msg.run_summary",
                    &[&s.name, &sim.participants.len(), &sim.crossings.len(), &(sim.duration_ms() / 60_000), &s.seed]
                )
            );
            let opts = run_options(&args.emit, s.zone()?, s.seed)?;
            play(sim, opts, &args.emit).await?;
        }
        Cmd::Replay(args) => {
            let zone: chrono_tz::Tz =
                args.timezone.parse().map_err(|_| anyhow::anyhow!(tf("err.timezone", &[&args.timezone])))?;
            let text =
                std::fs::read_to_string(&args.input).with_context(|| tf("err.read_file", &[&args.input.display()]))?;
            let sim = replay::load(
                &text,
                &ReplayOptions {
                    format: args.format,
                    timing_point: args.timing_point.clone(),
                    zone,
                    race_date: args.race_date.unwrap_or_else(|| chrono::Utc::now().with_timezone(&zone).date_naive()),
                    shift_to_now: !args.keep_timestamps,
                },
            )?;
            eprintln!("{}", tf("msg.replay_summary", &[&sim.crossings.len(), &(sim.duration_ms() / 1000)]));
            let opts = run_options(&args.emit, zone, args.seed)?;
            play(sim, opts, &args.emit).await?;
        }
    }
    Ok(())
}

// Reads are built on one tokio worker and dropped on others (every output
// has its own task). glibc malloc contends on its arena locks under that
// pattern; with mimalloc a 30 000-runner race at full speed to four outputs
// runs ~2.7x faster (0.7 s vs 1.9 s, ~10% more memory). Disable with
// `--no-default-features`.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let lang = Lang::detect(Lang::prescan(&args).as_deref(), |k| std::env::var(k).ok());
    i18n::set_lang(lang);
    let cli = match parse_cli(lang, args) {
        Ok(cli) => cli,
        Err(code) => return code,
    };
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    match execute(cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}: {e:#}", t("err.prefix"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        let m = localized_command(Lang::En)
            .try_get_matches_from(std::iter::once("wodira-timing-emulator").chain(args.iter().copied()))
            .unwrap_or_else(|e| panic!("{e}"));
        Cli::from_arg_matches(&m).unwrap()
    }

    fn walk(cmd: &Command, path: Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
        for a in cmd.get_arguments() {
            out.push((path.clone(), a.get_id().to_string()));
        }
        for s in cmd.get_subcommands() {
            let mut p = path.clone();
            p.push(s.get_name().to_string());
            walk(s, p, out);
        }
    }

    #[test]
    fn every_command_and_argument_is_translated() {
        let cmd = Cli::command();
        let mut args = Vec::new();
        walk(&cmd, Vec::new(), &mut args);
        for lang in Lang::ALL {
            assert!(lookup(lang, "about").is_some());
            for s in cmd.get_subcommands() {
                assert!(lookup(lang, &format!("cmd.{}", s.get_name())).is_some(), "{lang:?}: cmd.{}", s.get_name());
            }
            for (path, id) in &args {
                let scoped = path.last().map(|s| format!("arg.{s}.{id}"));
                let found =
                    scoped.and_then(|k| lookup(lang, &k)).or_else(|| lookup(lang, &format!("arg.{id}"))).is_some();
                assert!(found, "{lang:?}: no help for {path:?} --{id}");
            }
            for (arg, values) in [
                ("profile", Discipline::value_variants().iter().filter_map(ValueEnum::to_possible_value).collect()),
                ("chip_format", ChipFormat::value_variants().iter().filter_map(ValueEnum::to_possible_value).collect()),
                ("format", ReplayFormat::value_variants().iter().filter_map(ValueEnum::to_possible_value).collect()),
            ] as [(&str, Vec<PossibleValue>); 3]
            {
                for v in values {
                    assert!(lookup(lang, &format!("val.{arg}.{}", v.get_name())).is_some(), "{arg}={}", v.get_name());
                }
            }
        }
    }

    // Phrases that must only appear in their own language.
    const ENGLISH_ONLY: &[&str] = &[
        "Usage:",
        "Options:",
        "Commands:",
        "Print help",
        "[default:",
        "possible values",
        "Possible values",
        "Simulate a race",
        "Built-in event profile",
        "Clock speed",
        "Road running",
        "Incrementally appended",
    ];
    const SPANISH_ONLY: &[&str] = &[
        "Uso:",
        "Opciones",
        "Comandos",
        "Muestra la ayuda",
        "por defecto",
        "valores posibles",
        "Simula una carrera",
        "Perfil de evento",
        "Velocidad del reloj",
        "Asfalto",
        "se añaden",
    ];

    #[test]
    fn help_is_monolingual() {
        for path in [&[][..], &["run"], &["replay"], &["scenario"], &["roster"], &["profiles"]] {
            let en = render_help(Lang::En, path);
            let es = render_help(Lang::Es, path);
            for s in SPANISH_ONLY {
                assert!(!en.contains(s), "English help of {path:?} contains {s:?}:\n{en}");
            }
            for s in ENGLISH_ONLY {
                assert!(!es.contains(s), "Spanish help of {path:?} contains {s:?}:\n{es}");
            }
        }
        let run_es = render_help(Lang::Es, &["run"]);
        assert!(run_es.contains("Uso:") && run_es.contains("Velocidad del reloj"), "{run_es}");
        let run_en = render_help(Lang::En, &["run"]);
        assert!(run_en.contains("Usage:") && run_en.contains("Clock speed"), "{run_en}");
    }

    #[test]
    fn output_help_lists_every_kind_in_both_languages() {
        for lang in Lang::ALL {
            let help = render_help(lang, &["run"]);
            for k in OUTPUT_KINDS {
                assert!(help.contains(k.name), "{lang:?}: {} missing", k.name);
                assert!(help.contains(k.describe(lang)), "{lang:?}: {} description missing", k.name);
            }
        }
    }

    #[test]
    fn wire_values_are_not_translated() {
        let es = render_help(Lang::Es, &["run"]);
        for v in ["--output", "--speed", "road", "trail", "transponder", "rr-tcp"] {
            assert!(es.contains(v), "{v} missing from Spanish help");
        }
        let cli = parse(&["--lang", "es", "run", "--profile", "trail", "-o", "file-csv:*=/tmp/x.csv"]);
        assert_eq!(cli.lang.as_deref(), Some("es"));
        let Cmd::Run(run) = cli.command else { panic!("expected run") };
        assert_eq!(run.scenario.profile, Discipline::Trail);
    }

    #[test]
    fn spanish_errors_are_localized() {
        let e = localized_command(Lang::Es).try_get_matches_from(["emu", "run", "--bogus"]).unwrap_err();
        assert_eq!(clap_error_message(Lang::Es, &e), "argumento inesperado '--bogus'");
        let e = localized_command(Lang::Es).try_get_matches_from(["emu", "run", "--profile", "moon"]).unwrap_err();
        assert!(clap_error_message(Lang::Es, &e).starts_with("valor no válido 'moon' para '--profile"), "{e}");
        let e = localized_command(Lang::Es).try_get_matches_from(["emu", "run"]).unwrap_err();
        assert!(clap_error_message(Lang::Es, &e).starts_with("faltan argumentos obligatorios"));
    }

    #[test]
    fn scenario_file_keeps_its_seed_and_timezone_unless_overridden() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.toml");
        let mut s = builtin(Discipline::Road, &ProfileOptions { seed: 7, ..Default::default() });
        s.timezone = "Europe/Lisbon".into();
        std::fs::write(&path, toml::to_string(&s).unwrap()).unwrap();
        let p = path.to_str().unwrap();
        let Cmd::Scenario(args) = parse(&["scenario", "--scenario", p]).command else { panic!() };
        let loaded = args.load().unwrap();
        assert_eq!((loaded.seed, loaded.timezone.as_str()), (7, "Europe/Lisbon"));
        let Cmd::Scenario(args) = parse(&["scenario", "--scenario", p, "--seed", "9", "--timezone", "UTC"]).command
        else {
            panic!()
        };
        let loaded = args.load().unwrap();
        assert_eq!((loaded.seed, loaded.timezone.as_str()), (9, "UTC"));
        let Cmd::Scenario(args) = parse(&["scenario"]).command else { panic!() };
        assert_eq!(args.load().unwrap().seed, DEFAULT_SEED);
    }

    #[test]
    fn parses_scheduled_console_commands() {
        assert_eq!(
            parse_at("600=burst 50 START").unwrap(),
            ScheduledCommand {
                at_ms: 600_000,
                command: ConsoleCommand::Burst { count: 50, timing_point: "START".into() }
            }
        );
        assert_eq!(parse_at("1.5=ghost FINISH").unwrap().at_ms, 1500);
        assert!(parse_at("ghost FINISH").is_err());
        assert!(parse_at("-1=quit").is_err());
        assert!(parse_at("10=dance").is_err());
        let Cmd::Run(run) = parse(&["run", "-o", "file-csv:*=/tmp/x.csv", "--at", "30=disconnect FINISH 5"]).command
        else {
            panic!()
        };
        assert_eq!(run.emit.at[0].command, ConsoleCommand::Disconnect { timing_point: "FINISH".into(), secs: 5 });
    }

    #[test]
    fn output_parser_rejects_unknown_kinds_with_the_list() {
        let err = parse_output("nope:FINISH=x").unwrap_err();
        assert!(err.contains("rr-tcp") && err.contains("llrp"), "{err}");
        assert!(parse_output("rr-tcp:FINISH").is_err());
        assert!(parse_output("rr-tcp").is_err());
        assert_eq!(parse_output("rr-tcp:FINISH=0.0.0.0:3601").unwrap().timing_point, "FINISH");
    }
}
