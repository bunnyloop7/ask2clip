use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::doctor::ToolCapabilities;
use crate::dto::{AppError, ErrorCode, ToolId, ToolReport};
use crate::storage::atomic::write_atomic;
use crate::storage::safe_fs::{
    FileFingerprint, FingerprintStatus, compute_fingerprint_from_file, open_file_no_follow,
    verify_fingerprint_on_file,
};

pub const TOOLS_CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedTool {
    pub spec_hash: String,
    pub path: String,
    pub size: u64,
    pub modified_secs: u64,
    pub modified_nanos: u32,
    /// Of 8 KiB at both ends. Empty in an entry of an earlier version of the app.
    #[serde(default)]
    pub sample_sha256: String,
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
    /// The report of a tool that has not changed. The rule is that of media files: size, time and
    /// a sample of both ends are enough, otherwise the full hash decides. A tool has hundreds of
    /// megabytes, and this is asked at every start.
    pub fn get_valid(
        &mut self,
        tool: ToolId,
        spec_hash: &str,
        resolved_path: &Path,
    ) -> Option<&CachedTool> {
        let entry = self.tools.get_mut(&tool)?;
        if entry.spec_hash != spec_hash
            || entry.path != resolved_path.to_string_lossy()
            || entry.report.status != crate::dto::ToolStatus::Ready
            || entry.sample_sha256.is_empty()
        {
            return None;
        }
        let expected = FileFingerprint {
            size: entry.size,
            modified_secs: entry.modified_secs,
            modified_nanos: entry.modified_nanos,
            sample_sha256: entry.sample_sha256.clone(),
            full_sha256: entry.sha256.clone(),
        };
        let mut file = open_file_no_follow(resolved_path).ok()?;
        match verify_fingerprint_on_file(&mut file, &expected).ok()? {
            FingerprintStatus::MatchedFast => {}
            FingerprintStatus::MatchedAfterFullHash => {
                // So that the next start is quick again.
                let now = compute_fingerprint_from_file(&mut file).ok()?;
                entry.size = now.size;
                entry.modified_secs = now.modified_secs;
                entry.modified_nanos = now.modified_nanos;
                entry.sample_sha256 = now.sample_sha256;
            }
            FingerprintStatus::Changed => return None,
        }
        Some(entry)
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

#[cfg(test)]
mod tests {
    use std::fs::{self, OpenOptions};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::dto::{LinkId, ToolStatus};
    use crate::storage::safe_fs::compute_fingerprint;

    /// Writes the file and gives it `modified` again, so that only the content differs.
    fn rewrite(path: &Path, bytes: &[u8], modified: SystemTime) {
        fs::write(path, bytes).unwrap();
        let file = OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(modified).unwrap();
    }

    fn entry_of(path: &Path) -> CachedTool {
        let fp = compute_fingerprint(path).unwrap();
        CachedTool {
            spec_hash: "spec".into(),
            path: path.to_string_lossy().into_owned(),
            size: fp.size,
            modified_secs: fp.modified_secs,
            modified_nanos: fp.modified_nanos,
            sample_sha256: fp.sample_sha256,
            sha256: fp.full_sha256,
            report: ToolReport {
                tool: ToolId::Deno,
                status: ToolStatus::Ready,
                version: Some("2.9.10".into()),
                found_by: None,
                display_path: None,
                manager: None,
                missing_features: Vec::new(),
                encoders: None,
                license: "MIT".into(),
                homepage: LinkId::Deno,
                last_good_version: None,
            },
            capabilities: ToolCapabilities::default(),
            last_good_version: Some("2.9.10".into()),
        }
    }

    #[test]
    fn an_unchanged_tool_is_known_without_reading_all_of_it() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("ask2clip-toolcache-{nanos}"));
        let original = vec![7u8; 64 * 1024];
        fs::write(&path, &original).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();

        let mut cache = ToolsCache::default();
        cache.put(ToolId::Deno, entry_of(&path));
        let is_known = |cache: &mut ToolsCache| {
            let found = cache.get_valid(ToolId::Deno, "spec", &path);
            found.is_some()
        };
        assert!(is_known(&mut cache));
        assert!(cache.get_valid(ToolId::Deno, "other spec", &path).is_none());

        // The same rule as for media files: size, time and both ends are the same, so the middle
        // is not read. A cache that hashed all of the file would notice this change.
        let mut middle = original.clone();
        middle[32 * 1024] = 0;
        rewrite(&path, &middle, modified);
        assert!(is_known(&mut cache));

        // Once an end differs the full hash decides, and the tool is probed again.
        let mut end = original.clone();
        *end.last_mut().unwrap() = 0;
        rewrite(&path, &end, modified);
        assert!(!is_known(&mut cache));

        // Only the time differs: the full hash still matches, and the next look is quick again.
        let later = modified + Duration::from_secs(5);
        rewrite(&path, &original, later);
        assert!(is_known(&mut cache));
        assert_eq!(cache.tools[&ToolId::Deno], entry_of(&path));

        // An entry from an earlier version of the app has no sample. It is probed once more.
        let mut old = serde_json::to_value(&cache).unwrap();
        old["tools"]["deno"]
            .as_object_mut()
            .unwrap()
            .remove("sample_sha256");
        let mut old: ToolsCache = serde_json::from_value(old).unwrap();
        assert!(!is_known(&mut old));
        assert_eq!(old.last_good_version(ToolId::Deno), Some("2.9.10"));

        let _ = fs::remove_file(&path);
    }
}
