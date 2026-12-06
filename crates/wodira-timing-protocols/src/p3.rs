//! AMB/MYLAPS P3 decoder protocol (binary, TCP).
//!
//! Used by AMB/MYLAPS TranX, RC4 and ProChip-era decoders (cycling,
//! motorsport). The **decoder is the TCP server** (port **5403**, at most 4
//! connections); timing software connects as a client.
//!
//! There is no public specification. What is here comes from open-source
//! parsers (e.g. `datagutten/amb-p3-parser`):
//!
//! * Frame: start byte `0x8E` … end byte `0x8F`. Inside, `0x8D` escapes the
//!   next byte, sent as `byte + 0x20`. The encoder escapes `0x8D`, `0x8E` and
//!   `0x8F`; the decoder unescapes any `0x8D` pair.
//! * Unescaped header, little endian: `[0]` start, `[1]` version, `[2..4]`
//!   length of the whole record, `[4..6]` CRC, `[6..8]` flags, `[8..10]` type
//!   of record (TOR); then TLVs (`id u8`, `len u8`, little-endian value).
//! * Field sizes are driven by the TLV length, never assumed.
//!
//! **Unverified assumption — CRC:** no source we have documents the CRC
//! algorithm. [`Record::encode`] writes CRC-16/CCITT-FALSE (poly `0x1021`,
//! init `0xFFFF`) over the unescaped record with the CRC field zeroed, and
//! [`Record::decode`] never rejects a frame because of its CRC (it only
//! reports [`Decoded::crc_ok`]). Encoded TLV sizes are assumptions too; the
//! decoder does not depend on them.

use crate::{ParseError, invalid};

/// TCP port of the decoder.
pub const DEFAULT_PORT: u16 = 5403;
/// Simultaneous client connections a decoder accepts.
pub const MAX_CONNECTIONS: usize = 4;
/// Start of record.
pub const SOR: u8 = 0x8E;
/// End of record.
pub const EOR: u8 = 0x8F;
/// Escape: the next byte is sent as `byte + 0x20`.
pub const ESC: u8 = 0x8D;
/// Record version written by the encoder.
pub const VERSION: u8 = 0x02;
/// Longest frame the [`Framer`] buffers before dropping it as garbage.
pub const MAX_FRAME: usize = 4096;
/// Unescaped header length (start byte included).
pub const HEADER_LEN: usize = 10;

/// Types of record.
pub mod tor {
    pub const RESET: u16 = 0x00;
    pub const PASSING: u16 = 0x01;
    pub const STATUS: u16 = 0x02;
    pub const VERSION: u16 = 0x03;
    pub const RESEND: u16 = 0x04;
    pub const CLEAR_PASSING: u16 = 0x05;
    pub const SERVER_SETTINGS: u16 = 0x13;
    pub const SESSION: u16 = 0x15;
    pub const NETWORK_SETTINGS: u16 = 0x16;
    pub const WATCHDOG: u16 = 0x18;
    pub const PING: u16 = 0x20;
    pub const GET_TIME: u16 = 0x24;
    pub const GENERAL_SETTINGS: u16 = 0x28;
    pub const SIGNALS: u16 = 0x2D;
    pub const LOOP_TRIGGER: u16 = 0x2F;
    pub const GPS_INFO: u16 = 0x30;
    pub const FIRST_CONTACT: u16 = 0x45;
    pub const TIMELINE: u16 = 0x4A;
    pub const ERROR: u16 = 0xFFFF;
}

/// TLVs of a PASSING record.
pub mod passing_tlv {
    pub const PASSING_NUMBER: u8 = 0x01;
    pub const TRANSPONDER: u8 = 0x03;
    /// Microseconds since the epoch, decoder clock.
    pub const RTC_TIME: u8 = 0x04;
    pub const STRENGTH: u8 = 0x05;
    pub const HITS: u8 = 0x06;
    pub const FLAGS: u8 = 0x08;
    pub const TRAN_CODE: u8 = 0x0A;
    pub const USER_FLAG: u8 = 0x0E;
    pub const DRIVER_ID: u8 = 0x0F;
    /// Microseconds since the epoch, UTC.
    pub const UTC_TIME: u8 = 0x10;
    pub const SPORT: u8 = 0x14;
    pub const VOLTAGE: u8 = 0x30;
    pub const TEMPERATURE: u8 = 0x31;
}

