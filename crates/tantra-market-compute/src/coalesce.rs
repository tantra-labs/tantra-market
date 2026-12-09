//! Tokio-free, WASM-portable tick coalescing core with exchange-time monotonicity
//! and bounded per-instrument capacity (gaps 0012 & 0023).

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, Utc};
use tantra_core::{InstrumentId, Tick};

/// Extracts the exchange timestamp from any canonical [`Tick`] variant.
#[must_use]
pub fn tick_exchange_ts(tick: &Tick) -> DateTime<Utc> {
    match tick {
        Tick::Ltp { exchange_ts, .. }
        | Tick::Quote { exchange_ts, .. }
        | Tick::Depth { exchange_ts, .. } => *exchange_ts,
    }
}

/// Overflow policy when the bounded per-instrument buffer is saturated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackpressurePolicy {
    /// Retain the newest tick per instrument (LVC semantics) and evict the
    /// least-recently-updated instrument when `max_instruments` is exceeded.
    #[default]
    CoalesceLatest,
    /// Evict the oldest pending instrument when capacity is reached, counting it
    /// as a backpressure drop; overwrite same-instrument ticks with latest.
    DropOldest,
    /// Drop the incoming tick if the pending map is at capacity or already
    /// holds a pending tick for the instrument.
    DropNewest,
}

/// Explicit drop, eviction, and coalescing counters tracked by [`CoalescingTickCore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CoalescingStats {
    /// Ticks rejected because `exchange_ts < prev_exchange_ts` for the same instrument.
    pub dropped_out_of_order: u64,
    /// Ticks dropped due to capacity policy (`DropOldest` eviction or `DropNewest` rejection).
    pub dropped_backpressure: u64,
    /// Entries evicted from bounded maps to enforce `max_instruments`.
    pub evicted_capacity: u64,
    /// Pending latest-value ticks overwritten by a newer tick for the same instrument.
    pub coalesced_overwrites: u64,
    /// Total monotonic ticks accepted into the pipeline (direct sends + buffered).
    pub total_pushed: u64,
    /// Total ticks successfully delivered/drained from the pipeline.
    pub total_drained: u64,
}

impl CoalescingStats {
    /// Total ticks lost/dropped (out-of-order + backpressure drops).
    #[must_use]
    pub const fn total_dropped(&self) -> u64 {
        self.dropped_out_of_order + self.dropped_backpressure
    }
}

/// Sync, tokio-free coalescing tick core safe for WASM and async shells.
#[derive(Debug, Clone)]
pub struct CoalescingTickCore {
    max_instruments: usize,
    policy: BackpressurePolicy,
    seq: u64,
    /// Last seen `(exchange_ts, seq)` per instrument for O(1) amortized LRU eviction.
    last_timestamps: HashMap<InstrumentId, (DateTime<Utc>, u64)>,
    ts_lru: VecDeque<(u64, InstrumentId)>,
    /// Pending latest tick per instrument + FIFO sequence tag for fair draining.
    pending: HashMap<InstrumentId, (Tick, u64)>,
    pending_order: VecDeque<(u64, InstrumentId)>,
    stats: CoalescingStats,
}

impl Default for CoalescingTickCore {
    fn default() -> Self {
        Self::new(10_000, BackpressurePolicy::CoalesceLatest)
    }
}

impl CoalescingTickCore {
    /// Creates a bounded coalescing core. `max_instruments` is clamped to at least 1.
    #[must_use]
    pub fn new(max_instruments: usize, policy: BackpressurePolicy) -> Self {
        let cap = max_instruments.max(1);
        Self {
            max_instruments: cap,
            policy,
            seq: 0,
            last_timestamps: HashMap::new(),
            ts_lru: VecDeque::new(),
            pending: HashMap::new(),
            pending_order: VecDeque::new(),
            stats: CoalescingStats::default(),
        }
    }

    /// Configured instrument capacity bound.
    #[must_use]
    pub const fn max_instruments(&self) -> usize {
        self.max_instruments
    }

    /// Configured overflow policy.
    #[must_use]
    pub const fn policy(&self) -> BackpressurePolicy {
        self.policy
    }

    /// Number of instruments currently buffered in the pending coalescing map.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Returns `true` if `instrument` currently has a buffered tick awaiting drain.
    ///
    /// Callers using a hybrid bounded channel + overflow LVC should push new ticks
    /// for instruments that already have a pending entry directly into the coalescer
    /// rather than bypassing pending state (preserving chronological order).
    #[must_use]
    pub fn has_pending(&self, instrument: &InstrumentId) -> bool {
        self.pending.contains_key(instrument)
    }

    /// Cumulative pipeline statistics.
    #[must_use]
    pub const fn stats(&self) -> CoalescingStats {
        self.stats
    }

    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    /// Checks per-instrument `exchange_ts` monotonicity and updates the bounded LRU tracker.
    ///
    /// Returns `false` (and increments `dropped_out_of_order`) if `tick.exchange_ts()` is
    /// strictly older than the last accepted tick for that instrument.
    ///
    /// Un-timestamped ticks (`exchange_ts == DateTime::UNIX_EPOCH`, e.g., broker LTP frames
    /// or REST snapshots lacking an exchange/server timestamp) bypass the monotonic comparison
    /// and do not overwrite a previously recorded positive exchange watermark.
    pub fn check_and_record_ts(&mut self, tick: &Tick) -> bool {
        let ex_ts = tick_exchange_ts(tick);
        if ex_ts == DateTime::UNIX_EPOCH {
            return true;
        }

        let inst = tick.instrument();
        if let Some((prev_ts, _)) = self.last_timestamps.get(inst)
            && ex_ts < *prev_ts
        {
            self.stats.dropped_out_of_order += 1;
            return false;
        }

        let seq = self.next_seq();
        let is_new = !self.last_timestamps.contains_key(inst);
        if is_new && self.last_timestamps.len() >= self.max_instruments {
            self.evict_oldest_timestamp();
        }
        self.last_timestamps.insert(inst.clone(), (ex_ts, seq));
        self.ts_lru.push_back((seq, inst.clone()));
        // Periodically compact stale sequence entries in ts_lru if many overwrites occurred.
        if self.ts_lru.len() > self.max_instruments.saturating_mul(4) {
            self.compact_ts_lru();
        }
        true
    }

