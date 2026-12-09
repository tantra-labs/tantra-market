#![deny(missing_docs)]
#![deny(rustdoc::broken_intra_doc_links)]
#![deny(unsafe_code)]

//! Market data catalog, Parquet readers/writers, and report exporters for Tantra.

pub mod bhavcopy;
/// Four-quadrant open-interest buildup classification (gap 0002).
pub mod buildup;
/// Bridge from legacy `f64` wire types to canonical `tantra_core` types.
pub mod canonical;
/// Options-chain enumeration/reader (gap 0001).
pub mod chain;
pub mod dataset;
/// Minute-level intraday option-chain timeseries and rolling continuous futures OI readers (gap 0020).
pub mod derivatives;
pub mod export;
/// Data import sources and loaders
pub mod import;
/// Dated instrument snapshots (E1-S3).
pub mod instruments;
/// Parquet Lakehouse v2/v3: canonical, exact-decimal, Hive-partitioned & CAS storage.
pub mod lakehouse;
/// A writable latest-quote store layered over a [`DatasetReader`].
pub mod live_quotes;
/// Lakehouse v3 git-style CAS manifest resolver, writer, and alias directory.
pub mod manifest;
/// Open-interest time-series snapshot stores (gap 0002).
pub mod open_interest;
/// A persistent Parquet tick store (ADR 0030).
pub mod parquet_ticks;
pub mod reader;
/// Live tick recorder daemon flushing to the lakehouse.
pub mod recorder;
pub mod reference_price_bands;
/// Object-store / filesystem abstraction (`LakehouseFs`) and byte-bounded LRU cache (`ByteLruCache`).
pub mod storage;
pub mod ticks;

pub use buildup::{BuildupAnalyzer, BuildupClass, BuildupReader, BuildupSignal, classify_buildup};
pub use chain::InstrumentChainReader;
pub use dataset::{
    ColumnarSlice, ColumnarSliceBuilder, Dataset, DatasetBuildError, DatasetChunk, DatasetFeed,
    StreamedDatasetFeed,
};
pub use derivatives::{
    DerivativesStoreError, FuturesContinuousOiReader, FuturesContinuousOiRow,
    IntradayChainOiSummaryPoint, IntradayChainSnapshot, IntradayChainStrikeRow,
    IntradayChainTimeseriesReader, IntradayStraddlePoint, LakehouseDerivativesReader,
    extract_intraday_straddle, futures_continuous_oi_batch, futures_continuous_oi_schema,
    intraday_chain_batch, intraday_chain_schema, summarize_intraday_oi,
    write_futures_continuous_oi_file, write_intraday_chain_file,
};
pub use export::{
    CsvReportWriter, ExportError, JsonReportWriter, MarkdownReportWriter, ReportWriter,
};
pub use import::block_deals_projection::{
    BlockDealProjection, BlockDealsProjectionError, BlockDealsProjectionReader,
};
pub use import::classifications_projection::{
    ClassificationProjection, ClassificationsProjectionError, ClassificationsProjectionReader,
    ProjectedAssetClass,
};
pub use import::corporate_actions_projection::{
    CorporateActionProjection, CorporateActionsProjectionError, CorporateActionsProjectionReader,
};
pub use import::delivery_projection::{
    DeliveryProjection, DeliveryProjectionError, DeliveryProjectionReader,
};
pub use import::economic_calendar_projection::{
    EconomicCalendarProjection, EconomicCalendarProjectionError, EconomicCalendarProjectionReader,
};
pub use import::filings_projection::{
    FilingProjection, FilingsProjectionError, FilingsProjectionReader,
};
pub use import::fundamentals_projection::{
    FundamentalRatiosProjection, FundamentalStatementProjection, FundamentalsProjectionError,
    FundamentalsProjectionReader,
};
pub use import::funds_ipos_projection::{
    FundsIposProjectionError, FundsIposProjectionReader, IpoProjection, IpoSubscriptionProjection,
    MutualFundMetaProjection, MutualFundNavProjection, MutualFundReturnProjection,
};
pub use import::index_membership_projection::{
    IndexMembershipProjection, IndexMembershipProjectionError, IndexMembershipProjectionReader,
    IndexUniverseSummary, canonical_index_id,
};
pub use import::institutional_flows_projection::{
    InstitutionalFlowProjection, InstitutionalFlowsProjectionError,
    InstitutionalFlowsProjectionReader,
};
pub use import::news_projection::{NewsProjection, NewsProjectionError, NewsProjectionReader};
pub use import::parquet_source::{ParquetBarSource, ParquetError};
pub use instruments::{CatalogError, CatalogInstrumentMaster, snapshot_schema};
pub use lakehouse::{
    CompactionReport, Lakehouse, LakehouseCompression, LakehouseError, bar_schema_v2,
    bar_schema_v3, tick_schema_v2, tick_schema_v3,
};
pub use live_quotes::{DEFAULT_CHAIN_RING_CAPACITY, LiveQuoteStore};
pub use manifest::{
    InstrumentAlias, LAKEHOUSE_SCHEMA_VERSION, LocalRefStore, ManifestCommit, ManifestEntry,
    ManifestError, ManifestResolver, RefStore, commit_entries, commit_entries_cas, create_tag,
    write_cas_batch,
};
pub use open_interest::{
    InMemoryOpenInterestStore, OI_DIR, OiStoreError, OpenInterestSnapshot, OpenInterestStore,
    ParquetOpenInterestStore, oi_schema, write_oi_file,
};
pub use parquet_ticks::{
    DepthTick, ParquetTickStore, TICK_DIR, TickStoreError, tick_schema, write_depth_file,
    write_tick_file,
};
pub use ports::{ChainContract, ChainReader};
pub use reader::{DatasetReader, ReaderError};
pub use recorder::{RecorderConfig, RecorderStats, TickRecorder};
pub use reference_price_bands::{
    PriceBandProjectionError, PriceBandProjectionReader, PriceBandRead,
};
pub use storage::{
    ByteLruCache, DEFAULT_CACHE_BYTES, LakehouseFs, LocalFs, MemoryLakehouseFs, StorageError,
};
pub use ticks::InMemoryTickReader;

/// Local port traits and data types (replaces the deleted `honba-kokoro-ports`).
pub mod ports;
/// Local market-data wire types (replaces the deleted `honba-kokoro-{entities,messages}`).
pub mod wire;