/// TLVs of a STATUS record.
pub mod status_tlv {
    pub const NOISE: u8 = 0x01;
    pub const GPS: u8 = 0x06;
    pub const TEMPERATURE: u8 = 0x07;
    pub const SATINUSE: u8 = 0x0A;
    pub const LOOP_TRIGGERS: u8 = 0x0B;
    /// Tenths of a volt.
    pub const INPUT_VOLTAGE: u8 = 0x0C;
}

/// TLVs common to every record.
pub mod common_tlv {
    pub const DECODER_ID: u8 = 0x81;
    pub const CONTROLLER_ID: u8 = 0x83;
    pub const REQUEST_ID: u8 = 0x85;
}

/// Escapes the bytes between the start and end markers.
pub fn escape(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 4);
    for &b in raw {
        if matches!(b, ESC | SOR | EOR) {
            out.push(ESC);
            out.push(b.wrapping_add(0x20));
        } else {
            out.push(b);
        }
    }
    out
}

/// Reverses [`escape`]. A trailing lone escape byte is dropped.
pub fn unescape(escaped: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(escaped.len());
    let mut bytes = escaped.iter();
    while let Some(&b) = bytes.next() {
        if b == ESC {
            if let Some(&next) = bytes.next() {
                out.push(next.wrapping_sub(0x20));
            }
        } else {
            out.push(b);
        }
    }
    out
}

/// CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF). **Unverified** as the P3
/// CRC: see the module docs.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// One TLV field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tlv {
    pub id: u8,
    pub value: Vec<u8>,
}

impl Tlv {
    /// Unsigned little-endian value of `size` bytes (1..=8).
    pub fn uint(id: u8, size: usize, value: u64) -> Self {
        Self { id, value: value.to_le_bytes()[..size.clamp(1, 8)].to_vec() }
    }

    /// Signed (two's complement) little-endian value of `size` bytes.
    pub fn int(id: u8, size: usize, value: i64) -> Self {
        Self { id, value: value.to_le_bytes()[..size.clamp(1, 8)].to_vec() }
    }

    /// Little-endian unsigned value; `None` for empty or > 8 bytes.
    pub fn as_uint(&self) -> Option<u64> {
        if self.value.is_empty() || self.value.len() > 8 {
            return None;
        }
        let mut bytes = [0u8; 8];
        bytes[..self.value.len()].copy_from_slice(&self.value);
        Some(u64::from_le_bytes(bytes))
    }

    /// Little-endian value sign-extended from its own length.
    pub fn as_int(&self) -> Option<i64> {
        let raw = self.as_uint()?;
        let bits = self.value.len() * 8;
        if bits == 64 {
            return Some(raw as i64);
        }
        let shift = 64 - bits;
        Some(((raw << shift) as i64) >> shift)
    }
}

/// A P3 record: header fields plus TLVs, in wire order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub version: u8,
    pub flags: u16,
    pub tor: u16,
    pub tlvs: Vec<Tlv>,
}

/// A decoded record with the header values that [`Record::encode`]
/// recomputes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub record: Record,
    pub declared_length: u16,
    pub crc: u16,
    /// CRC this module would have written (see the module docs).
    pub computed_crc: u16,
}

impl Decoded {
    /// Whether the CRC matches the *assumed* algorithm. Informational only.
    pub fn crc_ok(&self) -> bool {
        self.crc == self.computed_crc
    }
}

