use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::dto::{AppError, CacheLimits, ErrorCode, Platform};
use crate::storage::atomic::{rename_with_retry, write_atomic};
use crate::storage::safe_fs::{
    FileFingerprint, FingerprintStatus, compute_fingerprint_from_file, create_dir_owner_only,
    is_cloud_placeholder_meta, is_symlink_or_reparse_meta, open_file_no_follow,
    open_file_rw_no_follow, verify_fingerprint_on_file,
};
use crate::storage::{StoragePaths, encode_hex};

pub const CACHE_META_SCHEMA_VERSION: u32 = 1;
pub const SOURCES_TTL_SECS: u64 = 7 * 86_400;
pub const TRANSCRIPTS_TTL_SECS: u64 = 24 * 3_600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheKind {
    Sources,
    Proxies,
    Transcripts,
    YtDlp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    pub platform: Platform,
    pub media_id: String,
    pub format_key: String,
    pub range_ms: Option<(u64, u64)>,
}

impl CacheKey {
    pub fn hash_hex(&self) -> String {
        let mut hasher = Sha256::new();
        let platform = match self.platform {
            Platform::Youtube => b"youtube".as_slice(),
            Platform::Tiktok => b"tiktok".as_slice(),
            Platform::X => b"x".as_slice(),
            Platform::Threads => b"threads".as_slice(),
        };
        update_field(&mut hasher, platform);
        update_field(&mut hasher, self.media_id.as_bytes());
        update_field(&mut hasher, self.format_key.as_bytes());
        match self.range_ms {
            Some((start, end)) => {
                hasher.update([1u8]);
                hasher.update(start.to_le_bytes());
                hasher.update(end.to_le_bytes());
            }
            None => hasher.update([0u8]),
        }
        encode_hex(&hasher.finalize())
    }
}

fn update_field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntryMeta {
    pub schema_version: u32,
    pub key: CacheKey,
    pub format_id: Option<String>,
    pub ext: Option<String>,
    pub fingerprint: FileFingerprint,
    pub range_ms: Option<(u64, u64)>,
    pub created_at_secs: u64,
    pub last_used_at_secs: u64,
}

#[derive(Debug)]
pub struct CacheLease {
    path: PathBuf,
    _file: File,
    in_use: Arc<Mutex<HashMap<PathBuf, usize>>>,
}

