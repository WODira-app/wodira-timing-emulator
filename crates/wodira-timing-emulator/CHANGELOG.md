# Changelog

All notable changes to `wodira-timing-emulator` are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- English and Spanish interface: `--lang en|es`, `WODIRA_EMU_LANG`, or the system locale. Help, progress lines, errors and the interactive console are translated; wire output is not.
- `--at SECONDS=COMMAND` schedules console commands (`fire`, `burst`, `ghost`, `disconnect`, `malformed`, `speed`, `pause`, `quit`…) at a race time from the command line.
- Output kinds `llrp`, `chronotrack-client`, `p3` and pseudo-terminal serial outputs (`serial-ipico`, `serial-rr`, `serial-csv`) listed in `--output` help.
- Bundled example scenario `scenarios/club-5k.toml`.
- Ubidium: `OpenStatusStream` (battery, GPS, firmware, partial updates), the UDP `Shout` availability broadcast (`?shout=host:port`), and the `count` / `CURRENTLY_EXISTING` / `END_OF_FILE` ends of a passing request. Checked against RACE RESULT's own SDK classes.
- README (English and Spanish), CONTRIBUTING.
- Ubidium: the device answers the unary `Ping`, and a new `ubidium-client` output plays a Ubidium configured with a custom server: it connects out to a `TimingServer`, sends its id in the `device-id` metadata, keeps the passing, status and command streams open, answers `CmdPing` and reconnects.

### Changed

- The binary uses mimalloc as its global allocator (feature `mimalloc`, on by default): reads are allocated and freed on different tokio workers, where glibc malloc contends; a 30 000-runner race at full speed runs about 2.7x faster.

### Fixed

- An output whose client stops reading no longer freezes the race: after 2 s with a full queue its events are dropped (counted and reported) until it catches up.
- Simulated link latency no longer caps throughput: delayed messages overlap, as on a slow link.
- A failing `accept` (for example, out of file descriptors) backs off instead of spinning.
- File outputs are buffered and written in batches, much faster in fast-forward runs.
- A scenario file's own `seed` and `timezone` were overwritten by the command-line defaults; they are now kept unless `--seed` / `--timezone` are given.

## [0.1.0]

### Added

- Deterministic race simulation: built-in profiles (`road`, `trail`, `cycling`, `hybrid`, `triathlon`) and TOML scenarios with waves, categories, splits, legs and behaviour knobs.
- Virtual clock (real time, accelerated, paused, stepped) and interactive console.
- Outputs: RACE RESULT decoder (server and client mode) and Ubidium gRPC, Impinj IoT Device Interface (HTTP stream, MQTT), MYLAPS T&S exporter, Ipico, timingsense TsV1, incremental CSV/RACE RESULT/JSONL files.
- Fault injection: disconnects, latency, malformed records, clock drift, bounces, ghosts, decoder without GPS or in test mode.
- Replay of CSV, RACE RESULT and Impinj JSONL recordings.
- `participants.csv` and `setup.json` export.