fn unescaped_record(version: u8, length: u16, crc: u16, flags: u16, tor: u16, tlvs: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(HEADER_LEN + tlvs.len() + 1);
    raw.push(SOR);
    raw.push(version);
    raw.extend(length.to_le_bytes());
    raw.extend(crc.to_le_bytes());
    raw.extend(flags.to_le_bytes());
    raw.extend(tor.to_le_bytes());
    raw.extend_from_slice(tlvs);
    raw.push(EOR);
    raw
}

impl Record {
    pub fn new(tor: u16, tlvs: Vec<Tlv>) -> Self {
        Self { version: VERSION, flags: 0, tor, tlvs }
    }

    /// TLV by id (first occurrence).
    pub fn tlv(&self, id: u8) -> Option<&Tlv> {
        self.tlvs.iter().find(|t| t.id == id)
    }

    /// Escaped frame, start and end bytes included.
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::new();
        for t in &self.tlvs {
            let len = t.value.len().min(255);
            body.push(t.id);
            body.push(len as u8);
            body.extend_from_slice(&t.value[..len]);
        }
        let length = (HEADER_LEN + body.len() + 1).min(usize::from(u16::MAX)) as u16;
        let zeroed = unescaped_record(self.version, length, 0, self.flags, self.tor, &body);
        let crc = crc16(&zeroed);
        let raw = unescaped_record(self.version, length, crc, self.flags, self.tor, &body);
        let mut frame = Vec::with_capacity(raw.len() + 8);
        frame.push(SOR);
        frame.extend(escape(&raw[1..raw.len() - 1]));
        frame.push(EOR);
        frame
    }

    /// Decodes one escaped frame (as returned by [`Framer::push`]). Never
    /// rejects on CRC or on a length field that disagrees with the frame.
    pub fn decode(frame: &[u8]) -> Result<Decoded, ParseError> {
        if frame.first() != Some(&SOR) || frame.last() != Some(&EOR) || frame.len() < 2 {
            return Err(invalid("p3 frame", hex(frame)));
        }
        let content = unescape(&frame[1..frame.len() - 1]);
        // Header minus the start byte.
        if content.len() < HEADER_LEN - 1 {
            return Err(ParseError::TooFewFields { expected: HEADER_LEN + 1, got: content.len() + 2 });
        }
        let u16_at = |i: usize| u16::from_le_bytes([content[i], content[i + 1]]);
        let (version, declared_length, crc, flags, tor) = (content[0], u16_at(1), u16_at(3), u16_at(5), u16_at(7));
        let body = &content[HEADER_LEN - 1..];
        let mut tlvs = Vec::new();
        let mut i = 0;
        while i < body.len() {
            if i + 2 > body.len() {
                return Err(invalid("p3 tlv", hex(&body[i..])));
            }
            let (id, len) = (body[i], usize::from(body[i + 1]));
            let end = i + 2 + len;
            if end > body.len() {
                return Err(invalid("p3 tlv", hex(&body[i..])));
            }
            tlvs.push(Tlv { id, value: body[i + 2..end].to_vec() });
            i = end;
        }
        let computed_crc = crc16(&unescaped_record(version, declared_length, 0, flags, tor, body));
        Ok(Decoded { record: Record { version, flags, tor, tlvs }, declared_length, crc, computed_crc })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().take(64).map(|b| format!("{b:02x}")).collect()
}

/// Splits a byte stream into escaped frames (`0x8E … 0x8F`). Bytes outside a
/// frame are skipped; a start byte inside an unfinished frame restarts it;
/// frames longer than [`MAX_FRAME`] are dropped.
#[derive(Debug, Default)]
pub struct Framer {
    buf: Vec<u8>,
    in_frame: bool,
}

impl Framer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for &b in bytes {
            match b {
                SOR => {
                    self.buf.clear();
                    self.buf.push(SOR);
                    self.in_frame = true;
                }
                _ if !self.in_frame => {}
                EOR => {
                    self.buf.push(EOR);
                    out.push(std::mem::take(&mut self.buf));
                    self.in_frame = false;
                }
                _ if self.buf.len() >= MAX_FRAME => {
                    self.buf.clear();
                    self.in_frame = false;
                }
                _ => self.buf.push(b),
            }
        }
        out
    }

    /// Bytes of an unfinished frame.
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

