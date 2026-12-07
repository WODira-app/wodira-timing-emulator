# Wodira Timing Emulator

Deterministic race emulator for sports timing, and the wire-format library it is built on. It simulates participants crossing timing mats and emits the reads over the protocols real equipment uses, so timing software can be tested end to end without hardware.

*Versión en español: [crates/wodira-timing-emulator/README.es.md](crates/wodira-timing-emulator/README.es.md).*

| Crate | What it is |
|---|---|
| [`wodira-timing-emulator`](crates/wodira-timing-emulator/README.md) | The emulator (CLI): road, trail, cycling, hybrid and triathlon profiles or your own scenario, fault injection, replay, English and Spanish interface |
| [`wodira-timing-protocols`](crates/wodira-timing-protocols/README.md) | Parsers and encoders: RACE RESULT decoder and Ubidium, Impinj IoT Device Interface, LLRP, MYLAPS T&S, AMB P3, ChronoTrack CTP01, Ipico, timingsense TsV1, delimited files |

## Download

The [latest release](https://github.com/WODira-app/wodira-timing-emulator/releases/latest) has an installer per system (`.exe` for Windows, `.pkg` for macOS Apple Silicon and Intel, `.deb` and `.AppImage` for Linux x86_64 and arm64) and portable archives. It is a command-line tool: after installing, open a new terminal and run `wodira-timing-emulator --help`. Nothing is code-signed.

## Quick start

```sh
cargo run --release -p wodira-timing-emulator -- run --profile road --speed 20 \
  --output rr-tcp:FINISH=127.0.0.1:3601
cargo run -p wodira-timing-emulator -- --help
```

Rust 1.88 or newer. Every output kind, option and limitation is in the [emulator README](crates/wodira-timing-emulator/README.md).

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

[`tools/ubidium-sdk-interop`](tools/ubidium-sdk-interop/README.md) checks the Ubidium output against RACE RESULT's own SDK classes (the SDK is not included).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

RACE RESULT, Ubidium, Impinj, MYLAPS, AMB, ChronoTrack, Ipico, timingsense, HYROX and other names are trademarks of their respective owners. This project is not affiliated with, endorsed by or sponsored by any of them.
