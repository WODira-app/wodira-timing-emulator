//! Wodira Emulator/Simulator Timing.
//!
//! Generates deterministic races (road, trail, cycling, hybrid, triathlon or
//! custom TOML scenarios) and emits the reads through the same wire
//! protocols real equipment uses, so a timing agent can be tested end to end
//! without hardware.

pub mod clock;
pub mod i18n;
pub mod outputs;
pub mod prng;
pub mod replay;
pub mod runner;
pub mod scenario;
pub mod simulate;
