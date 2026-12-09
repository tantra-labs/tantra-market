#![deny(unsafe_code)]
//! L1 pure compute crate for the Tantra platform (plan 0026 Phase 1.3).
//!
//! Zero I/O, zero clock, wasm32-clean. Contains:
//! - [`coalesce`]: tokio-free tick coalescing buffer with exchange-ts monotonicity.
//! - [`indicators`]: incremental technical indicators over price and bar series.
//! - [`finance`]: generic market contracts, market packs and the India
//!   microstructure pack (feature `india`).
//!
//! Modules are intentionally not glob re-exported at the crate root.

pub mod coalesce;
pub mod finance;
pub mod indicators;
