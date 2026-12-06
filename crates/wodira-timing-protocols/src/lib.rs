//! Wire formats used by timing hardware and software on the market.
//!
//! This crate only models *documented* formats: it parses and emits them, and
//! knows nothing about Wodira, events or checkpoints. Both the agent and the
//! emulator depend on it, which guarantees that what the emulator writes is
//! exactly what the agent reads.
//!
//! * [`race_result`] — RACE RESULT decoder TCP protocol (`;`-delimited passings).
//! * [`impinj`] — Impinj IoT Device Interface JSON events (`tagInventoryEvent`).
//! * [`mylaps`] — MYLAPS Timing & Scoring TCP/IP exporter (`@`-delimited, V1/V2).
//! * [`ipico`] — Ipico Sports reader ASCII tag stream (`aa…` lines with LRC).
//! * [`ubidium`] — RACE RESULT Ubidium gRPC passing stream (protobuf messages).
//! * [`timingsense`] — timingsense TSConnector socket export TsV1 (Copérnico reads).
//! * [`chronotrack`] — ChronoTrack Socket Protocol 1 (CTP01, `~`-delimited, CT01_33 tag events).
//! * [`llrp`] — EPCglobal Low Level Reader Protocol 1.0.1/1.1 (binary TCP 5084, generic UHF readers).
//! * [`p3`] — AMB/MYLAPS P3 binary decoder protocol (escaped frames, TLV records).
//! * [`delimited`] — configurable delimited text (CSV/TSV/`|`/`;`) rows.

pub mod chronotrack;
pub mod delimited;
pub mod impinj;
pub mod ipico;
pub mod llrp;
pub mod mylaps;
pub mod p3;
pub mod race_result;
mod split;
pub mod timingsense;
pub mod ubidium;

pub use split::split_delimited;

/// Error returned by every parser in this crate.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("empty line")]
    Empty,
    #[error("expected at least {expected} fields, got {got}")]
    TooFewFields { expected: usize, got: usize },
    #[error("invalid {field}: {value:?}")]
    InvalidField { field: &'static str, value: String },
    #[error("missing {0}")]
    Missing(&'static str),
    #[error("invalid json: {0}")]
    Json(String),
    #[error("unsupported event type {0:?}")]
    UnsupportedEvent(String),
}

pub(crate) fn invalid(field: &'static str, value: impl Into<String>) -> ParseError {
    ParseError::InvalidField { field, value: value.into() }
}
