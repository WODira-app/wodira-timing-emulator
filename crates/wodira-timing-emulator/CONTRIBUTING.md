# Contributing

Thanks for helping. This crate is meant to stay **independent**: it must not depend on any service-specific crate (keep `wodira-timing-protocols` and `wodira-timing-emulator` free of product code).

## Before opening a pull request

```sh
cargo fmt --all --check
cargo clippy -p wodira-timing-emulator --all-targets
cargo test -p wodira-timing-emulator
```

All three must pass without warnings.

## Guidelines

- **Protocols from public documentation.** Cite the document (title, version, URL when public) in the module docs. Never paste confidential or NDA material. When something is not documented, say so in a comment and keep the behaviour tolerant.
- **Tests first.** Add a test with real wire examples (from the public document) for every format change; for the emulator, add a parse/encode round trip.
- **Determinism.** Anything random in the emulator goes through the seeded `Prng`; never use the system RNG or wall-clock time in the simulation.
- **Interface text.** User-facing strings of the emulator live in `src/i18n.rs` with English and Spanish translations (the tests fail if one is missing). Wire values, file formats, TOML keys, flag names and console command words are never translated.
- **New output kind.** Add the row to `OUTPUT_KINDS` in `src/i18n.rs` (help text), the encoder, the runner wiring, and the README table in both languages.
- Keep changes small and focused; update `CHANGELOG.md` under *Unreleased*.

## License

This crate is dual licensed under MIT OR Apache-2.0. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in it by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
