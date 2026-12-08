//! Error types for the India crate.

use thiserror::Error;

/// Convenience alias for results produced by this crate.
pub type Result<T> = std::result::Result<T, IndiaError>;

/// Errors that India-specific operations can produce.
#[derive(Debug, Error, PartialEq)]
#[non_exhaustive]
pub enum IndiaError {
    /// A date or timestamp could not be constructed.
    #[error("invalid date: {0}")]
    InvalidDate(String),

    /// An operation referenced a segment that isn't recognised.
    #[error("unknown segment: {0}")]
    UnknownSegment(String),

    /// An operation referenced a symbol that isn't in the universe.
    #[error("symbol not found: {0}")]
    SymbolNotFound(String),
}

impl From<IndiaError> for crate::finance::MarketError {
    fn from(err: IndiaError) -> Self {
        match err {
            IndiaError::InvalidDate(d) => crate::finance::MarketError::InvalidDate(d),
            IndiaError::UnknownSegment(s) => crate::finance::MarketError::UnknownSegment(s),
            IndiaError::SymbolNotFound(sym) => crate::finance::MarketError::SymbolNotFound(sym),
        }
    }
}

impl From<crate::finance::MarketError> for IndiaError {
    fn from(err: crate::finance::MarketError) -> Self {
        match err {
            crate::finance::MarketError::InvalidDate(d) => IndiaError::InvalidDate(d),
            crate::finance::MarketError::UnknownSegment(s) => IndiaError::UnknownSegment(s),
            crate::finance::MarketError::SymbolNotFound(sym) => IndiaError::SymbolNotFound(sym),
            other => IndiaError::InvalidDate(other.to_string()),
        }
    }
}
