//! A writable latest-quote store layered over a [`DatasetReader`].
//!
//! [`LiveQuoteStore`] is a [`QuoteReader`] whose "latest" answer can be refreshed from a live
//! feed ([`LiveQuoteStore::put_quote`], [`LiveQuoteStore::put_bar`]), a [`TradeReader`]
//! whose latest trade print and session-day volume can be refreshed from a live trade feed
//! ([`LiveQuoteStore::put_trade`]), a [`DepthReader`] whose order-book snapshot can be
//! refreshed from a live L2 depth feed ([`LiveQuoteStore::put_depth`]), and an
//! [`IntradayChainTimeseriesReader`] retaining a bounded ring buffer of intraday option-chain
//! snapshots ([`LiveQuoteStore::put_intraday_chain_snapshot`]). A query with `as_of`
//! keeps replay semantics and is answered by the fallback dataset; only the latest-quote
//! query (`as_of = None`) sees live data, and falls back to the dataset until the first write.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use tantra_core::InstrumentId;

use crate::DatasetReader;
use crate::derivatives::{IntradayChainSnapshot, IntradayChainTimeseriesReader};
use crate::ports::{
    DepthReader, DepthSnapshot, PortError, PortResult, QuoteReader, TradeReader, TradeSnapshot,
};
use crate::wire::{Bar, QuoteTick, TradeTick, UnixNanos};

/// Default capacity (snapshots per `(underlying, expiry)`) for live intraday option-chain history.
pub const DEFAULT_CHAIN_RING_CAPACITY: usize = 512;

/// The live state kept per instrument: the latest trade and the day-volume accumulator.
#[derive(Debug, Clone)]
struct LiveTradeState {
    last: TradeTick,
    day_volume: f64,
    volume_date: NaiveDate,
}

/// Latest live quotes per instrument, with a [`DatasetReader`] fallback.
#[derive(Debug)]
pub struct LiveQuoteStore {
    live: RwLock<HashMap<InstrumentId, QuoteTick>>,
    trades: RwLock<HashMap<InstrumentId, LiveTradeState>>,
    depth: RwLock<HashMap<InstrumentId, DepthSnapshot>>,
    intraday_chains: RwLock<HashMap<(String, NaiveDate), VecDeque<IntradayChainSnapshot>>>,
    chain_ring_capacity: usize,
    fallback: Arc<DatasetReader>,
}

impl LiveQuoteStore {
    /// Creates an empty store answering from `fallback` until quotes are put.
    pub fn new(fallback: Arc<DatasetReader>) -> Self {
        Self {
            live: RwLock::new(HashMap::new()),
            trades: RwLock::new(HashMap::new()),
            depth: RwLock::new(HashMap::new()),
            intraday_chains: RwLock::new(HashMap::new()),
            chain_ring_capacity: DEFAULT_CHAIN_RING_CAPACITY,
            fallback,
        }
    }

    /// Overrides the per-`(underlying, expiry)` ring-buffer capacity for intraday option-chain
    /// snapshots (`capacity.max(1)`).
    #[must_use]
    pub fn with_chain_ring_capacity(mut self, capacity: usize) -> Self {
        self.chain_ring_capacity = capacity.max(1);
        self
    }

    /// Records `quote` unless the held quote for its instrument has a later `ts_event`.
    /// An equal `ts_event` replaces (the newer write wins).
    pub fn put_quote(&self, quote: QuoteTick) {
        let mut live = self.live.write().unwrap_or_else(|e| e.into_inner());
        match live.get(quote.instrument_id()) {
            Some(held) if held.ts_event() > quote.ts_event() => {}
            _ => {
                live.insert(quote.instrument_id().clone(), quote);
            }
        }
    }

    /// Records the quote a bar implies: bid and ask are the close, sizes zero, both
    /// timestamps the bar's `ts_event` (the same derivation [`DatasetReader`] uses).
    pub fn put_bar(&self, bar: &Bar) {
        let close = bar.close();
        self.put_quote(QuoteTick::new(
            bar.bar_type().instrument_id().clone(),
            close,
            close,
            0.0,
            0.0,
            bar.ts_event(),
            bar.ts_event(),
        ));
    }

    /// Records `trade` unless the held trade for its instrument has a later `ts_event`.
    /// An equal `ts_event` replaces (the newer write wins). The session-day volume is
    /// reset on the first trade of a new UTC day and accumulated afterwards.
    pub fn put_trade(&self, trade: TradeTick) {
        let mut trades = self.trades.write().unwrap_or_else(|e| e.into_inner());
        let trade_date = trade.ts_event().to_datetime().date_naive();
        let held = trades.get(trade.instrument_id());
        if held.is_some_and(|state| state.last.ts_event() > trade.ts_event()) {
            return;
        }
        let state = match held {
            Some(state) if state.volume_date == trade_date => LiveTradeState {
                last: trade.clone(),
                day_volume: state.day_volume + trade.size(),
                volume_date: state.volume_date,
            },
            _ => {
                let size = trade.size();
                LiveTradeState {
                    last: trade,
                    day_volume: size,
                    volume_date: trade_date,
                }
            }
        };
        trades.insert(state.last.instrument_id().clone(), state);
    }

