# Changelog

All notable changes to `wodira-timing-protocols` are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `llrp`: EPCglobal Low Level Reader Protocol 1.0.1/1.1.
- `chronotrack`: ChronoTrack Socket Protocol 1 (CTP01).
- `p3`: AMB/MYLAPS P3 binary decoder protocol (no public specification; assumptions documented).
- `ubidium`: status stream (`Status`, `StatusRequest`, `StatusResponse`, partial-update merge) and the UDP availability broadcast (`Shout`, `shout_target`).
- README (English and Spanish), CONTRIBUTING.
- `ubidium`: `Ping` and `CmdPing`/`CmdPong` keep-alives, `CommandRequest`/`CommandResponse`, and the `TimingServer` method paths plus the `device-id` metadata key (device connects out).

### Fixed

- `llrp`: the framer no longer takes quadratic time on a burst of messages.

## [0.1.0]

### Added

- `race_result`: RACE RESULT decoder TCP protocol 1.0–2.6.
- `ubidium`: RACE RESULT Ubidium gRPC passing stream messages.
- `impinj`: Impinj IoT Device Interface events.
- `mylaps`: MYLAPS Timing & Scoring TCP/IP exporter (V1/V2).
- `ipico`: Ipico ASCII tag stream.
- `timingsense`: timingsense TSConnector TsV1 socket export.
- `delimited`: configurable delimited text.