/// Which clock a passing time comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSource {
    /// `UTC_TIME`: microseconds since the Unix epoch, UTC.
    Utc(u64),
    /// `RTC_TIME`: microseconds since the epoch on the decoder's clock.
    Rtc(u64),
}

/// A PASSING record (TOR `0x01`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Passing {
    pub passing_number: Option<u64>,
    pub transponder: Option<u64>,
    pub rtc_time_us: Option<u64>,
    pub utc_time_us: Option<u64>,
    pub strength: Option<u64>,
    pub hits: Option<u64>,
    pub flags: Option<u64>,
    pub tran_code: Option<u64>,
    pub user_flag: Option<u64>,
    pub driver_id: Option<u64>,
    pub sport: Option<u64>,
    pub voltage: Option<u64>,
    pub temperature: Option<i64>,
    pub decoder_id: Option<u64>,
    pub controller_id: Option<u64>,
    pub request_id: Option<u64>,
    /// TLVs this module does not know, kept in order.
    pub unknown: Vec<Tlv>,
}

impl Passing {
    /// `UTC_TIME` when present, else `RTC_TIME`.
    pub fn time_us(&self) -> Option<TimeSource> {
        self.utc_time_us.map(TimeSource::Utc).or(self.rtc_time_us.map(TimeSource::Rtc))
    }

    pub fn from_record(record: &Record) -> Self {
        use passing_tlv::*;
        let mut p = Passing::default();
        for t in &record.tlvs {
            let slot = match t.id {
                PASSING_NUMBER => &mut p.passing_number,
                TRANSPONDER => &mut p.transponder,
                RTC_TIME => &mut p.rtc_time_us,
                UTC_TIME => &mut p.utc_time_us,
                STRENGTH => &mut p.strength,
                HITS => &mut p.hits,
                FLAGS => &mut p.flags,
                TRAN_CODE => &mut p.tran_code,
                USER_FLAG => &mut p.user_flag,
                DRIVER_ID => &mut p.driver_id,
                SPORT => &mut p.sport,
                VOLTAGE => &mut p.voltage,
                common_tlv::DECODER_ID => &mut p.decoder_id,
                common_tlv::CONTROLLER_ID => &mut p.controller_id,
                common_tlv::REQUEST_ID => &mut p.request_id,
                TEMPERATURE => {
                    p.temperature = t.as_int();
                    continue;
                }
                _ => {
                    p.unknown.push(t.clone());
                    continue;
                }
            };
            *slot = t.as_uint();
        }
        p
    }

    /// Record with the encoder's (assumed) field sizes.
    pub fn to_record(&self) -> Record {
        use passing_tlv::*;
        let mut tlvs = Vec::new();
        let mut put = |id: u8, size: usize, v: Option<u64>| {
            if let Some(v) = v {
                tlvs.push(Tlv::uint(id, size, v));
            }
        };
        put(PASSING_NUMBER, 4, self.passing_number);
        let transponder_size = if self.transponder.is_some_and(|t| t > u64::from(u32::MAX)) { 8 } else { 4 };
        put(TRANSPONDER, transponder_size, self.transponder);
        put(RTC_TIME, 8, self.rtc_time_us);
        put(STRENGTH, 2, self.strength);
        put(HITS, 2, self.hits);
        put(FLAGS, 2, self.flags);
        put(TRAN_CODE, 4, self.tran_code);
        put(USER_FLAG, 4, self.user_flag);
        put(DRIVER_ID, 1, self.driver_id);
        put(UTC_TIME, 8, self.utc_time_us);
        put(SPORT, 1, self.sport);
        put(VOLTAGE, 1, self.voltage);
        put(common_tlv::DECODER_ID, 4, self.decoder_id);
        put(common_tlv::CONTROLLER_ID, 4, self.controller_id);
        put(common_tlv::REQUEST_ID, 8, self.request_id);
        if let Some(t) = self.temperature {
            tlvs.push(Tlv::int(TEMPERATURE, 1, t));
        }
        tlvs.extend(self.unknown.iter().cloned());
        Record::new(tor::PASSING, tlvs)
    }
}

