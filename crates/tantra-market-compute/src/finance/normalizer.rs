//! Instrument Master & Corporate Actions Engine.
//!
//! Provides automated ingestion of instrument master data from multiple brokers
//! (Zerodha instruments.csv, Upstox complete.json.gz, NSE EQUITY_L.csv) and
//! corporate actions tracking (splits, bonuses, dividends, symbol changes).
//!
//! Maintains fast in-memory lookup indices for Token <-> `(Exchange, Symbol)` <-> ISIN
//! <-> `InstrumentId` resolution with deterministic insertion-order behavior.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use tantra_core::{Exchange, InstrumentId, Price, Quantity};
use thiserror::Error;

/// Errors from the instrument master.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum InstrumentMasterError {
    /// CSV parsing error.
    #[error("CSV parse error: {0}")]
    CsvParse(String),
    /// Invalid instrument entry.
    #[error("invalid instrument entry: {0}")]
    InvalidEntry(String),
    /// Instrument not found.
    #[error("instrument not found: {0}")]
    NotFound(String),
    /// Missing broker token for an operation that requires one.
    #[error("missing broker token for instrument: {0}")]
    MissingToken(String),
    /// File IO error.
    #[error("IO error: {0}")]
    Io(String),
}

/// Instrument master entry with all known identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstrumentMasterEntry {
    /// Exchange (NSE, BSE, etc.)
    pub exchange: Exchange,
    /// Trading symbol (e.g., "RELIANCE", "TCS")
    pub symbol: String,
    /// Broker-specific instrument token
    pub token: Option<String>,
    /// ISIN (International Securities Identification Number)
    pub isin: Option<String>,
    /// Instrument type (EQ, FUT, OPT, etc.)
    pub instrument_type: Option<String>,
    /// Lot size for F&O instruments
    pub lot_size: Option<u32>,
    /// Tick size for price precision
    pub tick_size: Option<Price>,
    /// Freeze quantity limit
    pub freeze_qty: Option<Quantity>,
}

