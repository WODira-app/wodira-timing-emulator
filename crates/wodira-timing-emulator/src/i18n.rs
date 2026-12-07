//! User interface language (English / Spanish) of the emulator.
//!
//! A small, dependency-free message catalog: every user-facing string of the
//! binary (CLI help, progress lines, errors, the interactive console) lives in
//! [`CATALOG`] with both translations. Wire values (protocol output, file
//! formats, TOML keys, flag names, enum values, console command words) are
//! never translated.
//!
//! The language is chosen once by the binary ([`Lang::detect`]) and stored
//! process-wide ([`set_lang`]); library code reads it through [`t`]/[`tf`].
//! The library default is English.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Es,
}

/// Environment variable that selects the language when `--lang` is absent.
pub const LANG_ENV: &str = "WODIRA_EMU_LANG";

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Es];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
        }
    }

    /// Accepts `en`, `es`, and locale-like values (`es_ES.UTF-8`, `en-GB`).
    pub fn parse(value: &str) -> Option<Lang> {
        let v = value.trim().to_ascii_lowercase();
        let base = v.split(['_', '-', '.', '@']).next().unwrap_or_default();
        match base {
            "en" => Some(Lang::En),
            "es" => Some(Lang::Es),
            _ => None,
        }
    }

    /// Resolution order: `--lang`, then `WODIRA_EMU_LANG`, then the OS locale
    /// (`LC_ALL`, `LC_MESSAGES`, `LANG`: the first non-empty one decides;
    /// Spanish when it starts with `es`), else English.
    pub fn detect(cli: Option<&str>, env: impl Fn(&str) -> Option<String>) -> Lang {
        if let Some(l) = cli.and_then(Lang::parse) {
            return l;
        }
        if let Some(l) = env(LANG_ENV).as_deref().and_then(Lang::parse) {
            return l;
        }
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| env(k)).find(|v| !v.trim().is_empty());
        match locale {
            Some(v) if v.trim().to_ascii_lowercase().starts_with("es") => Lang::Es,
            _ => Lang::En,
        }
    }

    /// Finds the value of `--lang` in raw arguments (before clap parses
    /// them, so the help itself can be localized).
    pub fn prescan<S: AsRef<str>>(args: &[S]) -> Option<String> {
        let mut it = args.iter().map(AsRef::as_ref);
        while let Some(a) = it.next() {
            if a == "--" {
                break;
            }
            if a == "--lang" {
                return it.next().map(str::to_string);
            }
            if let Some(v) = a.strip_prefix("--lang=") {
                return Some(v.to_string());
            }
        }
        None
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    CURRENT.store(if lang == Lang::Es { 1 } else { 0 }, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 { Lang::Es } else { Lang::En }
}

/// Looks a key up in a given language.
pub fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    CATALOG.iter().find(|(k, _, _)| *k == key).map(|(_, en, es)| if lang == Lang::Es { *es } else { *en })
}

/// Message in the current language (the key itself if it is missing).
pub fn t(key: &str) -> String {
    tl(lang(), key)
}

pub fn tl(lang: Lang, key: &str) -> String {
    debug_assert!(lookup(lang, key).is_some(), "missing i18n key {key}");
    lookup(lang, key).unwrap_or(key).to_string()
}

/// Message with `{0}`, `{1}`… placeholders filled in.
pub fn tf(key: &str, args: &[&dyn std::fmt::Display]) -> String {
    tfl(lang(), key, args)
}

pub fn tfl(lang: Lang, key: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = tl(lang, key);
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), &a.to_string());
    }
    out
}

/// One `--output` kind, documented once for the help text and the READMEs.
#[derive(Debug, Clone, Copy)]
pub struct OutputKindDoc {
    pub name: &'static str,
    pub example: &'static str,
    pub en: &'static str,
    pub es: &'static str,
}

impl OutputKindDoc {
    pub fn describe(&self, lang: Lang) -> &'static str {
        if lang == Lang::Es { self.es } else { self.en }
    }
}

