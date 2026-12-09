//! Exact-Decimal wire decoding and JSON parsing helpers (gap 0011).
//!
//! Enforces the zero-floats boundary invariant:
//! - Float wire values (Dhan binary `f32`) are validated finite & non-negative, converted
//!   via `Decimal::from_f32_retain`, and rounded to exchange decimal precision / tick size.
//! - REST JSON prices (`last_price`) are parsed verbatim from raw JSON number lexemes via
//!   [`Decimal::from_str_exact`] without ever routing through `f64`.
//! - Non-finite (`NaN`, `Infinity`), negative, or unparsable values surface as
//!   [`MdError::Decode`], never silently zeroed or dropped.

use chrono::{DateTime, FixedOffset, NaiveDateTime, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use tantra_core::{Exchange, Price};

use crate::MdError;

/// Standard tick size for an Indian exchange venue.
#[must_use]
pub fn exchange_tick_size(exchange: Exchange) -> Decimal {
    match exchange {
        Exchange::Cds => Decimal::new(1, 4), // 0.0001
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Mcx => Decimal::new(5, 2), // 0.05
    }
}

/// Number of decimal places preserved at the wire boundary for `exchange`.
#[must_use]
pub const fn exchange_price_dp(exchange: Exchange) -> u32 {
    match exchange {
        Exchange::Cds => 4,
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Mcx => 2,
    }
}

/// Round an arbitrary non-negative [`Decimal`] to the nearest valid multiple of `tick_size`.
pub fn round_to_tick(price: Decimal, tick_size: Decimal) -> Result<Price, MdError> {
    if tick_size <= Decimal::ZERO {
        return Err(MdError::Decode(format!(
            "tick_size must be positive, got {tick_size}"
        )));
    }
    if price < Decimal::ZERO {
        return Err(MdError::Decode(format!("negative wire price: {price}")));
    }
    let steps =
        (price / tick_size).round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    let rounded = (steps * tick_size).round_dp(tick_size.scale());
    Price::try_new(rounded)
        .map_err(|e| MdError::Decode(format!("invalid tick-rounded price {rounded}: {e}")))
}

/// Decode a wire `f32` price (Dhan binary feed) to a segment-rounded exact [`Price`].
///
/// Rejects `NaN`, infinities, and negative prices with [`MdError::Decode`].
pub fn decode_f32_price(value: f32, exchange: Exchange) -> Result<Price, MdError> {
    if !value.is_finite() || value < 0.0 {
        return Err(MdError::Decode(format!(
            "non-finite or negative f32 wire price: {value}"
        )));
    }
    let dec = Decimal::from_f32_retain(value)
        .ok_or_else(|| MdError::Decode(format!("unrepresentable f32 wire price: {value}")))?;
    let dp = exchange_price_dp(exchange);
    let rounded = dec.round_dp_with_strategy(dp, RoundingStrategy::MidpointAwayFromZero);
    Price::try_new(rounded)
        .map_err(|e| MdError::Decode(format!("invalid decoded price {rounded}: {e}")))
}

/// Decode a protocol `f64` field originating from a wire `f32` into an exact [`Price`].
///
/// When `value` round-trips cleanly through `f32`, converts via `from_f32_retain` to avoid
/// spurious binary extension artifacts; otherwise uses `from_f64_retain` and rounds to
/// exchange precision (`2` dp for equity/F&O/commodity, `4` dp for currency).
pub fn decode_f64_wire_price(value: f64, exchange: Exchange) -> Result<Price, MdError> {
    if !value.is_finite() || value < 0.0 {
        return Err(MdError::Decode(format!(
            "non-finite or negative wire price: {value}"
        )));
    }
    let as_f32 = value as f32;
    if f64::from(as_f32) == value {
        return decode_f32_price(as_f32, exchange);
    }
    let dec = Decimal::from_f64_retain(value)
        .ok_or_else(|| MdError::Decode(format!("unrepresentable wire price: {value}")))?;
    let dp = exchange_price_dp(exchange);
    let rounded = dec.round_dp_with_strategy(dp, RoundingStrategy::MidpointAwayFromZero);
    Price::try_new(rounded)
        .map_err(|e| MdError::Decode(format!("invalid decoded price {rounded}: {e}")))
}

/// Lightweight zero-float JSON AST keeping raw number lexemes verbatim as strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawJsonValue {
    /// JSON `null`.
    Null,
    /// JSON `true` / `false`.
    Bool(bool),
    /// Verbatim JSON number token (e.g. `"2450.10"`).
    Number(String),
    /// Unescaped JSON string.
    String(String),
    /// JSON array.
    Array(Vec<RawJsonValue>),
    /// JSON object preserving key order.
    Object(Vec<(String, RawJsonValue)>),
}