const fn exchange_rank(ex: Exchange) -> u8 {
    match ex {
        Exchange::Nse => 0,
        Exchange::Bse => 1,
        Exchange::Nfo => 2,
        Exchange::Mcx => 3,
        Exchange::Cds => 4,
    }
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

/// Instrument master lookup index.
///
/// Keyed by `(Exchange, Symbol)` so cross-listed instruments (e.g. `NSE:RELIANCE`
/// and `BSE:RELIANCE`) never collide, and empty tokens/ISINs are never indexed.
#[derive(Debug, Clone)]
pub struct InstrumentMaster {
    /// Token -> InstrumentId mapping
    token_index: HashMap<String, InstrumentId>,
    /// `(Exchange, SYMBOL)` -> InstrumentId mapping
    symbol_index: HashMap<(Exchange, String), InstrumentId>,
    /// ISIN -> canonical list of matching InstrumentIds (sorted deterministically by exchange rank, symbol)
    isin_index: HashMap<String, Vec<InstrumentId>>,
    /// Full entry storage keyed by InstrumentId
    entries: HashMap<InstrumentId, InstrumentMasterEntry>,
}

impl InstrumentMaster {
    /// Create a new empty instrument master.
    pub fn new() -> Self {
        Self {
            token_index: HashMap::new(),
            symbol_index: HashMap::new(),
            isin_index: HashMap::new(),
            entries: HashMap::new(),
        }
    }

    /// Get the number of instruments in the master.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Check if the master is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up an instrument by broker token.
    pub fn by_token(&self, token: &str) -> Option<&InstrumentId> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.token_index.get(trimmed)
    }

    /// Look up an instrument by broker token, returning a typed error if absent or blank.
    pub fn try_by_token(&self, token: &str) -> Result<&InstrumentId, InstrumentMasterError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(InstrumentMasterError::MissingToken("empty token".into()));
        }
        self.token_index
            .get(trimmed)
            .ok_or_else(|| InstrumentMasterError::NotFound(format!("token:{trimmed}")))
    }

    /// Look up an instrument by exact `(Exchange, symbol)` pair.
    pub fn by_exchange_symbol(&self, exchange: Exchange, symbol: &str) -> Option<&InstrumentId> {
        let norm = symbol.trim().to_ascii_uppercase();
        self.symbol_index.get(&(exchange, norm))
    }

    /// Look up an instrument by `(Exchange, symbol)` with a typed `NotFound` error.
    pub fn try_by_exchange_symbol(
        &self,
        exchange: Exchange,
        symbol: &str,
    ) -> Result<&InstrumentId, InstrumentMasterError> {
        self.by_exchange_symbol(exchange, symbol).ok_or_else(|| {
            InstrumentMasterError::NotFound(format!("{}:{symbol}", exchange.as_str()))
        })
    }

    /// Look up a unique instrument by bare symbol across exchanges.
    ///
    /// Returns `None` if the symbol does not exist or is ambiguous across multiple
    /// exchanges (use [`InstrumentMaster::by_exchange_symbol`] to disambiguate).
    pub fn by_symbol(&self, symbol: &str) -> Option<&InstrumentId> {
        let norm = symbol.trim().to_ascii_uppercase();
        let mut found: Option<&InstrumentId> = None;
        for ((_, sym), id) in &self.symbol_index {
            if sym == &norm {
                if found.is_some() {
                    return None;
                }
                found = Some(id);
            }
        }
        found
    }

    /// Look up the broker token recorded for an `(Exchange, symbol)`, returning a typed error if absent.
    pub fn require_token(
        &self,
        exchange: Exchange,
        symbol: &str,
    ) -> Result<&str, InstrumentMasterError> {
        let id = self.try_by_exchange_symbol(exchange, symbol)?;
        self.entries
            .get(id)
            .and_then(|e| e.token.as_deref())
            .ok_or_else(|| {
                InstrumentMasterError::MissingToken(format!(
                    "{}:{}",
                    exchange.as_str(),
                    id.symbol()
                ))
            })
    }

    /// Resolve tick size based on current instrument rules.
    pub fn resolve_tick_size(&self, id: &InstrumentId) -> Option<Price> {
        self.entries.get(id).and_then(|e| e.tick_size)
    }

    /// Resolve lot size based on current instrument rules.
    pub fn resolve_lot_size(&self, id: &InstrumentId) -> Option<u32> {
        self.entries.get(id).and_then(|e| e.lot_size)
    }

    /// Look up the canonical (exchange-rank ordered) instrument by ISIN.
    pub fn by_isin(&self, isin: &str) -> Option<&InstrumentId> {
        let trimmed = isin.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.isin_index.get(trimmed).and_then(|ids| ids.first())
    }

    /// Look up all instruments registered under an ISIN, deterministically ordered.
    pub fn all_by_isin(&self, isin: &str) -> &[InstrumentId] {
        let trimmed = isin.trim();
        if trimmed.is_empty() {
            return &[];
        }
        self.isin_index
            .get(trimmed)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Get the full entry for an instrument.
    pub fn entry(&self, id: &InstrumentId) -> Option<&InstrumentMasterEntry> {
        self.entries.get(id)
    }

    /// Validate, normalize, and insert an instrument into the master.
    ///
    /// Empty or whitespace-only `token` and `isin` values are stripped to `None`
    /// and never indexed as `""`. Replaces any existing record with the same
    /// `(exchange, symbol)` so lookup indices stay insertion-order independent.
    pub fn try_add(
        &mut self,
        mut entry: InstrumentMasterEntry,
    ) -> Result<InstrumentId, InstrumentMasterError> {
        entry.token = clean_opt(entry.token);
        entry.isin = clean_opt(entry.isin);
        entry.instrument_type = clean_opt(entry.instrument_type);

        let mut id = InstrumentId::try_new(entry.exchange, &entry.symbol)
            .map_err(|e| InstrumentMasterError::InvalidEntry(e.to_string()))?;
        entry.symbol = id.symbol().to_string();

        if let Some(tok) = &entry.token {
            id = id.with_token(tok.clone());
        }
        if let Some(isin) = &entry.isin {
            id = id.with_isin(isin.clone());
        }

        let sym_key = (entry.exchange, entry.symbol.clone());
        if let Some(prev_id) = self.symbol_index.insert(sym_key, id.clone())
            && prev_id != id
            && let Some(prev_entry) = self.entries.remove(&prev_id)
        {
            if let Some(old_tok) = prev_entry.token {
                self.token_index.remove(&old_tok);
            }
            if let Some(old_isin) = prev_entry.isin
                && let Some(list) = self.isin_index.get_mut(&old_isin)
            {
                list.retain(|x| x != &prev_id);
                if list.is_empty() {
                    self.isin_index.remove(&old_isin);
                }
            }
        }

        if let Some(tok) = &entry.token {
            self.token_index.insert(tok.clone(), id.clone());
        }
        if let Some(isin) = &entry.isin {
            let list = self.isin_index.entry(isin.clone()).or_default();
            if !list.contains(&id) {
                list.push(id.clone());
                list.sort_by(|a, b| {
                    exchange_rank(a.exchange())
                        .cmp(&exchange_rank(b.exchange()))
                        .then_with(|| a.symbol().cmp(b.symbol()))
                });
            }
        }
        self.entries.insert(id.clone(), entry);
        Ok(id)
    }

    /// Add an instrument to the master (ignoring invalid symbols).
    pub fn add(&mut self, entry: InstrumentMasterEntry) {
        let _ = self.try_add(entry);
    }

    /// Load instruments from a Zerodha instruments.csv payload.
    ///
    /// Accepts the raw CSV bytes so callers can feed a downloaded or
    /// memory-mapped master file without touching the OS filesystem (the
    /// crate stays WASM-portable; file/network loading lives in
    /// `tantra-market-loaders`).
    ///
    /// Expected CSV columns: instrument_token,exchange_token,tradingsymbol,name,last_price,expiry,strike,tick_size,lot_size,instrument_type,segment,exchange,etc.
    pub fn load_zerodha_csv(&mut self, csv_bytes: &[u8]) -> Result<usize, InstrumentMasterError> {
        let mut reader = csv::Reader::from_reader(csv_bytes);

        let mut count = 0;
        for result in reader.records() {
            let record = result.map_err(|e| InstrumentMasterError::CsvParse(e.to_string()))?;

            let token = record.get(0).unwrap_or("").trim().to_string();
            let exchange_str = record.get(11).or_else(|| record.get(1)).unwrap_or("NSE");
            let symbol = record.get(2).unwrap_or("").trim().to_string();
            let instrument_type = record.get(9).unwrap_or("").trim().to_string();
            let tick_size_str = record.get(7).unwrap_or("0.05");
            let lot_size_str = record.get(8).unwrap_or("1");

            let exchange: Exchange = exchange_str.trim().parse().unwrap_or(Exchange::Nse);
            let tick_size: Option<Price> = tick_size_str
                .parse::<Decimal>()
                .ok()
                .and_then(|d| Price::try_new(d).ok());
            let lot_size: Option<u32> = lot_size_str.parse::<u32>().ok();

            if symbol.is_empty() {
                continue;
            }

            let entry = InstrumentMasterEntry {
                exchange,
                symbol,
                token: if token.is_empty() { None } else { Some(token) },
                isin: None,
                instrument_type: if instrument_type.is_empty() {
                    None
                } else {
                    Some(instrument_type)
                },
                lot_size,
                tick_size,
                freeze_qty: None,
            };

            if self.try_add(entry).is_ok() {
                count += 1;
            }
        }

        Ok(count)
    }

    /// Load instruments from Upstox complete.json.gz file.
    ///
    /// Expected JSON structure: array of objects with fields: instrument_token, exchange_token, trading_symbol, name, expiry, strike, tick_size, lot_size, instrument_type, segment, exchange, etc.
    pub fn load_upstox_json(&mut self, data: &[u8]) -> Result<usize, InstrumentMasterError> {
        let records: Vec<UpstoxInstrument> = serde_json::from_slice(data)
            .map_err(|e| InstrumentMasterError::CsvParse(e.to_string()))?;

        let mut count = 0;
        for record in records {
            let exchange: Exchange = record.exchange.parse().unwrap_or(Exchange::Nse);
            let tick_size: Option<Price> = record
                .tick_size
                .parse::<Decimal>()
                .ok()
                .and_then(|d| Price::try_new(d).ok());
            let lot_size: Option<u32> = record.lot_size.parse::<u32>().ok();

            if record.trading_symbol.trim().is_empty() {
                continue;
            }

            let token = clean_opt(Some(record.instrument_token));
            let inst_type = clean_opt(Some(record.instrument_type));
            let entry = InstrumentMasterEntry {
                exchange,
                symbol: record.trading_symbol,
                token,
                isin: None,
                instrument_type: inst_type,
                lot_size,
                tick_size,
                freeze_qty: None,
            };

            if self.try_add(entry).is_ok() {
                count += 1;
            }
        }

        Ok(count)
    }

    /// Load instruments from an NSE EQUITY_L.csv payload.
    ///
    /// Accepts the raw CSV bytes so callers can feed a downloaded or
    /// memory-mapped master file without touching the OS filesystem (the
    /// crate stays WASM-portable; file/network loading lives in
    /// `tantra-market-loaders`).
    ///
    /// Expected CSV columns: SYMBOL,SERIES,DATE_OF_LISTING,PAID_UP_VALUE,MARKET_LOT,ISIN_NUMBER,FACE_VALUE
    pub fn load_nse_equity_csv(
        &mut self,
        csv_bytes: &[u8],
    ) -> Result<usize, InstrumentMasterError> {
        let mut reader = csv::Reader::from_reader(csv_bytes);

        let mut count = 0;
        for result in reader.records() {
            let record = result.map_err(|e| InstrumentMasterError::CsvParse(e.to_string()))?;

            let symbol = record.get(0).unwrap_or("").trim().to_string();
            let series = record.get(1).unwrap_or("EQ").trim();
            let isin = record.get(5).unwrap_or("").trim().to_string();
            let market_lot = record.get(4).unwrap_or("1");
            let face_value = record.get(6).unwrap_or("1.0");

            if symbol.is_empty() {
                continue;
            }

            let exchange: Exchange = Exchange::Nse;
            let lot_size: Option<u32> = market_lot.parse::<u32>().ok();
            let tick_size: Option<Price> = face_value
                .parse::<Decimal>()
                .ok()
                .and_then(|d| Price::try_new(d / Decimal::from(100)).ok());

            let entry = InstrumentMasterEntry {
                exchange,
                symbol,
                token: None,
                isin: if isin.is_empty() { None } else { Some(isin) },
                instrument_type: Some(if series.is_empty() {
                    "EQ".to_string()
                } else {
                    series.to_string()
                }),
                lot_size,
                tick_size,
                freeze_qty: None,
            };

            if self.try_add(entry).is_ok() {
                count += 1;
            }
        }

        Ok(count)
    }

    /// Import instruments from an `InstrumentMaster` export (serializable format).
    pub fn import_master(&mut self, instruments: &[InstrumentMasterEntry]) {
        for entry in instruments {
            self.add(entry.clone());
        }
    }

    /// Export all instruments deterministically ordered by `(exchange, symbol)`.
    pub fn export_master(&self) -> Vec<InstrumentMasterEntry> {
        let mut out: Vec<InstrumentMasterEntry> = self.entries.values().cloned().collect();
        out.sort_by(|a, b| {
            exchange_rank(a.exchange)
                .cmp(&exchange_rank(b.exchange))
                .then_with(|| a.symbol.cmp(&b.symbol))
        });
        out
    }
}