    fn evict_oldest_timestamp(&mut self) {
        while let Some((entry_seq, inst)) = self.ts_lru.pop_front() {
            if let Some((_, cur_seq)) = self.last_timestamps.get(&inst)
                && *cur_seq == entry_seq
            {
                self.last_timestamps.remove(&inst);
                self.stats.evicted_capacity += 1;
                break;
            }
        }
    }

    fn compact_ts_lru(&mut self) {
        let mut active: Vec<(u64, InstrumentId)> = self
            .last_timestamps
            .iter()
            .map(|(inst, (_, seq))| (*seq, inst.clone()))
            .collect();
        active.sort_unstable_by_key(|(seq, _)| *seq);
        self.ts_lru = active.into_iter().collect();
    }

    /// Buffers a tick that already passed `check_and_record_ts` into the pending LVC map.
    ///
    /// Returns `true` if retained/coalesced, `false` if dropped under `DropNewest`.
    pub fn enqueue_backpressure(&mut self, tick: Tick) -> bool {
        self.stats.total_pushed += 1;
        self.enqueue_internal(tick)
    }

    /// Monotonicity-checked push directly into the bounded coalescer (no async channel).
    ///
    /// Returns `true` if accepted/coalesced into pending, `false` if dropped
    /// (out-of-order or `DropNewest` backpressure).
    pub fn push(&mut self, tick: Tick) -> bool {
        if !self.check_and_record_ts(&tick) {
            return false;
        }
        self.stats.total_pushed += 1;
        self.enqueue_internal(tick)
    }

    fn enqueue_internal(&mut self, tick: Tick) -> bool {
        let inst = tick.instrument().clone();
        if let Some((slot, _)) = self.pending.get_mut(&inst) {
            match self.policy {
                BackpressurePolicy::CoalesceLatest | BackpressurePolicy::DropOldest => {
                    *slot = tick;
                    self.stats.coalesced_overwrites += 1;
                    return true;
                }
                BackpressurePolicy::DropNewest => {
                    self.stats.dropped_backpressure += 1;
                    return false;
                }
            }
        }

        if self.pending.len() >= self.max_instruments {
            match self.policy {
                BackpressurePolicy::DropNewest => {
                    self.stats.dropped_backpressure += 1;
                    return false;
                }
                BackpressurePolicy::CoalesceLatest | BackpressurePolicy::DropOldest => {
                    while let Some((entry_seq, old_inst)) = self.pending_order.pop_front() {
                        if let Some((_, cur_seq)) = self.pending.get(&old_inst)
                            && *cur_seq == entry_seq
                        {
                            self.pending.remove(&old_inst);
                            self.stats.evicted_capacity += 1;
                            if self.policy == BackpressurePolicy::DropOldest {
                                self.stats.dropped_backpressure += 1;
                            }
                            break;
                        }
                    }
                }
            }
        }

        let seq = self.next_seq();
        self.pending.insert(inst.clone(), (tick, seq));
        self.pending_order.push_back((seq, inst));
        true
    }

    /// Records a tick sent directly without hitting backpressure buffering.
    pub fn record_direct_send(&mut self) {
        self.stats.total_pushed += 1;
        self.stats.total_drained += 1;
    }

    /// Records a downstream channel-closed or send drop outside the core.
    pub fn record_backpressure_drop(&mut self) {
        self.stats.total_pushed += 1;
        self.stats.dropped_backpressure += 1;
    }

    /// Attempts to drain pending ticks using `try_send`.
    ///
    /// `try_send` returns:
    /// - `Ok(true)`: tick accepted by downstream; remove from pending.
    /// - `Ok(false)`: downstream still saturated; **retain** this tick and all
    ///   subsequent pending ticks in order and stop draining.
    /// - `Err(e)`: terminal transport error; retain unsent ticks and propagate `Err(e)`.
    pub fn drain_with<E, F>(&mut self, mut try_send: F) -> Result<usize, E>
    where
        F: FnMut(&Tick) -> Result<bool, E>,
    {
        let mut drained = 0usize;
        while let Some((entry_seq, inst)) = self.pending_order.pop_front() {
            let Some((tick_ref, cur_seq)) = self.pending.get(&inst) else {
                continue;
            };
            if *cur_seq != entry_seq {
                continue;
            }
            match try_send(tick_ref) {
                Ok(true) => {
                    self.pending.remove(&inst);
                    drained += 1;
                    self.stats.total_drained += 1;
                }
                Ok(false) => {
                    self.pending_order.push_front((entry_seq, inst));
                    break;
                }
                Err(e) => {
                    self.pending_order.push_front((entry_seq, inst));
                    return Err(e);
                }
            }
        }
        Ok(drained)
    }

    /// Drains and returns all pending ticks in FIFO order.
    pub fn drain_all(&mut self) -> Vec<Tick> {
        let mut out = Vec::with_capacity(self.pending.len());
        let _ = self.drain_with::<(), _>(|tick| {
            out.push(tick.clone());
            Ok(true)
        });
        out
    }

    /// Number of tracked instrument timestamps currently in the LRU cache.
    #[must_use]
    pub fn tracked_instruments_len(&self) -> usize {
        self.last_timestamps.len()
    }
}
