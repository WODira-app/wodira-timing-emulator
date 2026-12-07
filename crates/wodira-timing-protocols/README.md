# wodira-timing-protocols

*[Leer en español](README.es.md)*

Parsers and encoders for the wire formats of sports timing equipment: decoders, UHF RFID readers, exporters and delimited files. Pure Rust, no I/O, no async runtime: it turns bytes and lines into typed values and back. It knows nothing about events, results or any particular timing service.

It is the shared vocabulary of [`wodira-timing-emulator`](../wodira-timing-emulator/README.md), which encodes reads with it, and of any software that wants to read the same equipment: what the emulator writes is exactly what this crate parses.

> **License:** MIT OR Apache-2.0, at your option (see [License](#license)).

## Supported formats

| Module | Format | Public documentation |
|---|---|---|
| `race_result` | RACE RESULT System/Active decoder TCP protocol: `;`-delimited passings (protocol 1.0–2.6, 6–20 fields), `#P;` push, `PASSINGS`, ranges, `SETPROTOCOL`, `GETMODE`/`STARTOPERATION` | [RACE RESULT KB 19: Decoder TCP/IP](https://www.raceresult.com/en-ca/support/kbexport2?id=19) |
| `ubidium` | RACE RESULT Ubidium gRPC passing and status streams, `Ping` and `CmdPing` keep-alives, the `TimingServer` method paths (device connects out) and the UDP `Shout` broadcast (port 3603): hand-written `prost` messages with the SDK field numbers, checked against the SDK's generated classes | [RACE RESULT KB 33019: Ubidium SDK](https://www.raceresult.com/en-us/support/kbexport2?id=33019) |
| `impinj` | Impinj IoT Device Interface JSON events (`tagInventoryEvent`, `epc`/`epcHex`, `peakRssiCdbm`, `lastSeenTime`) for the HTTP stream, MQTT and webhooks | [Impinj IoT Device Interface](https://platform.impinj.com/site/docs/reader_api_welcome/) |
| `llrp` | EPCglobal Low Level Reader Protocol 1.0.1/1.1: binary framing, TLV/TV parameters, the messages needed to run an inventory and receive tag reports | [GS1 LLRP standard](https://www.gs1.org/standards/epc-rfid/llrp) |
| `mylaps` | MYLAPS Timing & Scoring TCP/IP exporter: `@`-delimited messages, `Passing` V2 and `Store` V1, `Pong`/`Ack` | MYLAPS *T&S TCP-IP V2 Protocol* (vendor document) |
| `p3` | AMB/MYLAPS P3 binary decoder protocol: escaped frames, TLV records | no public specification; see the module docs for assumptions |
| `chronotrack` | ChronoTrack Socket Protocol 1 (CTP01): `~`-delimited, `CT01_33` observations, push and pull modes | ChronoTrack *Socket Protocol 1* (vendor document) |
| `ipico` | Ipico reader ASCII tag stream (`aa…` lines of 36/42 characters with LRC, first/last seen) | *IPICO Reader Serial Protocol* (vendor document) |
| `timingsense` | timingsense TSConnector socket export TsV1 (JSON arrays terminated by `\r`) | timingsense *Socket Export Guide* (vendor document) |
| `delimited` | Configurable delimited text (CSV/TSV/`|`/`;`), column mapping and timestamp formats | — |

Every module documents its source and, where a document is ambiguous or missing, the assumption made.

## Install

Not on crates.io yet. Use it from a checkout or a git dependency:

```toml
[dependencies]
wodira-timing-protocols = { git = "https://github.com/WODira-app/wodira-timing-emulator" }
```

```sh
cargo test -p wodira-timing-protocols
```

## Quick start

```rust
use wodira_timing_protocols::impinj::ImpinjMessage;
use wodira_timing_protocols::race_result::DecoderLine;

// A RACE RESULT decoder line (pushed passing).
let line = "#P;2;1000;0000-00-00;12:30:47.000;888;4;-60.000000;c23fef;0;;;;;;;;D-4476";
if let Ok(DecoderLine::PushedPassing(p)) = DecoderLine::parse(line) {
    println!("{} at {} (antenna {:?})", p.code, p.time, p.antenna());
}

// An Impinj IoT Device Interface event (HTTP stream line or MQTT payload).
let json = r#"{"timestamp":"2026-02-26T17:13:37.432Z","eventType":"tagInventory","tagInventoryEvent":{"epc":"ikUCJA==","antennaPort":3,"peakRssiCdbm":-7400}}"#;
if let Ok(ImpinjMessage::TagInventory { event, tag }) = ImpinjMessage::parse(json) {
    println!("{:?} at {} ({:?} dBm)", tag.epc_hex(), event.timestamp, tag.peak_rssi_dbm());
}
```

All parsers return `Result<_, ParseError>`; malformed input is an error value, never a panic.

## Design

- **Documented formats only.** Field meanings follow the vendor documents named in each module. Where there is no public document (AMB P3) the module says so and lists what is assumed.
- **Lossless where possible.** Optional fields stay `Option`; unknown fields or parameters are skipped, not rejected, when the format allows it.
- **Symmetric.** Each format can be parsed and emitted, so an emulator and a reader share one definition.
- **No I/O.** Framing helpers split byte streams; sockets, serial ports and files belong to the caller.

## Limitations

- Only the subsets needed to receive reads are modelled (no reader configuration beyond starting an inventory).
- AMB P3: the CRC algorithm and some encoded field sizes are assumptions; decoding never rejects a frame for its CRC.
- Vendor documents are not redistributed here; obtain them from the vendors.

## Trademarks and affiliation

RACE RESULT, Ubidium, Impinj, MYLAPS, AMB, ChronoTrack, Ipico, timingsense, Copérnico and other names are trademarks of their respective owners. This project is not affiliated with, endorsed by or sponsored by any of them. Protocol implementations are based on publicly available documentation and, where none exists, on interoperable open-source implementations; they are provided for interoperability.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

See also [CHANGELOG.md](CHANGELOG.md) and [CONTRIBUTING.md](CONTRIBUTING.md).