/// Upstox instrument record from complete.json.gz.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct UpstoxInstrument {
    instrument_token: String,
    exchange_token: String,
    trading_symbol: String,
    name: String,
    expiry: Option<String>,
    strike: Option<String>,
    tick_size: String,
    lot_size: String,
    instrument_type: String,
    segment: String,
    exchange: String,
}

/// Corporate action event types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorporateActionType {
    /// Stock split (e.g., 1:10 means 1 old share -> 10 new shares)
    Split {
        /// Old shares count
        old_shares: u32,
        /// New shares count
        new_shares: u32,
    },
    /// Bonus issue (e.g., 1:1 means 1 bonus share for every 1 held)
    Bonus {
        /// Bonus shares per held share
        bonus_ratio_num: u32,
        /// Bonus ratio denominator
        bonus_ratio_den: u32,
    },
    /// Cash dividend
    Dividend {
        /// Dividend per share
        per_share: Price,
    },
    /// Symbol change (rename)
    SymbolRename {
        /// New symbol
        new_symbol: String,
    },
    /// Demerger
    Demerger {
        /// Resulting company ISIN
        resulting_isin: Option<String>,
    },
}

/// Corporate action record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateActionEvent {
    /// Instrument ISIN
    pub isin: String,
    /// Event type
    pub event_type: CorporateActionType,
    /// Effective date (ex-date)
    pub effective_date: NaiveDate,
    /// Announcement date
    pub announcement_date: Option<NaiveDate>,
    /// Record date
    pub record_date: Option<NaiveDate>,
}