/// Every output kind accepted by `--output kind:TIMING_POINT=target`. Add a
/// row here when a new output lands in `outputs/` + `runner.rs`.
pub const OUTPUT_KINDS: &[OutputKindDoc] = &[
    OutputKindDoc {
        name: "rr-tcp",
        example: "rr-tcp:FINISH=0.0.0.0:3601",
        en: "RACE RESULT decoder, TCP server",
        es: "Decodificador RACE RESULT, servidor TCP",
    },
    OutputKindDoc {
        name: "rr-tcp-client",
        example: "rr-tcp-client:FINISH=127.0.0.1:3700",
        en: "RACE RESULT decoder in client mode (connects to the target)",
        es: "Decodificador RACE RESULT en modo cliente (conecta al destino)",
    },
    OutputKindDoc {
        name: "impinj-http",
        example: "impinj-http:KM5=0.0.0.0:8080",
        en: "Impinj IoT Device Interface HTTP event stream (NDJSON)",
        es: "Stream HTTP de eventos del Impinj IoT Device Interface (NDJSON)",
    },
    OutputKindDoc {
        name: "impinj-mqtt",
        example: "impinj-mqtt:START=mqtt://127.0.0.1:1883/readers/start",
        en: "Impinj IoT Device Interface events published to an MQTT broker",
        es: "Eventos del Impinj IoT Device Interface publicados en un broker MQTT",
    },
    OutputKindDoc {
        name: "file-csv",
        example: "file-csv:FINISH=./finish.csv",
        en: "Incrementally appended CSV file",
        es: "Fichero CSV al que se añaden líneas",
    },
    OutputKindDoc {
        name: "file-rr",
        example: "file-rr:FINISH=./finish.txt",
        en: "Incrementally appended RACE RESULT passing file",
        es: "Fichero de pasadas RACE RESULT al que se añaden líneas",
    },
    OutputKindDoc {
        name: "file-jsonl",
        example: "file-jsonl:FINISH=./finish.jsonl",
        en: "Incrementally appended Impinj JSON Lines file",
        es: "Fichero JSON Lines de Impinj al que se añaden líneas",
    },
    OutputKindDoc {
        name: "mylaps-client",
        example: "mylaps-client:FINISH=127.0.0.1:3097",
        en: "MYLAPS Timing & Scoring TCP/IP exporter (connects to the target)",
        es: "Exportador TCP/IP de MYLAPS Timing & Scoring (conecta al destino)",
    },
    OutputKindDoc {
        name: "ipico",
        example: "ipico:FINISH=0.0.0.0:10000",
        en: "Ipico reader ASCII tag stream, TCP server",
        es: "Stream ASCII de un lector Ipico, servidor TCP",
    },
    OutputKindDoc {
        name: "timingsense",
        example: "timingsense:FINISH=0.0.0.0:2020",
        en: "timingsense TSConnector TsV1 socket export, TCP server",
        es: "Exportación por socket TsV1 de timingsense TSConnector, servidor TCP",
    },
    OutputKindDoc {
        name: "ubidium",
        example: "ubidium:FINISH=0.0.0.0:50051?shout=255.255.255.255:3603",
        en: "RACE RESULT Ubidium gRPC passing and status streams (h2c, no TLS); `?shout=` adds the UDP availability broadcast",
        es: "Streams gRPC de pasadas y de estado de RACE RESULT Ubidium (h2c, sin TLS); `?shout=` añade el anuncio UDP",
    },
    OutputKindDoc {
        name: "ubidium-client",
        example: "ubidium-client:FINISH=127.0.0.1:8443",
        en: "RACE RESULT Ubidium that connects out to a TimingServer (\"custom server\"; h2c, no TLS) and keeps its passing, status and command streams open",
        es: "RACE RESULT Ubidium que se conecta a un TimingServer («servidor personalizado»; h2c, sin TLS) y mantiene abiertos sus streams de pasadas, estado y comandos",
    },
    OutputKindDoc {
        name: "llrp",
        example: "llrp:FINISH=0.0.0.0:5084",
        en: "LLRP (EPCglobal Low Level Reader Protocol) reader, TCP server",
        es: "Lector LLRP (EPCglobal Low Level Reader Protocol), servidor TCP",
    },
    OutputKindDoc {
        name: "chronotrack-client",
        example: "chronotrack-client:FINISH=127.0.0.1:61611",
        en: "ChronoTrack controller socket protocol (connects to the target)",
        es: "Protocolo de socket de un controlador ChronoTrack (conecta al destino)",
    },
    OutputKindDoc {
        name: "p3",
        example: "p3:FINISH=0.0.0.0:5403",
        en: "AMB/MYLAPS P3 binary decoder protocol, TCP server",
        es: "Protocolo binario P3 de decodificadores AMB/MYLAPS, servidor TCP",
    },
    OutputKindDoc {
        name: "serial-ipico",
        example: "serial-ipico:FINISH=auto",
        en: "Ipico tag lines on a serial port (`auto` = new pseudo-terminal, or a device path)",
        es: "Líneas de Ipico por puerto serie (`auto` = pseudoterminal nuevo, o ruta del dispositivo)",
    },
    OutputKindDoc {
        name: "serial-rr",
        example: "serial-rr:FINISH=auto",
        en: "RACE RESULT passing lines on a serial port (`auto` = new pseudo-terminal, or a device path)",
        es: "Pasadas RACE RESULT por puerto serie (`auto` = pseudoterminal nuevo, o ruta del dispositivo)",
    },
    OutputKindDoc {
        name: "serial-csv",
        example: "serial-csv:FINISH=auto",
        en: "CSV lines on a serial port (`auto` = new pseudo-terminal, or a device path)",
        es: "Líneas CSV por puerto serie (`auto` = pseudoterminal nuevo, o ruta del dispositivo)",
    },
];