impl RawJsonValue {
    /// Parse complete JSON document bytes without touching `f64`.
    pub fn parse(bytes: &[u8]) -> Result<Self, MdError> {
        let mut p = JsonParser { bytes, pos: 0 };
        p.skip_ws();
        let val = p.parse_value()?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(MdError::Decode(format!(
                "trailing JSON bytes at offset {}",
                p.pos
            )));
        }
        Ok(val)
    }

    /// Look up an object field by key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow object key-value entries.
    #[must_use]
    pub fn as_object(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Object(fields) => Some(fields),
            _ => None,
        }
    }

    /// Borrow string contents.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// Parse a JSON number token into an exact [`Decimal`] without float conversion.
    pub fn as_decimal(&self) -> Result<Decimal, MdError> {
        let lexeme = match self {
            Self::Number(s) => s.as_str(),
            other => {
                return Err(MdError::Decode(format!(
                    "expected finite JSON number for Decimal, got {other:?}"
                )));
            }
        };
        if lexeme.contains('e') || lexeme.contains('E') {
            Decimal::from_scientific(lexeme).map_err(|e| {
                MdError::Decode(format!("invalid scientific JSON decimal '{lexeme}': {e}"))
            })
        } else {
            Decimal::from_str_exact(lexeme)
                .map_err(|e| MdError::Decode(format!("invalid JSON decimal '{lexeme}': {e}")))
        }
    }

    /// Parse a JSON number token directly into a domain [`Price`].
    pub fn as_price(&self) -> Result<Price, MdError> {
        let dec = self.as_decimal()?;
        if dec < Decimal::ZERO {
            return Err(MdError::Decode(format!("negative JSON price: {dec}")));
        }
        Price::try_new(dec).map_err(|e| MdError::Decode(format!("invalid price {dec}: {e}")))
    }

    /// Parse a JSON integer token as `i64`.
    pub fn as_i64(&self) -> Result<i64, MdError> {
        match self {
            Self::Number(s) => s
                .parse::<i64>()
                .map_err(|e| MdError::Decode(format!("expected i64, got '{s}': {e}"))),
            other => Err(MdError::Decode(format!("expected i64, got {other:?}"))),
        }
    }

    /// Parse a JSON integer token as `u64`.
    pub fn as_u64(&self) -> Result<u64, MdError> {
        match self {
            Self::Number(s) => s
                .parse::<u64>()
                .map_err(|e| MdError::Decode(format!("expected u64, got '{s}': {e}"))),
            other => Err(MdError::Decode(format!("expected u64, got {other:?}"))),
        }
    }
}

/// Extract an exchange trade/quote timestamp from a broker JSON quote object, falling back
/// to the HTTP `Date` response header or `DateTime::UNIX_EPOCH` (never forging `Utc::now()`).
#[must_use]
pub fn parse_broker_timestamp(
    quote: &RawJsonValue,
    http_date_header: Option<&str>,
) -> DateTime<Utc> {
    for key in ["last_trade_time", "exchange_timestamp", "timestamp", "ltt"] {
        if let Some(val) = quote.get(key)
            && let Some(ts) = parse_timestamp_value(val)
        {
            return ts;
        }
    }
    if let Some(hdr) = http_date_header
        && let Ok(dt) = DateTime::parse_from_rfc2822(hdr.trim())
    {
        return dt.with_timezone(&Utc);
    }
    DateTime::UNIX_EPOCH
}