    /// Records `snapshot` as the live order-book depth for `instrument`, replacing any
    /// previously held book.
    pub fn put_depth(&self, instrument: InstrumentId, snapshot: DepthSnapshot) {
        self.depth
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(instrument, snapshot);
    }

    /// Appends or updates a minute-level intraday option-chain snapshot in the bounded
    /// per-`(underlying, expiry)` ring buffer (`chain_ring_capacity`).
    pub fn put_intraday_chain_snapshot(&self, snapshot: IntradayChainSnapshot) {
        let key = (snapshot.underlying.to_ascii_uppercase(), snapshot.expiry);
        let mut guard = self
            .intraday_chains
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let ring = guard.entry(key).or_default();
        if let Some(pos) = ring.iter().position(|s| s.as_of == snapshot.as_of) {
            ring[pos] = snapshot;
            return;
        }
        if ring.back().is_none_or(|last| snapshot.as_of >= last.as_of) {
            ring.push_back(snapshot);
        } else {
            let idx = ring
                .iter()
                .position(|s| s.as_of > snapshot.as_of)
                .unwrap_or(ring.len());
            ring.insert(idx, snapshot);
        }
        while ring.len() > self.chain_ring_capacity {
            ring.pop_front();
        }
    }

    /// Synchronously inspects buffered intraday option-chain snapshots for `(underlying, expiry)`
    /// within optional `[from, to]`.
    pub fn intraday_chain_snapshots(
        &self,
        underlying: &str,
        expiry: NaiveDate,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> Vec<IntradayChainSnapshot> {
        let key = (underlying.to_ascii_uppercase(), expiry);
        let guard = self
            .intraday_chains
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(&key)
            .map(|ring| {
                ring.iter()
                    .filter(|s| {
                        from.is_none_or(|f| s.as_of >= f) && to.is_none_or(|t| s.as_of <= t)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The latest quote the fallback dataset holds (the store's *pre-live* answer).
    pub async fn read_fallback(&self, id: &InstrumentId) -> PortResult<Option<QuoteTick>> {
        self.fallback.read_quote(id, None).await
    }
}

#[async_trait]
impl QuoteReader for LiveQuoteStore {
    async fn read_quote(
        &self,
        id: &InstrumentId,
        as_of: Option<UnixNanos>,
    ) -> PortResult<Option<QuoteTick>> {
        if as_of.is_none() {
            let held = self
                .live
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(id)
                .cloned();
            if held.is_some() {
                return Ok(held);
            }
        }
        self.fallback.read_quote(id, as_of).await
    }
}

#[async_trait]
impl TradeReader for LiveQuoteStore {
    async fn read_trade_snapshot(&self, id: &InstrumentId) -> PortResult<Option<TradeSnapshot>> {
        Ok(self
            .trades
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .map(|state| TradeSnapshot {
                instrument: id.clone(),
                last: state.last,
                day_volume: state.day_volume,
            }))
    }
}

#[async_trait]
impl DepthReader for LiveQuoteStore {
    async fn read_depth(&self, id: &InstrumentId, levels: usize) -> PortResult<DepthSnapshot> {
        let mut book = self
            .depth
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned();
        match book.as_mut() {
            Some(book) => {
                book.bids.truncate(levels);
                book.asks.truncate(levels);
                Ok(book.clone())
            }
            None => Err(PortError::Unsupported(format!(
                "{id} has no live order-book depth yet (see tantra-market/docs/gaps/0006)"
            ))),
        }
    }
}

#[async_trait]
impl IntradayChainTimeseriesReader for LiveQuoteStore {
    async fn read_intraday_chain_timeseries(
        &self,
        underlying: &str,
        expiry: NaiveDate,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> PortResult<Vec<IntradayChainSnapshot>> {
        Ok(self.intraday_chain_snapshots(underlying, expiry, from, to))
    }

    async fn list_intraday_chain_expiries(&self, underlying: &str) -> PortResult<Vec<NaiveDate>> {
        let target = underlying.to_ascii_uppercase();
        let guard = self
            .intraday_chains
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let expiries: BTreeSet<NaiveDate> = guard
            .keys()
            .filter(|(u, _)| *u == target)
            .map(|(_, exp)| *exp)
            .collect();
        Ok(expiries.into_iter().collect())
    }
}