/// Comma-separated kind names.
pub fn output_kind_names() -> String {
    OUTPUT_KINDS.iter().map(|k| k.name).collect::<Vec<_>>().join(", ")
}

/// Long help list of output kinds: `name  description (example)` per line.
pub fn output_kinds_long(lang: Lang) -> String {
    let width = OUTPUT_KINDS.iter().map(|k| k.name.len()).max().unwrap_or(0);
    OUTPUT_KINDS
        .iter()
        .map(|k| format!("  {:<width$}  {} ({})", k.name, k.describe(lang), k.example))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `(key, English, Spanish)`. Keys:
/// * `about`, `cmd.<subcommand>`: command descriptions;
/// * `arg.<id>` / `arg.<subcommand>.<id>`: argument help (the second wins);
/// * `long.arg.<id>`: extra paragraph for `--help`;
/// * `vn.<id>`: value placeholder shown in the help;
/// * `val.<id>.<value>`: description of a possible value;
/// * everything else: messages.
pub const CATALOG: &[(&str, &str, &str)] = &[
    // --- Commands -----------------------------------------------------------
    (
        "about",
        "Deterministic race emulator: simulates participants crossing timing mats and emits the reads through the \
         wire protocols of real timing equipment, so timing software can be tested without hardware.",
        "Emulador determinista de carreras: simula a los participantes pasando por las alfombras de cronometraje y \
         emite las lecturas con los protocolos de los equipos reales, para probar software de cronometraje sin \
         hardware.",
    ),
    ("cmd.profiles", "List the built-in event profiles.", "Lista los perfiles de evento incluidos."),
    (
        "cmd.scenario",
        "Print a profile as an editable TOML scenario.",
        "Imprime un perfil como escenario TOML editable.",
    ),
    (
        "cmd.roster",
        "Write participants.csv and setup.json for a scenario.",
        "Escribe participants.csv y setup.json de un escenario.",
    ),
    (
        "cmd.run",
        "Simulate a race and emit its reads through the outputs.",
        "Simula una carrera y emite sus lecturas por las salidas.",
    ),
    (
        "cmd.replay",
        "Re-emit a recorded file of reads keeping its original timing.",
        "Reemite un fichero de lecturas grabado respetando sus tiempos originales.",
    ),
    // --- Arguments ----------------------------------------------------------
    (
        "arg.lang",
        "Interface language (default: $WODIRA_EMU_LANG, then the system locale).",
        "Idioma de la interfaz (por omisión: $WODIRA_EMU_LANG y después el idioma del sistema).",
    ),
    ("vn.lang", "LANG", "IDIOMA"),
    ("val.lang.en", "English", "Inglés"),
    ("val.lang.es", "Spanish", "Español"),
    ("arg.help", "Print help (`-h` short, `--help` full).", "Muestra la ayuda (`-h` breve, `--help` completa)."),
    ("arg.version", "Print the version.", "Muestra la versión."),
    ("arg.profile", "Built-in event profile.", "Perfil de evento incluido."),
    ("vn.profile", "PROFILE", "PERFIL"),
    (
        "val.profile.road",
        "Road running: mass start by corrals, km splits.",
        "Asfalto: salida masiva por cajones, parciales por km.",
    ),
    (
        "val.profile.trail",
        "Trail/ultra: aid stations, elevation, DNFs and cut-offs.",
        "Trail/ultra: avituallamientos, desnivel, abandonos y cortes horarios.",
    ),
    (
        "val.profile.cycling",
        "Cycling circuit: laps over one line, bunch finishes.",
        "Ciclismo en circuito: vueltas sobre una línea, llegadas en pelotón.",
    ),
    (
        "val.profile.hybrid",
        "Hybrid fitness race (HYROX-style format): 8 × (1 km + station), heats.",
        "Carrera híbrida (formato tipo HYROX): 8 × (1 km + estación), tandas.",
    ),
    (
        "val.profile.triathlon",
        "Triathlon: swim, T1, bike, T2, run; wave starts.",
        "Triatlón: natación, T1, bici, T2, carrera; salidas por oleadas.",
    ),
    (
        "arg.scenario",
        "Custom TOML scenario (start from the `scenario` command output).",
        "Escenario TOML propio (parte de la salida del comando `scenario`).",
    ),
    ("vn.scenario", "FILE", "FICHERO"),
    (
        "arg.participants",
        "Number of participants (overrides the profile or scenario).",
        "Número de participantes (sustituye al del perfil o escenario).",
    ),
    ("vn.participants", "N", "N"),
    (
        "arg.distance_km",
        "Race distance (road/trail) or circuit length (cycling), km. Profiles only.",
        "Distancia (asfalto/trail) o longitud del circuito (ciclismo), km. Solo perfiles.",
    ),
    ("vn.distance_km", "KM", "KM"),
    ("arg.laps", "Laps (cycling profile).", "Vueltas (perfil de ciclismo)."),
    ("vn.laps", "N", "N"),
    (
        "arg.seed",
        "Random seed: the same seed replays exactly the same race (default 42, or the scenario file's seed).",
        "Semilla aleatoria: la misma semilla repite exactamente la misma carrera (por omisión 42, o la del \
         escenario).",
    ),
    ("vn.seed", "SEED", "SEMILLA"),
    (
        "arg.start",
        "Local start time of the first wave, `YYYY-MM-DDTHH:MM:SS` (default: now).",
        "Hora local de salida de la primera oleada, `AAAA-MM-DDTHH:MM:SS` (por omisión: ahora).",
    ),
    ("vn.start", "DATETIME", "FECHA_HORA"),
    (
        "arg.timezone",
        "IANA time zone of the timing equipment clocks (default Europe/Madrid, or the scenario file's).",
        "Zona horaria IANA de los relojes del equipo (por omisión Europe/Madrid, o la del escenario).",
    ),
    ("vn.timezone", "ZONE", "ZONA"),
    (
        "arg.chip_format",
        "Chip code format (default: the profile's). Profiles only.",
        "Formato del código de chip (por omisión: el del perfil). Solo perfiles.",
    ),
    ("vn.chip_format", "FORMAT", "FORMATO"),
    (
        "val.chip_format.epc",
        "96-bit EPC, hex (UHF passive, Impinj readers).",
        "EPC de 96 bits en hex (UHF pasivo, lectores Impinj).",
    ),
    (
        "val.chip_format.transponder",
        "Reusable RACE RESULT-style alphanumeric transponder code.",
        "Código alfanumérico de transpondedor reutilizable, estilo RACE RESULT.",
    ),
    ("val.chip_format.bib", "Disposable tag programmed with the bib number.", "Chip desechable grabado con el dorsal."),
    (
        "val.chip_format.mylaps",
        "MYLAPS ProChip/BibTag code: two letters + five digits.",
        "Código MYLAPS ProChip/BibTag: dos letras y cinco dígitos.",
    ),
    ("val.chip_format.ipico", "Ipico tag id: 12 hex digits.", "Identificador Ipico: 12 dígitos hex."),
    ("arg.out_dir", "Directory for participants.csv and setup.json.", "Directorio de participants.csv y setup.json."),
    ("vn.out_dir", "DIR", "DIR"),
    (
        "arg.outputs",
        "Output `kind:TIMING_POINT=target`, repeatable; `*` as timing point serves every point. Kinds: {kinds}.",
        "Salida `tipo:PUNTO=destino`, repetible; `*` como punto sirve todos los puntos. Tipos: {kinds}.",
    ),
    ("long.arg.outputs", "Output kinds:", "Tipos de salida:"),
    ("vn.outputs", "KIND:TP=TARGET", "TIPO:PUNTO=DESTINO"),
    (
        "arg.speed",
        "Clock speed: 1 = real time, 20 = twenty times faster.",
        "Velocidad del reloj: 1 = tiempo real, 20 = veinte veces más rápido.",
    ),
    ("vn.speed", "X", "X"),
    (
        "arg.interactive",
        "Read console commands from stdin (pause, speed, step, fire, burst, ghost…).",
        "Lee comandos de consola por stdin (pause, speed, step, fire, burst, ghost…).",
    ),
    (
        "arg.at",
        "Run a console command at a race time, `SECONDS=COMMAND`, repeatable (e.g. `600=burst 50 START`).",
        "Ejecuta un comando de consola en un momento de la carrera, `SEGUNDOS=COMANDO`, repetible (p. ej. \
         `600=burst 50 START`).",
    ),
    ("vn.at", "SECS=COMMAND", "SEG=COMANDO"),
    (
        "arg.keep_alive",
        "Keep serving after the last read instead of exiting.",
        "Sigue sirviendo después de la última lectura en vez de terminar.",
    ),
    (
        "arg.malformed_rate",
        "Probability of a corrupt record after each read (0–1).",
        "Probabilidad de un registro corrupto después de cada lectura (0–1).",
    ),
    ("vn.malformed_rate", "P", "P"),
    ("arg.latency_ms", "Network latency added to every write, ms.", "Latencia de red añadida a cada escritura, ms."),
    ("vn.latency_ms", "MS", "MS"),
    (
        "arg.drift",
        "Device clock drift, `TIMING_POINT=ms` or `*=ms`, repeatable.",
        "Deriva del reloj del equipo, `PUNTO=ms` o `*=ms`, repetible.",
    ),
    ("vn.drift", "TP=MS", "PUNTO=MS"),
    (
        "arg.disconnect_every",
        "Cut every link every N simulated seconds…",
        "Corta todos los enlaces cada N segundos simulados…",
    ),
    ("vn.disconnect_every", "SECS", "SEG"),
    ("arg.disconnect_for", "…for this many seconds.", "…durante estos segundos."),
    ("vn.disconnect_for", "SECS", "SEG"),
    (
        "arg.rr_no_gps",
        "RACE RESULT decoders without GPS (dates `0000-00-0N`).",
        "Decodificadores RACE RESULT sin GPS (fechas `0000-00-0N`).",
    ),
    (
        "arg.rr_test_mode",
        "RACE RESULT decoders boot in test mode (the client must send STARTOPERATION).",
        "Los decodificadores RACE RESULT arrancan en modo test (el cliente debe enviar STARTOPERATION).",
    ),
    (
        "arg.impinj_epc_hex",
        "Impinj: include `epcHex` (disabled by default on the reader).",
        "Impinj: incluye `epcHex` (desactivado por defecto en el lector).",
    ),
    ("arg.impinj_last_seen", "Impinj: include `lastSeenTime`.", "Impinj: incluye `lastSeenTime`."),
    (
        "arg.impinj_auth",
        "Impinj HTTP Basic credentials `user:password`.",
        "Credenciales HTTP Basic de Impinj `usuario:contraseña`.",
    ),
    ("vn.impinj_auth", "USER:PASSWORD", "USUARIO:CONTRASEÑA"),
    (
        "arg.impinj_manual_start",
        "Impinj: wait for a preset start call before streaming.",
        "Impinj: espera a que se arranque un preset antes de emitir.",
    ),
    (
        "arg.impinj_keepalive_secs",
        "Impinj HTTP stream keepalive interval, seconds.",
        "Intervalo de keepalive del stream HTTP de Impinj, segundos.",
    ),
    ("vn.impinj_keepalive_secs", "SECS", "SEG"),
    (
        "arg.mqtt_qos",
        "MQTT QoS for Impinj MQTT outputs (0, 1 or 2).",
        "QoS MQTT de las salidas Impinj MQTT (0, 1 o 2).",
    ),
    ("vn.mqtt_qos", "QOS", "QOS"),
    (
        "arg.split_file_writes",
        "File outputs write each line in two flushes (partial lines).",
        "Las salidas a fichero escriben cada línea en dos veces (líneas parciales).",
    ),
    (
        "arg.write_setup",
        "Also write participants.csv and setup.json to this directory.",
        "Escribe también participants.csv y setup.json en este directorio.",
    ),
    ("vn.write_setup", "DIR", "DIR"),
    (
        "arg.bounce_rate",
        "Extra reads of the same crossing (bounces), probability per crossing.",
        "Lecturas repetidas del mismo paso (rebotes), probabilidad por paso.",
    ),
    ("vn.bounce_rate", "P", "P"),
    (
        "arg.ghost_rate",
        "Unregistered chips crossing (ghosts), probability per crossing.",
        "Chips no inscritos que pasan (fantasmas), probabilidad por paso.",
    ),
    ("vn.ghost_rate", "P", "P"),
    ("arg.dnf_rate", "Share of starters who do not finish.", "Proporción de participantes que abandonan."),
    ("vn.dnf_rate", "P", "P"),
    ("arg.input", "Recorded file to replay.", "Fichero grabado que se reproduce."),
    ("vn.input", "FILE", "FICHERO"),
    ("arg.format", "Format of the recorded file.", "Formato del fichero grabado."),
    ("vn.format", "FORMAT", "FORMATO"),
    (
        "val.format.csv",
        "Standard CSV (`bib,tag,timestamp,antenna,rssi_dbm`).",
        "CSV estándar (`bib,tag,timestamp,antenna,rssi_dbm`).",
    ),
    (
        "val.format.rr",
        "RACE RESULT passing records (with or without `#P;`), .txt.",
        "Pasadas RACE RESULT (con o sin `#P;`), .txt.",
    ),
    ("val.format.jsonl", "Impinj IoT events, one JSON per line.", "Eventos Impinj IoT, un JSON por línea."),
    (
        "arg.timing_point",
        "Timing point the recorded reads belong to.",
        "Punto de cronometraje al que pertenecen las lecturas grabadas.",
    ),
    ("vn.timing_point", "TP", "PUNTO"),
    (
        "arg.replay.timezone",
        "IANA time zone of local times in the file and of the emitted device clocks.",
        "Zona horaria IANA de las horas locales del fichero y de los relojes emitidos.",
    ),
    (
        "arg.race_date",
        "Race date for RACE RESULT records without GPS (default: today).",
        "Fecha de la carrera para pasadas RACE RESULT sin GPS (por omisión: hoy).",
    ),
    ("vn.race_date", "YYYY-MM-DD", "AAAA-MM-DD"),
    (
        "arg.keep_timestamps",
        "Keep the original timestamps instead of re-basing the first read to now.",
        "Conserva las marcas de tiempo originales en vez de mover la primera lectura a ahora.",
    ),
    (
        "arg.replay.seed",
        "Seed for injected faults (malformed records, manual reads).",
        "Semilla de los fallos inyectados (registros corruptos, lecturas manuales).",
    ),
    // --- clap chrome --------------------------------------------------------
    ("heading.options", "Options", "Opciones"),
    ("heading.commands", "Commands", "Comandos"),
    ("help.more", "For more information, try '--help'.", "Para más información, prueba '--help'."),
    ("clap.unknown_argument", "unexpected argument '{0}'", "argumento inesperado '{0}'"),
    ("clap.invalid_subcommand", "unrecognized subcommand '{0}'", "subcomando desconocido '{0}'"),
    ("clap.invalid_value", "invalid value '{0}' for '{1}'", "valor no válido '{0}' para '{1}'"),
    ("clap.possible_values", "possible values: {0}", "valores posibles: {0}"),
    ("clap.value_validation", "invalid value '{0}' for '{1}': {2}", "valor no válido '{0}' para '{1}': {2}"),
    (
        "clap.missing_required",
        "the following required arguments were not provided: {0}",
        "faltan argumentos obligatorios: {0}",
    ),
    ("clap.conflict", "'{0}' cannot be used with '{1}'", "'{0}' no se puede usar junto con '{1}'"),
    ("clap.missing_value", "a value is required for '{0}'", "'{0}' necesita un valor"),
    ("clap.too_many", "'{0}' was given more than once", "'{0}' se ha indicado más de una vez"),
    ("clap.missing_subcommand", "a subcommand is required", "falta un subcomando"),
    ("clap.generic", "invalid arguments: {0}", "argumentos no válidos: {0}"),
    // --- Progress and summaries ---------------------------------------------
    (
        "profile.line",
        "[participants: {0} · timing points: {1} · splits: {2}]",
        "[participantes: {0} · puntos de cronometraje: {1} · parciales: {2}]",
    ),
    ("msg.wrote_setup", "wrote {0}/participants.csv and setup.json", "escritos {0}/participants.csv y setup.json"),
    (
        "msg.run_summary",
        "{0}: {1} participants, {2} reads over {3} min (seed {4})",
        "{0}: {1} participantes, {2} lecturas en {3} min (semilla {4})",
    ),
    ("msg.replay_summary", "replaying {0} reads over {1} s", "reproduciendo {0} lecturas en {1} s"),
    (
        "msg.done",
        "done: {0} reads emitted ({1} scheduled, {2} manual), {3} faults",
        "fin: {0} lecturas emitidas ({1} programadas, {2} manuales), {3} fallos",
    ),
    (
        "msg.dropped",
        "warning: {0} events were not sent by outputs that stopped keeping up (a client not reading)",
        "aviso: {0} eventos no se enviaron por salidas que dejaron de seguir el ritmo (un cliente que no lee)",
    ),
    (
        "msg.status",
        "race time {0} · speed {1}x · {2} · emitted {3} · remaining {4} · manual {5} · faults {6}",
        "tiempo de carrera {0} · velocidad {1}x · {2} · emitidas {3} · pendientes {4} · manuales {5} · fallos {6}",
    ),
    ("msg.paused", "paused", "en pausa"),
    ("msg.running", "running", "en marcha"),
    // --- Interactive console ------------------------------------------------
    (
        "console.help",
        "commands: pause | resume | speed <x> | step <secs> | fire <bib|chip> <tp> | burst <n> <tp> | ghost <tp> | \
         disconnect <tp|*> [secs] | malformed <tp|*> | status | quit",
        "comandos: pause | resume | speed <x> | step <seg> | fire <dorsal|chip> <punto> | burst <n> <punto> | \
         ghost <punto> | disconnect <punto|*> [seg] | malformed <punto|*> | status | quit",
    ),
    ("console.unknown", "unknown command \"{0}\"", "comando desconocido \"{0}\""),
    ("console.missing_number", "missing number", "falta un número"),
    ("console.bad_number", "not a number: {0}", "no es un número: {0}"),
    ("console.missing_argument", "missing argument", "falta un argumento"),
    // --- Errors -------------------------------------------------------------
    ("err.prefix", "error", "error"),
    ("err.drift", "--drift expects TIMING_POINT=ms, got \"{0}\"", "--drift espera PUNTO=ms, recibido \"{0}\""),
    (
        "err.at",
        "--at expects SECONDS=COMMAND (e.g. 600=burst 50 START), got \"{0}\"",
        "--at espera SEGUNDOS=COMANDO (p. ej. 600=burst 50 START), recibido \"{0}\"",
    ),
    (
        "err.output_format",
        "expected kind:TIMING_POINT=target, got \"{0}\"",
        "se esperaba tipo:PUNTO=destino, recibido \"{0}\"",
    ),
    ("err.output_kind", "unknown output kind \"{0}\" (kinds: {1})", "tipo de salida desconocido \"{0}\" (tipos: {1})"),
    ("err.read_file", "cannot read {0}", "no se puede leer {0}"),
    ("err.timezone", "unknown time zone \"{0}\"", "zona horaria desconocida \"{0}\""),
    ("err.invalid_toml", "invalid scenario TOML", "TOML de escenario no válido"),
    ("err.no_splits", "scenario has no splits", "el escenario no tiene parciales"),
    (
        "err.unknown_tp",
        "split {0} uses unknown timing point {1}",
        "el parcial {0} usa un punto de cronometraje desconocido: {1}",
    ),
    ("err.first_split", "the first split must be the start", "el primer parcial debe ser la salida"),
    ("err.last_split", "the last split must be the finish", "el último parcial debe ser la meta"),
    (
        "err.leg_needed",
        "every split after the start needs a leg",
        "cada parcial después de la salida necesita un tramo (leg)",
    ),
    (
        "err.need_cat_wave",
        "scenario needs at least one category and one wave",
        "el escenario necesita al menos una categoría y una oleada",
    ),
    ("err.start_format", "start \"{0}\" must be YYYY-MM-DDTHH:MM:SS", "la salida \"{0}\" debe ser AAAA-MM-DDTHH:MM:SS"),
    ("err.dst_gap", "the start falls in a DST gap", "la salida cae en un salto de hora (cambio de horario)"),
    ("err.unresolvable_time", "unresolvable local time", "hora local imposible de resolver"),
    (
        "err.no_reads",
        "no reads found in the replay input ({0} unparseable lines)",
        "no hay lecturas en el fichero a reproducir ({0} líneas no válidas)",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<String> {
        let mut out: Vec<String> = (0..10).map(|i| format!("{{{i}")).filter(|p| s.contains(p.as_str())).collect();
        if s.contains("{kinds}") {
            out.push("{kinds}".into());
        }
        out
    }

    #[test]
    fn every_key_has_both_translations() {
        let mut seen = std::collections::HashSet::new();
        for (key, en, es) in CATALOG {
            assert!(seen.insert(*key), "duplicate key {key}");
            assert!(!en.trim().is_empty(), "{key}: empty English");
            assert!(!es.trim().is_empty(), "{key}: empty Spanish");
            assert_eq!(placeholders(en), placeholders(es), "{key}: placeholders differ");
        }
        for k in OUTPUT_KINDS {
            assert!(!k.en.is_empty() && !k.es.is_empty(), "{}", k.name);
            assert!(k.example.starts_with(&format!("{}:", k.name)), "{}", k.name);
        }
        let names: std::collections::HashSet<_> = OUTPUT_KINDS.iter().map(|k| k.name).collect();
        assert_eq!(names.len(), OUTPUT_KINDS.len(), "duplicate output kind");
    }

    #[test]
    fn output_kind_table_lists_the_new_protocols() {
        let names = output_kind_names();
        for kind in
            ["llrp", "chronotrack-client", "p3", "serial-ipico", "serial-rr", "serial-csv", "ubidium", "ubidium-client"]
        {
            assert!(names.split(", ").any(|n| n == kind), "{kind} missing");
        }
        assert!(output_kinds_long(Lang::Es).contains("pseudoterminal"));
        assert!(output_kinds_long(Lang::En).contains("pseudo-terminal"));
    }

    #[test]
    fn detection_order_is_flag_env_locale_default() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        // Flag beats everything.
        assert_eq!(Lang::detect(Some("es"), env(&[(LANG_ENV, "en"), ("LANG", "en_US.UTF-8")])), Lang::Es);
        assert_eq!(Lang::detect(Some("en"), env(&[(LANG_ENV, "es"), ("LC_ALL", "es_ES.UTF-8")])), Lang::En);
        // Then WODIRA_EMU_LANG.
        assert_eq!(Lang::detect(None, env(&[(LANG_ENV, "es"), ("LANG", "en_US.UTF-8")])), Lang::Es);
        assert_eq!(Lang::detect(None, env(&[(LANG_ENV, "en"), ("LANG", "es_ES.UTF-8")])), Lang::En);
        // An invalid value falls through to the locale.
        assert_eq!(Lang::detect(Some("fr"), env(&[(LANG_ENV, "de"), ("LANG", "es_AR.UTF-8")])), Lang::Es);
        // Locale: LC_ALL, then LC_MESSAGES, then LANG.
        assert_eq!(Lang::detect(None, env(&[("LC_ALL", "es_ES.UTF-8"), ("LANG", "en_US")])), Lang::Es);
        assert_eq!(Lang::detect(None, env(&[("LC_ALL", ""), ("LC_MESSAGES", "en_GB"), ("LANG", "es_ES")])), Lang::En);
        assert_eq!(Lang::detect(None, env(&[("LANG", "es_MX.UTF-8")])), Lang::Es);
        assert_eq!(Lang::detect(None, env(&[("LANG", "C.UTF-8")])), Lang::En);
        // Default.
        assert_eq!(Lang::detect(None, env(&[])), Lang::En);
    }

    #[test]
    fn prescans_the_lang_flag() {
        assert_eq!(Lang::prescan(&["emu", "--lang", "es", "run"]).as_deref(), Some("es"));
        assert_eq!(Lang::prescan(&["emu", "run", "--lang=en"]).as_deref(), Some("en"));
        assert_eq!(Lang::prescan(&["emu", "run", "--", "--lang", "es"]), None);
        assert_eq!(Lang::prescan(&["emu", "profiles"]), None);
    }

    #[test]
    fn formats_placeholders() {
        assert_eq!(tfl(Lang::En, "msg.replay_summary", &[&3, &7]), "replaying 3 reads over 7 s");
        assert_eq!(tfl(Lang::Es, "msg.replay_summary", &[&3, &7]), "reproduciendo 3 lecturas en 7 s");
    }
}
