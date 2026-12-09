//! Object-store / filesystem abstraction (`LakehouseFs`) and byte-bounded LRU cache (`ByteLruCache`).
//!
//! Closes the core filesystem abstraction and bounded-memory pieces of
//! `tantra-market/docs/gaps/0013-store-memory-bounds-and-object-store.md`:
//! readers work identically over [`LocalFs`] and [`MemoryLakehouseFs`] via async
//! [`LakehouseFs`] operations and cache decoded objects under [`ByteLruCache`].

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::hash::Hash;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use thiserror::Error;
use uuid::Uuid;

/// Default byte budget for lazy store object/partition caches (64 MiB).
pub const DEFAULT_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Errors returned by a [`LakehouseFs`] backend.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Underlying filesystem or transport I/O failure.
    #[error("storage I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Requested object or prefix does not exist.
    #[error("storage object not found: {0}")]
    NotFound(String),
    /// Conditional create (`put_if_absent`) found an existing object.
    #[error("storage object already exists: {0}")]
    AlreadyExists(String),
    /// Relative key failed traversal or normalization validation.
    #[error("invalid storage relative path: {0}")]
    InvalidPath(String),
}

/// Abstract storage backend shared by local disk and in-memory / object-store adapters.
#[async_trait]
pub trait LakehouseFs: Send + Sync + std::fmt::Debug {
    /// Lists all object keys under `prefix` (relative `/` paths), in lexicographic order.
    async fn list(&self, prefix: &str) -> Result<Vec<String>, StorageError>;

    /// Reads the entire object at `rel_path`.
    async fn get_bytes(&self, rel_path: &str) -> Result<Vec<u8>, StorageError>;

    /// Reads up to `len` bytes starting at byte offset `start` from `rel_path`.
    async fn get_range(
        &self,
        rel_path: &str,
        start: u64,
        len: usize,
    ) -> Result<Vec<u8>, StorageError>;

    /// Atomically writes `bytes` to `rel_path`, creating parent prefixes as needed.
    async fn put_atomic(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError>;

    /// Atomically writes `bytes` to `rel_path` only if it does not already exist.
    async fn put_if_absent(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError>;

    /// Returns `true` when `rel_path` exists as an object.
    async fn exists(&self, rel_path: &str) -> Result<bool, StorageError>;
}

/// Normalizes a relative `/` path, rejecting leading `/`, `..`, or invalid components.
pub(crate) fn normalize_rel_path(
    rel_path: &str,
    allow_empty: bool,
) -> Result<String, StorageError> {
    let trimmed = rel_path.trim();
    if trimmed.contains('\0') {
        return Err(StorageError::InvalidPath(rel_path.to_string()));
    }
    if trimmed.is_empty() {
        if allow_empty {
            return Ok(String::new());
        }
        return Err(StorageError::InvalidPath(rel_path.to_string()));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(StorageError::InvalidPath(rel_path.to_string()));
    }
    let mut parts = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| StorageError::InvalidPath(rel_path.to_string()))?;
                if !s.is_empty() {
                    parts.push(s.to_string());
                }
            }
            Component::CurDir => {}
            _ => return Err(StorageError::InvalidPath(rel_path.to_string())),
        }
    }
    if parts.is_empty() && !allow_empty {
        return Err(StorageError::InvalidPath(rel_path.to_string()));
    }
    Ok(parts.join("/"))
}

/// Local filesystem implementation of [`LakehouseFs`] rooted at a directory.
#[derive(Debug, Clone)]
pub struct LocalFs {
    root: PathBuf,
}

