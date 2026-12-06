//! Impinj IoT Device Interface (R700 family) reader events.
//!
//! Based on the IoT Device Interface OpenAPI spec v1.7 (`ReaderEvent`,
//! `TagInventoryEvent`). The same JSON object is delivered over:
//!
//! * HTTP stream `GET /api/v1/data/stream`: one JSON event per line; a bare
//!   CR-LF is sent as keep-alive when idle (clients should reconnect after
//!   ~90 s without any byte).
//! * MQTT: one event per message, published to the configured `eventTopic`.
//! * Webhook `PUT`: a JSON **array** of events (may be empty).
//!
//! Field notes: `epc`/`tid` are base64, `epcHex`/`tidHex` uppercase hex;
//! `peakRssiCdbm` and `transmitPowerCdbm` are centi-dBm integers
//! (-5750 = -57.50 dBm); `frequency` is kHz; `timestamp` is RFC 3339 UTC with
//! up to nanosecond precision. Every `tagInventoryEvent` field is optional
//! because each can be disabled in `eventConfig.tagInventory`.

use base64::Engine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ParseError;

pub const STREAM_PATH: &str = "/api/v1/data/stream";
/// Seconds without data after which a stream client should reconnect.
pub const STREAM_IDLE_RECONNECT_SECS: u64 = 90;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderEvent {
    pub timestamp: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    pub event_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_inventory_event: Option<TagInventoryEvent>,
    /// Every other `*Event` property, preserved verbatim.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInventoryEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epc_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tid_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antenna_port: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antenna_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_rssi_cdbm: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transmit_power_cdbm: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_time: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_angle: Option<f64>,
}

impl TagInventoryEvent {
    /// EPC as uppercase hex, from `epcHex` or by decoding the base64 `epc`
    /// (standard or URL-safe alphabet, padded or not).
    pub fn epc_hex(&self) -> Option<String> {
        if let Some(hex) = self.epc_hex.as_deref().filter(|h| !h.is_empty()) {
            return Some(hex.to_ascii_uppercase());
        }
        let b64 = self.epc.as_deref()?.trim();
        let engines = [
            base64::engine::general_purpose::STANDARD,
            base64::engine::general_purpose::URL_SAFE,
            base64::engine::general_purpose::STANDARD_NO_PAD,
            base64::engine::general_purpose::URL_SAFE_NO_PAD,
        ];
        let bytes = engines.iter().find_map(|e| e.decode(b64).ok())?;
        Some(bytes.iter().map(|b| format!("{b:02X}")).collect())
    }

    /// `peakRssiCdbm` converted to dBm.
    pub fn peak_rssi_dbm(&self) -> Option<f64> {
        self.peak_rssi_cdbm.map(|c| f64::from(c) / 100.0)
    }
}

/// Encodes a hex EPC the way the reader does by default (`epc`, base64).
pub fn epc_base64_from_hex(hex: &str) -> Option<String> {
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// A message received from any Impinj transport.
// Parsed and consumed one at a time; the size gap does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum ImpinjMessage {
    /// Blank CR-LF line on the HTTP stream.
    KeepAlive,
    TagInventory {
        event: ReaderEvent,
        tag: TagInventoryEvent,
    },
    /// Any other event type (antennaConnected, inventoryStatus, overflow...).
    Other(ReaderEvent),
}

impl ImpinjMessage {
    /// Parses one stream line or one MQTT payload.
    pub fn parse(payload: &str) -> Result<Self, ParseError> {
        let payload = payload.trim();
        if payload.is_empty() {
            return Ok(ImpinjMessage::KeepAlive);
        }
        let event: ReaderEvent = serde_json::from_str(payload).map_err(|e| ParseError::Json(e.to_string()))?;
        Ok(Self::from_event(event))
    }

    /// Parses a webhook body: an array of events (possibly empty) or a single
    /// event object.
    pub fn parse_many(body: &str) -> Result<Vec<Self>, ParseError> {
        let body = body.trim();
        if body.starts_with('[') {
            let events: Vec<ReaderEvent> = serde_json::from_str(body).map_err(|e| ParseError::Json(e.to_string()))?;
            Ok(events.into_iter().map(Self::from_event).collect())
        } else {
            Self::parse(body).map(|m| vec![m])
        }
    }