/// A STATUS record (TOR `0x02`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub noise: Option<u64>,
    pub gps: Option<u64>,
    pub temperature: Option<i64>,
    pub sat_in_use: Option<u64>,
    pub loop_triggers: Option<u64>,
    /// Tenths of a volt.
    pub input_voltage: Option<u64>,
    pub decoder_id: Option<u64>,
    pub unknown: Vec<Tlv>,
}

impl Status {
    pub fn from_record(record: &Record) -> Self {
        use status_tlv::*;
        let mut s = Status::default();
        for t in &record.tlvs {
            let slot = match t.id {
                NOISE => &mut s.noise,
                GPS => &mut s.gps,
                SATINUSE => &mut s.sat_in_use,
                LOOP_TRIGGERS => &mut s.loop_triggers,
                INPUT_VOLTAGE => &mut s.input_voltage,
                common_tlv::DECODER_ID => &mut s.decoder_id,
                TEMPERATURE => {
                    s.temperature = t.as_int();
                    continue;
                }
                _ => {
                    s.unknown.push(t.clone());
                    continue;
                }
            };
            *slot = t.as_uint();
        }
        s
    }

    pub fn to_record(&self) -> Record {
        use status_tlv::*;
        let mut tlvs = Vec::new();
        let mut put = |id: u8, size: usize, v: Option<u64>| {
            if let Some(v) = v {
                tlvs.push(Tlv::uint(id, size, v));
            }
        };
        put(NOISE, 2, self.noise);
        put(GPS, 1, self.gps);
        put(SATINUSE, 1, self.sat_in_use);
        put(LOOP_TRIGGERS, 1, self.loop_triggers);
        put(INPUT_VOLTAGE, 1, self.input_voltage);
        put(common_tlv::DECODER_ID, 4, self.decoder_id);
        if let Some(t) = self.temperature {
            tlvs.push(Tlv::int(TEMPERATURE, 2, t));
        }
        tlvs.extend(self.unknown.iter().cloned());
        Record::new(tor::STATUS, tlvs)
    }
}

/// A VERSION record (TOR `0x03`). Its TLVs are not documented in our
/// sources, so they are kept raw.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version {
    pub decoder_id: Option<u64>,
    pub tlvs: Vec<Tlv>,
}

/// A record by type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Passing(Passing),
    Status(Status),
    Version(Version),
    /// Any other TOR, preserved as is.
    Other(Record),
}

impl Message {
    pub fn from_record(record: Record) -> Self {
        match record.tor {
            tor::PASSING => Message::Passing(Passing::from_record(&record)),
            tor::STATUS => Message::Status(Status::from_record(&record)),
            tor::VERSION => Message::Version(Version {
                decoder_id: record.tlv(common_tlv::DECODER_ID).and_then(Tlv::as_uint),
                tlvs: record.tlvs,
            }),
            _ => Message::Other(record),
        }
    }

    /// Decodes one escaped frame.
    pub fn parse_frame(frame: &[u8]) -> Result<Self, ParseError> {
        Ok(Self::from_record(Record::decode(frame)?.record))
    }

