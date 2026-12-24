use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::doctor::ToolCapabilities;
use crate::dto::{AppError, ErrorCode, ToolId, ToolReport};
use crate::storage::atomic::write_atomic;
use crate::storage::safe_fs::{FileFingerprint, open_file_no_follow};

pub const TOOLS_CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedTool {
    pub spec_hash: String,
    pub path: String,
    pub size: u64,
    pub modified_secs: u64,
    pub modified_nanos: u32,
    pub sha256: String,
    pub report: ToolReport,
    pub capabilities: ToolCapabilities,
    pub last_good_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsCache {
    pub schema_version: u32,
    pub tools: BTreeMap<ToolId, CachedTool>,
}

impl Default for ToolsCache {
    fn default() -> Self {
        Self {
            schema_version: TOOLS_CACHE_SCHEMA_VERSION,
            tools: BTreeMap::new(),
        }
    }
}

impl ToolsCache {
    pub fn get_valid(
        &self,
        tool: ToolId,
        spec_hash: &str,
        resolved_path: &Path,
        fingerprint: &FileFingerprint,
    ) -> Option<&CachedTool> {
        let entry = self.tools.get(&tool)?;
        if entry.spec_hash == spec_hash
            && entry.path == resolved_path.to_string_lossy()
            && entry.size == fingerprint.size
            && entry.modified_secs == fingerprint.modified_secs
            && entry.modified_nanos == fingerprint.modified_nanos
            && entry.sha256 == fingerprint.full_sha256
            && entry.report.status == crate::dto::ToolStatus::Ready
        {
            Some(entry)
        } else {
            None
        }
    }

    pub fn last_good_version(&self, tool: ToolId) -> Option<&str> {
        self.tools
            .get(&tool)
            .and_then(|entry| entry.last_good_version.as_deref())
    }

    pub fn put(&mut self, tool: ToolId, entry: CachedTool) {
        self.tools.insert(tool, entry);
    }
}

#[derive(Debug, Clone)]
pub struct ToolsCacheStore {
    path: PathBuf,
}

impl ToolsCacheStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn load(&self) -> ToolsCache {
        let Ok(mut file) = open_file_no_follow(&self.path) else {
            return ToolsCache::default();
        };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return ToolsCache::default();
        }
        match serde_json::from_slice::<ToolsCache>(&bytes) {
            Ok(cache) if cache.schema_version == TOOLS_CACHE_SCHEMA_VERSION => cache,
            _ => ToolsCache::default(),
        }
    }

    pub fn save(&self, cache: &ToolsCache) -> Result<(), AppError> {
        let mut bytes = serde_json::to_vec_pretty(cache).map_err(|_| AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: "failed to serialize tools cache".into(),
        })?;
        bytes.push(b'\n');
        write_atomic(&self.path, &bytes).map_err(|_| AppError {
            code: ErrorCode::OutputWriteFailed,
            retryable: true,
            detail_redacted: "failed to save tools cache".into(),
        })
    }
}