impl LocalFs {
    /// Creates a [`LocalFs`] rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Root directory of this filesystem adapter.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve_abs(&self, rel_path: &str, allow_empty: bool) -> Result<PathBuf, StorageError> {
        let norm = normalize_rel_path(rel_path, allow_empty)?;
        let mut out = self.root.clone();
        if !norm.is_empty() {
            for seg in norm.split('/') {
                out.push(seg);
            }
        }
        Ok(out)
    }

    /// Synchronously lists all regular files under `prefix`.
    pub fn list_sync(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let norm_prefix = normalize_rel_path(prefix, true)?;
        let start_dir = self.resolve_abs(&norm_prefix, true)?;
        if !start_dir.exists() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        if start_dir.is_file() {
            files.push(norm_prefix);
            return Ok(files);
        }
        collect_files_rel(&self.root, &start_dir, &mut files)?;
        files.sort();
        Ok(files)
    }

    /// Synchronously reads all bytes from `rel_path`.
    pub fn get_bytes_sync(&self, rel_path: &str) -> Result<Vec<u8>, StorageError> {
        let abs = self.resolve_abs(rel_path, false)?;
        match fs::read(&abs) {
            Ok(bytes) => Ok(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(StorageError::NotFound(rel_path.to_string()))
            }
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    /// Synchronously reads up to `len` bytes from `rel_path` starting at `start`.
    pub fn get_range_sync(
        &self,
        rel_path: &str,
        start: u64,
        len: usize,
    ) -> Result<Vec<u8>, StorageError> {
        let abs = self.resolve_abs(rel_path, false)?;
        let mut file = match File::open(&abs) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(StorageError::NotFound(rel_path.to_string()));
            }
            Err(e) => return Err(StorageError::Io(e)),
        };
        let file_len = file.metadata()?.len();
        if start >= file_len || len == 0 {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(start))?;
        let to_read = usize::try_from(file_len - start)
            .unwrap_or(usize::MAX)
            .min(len);
        let mut buf = vec![0u8; to_read];
        file.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Synchronously writes `bytes` to `rel_path` via temp-file + atomic rename.
    pub fn put_atomic_sync(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let abs = self.resolve_abs(rel_path, false)?;
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = abs.with_file_name(format!(".{}.tmp", Uuid::new_v4().simple()));
        {
            let mut f = File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &abs)?;
        Ok(())
    }

    /// Synchronously writes `bytes` only if `rel_path` does not already exist.
    pub fn put_if_absent_sync(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let abs = self.resolve_abs(rel_path, false)?;
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = abs.with_file_name(format!(".{}.tmp", Uuid::new_v4().simple()));
        {
            let mut f = File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        match fs::hard_link(&tmp, &abs) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
                Err(StorageError::AlreadyExists(rel_path.to_string()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                let res = OpenOptions::new().write(true).create_new(true).open(&abs);
                match res {
                    Ok(mut handle) => {
                        handle.write_all(bytes)?;
                        handle.sync_all()?;
                        let _ = fs::remove_file(&tmp);
                        Ok(())
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        let _ = fs::remove_file(&tmp);
                        Err(StorageError::AlreadyExists(rel_path.to_string()))
                    }
                    Err(err) => {
                        let _ = fs::remove_file(&tmp);
                        Err(StorageError::Io(err))
                    }
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                Err(StorageError::Io(e))
            }
        }
    }

    /// Synchronously checks whether `rel_path` exists.
    pub fn exists_sync(&self, rel_path: &str) -> Result<bool, StorageError> {
        let abs = self.resolve_abs(rel_path, false)?;
        Ok(abs.is_file())
    }
}

fn collect_files_rel(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), std::io::Error> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_files_rel(root, &path, out)?;
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let parts: Vec<String> = rel
                .components()
                .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
                .collect();
            if !parts.is_empty() {
                out.push(parts.join("/"));
            }
        }
    }
    Ok(())
}