    pub fn to_record(&self) -> Record {
        match self {
            Message::Passing(p) => p.to_record(),
            Message::Status(s) => s.to_record(),
            Message::Version(v) => Record::new(tor::VERSION, v.tlvs.clone()),
            Message::Other(r) => r.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passing() -> Passing {
        Passing {
            passing_number: Some(1042),
            transponder: Some(4_123_456),
            rtc_time_us: Some(1_765_000_000_123_000),
            utc_time_us: Some(1_764_996_400_123_000),
            strength: Some(127),
            hits: Some(33),
            flags: Some(0),
            decoder_id: Some(0x0009_0A1B),
            ..Passing::default()
        }
    }

    #[test]
    fn escape_round_trips_and_covers_control_bytes() {
        let raw = [0x01, 0x8D, 0x8E, 0x8F, 0x90, 0x00];
        let escaped = escape(&raw);
        assert_eq!(escaped, vec![0x01, 0x8D, 0xAD, 0x8D, 0xAE, 0x8D, 0xAF, 0x90, 0x00]);
        assert!(!escaped.contains(&SOR) && !escaped.contains(&EOR));
        assert_eq!(unescape(&escaped), raw);
        // A dangling escape at the end is dropped, not a panic.
        assert_eq!(unescape(&[0x01, ESC]), vec![0x01]);
    }

    #[test]
    fn crc_is_ccitt_false() {
        // CRC-16/CCITT-FALSE check value.
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }

    #[test]
    fn passing_record_round_trips_through_a_frame() {
        let frame = passing().to_record().encode();
        assert_eq!(frame.first(), Some(&SOR));
        assert_eq!(frame.last(), Some(&EOR));
        assert!(!frame[1..frame.len() - 1].iter().any(|b| *b == SOR || *b == EOR));
        let decoded = Record::decode(&frame).unwrap();
        assert_eq!(decoded.record.tor, tor::PASSING);
        assert_eq!(decoded.record.version, VERSION);
        assert_eq!(decoded.declared_length as usize, unescape(&frame).len());
        assert!(decoded.crc_ok(), "encoder writes the (assumed) CRC");
        assert_eq!(Message::from_record(decoded.record), Message::Passing(passing()));
    }

    #[test]
    fn header_layout_is_little_endian() {
        let record = Record { version: 2, flags: 0, tor: tor::PASSING, tlvs: vec![Tlv::uint(0x01, 4, 0x1234)] };
        let raw = unescape(&record.encode()[1..]);
        // [0]=SOR [1]=version [2..4]=length [4..6]=crc [6..8]=flags [8..10]=tor, TLVs, EOR.
        assert_eq!(raw.len() + 1, 10 + 6 + 1);
        let frame = record.encode();
        assert_eq!(frame[1], 2);
        assert_eq!(u16::from_le_bytes([frame[2], frame[3]]) as usize, 17);
        assert_eq!(&frame[8..10], &[0x01, 0x00]);
        assert_eq!(&frame[10..16], &[0x01, 0x04, 0x34, 0x12, 0x00, 0x00]);
    }

    #[test]
    fn decoder_accepts_a_bad_crc_and_keeps_unknown_tlvs() {
        let mut record = passing().to_record();
        record.tlvs.push(Tlv { id: 0x77, value: vec![1, 2, 3] });
        let mut frame = record.encode();
        frame[4] ^= 0x01; // the CRC algorithm is unverified: never reject on it
        let decoded = Record::decode(&frame).unwrap();
        assert!(!decoded.crc_ok());
        let Message::Passing(p) = Message::from_record(decoded.record) else { panic!("not a passing") };
        assert_eq!(p.transponder, Some(4_123_456));
        assert_eq!(p.unknown, vec![Tlv { id: 0x77, value: vec![1, 2, 3] }]);
    }

    #[test]
    fn field_sizes_are_length_driven() {
        let record = Record {
            version: VERSION,
            flags: 0,
            tor: tor::PASSING,
            tlvs: vec![
                Tlv::uint(passing_tlv::PASSING_NUMBER, 2, 7),
                Tlv::uint(passing_tlv::TRANSPONDER, 8, 99),
                Tlv::uint(passing_tlv::RTC_TIME, 8, 5),
            ],
        };
        let Message::Passing(p) = Message::from_record(Record::decode(&record.encode()).unwrap().record) else {
            panic!()
        };
        assert_eq!((p.passing_number, p.transponder, p.rtc_time_us), (Some(7), Some(99), Some(5)));
        assert_eq!(p.time_us(), Some(TimeSource::Rtc(5)));
    }

    #[test]
    fn prefers_utc_time_over_rtc_time() {
        assert_eq!(passing().time_us(), Some(TimeSource::Utc(1_764_996_400_123_000)));
        assert_eq!(Passing::default().time_us(), None);
    }

    #[test]
    fn status_and_unknown_tors() {
        let status = Status {
            noise: Some(12),
            gps: Some(1),
            temperature: Some(-5),
            sat_in_use: Some(7),
            loop_triggers: Some(3),
            input_voltage: Some(124),
            decoder_id: Some(0x0009_0A1B),
            unknown: vec![],
        };
        let frame = status.to_record().encode();
        assert_eq!(Message::parse_frame(&frame).unwrap(), Message::Status(status));
        let other = Record { version: VERSION, flags: 0, tor: tor::GET_TIME, tlvs: vec![Tlv::uint(0x81, 4, 1)] };
        assert!(matches!(Message::parse_frame(&other.encode()).unwrap(), Message::Other(r) if r.tor == tor::GET_TIME));
        let version = Record { version: VERSION, flags: 0, tor: tor::VERSION, tlvs: vec![Tlv::uint(0x81, 4, 9)] };
        assert!(
            matches!(Message::parse_frame(&version.encode()).unwrap(), Message::Version(v) if v.decoder_id == Some(9))
        );
    }

    #[test]
    fn framer_handles_split_reads_garbage_and_back_to_back_frames() {
        let a = passing().to_record().encode();
        let mut b_passing = passing();
        b_passing.passing_number = Some(1043);
        let b = b_passing.to_record().encode();
        let mut stream = vec![0x00, 0x42, EOR, 0x13];
        stream.extend(&a);
        stream.extend(&b);
        let mut framer = Framer::new();
        let mut frames = Vec::new();
        for chunk in stream.chunks(3) {
            frames.extend(framer.push(chunk));
        }
        assert_eq!(frames, vec![a.clone(), b]);
        assert_eq!(framer.pending(), 0);
        // A start byte inside an unfinished frame restarts the frame.
        let mut framer = Framer::new();
        let mut broken = vec![SOR, 0x02, 0x10];
        broken.extend(&a);
        assert_eq!(framer.push(&broken), vec![a]);
    }

    #[test]
    fn framer_bounds_an_unterminated_frame() {
        let mut framer = Framer::new();
        let mut junk = vec![SOR];
        junk.extend(std::iter::repeat_n(0x11u8, MAX_FRAME * 2));
        assert!(framer.push(&junk).is_empty());
        assert!(framer.pending() <= MAX_FRAME);
    }

    #[test]
    fn rejects_short_or_foreign_frames() {
        assert!(Record::decode(&[]).is_err());
        assert!(Record::decode(&[SOR, EOR]).is_err());
        assert!(Record::decode(&[0x00, 0x02, 0x0b, 0x00, 0, 0, 0, 0, 1, 0, EOR]).is_err());
        // A TLV whose length runs past the record end.
        let mut frame = passing().to_record().encode();
        let end = frame.len() - 1;
        frame.insert(end, 0x09);
        frame.insert(end + 1, 0x20);
        assert!(Record::decode(&frame).is_err());
    }

    /// Property-style: random bytes never panic the framer or the decoder.
    #[test]
    fn fuzzed_input_never_panics() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let valid = passing().to_record().encode();
        for round in 0..2_000 {
            let len = (next() % 96) as usize;
            let mut bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            if round % 3 == 0 {
                // Mutate a valid frame instead of pure noise.
                bytes = valid.clone();
                for _ in 0..1 + next() % 4 {
                    let i = (next() as usize) % bytes.len();
                    bytes[i] = next() as u8;
                }
            }
            if round % 5 == 0 {
                bytes.insert(0, SOR);
                bytes.push(EOR);
            }
            let mut framer = Framer::new();
            for chunk in bytes.chunks(1 + (next() % 7) as usize) {
                for frame in framer.push(chunk) {
                    let _ = Message::parse_frame(&frame);
                }
            }
            let _ = Record::decode(&bytes);
            let _ = unescape(&bytes);
        }
    }
}