fn parse_timestamp_value(val: &RawJsonValue) -> Option<DateTime<Utc>> {
    match val {
        RawJsonValue::Number(_) => {
            let n = val.as_i64().ok()?;
            if n <= 0 {
                return None;
            }
            if n > 10_000_000_000 {
                DateTime::from_timestamp_millis(n)
            } else {
                DateTime::from_timestamp(n, 0)
            }
        }
        RawJsonValue::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
                return Some(dt.with_timezone(&Utc));
            }
            if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S")
                && let Some(ist) = FixedOffset::east_opt(5 * 3600 + 30 * 60)
                && let Some(local) = naive.and_local_timezone(ist).single()
            {
                return Some(local.with_timezone(&Utc));
            }
            if let Ok(epoch) = trimmed.parse::<i64>()
                && epoch > 0
            {
                return DateTime::from_timestamp(epoch, 0);
            }
            None
        }
        _ => None,
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Result<u8, MdError> {
        let b = self
            .peek()
            .ok_or_else(|| MdError::Decode("unexpected end of JSON input".into()))?;
        self.pos += 1;
        Ok(b)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self) -> Result<RawJsonValue, MdError> {
        self.skip_ws();
        match self.peek() {
            Some(b'n') => self.parse_literal(b"null", RawJsonValue::Null),
            Some(b't') => self.parse_literal(b"true", RawJsonValue::Bool(true)),
            Some(b'f') => self.parse_literal(b"false", RawJsonValue::Bool(false)),
            Some(b'"') => self.parse_string().map(RawJsonValue::String),
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(MdError::Decode(format!(
                "unexpected JSON token byte 0x{b:02x} at offset {}",
                self.pos
            ))),
            None => Err(MdError::Decode("unexpected end of JSON input".into())),
        }
    }

    fn parse_literal(
        &mut self,
        expected: &[u8],
        out: RawJsonValue,
    ) -> Result<RawJsonValue, MdError> {
        if self.bytes[self.pos..].starts_with(expected) {
            self.pos += expected.len();
            Ok(out)
        } else {
            Err(MdError::Decode(format!(
                "invalid JSON literal at offset {}",
                self.pos
            )))
        }
    }

    fn parse_number(&mut self) -> Result<RawJsonValue, MdError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => {
                return Err(MdError::Decode(format!(
                    "invalid JSON number at offset {start}"
                )));
            }
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(MdError::Decode(format!(
                    "invalid JSON decimal fraction at offset {start}"
                )));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(MdError::Decode(format!(
                    "invalid JSON exponent at offset {start}"
                )));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let lexeme = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|e| MdError::Decode(e.to_string()))?;
        Ok(RawJsonValue::Number(lexeme.to_string()))
    }

    fn parse_string(&mut self) -> Result<String, MdError> {
        if self.next()? != b'"' {
            return Err(MdError::Decode("expected opening quote".into()));
        }
        let mut out = String::new();
        loop {
            let b = self.next()?;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.next()?;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex_bytes =
                                self.bytes.get(self.pos..self.pos + 4).ok_or_else(|| {
                                    MdError::Decode("truncated unicode escape".into())
                                })?;
                            let hex_str = std::str::from_utf8(hex_bytes)
                                .map_err(|e| MdError::Decode(e.to_string()))?;
                            let code = u16::from_str_radix(hex_str, 16).map_err(|e| {
                                MdError::Decode(format!("invalid unicode escape: {e}"))
                            })?;
                            self.pos += 4;
                            if (0xD800..=0xDBFF).contains(&code) {
                                // High surrogate paired with low surrogate.
                                if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                    return Err(MdError::Decode(
                                        "unpaired high unicode surrogate".into(),
                                    ));
                                }
                                self.pos += 2;
                                let low_bytes =
                                    self.bytes.get(self.pos..self.pos + 4).ok_or_else(|| {
                                        MdError::Decode("truncated surrogate pair".into())
                                    })?;
                                let low_str = std::str::from_utf8(low_bytes)
                                    .map_err(|e| MdError::Decode(e.to_string()))?;
                                let low = u16::from_str_radix(low_str, 16).map_err(|e| {
                                    MdError::Decode(format!("invalid low surrogate: {e}"))
                                })?;
                                self.pos += 4;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(MdError::Decode(
                                        "invalid low unicode surrogate".into(),
                                    ));
                                }
                                let cp = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                let ch = char::from_u32(cp)
                                    .ok_or_else(|| MdError::Decode("invalid codepoint".into()))?;
                                out.push(ch);
                            } else {
                                let ch = char::from_u32(u32::from(code))
                                    .ok_or_else(|| MdError::Decode("invalid codepoint".into()))?;
                                out.push(ch);
                            }
                        }
                        other => {
                            return Err(MdError::Decode(format!(
                                "invalid JSON escape '\\{}'",
                                other as char
                            )));
                        }
                    }
                }
                b if b < 0x20 => {
                    return Err(MdError::Decode(
                        "unescaped control character in JSON".into(),
                    ));
                }
                first => {
                    // Decode UTF-8 scalar safely from slice without splitting multibyte chars.
                    let start = self.pos - 1;
                    let width = if first < 0x80 {
                        1
                    } else if first & 0xE0 == 0xC0 {
                        2
                    } else if first & 0xF0 == 0xE0 {
                        3
                    } else if first & 0xF8 == 0xF0 {
                        4
                    } else {
                        return Err(MdError::Decode("invalid UTF-8 byte in JSON".into()));
                    };
                    let end = start + width;
                    if end > self.bytes.len() {
                        return Err(MdError::Decode("truncated UTF-8 sequence in JSON".into()));
                    }
                    let slice = std::str::from_utf8(&self.bytes[start..end])
                        .map_err(|e| MdError::Decode(e.to_string()))?;
                    out.push_str(slice);
                    self.pos = end;
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<RawJsonValue, MdError> {
        self.next()?; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(RawJsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b']' => return Ok(RawJsonValue::Array(items)),
                other => {
                    return Err(MdError::Decode(format!(
                        "expected ',' or ']' in JSON array, got 0x{other:02x}"
                    )));
                }
            }
        }
    }

    fn parse_object(&mut self) -> Result<RawJsonValue, MdError> {
        self.next()?; // '{'
        let mut fields = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(RawJsonValue::Object(fields));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next()? != b':' {
                return Err(MdError::Decode("expected ':' after JSON object key".into()));
            }
            let val = self.parse_value()?;
            fields.push((key, val));
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b'}' => return Ok(RawJsonValue::Object(fields)),
                other => {
                    return Err(MdError::Decode(format!(
                        "expected ',' or '}}' in JSON object, got 0x{other:02x}"
                    )));
                }
            }
        }
    }
}
