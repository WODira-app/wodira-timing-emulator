# wodira-timing-emulator

*[Leer en español](README.es.md)*

A deterministic race emulator for sports timing. It simulates participants crossing timing mats (road races, trail, cycling circuits, hybrid fitness races, triathlon or your own course) and emits every read through the **same wire protocols real timing equipment uses**: decoders, RFID readers, exporters and incrementally written files. Point your timing software at it and test end to end without hardware.

- Same seed, same race: every simulation is reproducible.
- Virtual clock: real time, accelerated (`--speed 100`), paused and stepped.
- Fault injection: start bursts, chip bounces, ghost chips, cut links, latency, corrupt records and clock drift.
- Replay of recorded files keeping their original timing.
- English and Spanish interface (`--lang en|es`).

> **License:** MIT OR Apache-2.0, at your option (see [License](#license)).

## Supported outputs

Each output is `kind:TIMING_POINT=target` (`--output`, repeatable). `*` as the timing point makes the output serve every point. `wodira-timing-emulator run --help` prints this same list.

| Kind | What it emits | Role | Public documentation |
|---|---|---|---|
| `rr-tcp` | RACE RESULT System/Active decoder TCP protocol (`;`-delimited passings, `#P;` push, protocol 1.0–2.6) | TCP server (3601) | [RACE RESULT KB 19: Decoder TCP/IP](https://www.raceresult.com/en-ca/support/kbexport2?id=19) |
| `rr-tcp-client` | Same, decoder in client mode | connects to the target | same |
| `ubidium` | RACE RESULT Ubidium gRPC `OpenPassingStream` (start by id, passing number or reference; end by `count`, newest passing or until stopped) and `OpenStatusStream` (battery, GPS, firmware; partial updates), h2c without TLS. `?shout=<host:port>` adds the UDP `Shout` broadcast every 2 s (`ubidium:FINISH=0.0.0.0:50051?shout=255.255.255.255:3603`) | gRPC server | [RACE RESULT KB 33019: Ubidium SDK](https://www.raceresult.com/en-us/support/kbexport2?id=33019) |
| `ubidium-client` | RACE RESULT Ubidium configured with a "custom server": connects out to a `TimingServer` (`ubidium-client:FINISH=127.0.0.1:8443`, h2c), sends its id in the `device-id` metadata, keeps the passing, status and command streams open, answers `CmdPing` and reconnects when a stream ends. The device also answers the unary `Ping` in server mode | gRPC client | same |
| `impinj-http` | Impinj IoT Device Interface HTTP event stream (NDJSON `tagInventoryEvent`) | HTTP server | [Impinj IoT Device Interface](https://platform.impinj.com/site/docs/reader_api_welcome/) |
| `impinj-mqtt` | Same events published to an MQTT broker (`mqtt://host:port/topic`) | MQTT client | same |
| `llrp` | EPCglobal Low Level Reader Protocol 1.0.1/1.1 (`RO_ACCESS_REPORT`) | TCP server (5084) | [GS1 LLRP standard](https://www.gs1.org/standards/epc-rfid/llrp) |
| `mylaps-client` | MYLAPS Timing & Scoring TCP/IP exporter (`Passing` V2, `Store` V1, resend until ack) | connects to the target (3097) | MYLAPS *T&S TCP-IP V2 Protocol* (vendor document) |
| `p3` | AMB/MYLAPS P3 binary decoder protocol | TCP server (5403) | no public specification; based on open-source parsers |
| `chronotrack-client` | ChronoTrack Socket Protocol 1 (CTP01, `CT01_33` observations) | connects to the target (61611) | ChronoTrack *Socket Protocol 1* (vendor document) |
| `ipico` | Ipico reader ASCII tag stream (`aa…` lines with LRC) | TCP server (10000) | *IPICO Reader Serial Protocol* (vendor document) |
| `timingsense` | timingsense TSConnector socket export TsV1 | TCP server (2020) | timingsense *Socket Export Guide* (vendor document) |
| `serial-ipico`, `serial-rr`, `serial-csv` | Ipico lines, RACE RESULT passings or CSV on a serial line: target `auto` creates a pseudo-terminal (Unix) and prints its path; any other target is an existing serial device | serial port | as above |
| `file-csv` | Appended CSV (`bib,tag,timestamp,antenna,rssi_dbm`) | file | — |
| `file-rr` | Appended RACE RESULT passing file | file | — |
| `file-jsonl` | Appended Impinj JSON Lines | file | — |

The encoders live in the companion crate [`wodira-timing-protocols`](../wodira-timing-protocols/README.md), which also parses every format.

## Build and install

Requires Rust (the workspace pins its toolchain in `rust-toolchain.toml`; the crate's minimum is in `Cargo.toml`, `rust-version`).

```sh
cargo build --release -p wodira-timing-emulator
# binary: target/release/wodira-timing-emulator
cargo install --path crates/wodira-timing-emulator   # optional
```

The commands below assume the binary is on your `PATH`; from a checkout, replace `wodira-timing-emulator` with `cargo run -p wodira-timing-emulator --`.

## Quick start

```sh
# Built-in profiles
wodira-timing-emulator profiles

# A 10 km road race, 100× faster, served as a RACE RESULT decoder on port 3601
wodira-timing-emulator run --profile road --speed 100 --output rr-tcp:FINISH=127.0.0.1:3601

# Several outputs at once; interactive console on stdin
wodira-timing-emulator run --profile road --speed 100 --interactive \
  --output rr-tcp:FINISH=127.0.0.1:3601 \
  --output impinj-http:KM5=127.0.0.1:8080 \
  --output file-csv:START=./start.csv

# Participants list + course for your timing software, then the race
wodira-timing-emulator roster --profile hybrid --out-dir ./setup   # participants.csv + setup.json
wodira-timing-emulator run --profile hybrid --speed 50 --write-setup ./setup \
  --output llrp:*=0.0.0.0:5084

# Start from a profile, edit, run your own scenario
wodira-timing-emulator scenario --profile trail > trail.toml
wodira-timing-emulator run --scenario trail.toml --speed 200 --output file-rr:*=./trail.txt

# Bundled example
wodira-timing-emulator run --scenario crates/wodira-timing-emulator/scenarios/club-5k.toml \
  --speed 50 --output 'file-csv:*=./club-5k.csv'
```

Quote targets containing `*` in shells that expand globs (`'file-csv:*=./x.csv'`).

### Profiles

| Profile | What it simulates |
|---|---|
| `road` | Mass start by corrals (two waves), km splits, gun time; 1500 participants, 10 km |
| `trail` | Aid stations, elevation, DNFs and cut-offs; 400 participants, 42 km |
| `cycling` | Laps over a single line, bunch finishes; 120 riders, 10 × 6 km |
| `hybrid` | HYROX-style format: 8 × (1 km run + station), heats of 20, roxzone mats crossed repeatedly |
| `triathlon` | Swim, T1, bike, T2, run; men and women waves |

Profile knobs: `--participants`, `--distance-km`, `--laps`, `--start`, `--timezone`, `--chip-format` (`epc`, `transponder`, `bib`, `mylaps`, `ipico`).

## Scenario TOML reference

`wodira-timing-emulator scenario --profile <p>` prints a complete scenario; [`scenarios/club-5k.toml`](scenarios/club-5k.toml) is a small hand-written one.

| Key | Meaning |
|---|---|
| `name` | Race name |
| `discipline` | `road`, `trail`, `cycling`, `hybrid`, `triathlon` (sets base paces and gun/chip timing mode) |
| `timezone` | IANA zone of the equipment clocks (e.g. `Europe/Madrid`) |
| `start` | Local start of the first wave, `YYYY-MM-DDTHH:MM:SS` (optional, default now) |
| `participants` | Number of entries |
| `seed` | Random seed (default 42) |
| `chip_format` | `epc`, `transponder`, `bib`, `mylaps`, `ipico` |
| `min_lap_secs` | Minimum seconds between two laps on the same mat (written to `setup.json`; default 10) |
| `[[timing_points]]` | `id`, `name`, `antennas` (default 2) |
| `[[splits]]` | Ordered course: `id`, `name`, `timing_point`, `kind` (`start` first, `finish` last, `split` in between), `lap` (default 1), `distance_m`, `cutoff_secs` (pulled out when later than this after their gun), `leg` |
| `leg` | Effort leading to the split: `kind` (`run`, `bike`, `swim`, `station`, `transition`), `distance_m`, `nominal_secs` (stations/transitions), `elevation_gain_m`, `label` |
| `[[categories]]` | `id`, `gender`, `share` (weight in the field), `pace_factor` (1.0 average, < 1 faster), `team_size` (2 for pairs sharing one chip) |
| `[[waves]]` | `id`, `offset_secs` (gun offset), `crossing_spread_secs` (time for the wave to cross the start), `categories` (empty = any), `capacity` (heat size) |
| `[behaviour]` | `bounce_rate`, `dns_rate`, `dnf_rate`, `miss_rate`, `ghost_rate`, `ability_sd`, `bunch_gap_secs` (cycling drafting) |

Command-line `--participants`, `--start`, `--seed` and `--timezone` override the file; the file's own seed and timezone are kept otherwise. `run` also accepts `--bounce-rate`, `--ghost-rate` and `--dnf-rate`.

`roster` and `run --write-setup` write two neutral files: `participants.csv` (`bib,chips,name,category,gender,wave`) and `setup.json` (timing points, ordered splits, gun time per wave, timing mode).

## Faults

| Option / console command | Fault |
|---|---|
| waves with `crossing_spread_secs`, `burst <n> <tp>` | Mass start bursts |
| `bounce_rate`, `--bounce-rate` | Repeated reads of the same chip within seconds |
| `ghost_rate`, `ghost <tp>` | Unregistered chips |
| `--disconnect-every N --disconnect-for S`, `disconnect <tp\|*> [secs]` | Abrupt socket close; new connections refused for a while |
| `--latency-ms` | Latency added to every network write |
| `--malformed-rate`, `malformed <tp\|*>` | Corrupt records |
| `--drift TP=ms` | Device clock drift per timing point (`*` for all) |
| `--rr-no-gps` | RACE RESULT dates `0000-00-0N` (no GPS) |
| `--rr-test-mode` | Decoder boots in test mode until `STARTOPERATION` |
| `--impinj-manual-start` | The reader waits for a preset start call |
| `--split-file-writes` | File lines written in two flushes (partial lines) |

### Interactive console and scheduled commands

With `--interactive` the emulator reads commands from stdin:

```text
pause | resume | speed <x> | step <secs> | fire <bib|chip> <tp> | burst <n> <tp> | ghost <tp> |
disconnect <tp|*> [secs] | malformed <tp|*> | status | quit
```

The same commands can be scheduled from the command line at a race time (seconds since the first gun) with `--at SECONDS=COMMAND`, repeatable:

```sh
wodira-timing-emulator run --profile road --speed 50 --output rr-tcp:*=127.0.0.1:3601 \
  --at '0=burst 200 START' --at '900=disconnect FINISH 20' --at '1200=fire 1042 FINISH' --at '1500=ghost FINISH'
```

Scheduled commands only fire while the run is active: with the default exit-when-done behaviour, commands later than the last read need `--keep-alive`.

## Replay

Re-emit a recorded file keeping the original spacing between reads, through any output:

```sh
wodira-timing-emulator replay --input ./finish.txt --format rr --timing-point FINISH \
  --output rr-tcp:FINISH=127.0.0.1:3601
```

Formats: `csv` (`bib,tag,timestamp,antenna,rssi_dbm`), `rr` (RACE RESULT passings, with or without `#P;`, usually `.txt`), `jsonl` (Impinj events). Timestamps are re-based so the first read happens now (`--keep-timestamps` keeps them); `--race-date` resolves RACE RESULT dates without GPS. Unparseable lines are skipped and counted.

## Determinism

The race (participants, chips, abilities, every crossing, bounces and ghosts) depends only on the scenario and its seed: the same scenario with the same `--seed` produces exactly the same reads, on any machine. Wall-clock dependent values are the start time when `--start` is not given and the moment interactive or scheduled commands are processed. Fault draws use their own seeded stream.

## Language

The interface (help, messages, errors, console) is available in English and Spanish. Selection order: `--lang en|es`, then the `WODIRA_EMU_LANG` environment variable, then the system locale (`LC_ALL`, `LC_MESSAGES`, `LANG`; Spanish when it starts with `es`), else English. Wire output, file formats, TOML keys, flag names and console command words are never translated. Contributions for more languages are welcome (`src/i18n.rs`).

## Limitations

- Built-in profile *data* (course names such as "Meta", category ids) is in Spanish; it is scenario content, not interface text. Write your own scenario for other names.
- Diagnostic log lines (connections, output errors) are English `tracing` logs; set `RUST_LOG=warn` to quiet them.
- Ubidium is served without TLS (h2c); real devices use TLS on port 443. Its `Shout` puts `h2c://host:port` in `address` so a listener knows where to connect; a real device sends its IP and serves TLS on 443. Checked against RACE RESULT's own SDK classes with [`tools/ubidium-sdk-interop`](../../tools/ubidium-sdk-interop/README.md).
- Pseudo-terminal serial outputs need a Unix-like OS.
- AMB P3 has no public specification: its CRC and some field sizes are assumptions (see `wodira-timing-protocols`).
- Reads are generated from a statistical model; they are plausible, not a replica of any real event.

## Trademarks and affiliation

RACE RESULT, Ubidium, Impinj, MYLAPS, AMB, ChronoTrack, Ipico, timingsense, Copérnico, HYROX and other names are trademarks of their respective owners. This project is not affiliated with, endorsed by or sponsored by any of them. Protocol implementations are based on publicly available documentation and, where none exists, on interoperable open-source implementations; they are provided for testing and interoperability.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

See also [CHANGELOG.md](CHANGELOG.md) and [CONTRIBUTING.md](CONTRIBUTING.md).