#[async_trait]
impl LakehouseFs for LocalFs {
    async fn list(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let fs = self.clone();
        let prefix = prefix.to_string();
        tokio::task::spawn_blocking(move || fs.list_sync(&prefix))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(e)))?
    }

    async fn get_bytes(&self, rel_path: &str) -> Result<Vec<u8>, StorageError> {
        let fs = self.clone();
        let rel = rel_path.to_string();
        tokio::task::spawn_blocking(move || fs.get_bytes_sync(&rel))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(e)))?
    }

    async fn get_range(
        &self,
        rel_path: &str,
        start: u64,
        len: usize,
    ) -> Result<Vec<u8>, StorageError> {
        let fs = self.clone();
        let rel = rel_path.to_string();
        tokio::task::spawn_blocking(move || fs.get_range_sync(&rel, start, len))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(e)))?
    }

    async fn put_atomic(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let fs = self.clone();
        let rel = rel_path.to_string();
        let data = bytes.to_vec();
        tokio::task::spawn_blocking(move || fs.put_atomic_sync(&rel, &data))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(e)))?
    }

    async fn put_if_absent(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let fs = self.clone();
        let rel = rel_path.to_string();
        let data = bytes.to_vec();
        tokio::task::spawn_blocking(move || fs.put_if_absent_sync(&rel, &data))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(e)))?
    }

    async fn exists(&self, rel_path: &str) -> Result<bool, StorageError> {
        let fs = self.clone();
        let rel = rel_path.to_string();
        tokio::task::spawn_blocking(move || fs.exists_sync(&rel))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(e)))?
    }
}

/// Deterministic zero-disk in-memory [`LakehouseFs`] (for object-store parity tests).
#[derive(Debug, Clone, Default)]
pub struct MemoryLakehouseFs {
    objects: Arc<RwLock<BTreeMap<String, Vec<u8>>>>,
}

impl MemoryLakehouseFs {
    /// Creates an empty in-memory object store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronously lists keys under `prefix`.
    pub fn list_sync(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let norm = normalize_rel_path(prefix, true)?;
        let guard = self.objects.read().unwrap_or_else(|e| e.into_inner());
        let with_slash = if norm.is_empty() {
            String::new()
        } else {
            format!("{norm}/")
        };
        Ok(guard
            .keys()
            .filter(|k| norm.is_empty() || k.as_str() == norm || k.starts_with(with_slash.as_str()))
            .cloned()
            .collect())
    }

    /// Synchronously writes `bytes` atomically under `rel_path`.
    pub fn put_atomic_sync(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let norm = normalize_rel_path(rel_path, false)?;
        let mut guard = self.objects.write().unwrap_or_else(|e| e.into_inner());
        guard.insert(norm, bytes.to_vec());
        Ok(())
    }

    /// Synchronously writes `bytes` only if `rel_path` is not present.
    pub fn put_if_absent_sync(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let norm = normalize_rel_path(rel_path, false)?;
        let mut guard = self.objects.write().unwrap_or_else(|e| e.into_inner());
        if guard.contains_key(&norm) {
            return Err(StorageError::AlreadyExists(norm));
        }
        guard.insert(norm, bytes.to_vec());
        Ok(())
    }

    /// Synchronously reads all bytes for `rel_path`.
    pub fn get_bytes_sync(&self, rel_path: &str) -> Result<Vec<u8>, StorageError> {
        let norm = normalize_rel_path(rel_path, false)?;
        let guard = self.objects.read().unwrap_or_else(|e| e.into_inner());
        guard
            .get(&norm)
            .cloned()
            .ok_or(StorageError::NotFound(norm))
    }

    /// Synchronously reads a byte range from `rel_path`.
    pub fn get_range_sync(
        &self,
        rel_path: &str,
        start: u64,
        len: usize,
    ) -> Result<Vec<u8>, StorageError> {
        let bytes = self.get_bytes_sync(rel_path)?;
        let start_usize = usize::try_from(start).unwrap_or(usize::MAX);
        if start_usize >= bytes.len() || len == 0 {
            return Ok(Vec::new());
        }
        let end = start_usize.saturating_add(len).min(bytes.len());
        Ok(bytes[start_usize..end].to_vec())
    }

    /// Synchronously checks whether `rel_path` exists.
    pub fn exists_sync(&self, rel_path: &str) -> Result<bool, StorageError> {
        let norm = normalize_rel_path(rel_path, false)?;
        let guard = self.objects.read().unwrap_or_else(|e| e.into_inner());
        Ok(guard.contains_key(&norm))
    }
}

#[async_trait]
impl LakehouseFs for MemoryLakehouseFs {
    async fn list(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        self.list_sync(prefix)
    }