/// Corporate actions registry.
#[derive(Debug, Clone, Default)]
pub struct CorporateActions {
    /// Events indexed by ISIN, sorted by effective date
    events: BTreeMap<String, Vec<CorporateActionEvent>>,
}

impl CorporateActions {
    /// Create a new empty corporate actions registry.
    pub fn new() -> Self {
        Self {
            events: BTreeMap::new(),
        }
    }

    /// Add a corporate action event.
    pub fn add_event(&mut self, event: CorporateActionEvent) {
        self.events
            .entry(event.isin.clone())
            .or_default()
            .push(event);
    }

    /// Get all events for an ISIN.
    pub fn events_for_isin(&self, isin: &str) -> Option<&[CorporateActionEvent]> {
        self.events.get(isin).map(|v| v.as_slice())
    }

    /// Get the adjustment factor for a given date (cumulative effect of all events
    /// up to and including the given date).
    pub fn adjustment_factor(&self, isin: &str, as_of: NaiveDate) -> Decimal {
        let mut factor = Decimal::ONE;

        if let Some(events) = self.events.get(isin) {
            for event in events {
                if event.effective_date <= as_of {
                    match &event.event_type {
                        CorporateActionType::Split {
                            old_shares,
                            new_shares,
                        } => {
                            factor *= Decimal::from(*old_shares) / Decimal::from(*new_shares);
                        }
                        CorporateActionType::Bonus {
                            bonus_ratio_num,
                            bonus_ratio_den,
                        } => {
                            factor *= Decimal::from(*bonus_ratio_den)
                                / Decimal::from(*bonus_ratio_num + *bonus_ratio_den);
                        }
                        CorporateActionType::Dividend { .. }
                        | CorporateActionType::SymbolRename { .. }
                        | CorporateActionType::Demerger { .. } => {}
                    }
                }
            }
        }

        factor
    }

    /// Adjust a historical price for corporate actions up to the given date.
    pub fn adjust_price(&self, isin: &str, historical_price: Price, as_of: NaiveDate) -> Price {
        let factor = self.adjustment_factor(isin, as_of);
        Price::try_new((historical_price.value() * factor).max(Decimal::ZERO))
            .unwrap_or(historical_price)
    }
}

impl Default for InstrumentMaster {
    fn default() -> Self {
        Self::new()
    }
}