    fn from_event(mut event: ReaderEvent) -> Self {
        match (event.event_type.as_str(), event.tag_inventory_event.take()) {
            ("tagInventory", Some(tag)) => ImpinjMessage::TagInventory { event, tag },
            (_, tag) => {
                event.tag_inventory_event = tag;
                ImpinjMessage::Other(event)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real R700 capture (gateway wrapper removed).
    const FULL: &str = r#"{"timestamp":"2023-06-28T07:24:00.277766184Z","hostname":"impinj-14-2f-f4","eventType":"tagInventory","tagInventoryEvent":{"epc":"4sRRo6UBH6APNUaT","epcHex":"E2C451A3A5011FA00F354693","tid":"4sRRoyAAJpN5qv0A","tidHex":"E2C451A32000269379AAFD00","pc":"NAA=","antennaPort":2,"antennaName":"MQTT","peakRssiCdbm":-5750,"frequency":921625,"transmitPowerCdbm":1000,"lastSeenTime":"2023-06-28T07:24:00.225324Z","phaseAngle":208.82,"tagMemoryData":[{"memoryBank":"user","wordOffset":0,"tagDataHex":""}]}}"#;
    // Default event configuration: base64 EPC only.
    const DEFAULTS: &str = r#"{"timestamp":"2026-02-26T17:13:37.432087177Z","eventType":"tagInventory","tagInventoryEvent":{"epc":"ikUCJA==","antennaPort":3,"peakRssiCdbm":-7400,"frequency":866900,"transmitPowerCdbm":3150}}"#;

    #[test]
    fn parses_full_capture() {
        let ImpinjMessage::TagInventory { event, tag } = ImpinjMessage::parse(FULL).unwrap() else { panic!() };
        assert_eq!(event.hostname.as_deref(), Some("impinj-14-2f-f4"));
        assert_eq!(event.timestamp.timestamp_subsec_nanos(), 277_766_184);
        assert_eq!(tag.epc_hex().as_deref(), Some("E2C451A3A5011FA00F354693"));
        assert_eq!(tag.antenna_port, Some(2));
        assert_eq!(tag.peak_rssi_dbm(), Some(-57.5));
        assert_eq!(tag.peak_rssi_cdbm, Some(-5750));
    }

    #[test]
    fn decodes_base64_epc_when_hex_disabled() {
        let ImpinjMessage::TagInventory { tag, .. } = ImpinjMessage::parse(DEFAULTS).unwrap() else { panic!() };
        assert_eq!(tag.epc_hex().as_deref(), Some("8A450224"));
        assert_eq!(tag.peak_rssi_dbm(), Some(-74.0));
        // Same EPC encoded back.
        assert_eq!(epc_base64_from_hex("8A450224").as_deref(), Some("ikUCJA=="));
        // The base64 decode must match the reader's own hex for the full capture.
        assert_eq!(epc_base64_from_hex("E2C451A3A5011FA00F354693").as_deref(), Some("4sRRo6UBH6APNUaT"));
    }

    #[test]
    fn keepalive_other_events_and_webhook_batches() {
        assert_eq!(ImpinjMessage::parse("\r\n").unwrap(), ImpinjMessage::KeepAlive);
        let status = r#"{"timestamp":"2026-12-05T10:00:00Z","eventType":"inventoryStatus","inventoryStatusEvent":{"status":"running"}}"#;
        let ImpinjMessage::Other(ev) = ImpinjMessage::parse(status).unwrap() else { panic!() };
        assert_eq!(ev.event_type, "inventoryStatus");
        assert!(ev.other.contains_key("inventoryStatusEvent"));
        assert!(ImpinjMessage::parse_many("[]").unwrap().is_empty());
        assert_eq!(ImpinjMessage::parse_many(&format!("[{FULL},{DEFAULTS}]")).unwrap().len(), 2);
    }

    #[test]
    fn rejects_corrupt_payloads() {
        assert!(matches!(ImpinjMessage::parse("{\"eventType\":"), Err(ParseError::Json(_))));
        assert!(matches!(ImpinjMessage::parse(r#"{"eventType":"tagInventory"}"#), Err(ParseError::Json(_))));
        let bad_epc = TagInventoryEvent { epc: Some("%%%".into()), ..Default::default() };
        assert_eq!(bad_epc.epc_hex(), None);
    }

    #[test]
    fn serialises_like_the_reader() {
        let ImpinjMessage::TagInventory { mut event, tag } = ImpinjMessage::parse(DEFAULTS).unwrap() else { panic!() };
        event.tag_inventory_event = Some(tag);
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["tagInventoryEvent"]["peakRssiCdbm"], -7400);
        assert_eq!(json["eventType"], "tagInventory");
        assert!(json.get("hostname").is_none());
    }
}
