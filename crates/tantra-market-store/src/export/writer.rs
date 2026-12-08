//! The `ReportWriter` trait.

use tantra_core::PerformanceSummary;

use crate::export::error::Result;

/// Something that serializes a [`PerformanceSummary`].
pub trait ReportWriter {
    /// Writes the report.
    fn write(&mut self, report: &PerformanceSummary) -> Result<()>;
}