impl CacheLease {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CacheLease {
    fn drop(&mut self) {
        let mut guard = self.in_use.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = guard.get_mut(&self.path) {
            if *count <= 1 {
                guard.remove(&self.path);
            } else {
                *count -= 1;
            }
        }
    }
}

#[derive(Debug)]
pub struct CacheHit {
    pub meta: CacheEntryMeta,
    pub lease: CacheLease,
}

#[derive(Debug)]
pub enum CacheLookup {
    Miss,
    Hit(Box<CacheHit>),
    Changed(AppError),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CacheUsage {
    pub sources_bytes: u64,
    pub proxies_bytes: u64,
    pub transcripts_bytes: u64,
    pub ytdlp_bytes: u64,
    pub skipped_symlinks: usize,
    pub skipped_cloud_placeholders: usize,
}

impl CacheUsage {
    pub fn total_bytes(&self) -> u64 {
        self.sources_bytes
            .saturating_add(self.proxies_bytes)
            .saturating_add(self.transcripts_bytes)
            .saturating_add(self.ytdlp_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EvictionReport {
    pub removed_entries: Vec<String>,
    pub removed_bytes: u64,
    pub kept_in_use: usize,
    pub failed_removals: usize,
    pub usage_after: CacheUsage,
}

#[derive(Debug, Clone)]
pub struct CacheStore {
    paths: StoragePaths,
    in_use: Arc<Mutex<HashMap<PathBuf, usize>>>,
    io_lock: Arc<Mutex<()>>,
}

impl CacheStore {
    pub fn new(paths: StoragePaths) -> Self {
        Self {
            paths,
            in_use: Arc::new(Mutex::new(HashMap::new())),
            io_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn dir_for(&self, kind: CacheKind) -> PathBuf {
        match kind {
            CacheKind::Sources => self.paths.sources_cache_dir(),
            CacheKind::Proxies => self.paths.proxies_cache_dir(),
            CacheKind::Transcripts => self.paths.transcripts_cache_dir(),
            CacheKind::YtDlp => self.paths.ytdlp_cache_dir(),
        }
    }

    pub fn put(
        &self,
        kind: CacheKind,
        key: CacheKey,
        format_id: Option<String>,
        ext: Option<String>,
        staged_file: &Path,
        now_secs: u64,
    ) -> Result<CacheEntryMeta, AppError> {
        let _io_guard = self.io_lock.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.dir_for(kind);
        create_dir_owner_only(&dir).map_err(|_| cache_write_err("failed to create cache dir"))?;
        let hash = key.hash_hex();
        let data_path = dir.join(&hash);
        let meta_path = dir.join(format!("{hash}.json"));

        let mut source_file = open_file_no_follow(staged_file)
            .map_err(|_| cache_write_err("staged cache file is unreadable"))?;
        let fingerprint = compute_fingerprint_from_file(&mut source_file)
            .map_err(|_| cache_write_err("failed to hash staged cache file"))?;
        drop(source_file);

        move_into_cache(staged_file, &data_path)?;
        let mut final_file = open_file_no_follow(&data_path)
            .map_err(|_| cache_write_err("cached file disappeared after move"))?;
        let final_fingerprint = compute_fingerprint_from_file(&mut final_file)
            .map_err(|_| cache_write_err("failed to verify cached file"))?;
        if final_fingerprint.full_sha256 != fingerprint.full_sha256 {
            let _ = fs::remove_file(&data_path);
            return Err(AppError {
                code: ErrorCode::InputChangedDuringJob,
                retryable: true,
                detail_redacted: "staged cache file changed while registering".into(),
            });
        }

        let meta = CacheEntryMeta {
            schema_version: CACHE_META_SCHEMA_VERSION,
            range_ms: key.range_ms,
            key,
            format_id,
            ext,
            fingerprint: final_fingerprint,
            created_at_secs: now_secs,
            last_used_at_secs: now_secs,
        };
        write_meta(&meta_path, &meta)?;
        Ok(meta)
    }

    pub fn lookup(&self, kind: CacheKind, key: &CacheKey, now_secs: u64) -> CacheLookup {
        let _io_guard = self.io_lock.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.dir_for(kind);
        let hash = key.hash_hex();
        let data_path = dir.join(&hash);
        let meta_path = dir.join(format!("{hash}.json"));
        let Ok(mut meta) = read_meta(&meta_path) else {
            return CacheLookup::Miss;
        };
        if meta.schema_version != CACHE_META_SCHEMA_VERSION || &meta.key != key {
            return CacheLookup::Miss;
        }
        if is_expired(kind, &meta, now_secs) {
            return CacheLookup::Miss;
        }
        let Ok(mut file) = open_file_no_follow(&data_path) else {
            return CacheLookup::Miss;
        };
        if file.try_lock_shared().is_err() {
            return CacheLookup::Miss;
        }
        match verify_fingerprint_on_file(&mut file, &meta.fingerprint) {
            Ok(FingerprintStatus::MatchedFast | FingerprintStatus::MatchedAfterFullHash) => {
                meta.last_used_at_secs = now_secs;
                let _ = write_meta(&meta_path, &meta);
                let lease = self.register_lease(data_path, file);
                CacheLookup::Hit(Box::new(CacheHit { meta, lease }))
            }
            Ok(FingerprintStatus::Changed) => CacheLookup::Changed(AppError {
                code: ErrorCode::InputChangedDuringJob,
                retryable: true,
                detail_redacted: "cached input file content changed".into(),
            }),
            Err(error) => CacheLookup::Changed(error),
        }
    }

    pub fn lookup_covering(
        &self,
        kind: CacheKind,
        platform: Platform,
        media_id: &str,
        format_key: &str,
        required: (u64, u64),
        now_secs: u64,
    ) -> CacheLookup {
        let _io_guard = self.io_lock.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.dir_for(kind);
        let Ok(entries) = fs::read_dir(&dir) else {
            return CacheLookup::Miss;
        };
        let mut best: Option<(u64, PathBuf, PathBuf, CacheEntryMeta)> = None;
        for entry in entries.flatten() {
            let meta_path = entry.path();
            if meta_path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(fs_meta) = fs::symlink_metadata(&meta_path) else {
                continue;
            };
            if !fs_meta.is_file()
                || is_symlink_or_reparse_meta(&fs_meta)
                || is_cloud_placeholder_meta(&fs_meta)
            {
                continue;
            }
            let Ok(parsed) = read_meta(&meta_path) else {
                continue;
            };
            if parsed.schema_version != CACHE_META_SCHEMA_VERSION
                || parsed.key.platform != platform
                || parsed.key.media_id != media_id
                || parsed.key.format_key != format_key
                || is_expired(kind, &parsed, now_secs)
            {
                continue;
            }
            let Some((start_ms, end_ms)) = parsed.range_ms else {
                continue;
            };
            if start_ms > required.0 || end_ms < required.1 {
                continue;
            }
            let Some(stem) = meta_path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let data_path = dir.join(stem);
            let Ok(data_meta) = fs::symlink_metadata(&data_path) else {
                continue;
            };
            if !data_meta.is_file()
                || is_symlink_or_reparse_meta(&data_meta)
                || is_cloud_placeholder_meta(&data_meta)
            {
                continue;
            }
            let span = end_ms.saturating_sub(start_ms);
            if best
                .as_ref()
                .is_none_or(|(best_span, _, _, _)| span < *best_span)
            {
                best = Some((span, data_path, meta_path, parsed));
            }
        }

        let Some((_, data_path, meta_path, mut meta)) = best else {
            return CacheLookup::Miss;
        };
        let Ok(mut file) = open_file_no_follow(&data_path) else {
            return CacheLookup::Miss;
        };
        if file.try_lock_shared().is_err() {
            return CacheLookup::Miss;
        }
        match verify_fingerprint_on_file(&mut file, &meta.fingerprint) {
            Ok(FingerprintStatus::MatchedFast | FingerprintStatus::MatchedAfterFullHash) => {
                meta.last_used_at_secs = now_secs;
                let _ = write_meta(&meta_path, &meta);
                let lease = self.register_lease(data_path, file);
                CacheLookup::Hit(Box::new(CacheHit { meta, lease }))
            }
            Ok(FingerprintStatus::Changed) => CacheLookup::Changed(AppError {
                code: ErrorCode::InputChangedDuringJob,
                retryable: true,
                detail_redacted: "cached input file content changed".into(),
            }),
            Err(error) => CacheLookup::Changed(error),
        }
    }

    pub fn usage(&self, kind: Option<CacheKind>) -> io::Result<CacheUsage> {
        let mut usage = CacheUsage::default();
        let kinds: &[CacheKind] = match kind {
            Some(ref single) => std::slice::from_ref(single),
            None => &[
                CacheKind::Sources,
                CacheKind::Proxies,
                CacheKind::Transcripts,
                CacheKind::YtDlp,
            ],
        };
        for &item in kinds {
            let (bytes, symlinks, placeholders) = dir_usage(&self.dir_for(item))?;
            match item {
                CacheKind::Sources => usage.sources_bytes = bytes,
                CacheKind::Proxies => usage.proxies_bytes = bytes,
                CacheKind::Transcripts => usage.transcripts_bytes = bytes,
                CacheKind::YtDlp => usage.ytdlp_bytes = bytes,
            }
            usage.skipped_symlinks += symlinks;
            usage.skipped_cloud_placeholders += placeholders;
        }
        Ok(usage)
    }

    pub fn enforce_limits(
        &self,
        limits: &CacheLimits,
        now_secs: u64,
    ) -> io::Result<EvictionReport> {
        let _io_guard = self.io_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut report = EvictionReport::default();
        self.evict_kind(
            CacheKind::Sources,
            Some(limits.sources_max_bytes),
            Some(SOURCES_TTL_SECS),
            now_secs,
            &mut report,
        )?;
        self.evict_kind(
            CacheKind::Proxies,
            Some(limits.proxies_max_bytes),
            None,
            now_secs,
            &mut report,
        )?;
        self.evict_kind(
            CacheKind::Transcripts,
            None,
            Some(TRANSCRIPTS_TTL_SECS),
            now_secs,
            &mut report,
        )?;
        report.usage_after = self.usage(None)?;
        Ok(report)
    }

    pub fn clear(&self, kind: Option<CacheKind>) -> io::Result<EvictionReport> {
        let _io_guard = self.io_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut report = EvictionReport::default();
        let kinds: &[CacheKind] = match kind {
            Some(ref single) => std::slice::from_ref(single),
            None => &[
                CacheKind::Sources,
                CacheKind::Proxies,
                CacheKind::Transcripts,
                CacheKind::YtDlp,
            ],
        };
        for &item in kinds {
            self.clear_dir(&self.dir_for(item), &mut report)?;
        }
        report.usage_after = self.usage(None)?;
        Ok(report)
    }

    fn register_lease(&self, path: PathBuf, file: File) -> CacheLease {
        let mut guard = self.in_use.lock().unwrap_or_else(|e| e.into_inner());
        *guard.entry(path.clone()).or_insert(0) += 1;
        CacheLease {
            path,
            _file: file,
            in_use: Arc::clone(&self.in_use),
        }
    }

    fn is_in_use(&self, path: &Path) -> bool {
        let guard = self.in_use.lock().unwrap_or_else(|e| e.into_inner());
        if guard.get(path).copied().unwrap_or(0) > 0 {
            return true;
        }
        drop(guard);
        match open_file_rw_no_follow(path) {
            Ok(file) => matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
            Err(_) => false,
        }
    }

    fn evict_kind(
        &self,
        kind: CacheKind,
        max_bytes: Option<u64>,
        ttl_secs: Option<u64>,
        now_secs: u64,
        report: &mut EvictionReport,
    ) -> io::Result<()> {
        let dir = self.dir_for(kind);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };

        struct Candidate {
            hash: String,
            data_path: PathBuf,
            meta_path: PathBuf,
            bytes: u64,
            last_used: u64,
            expired: bool,
        }

        let mut candidates = Vec::new();
        let mut total_bytes = 0u64;
        let mut seen_hashes = std::collections::HashSet::new();

        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_symlink_or_reparse_meta(&meta) || is_cloud_placeholder_meta(&meta) {
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            total_bytes = total_bytes.saturating_add(meta.len());
            let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let hash = name.strip_suffix(".json").unwrap_or(&name).to_owned();
            if !seen_hashes.insert(hash.clone()) {
                continue;
            }
            let data_path = dir.join(&hash);
            let meta_path = dir.join(format!("{hash}.json"));
            let data_size = fs::symlink_metadata(&data_path)
                .ok()
                .filter(|m| m.is_file() && !is_symlink_or_reparse_meta(m))
                .map_or(0, |m| m.len());
            let meta_size = fs::symlink_metadata(&meta_path)
                .ok()
                .filter(|m| m.is_file() && !is_symlink_or_reparse_meta(m))
                .map_or(0, |m| m.len());
            let (last_used, expired) = match read_meta(&meta_path) {
                Ok(parsed) if data_path.exists() => {
                    let expired = ttl_secs
                        .is_some_and(|ttl| now_secs.saturating_sub(parsed.last_used_at_secs) > ttl);
                    (parsed.last_used_at_secs, expired)
                }
                _ => (0, true),
            };
            candidates.push(Candidate {
                hash,
                data_path,
                meta_path,
                bytes: data_size.saturating_add(meta_size),
                last_used,
                expired,
            });
        }

        candidates.sort_by_key(|c| (!c.expired, c.last_used, c.hash.clone()));

        for candidate in candidates {
            let over_limit = max_bytes.is_some_and(|limit| total_bytes > limit);
            if !candidate.expired && !over_limit {
                continue;
            }
            if candidate.data_path.exists() && self.is_in_use(&candidate.data_path) {
                report.kept_in_use += 1;
                continue;
            }
            let mut removed_all = true;
            for path in [&candidate.data_path, &candidate.meta_path] {
                if path.exists() {
                    match fs::remove_file(path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => {
                            removed_all = false;
                            report.failed_removals += 1;
                        }
                    }
                }
            }
            if removed_all {
                total_bytes = total_bytes.saturating_sub(candidate.bytes);
                report.removed_bytes = report.removed_bytes.saturating_add(candidate.bytes);
                report.removed_entries.push(candidate.hash);
            }
        }

        Ok(())
    }

    fn clear_dir(&self, dir: &Path, report: &mut EvictionReport) -> io::Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_symlink_or_reparse_meta(&meta) {
                continue;
            }
            if meta.is_file() {
                if self.is_in_use(&path) {
                    report.kept_in_use += 1;
                    continue;
                }
                let size = meta.len();
                match fs::remove_file(&path) {
                    Ok(()) => {
                        report.removed_bytes = report.removed_bytes.saturating_add(size);
                        if let Some(name) = entry.file_name().to_str() {
                            report.removed_entries.push(name.to_owned());
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => report.failed_removals += 1,
                }
            } else if meta.is_dir() {
                self.clear_dir(&path, report)?;
                let _ = fs::remove_dir(&path);
            }
        }
        Ok(())
    }
}

fn is_expired(kind: CacheKind, meta: &CacheEntryMeta, now_secs: u64) -> bool {
    match kind {
        CacheKind::Sources => now_secs.saturating_sub(meta.last_used_at_secs) > SOURCES_TTL_SECS,
        CacheKind::Transcripts => {
            now_secs.saturating_sub(meta.last_used_at_secs) > TRANSCRIPTS_TTL_SECS
        }
        CacheKind::Proxies | CacheKind::YtDlp => false,
    }
}

fn move_into_cache(staged: &Path, destination: &Path) -> Result<(), AppError> {
    if rename_with_retry(staged, destination).is_ok() {
        return Ok(());
    }
    let bytes = {
        let mut file = open_file_no_follow(staged)
            .map_err(|_| cache_write_err("failed to read staged file for cache copy"))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)
            .map_err(|_| cache_write_err("failed to copy staged file"))?;
        buf
    };
    write_atomic(destination, &bytes)
        .map_err(|_| cache_write_err("failed to write cache entry"))?;
    let _ = fs::remove_file(staged);
    Ok(())
}

fn write_meta(path: &Path, meta: &CacheEntryMeta) -> Result<(), AppError> {
    let mut bytes = serde_json::to_vec_pretty(meta)
        .map_err(|_| cache_write_err("failed to serialize cache metadata"))?;
    bytes.push(b'\n');
    write_atomic(path, &bytes).map_err(|_| cache_write_err("failed to write cache metadata"))
}

fn read_meta(path: &Path) -> io::Result<CacheEntryMeta> {
    let mut file = open_file_no_follow(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn dir_usage(dir: &Path) -> io::Result<(u64, usize, usize)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, 0, 0)),
        Err(error) => return Err(error),
    };
    let mut bytes = 0u64;
    let mut symlinks = 0usize;
    let mut placeholders = 0usize;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if is_symlink_or_reparse_meta(&meta) {
            symlinks += 1;
            continue;
        }
        if is_cloud_placeholder_meta(&meta) {
            placeholders += 1;
            continue;
        }
        if meta.is_file() {
            bytes = bytes.saturating_add(meta.len());
        } else if meta.is_dir() {
            let (sub_bytes, sub_sym, sub_cloud) = dir_usage(&path)?;
            bytes = bytes.saturating_add(sub_bytes);
            symlinks += sub_sym;
            placeholders += sub_cloud;
        }
    }
    Ok((bytes, symlinks, placeholders))
}

fn cache_write_err(detail: &str) -> AppError {
    AppError {
        code: ErrorCode::OutputWriteFailed,
        retryable: true,
        detail_redacted: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_paths(name: &str) -> (PathBuf, StoragePaths) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ask2clip-cache-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let paths = StoragePaths::under_root(&root);
        (root, paths)
    }

    fn key(id: &str) -> CacheKey {
        CacheKey {
            platform: Platform::Youtube,
            media_id: id.into(),
            format_key: "bv+ba|res,fps,proto".into(),
            range_ms: None,
        }
    }

    #[test]
    fn cache_put_lookup_tamper_and_lru_eviction_respect_in_use() {
        let (root, paths) = test_paths("lru");
        let store = CacheStore::new(paths.clone());

        let stage1 = root.join("stage1.bin");
        fs::write(&stage1, vec![b'a'; 1000]).unwrap();
        store
            .put(
                CacheKind::Sources,
                key("id1"),
                Some("137".into()),
                Some("mp4".into()),
                &stage1,
                100,
            )
            .unwrap();

        let stage2 = root.join("stage2.bin");
        fs::write(&stage2, vec![b'b'; 1000]).unwrap();
        store
            .put(
                CacheKind::Sources,
                key("id2"),
                Some("137".into()),
                Some("mp4".into()),
                &stage2,
                200,
            )
            .unwrap();

        let stage3 = root.join("stage3.bin");
        fs::write(&stage3, vec![b'c'; 1000]).unwrap();
        store
            .put(
                CacheKind::Sources,
                key("id3"),
                Some("137".into()),
                Some("mp4".into()),
                &stage3,
                300,
            )
            .unwrap();

        let hit1 = match store.lookup(CacheKind::Sources, &key("id1"), 310) {
            CacheLookup::Hit(hit) => hit,
            other => panic!("expected hit, got {other:?}"),
        };

        let limits = CacheLimits {
            sources_max_bytes: 3200,
            proxies_max_bytes: 2000,
        };
        let report = store.enforce_limits(&limits, 320).unwrap();
        assert!(report.removed_entries.contains(&key("id2").hash_hex()));
        assert!(!report.removed_entries.contains(&key("id1").hash_hex()));
        assert!(!report.removed_entries.contains(&key("id3").hash_hex()));
        assert!(report.usage_after.sources_bytes >= 1000);

        drop(hit1);

        let data3 = paths.sources_cache_dir().join(key("id3").hash_hex());
        fs::write(&data3, vec![b'z'; 1000]).unwrap();
        match store.lookup(CacheKind::Sources, &key("id3"), 330) {
            CacheLookup::Changed(error) => {
                assert_eq!(error.code, ErrorCode::InputChangedDuringJob);
            }
            other => panic!("expected Changed, got {other:?}"),
        }

        let expired_report = store
            .enforce_limits(&limits, 330 + SOURCES_TTL_SECS + 1)
            .unwrap();
        assert_eq!(expired_report.usage_after.sources_bytes, 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_clear_does_not_touch_files_outside_cache_subdir() {
        let (root, paths) = test_paths("clear_scope");
        fs::create_dir_all(&paths.cache_base_dir).unwrap();
        let webview_file = paths.cache_base_dir.join("webview-marker.txt");
        fs::write(&webview_file, b"keep").unwrap();

        let store = CacheStore::new(paths.clone());
        let stage = root.join("s.bin");
        fs::write(&stage, b"cached").unwrap();
        store
            .put(
                CacheKind::Proxies,
                key("p1"),
                None,
                Some("mp4".into()),
                &stage,
                10,
            )
            .unwrap();

        store.clear(None).unwrap();
        assert!(webview_file.exists());
        assert_eq!(store.usage(None).unwrap().total_bytes(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lookup_covering_reuses_superset_proxy_window_and_rejects_partial() {
        let (root, paths) = test_paths("covering");
        let store = CacheStore::new(paths);
        let stage = root.join("win.mp4");
        fs::write(&stage, vec![b'x'; 2048]).unwrap();
        let wide_key = CacheKey {
            platform: Platform::Youtube,
            media_id: "dQw4w9WgXcQ".into(),
            format_key: "preview:480".into(),
            range_ms: Some((60_000, 120_000)),
        };
        store
            .put(
                CacheKind::Proxies,
                wide_key,
                Some("18".into()),
                Some("mp4".into()),
                &stage,
                500,
            )
            .unwrap();

        match store.lookup_covering(
            CacheKind::Proxies,
            Platform::Youtube,
            "dQw4w9WgXcQ",
            "preview:480",
            (70_000, 110_000),
            510,
        ) {
            CacheLookup::Hit(hit) => assert_eq!(hit.meta.range_ms, Some((60_000, 120_000))),
            other => panic!("expected covering hit, got {other:?}"),
        }

        assert!(matches!(
            store.lookup_covering(
                CacheKind::Proxies,
                Platform::Youtube,
                "dQw4w9WgXcQ",
                "preview:480",
                (50_000, 110_000),
                510,
            ),
            CacheLookup::Miss
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_put_lookup_and_enforce_limits_remain_consistent() {
        let (root, paths) = test_paths("concurrent");
        let store = CacheStore::new(paths);
        let limits = CacheLimits {
            sources_max_bytes: 16 * 1024,
            proxies_max_bytes: 16 * 1024,
        };
        let mut handles = Vec::new();
        for worker in 0..4u64 {
            let store = store.clone();
            let root = root.clone();
            let limits = limits.clone();
            handles.push(std::thread::spawn(move || {
                for step in 0..10u64 {
                    let stage = root.join(format!("w{worker}_s{step}.bin"));
                    fs::write(&stage, vec![(worker as u8) + 1; 512]).unwrap();
                    let k = key(&format!("id_{worker}_{step}"));
                    store
                        .put(
                            CacheKind::Sources,
                            k.clone(),
                            None,
                            Some("mp4".into()),
                            &stage,
                            100 + step,
                        )
                        .unwrap();
                    let _ = store.lookup(CacheKind::Sources, &k, 100 + step);
                    let _ = store.enforce_limits(&limits, 100 + step);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let _ = fs::remove_dir_all(&root);
    }
}