    async fn get_bytes(&self, rel_path: &str) -> Result<Vec<u8>, StorageError> {
        self.get_bytes_sync(rel_path)
    }

    async fn get_range(
        &self,
        rel_path: &str,
        start: u64,
        len: usize,
    ) -> Result<Vec<u8>, StorageError> {
        self.get_range_sync(rel_path, start, len)
    }

    async fn put_atomic(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        self.put_atomic_sync(rel_path, bytes)
    }

    async fn put_if_absent(&self, rel_path: &str, bytes: &[u8]) -> Result<(), StorageError> {
        self.put_if_absent_sync(rel_path, bytes)
    }

    async fn exists(&self, rel_path: &str) -> Result<bool, StorageError> {
        self.exists_sync(rel_path)
    }
}

/// Byte-bounded Least-Recently-Used cache guaranteeing `current_bytes() <= max_bytes()`.
#[derive(Debug)]
pub struct ByteLruCache<K, V> {
    max_bytes: usize,
    current_bytes: usize,
    next_seq: u64,
    evictions: u64,
    hits: u64,
    misses: u64,
    entries: HashMap<K, (u64, usize, Arc<V>)>,
    order: BTreeMap<u64, K>,
}

impl<K, V> ByteLruCache<K, V>
where
    K: Eq + Hash + Clone,
{
    /// Creates an empty cache bounded by `max_bytes`.
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            current_bytes: 0,
            next_seq: 0,
            evictions: 0,
            hits: 0,
            misses: 0,
            entries: HashMap::new(),
            order: BTreeMap::new(),
        }
    }

    /// Configured maximum memory budget in bytes.
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Current cached payload footprint in bytes.
    pub fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    /// Number of entries currently cached.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when zero entries are cached.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of entries evicted due to the byte budget.
    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    /// Number of cache hits.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Number of cache misses.
    pub fn misses(&self) -> u64 {
        self.misses
    }

    /// Clears all cached entries.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.current_bytes = 0;
    }

    /// Looks up `key`, promoting it to most-recently-used on hit.
    pub fn get(&mut self, key: &K) -> Option<Arc<V>> {
        let Some((old_seq, size, val)) = self.entries.remove(key) else {
            self.misses += 1;
            return None;
        };
        self.order.remove(&old_seq);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.order.insert(seq, key.clone());
        let out = Arc::clone(&val);
        self.entries.insert(key.clone(), (seq, size, val));
        self.hits += 1;
        Some(out)
    }

    /// Inserts `(key, value)` accounting for `byte_len`, evicting LRU entries as needed.
    ///
    /// If `byte_len > max_bytes()`, the cache is drained to respect the strict byte limit
    /// and the oversized entry is not retained.
    pub fn insert(&mut self, key: K, value: Arc<V>, byte_len: usize) {
        if let Some((old_seq, old_bytes, _)) = self.entries.remove(&key) {
            self.order.remove(&old_seq);
            self.current_bytes = self.current_bytes.saturating_sub(old_bytes);
        }
        if byte_len > self.max_bytes {
            self.evict_until(0);
            return;
        }
        self.evict_until(self.max_bytes - byte_len);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.order.insert(seq, key.clone());
        self.entries.insert(key, (seq, byte_len, value));
        self.current_bytes = self.current_bytes.saturating_add(byte_len);
    }

    fn evict_until(&mut self, target_max_bytes: usize) {
        while self.current_bytes > target_max_bytes {
            let Some((_, oldest_key)) = self.order.pop_first() else {
                break;
            };
            if let Some((_, size, _)) = self.entries.remove(&oldest_key) {
                self.current_bytes = self.current_bytes.saturating_sub(size);
                self.evictions += 1;
            }
        }
    }
}

/// Builds a Parquet reader from raw bytes via [`bytes::Bytes`] (zero disk I/O).
pub(crate) fn parquet_builder_from_bytes(
    raw: Vec<u8>,
) -> Result<ParquetRecordBatchReaderBuilder<Bytes>, parquet::errors::ParquetError> {
    ParquetRecordBatchReaderBuilder::try_new(Bytes::from(raw))
}
