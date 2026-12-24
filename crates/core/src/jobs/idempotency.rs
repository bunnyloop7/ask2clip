use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::dto::{AppError, ErrorCode};
use crate::storage::sha256_hex;

pub const DEFAULT_IDEMPOTENCY_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyOutcome {
    New,
    Existing(String),
}

#[derive(Debug, Clone)]
struct Entry {
    request_hash: String,
    job_id: String,
    terminal_at: Option<Instant>,
}

#[derive(Debug)]
pub struct IdempotencyStore {
    ttl: Duration,
    entries: HashMap<String, Entry>,
}

impl Default for IdempotencyStore {
    fn default() -> Self {
        Self::new(DEFAULT_IDEMPOTENCY_TTL)
    }
}

impl IdempotencyStore {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: HashMap::new(),
        }
    }

    pub fn check_and_insert(
        &mut self,
        key: &str,
        canonical_request: &[u8],
        new_job_id: &str,
        now: Instant,
    ) -> Result<IdempotencyOutcome, AppError> {
        self.prune_expired(now);
        let request_hash = sha256_hex(canonical_request);
        if let Some(existing) = self.entries.get(key) {
            if existing.request_hash == request_hash {
                return Ok(IdempotencyOutcome::Existing(existing.job_id.clone()));
            }
            return Err(AppError {
                code: ErrorCode::IdempotencyKeyConflict,
                retryable: false,
                detail_redacted: "idempotency key reused with a different request".into(),
            });
        }
        self.entries.insert(
            key.to_owned(),
            Entry {
                request_hash,
                job_id: new_job_id.to_owned(),
                terminal_at: None,
            },
        );
        Ok(IdempotencyOutcome::New)
    }

    pub fn mark_terminal(&mut self, job_id: &str, now: Instant) {
        for entry in self.entries.values_mut() {
            if entry.job_id == job_id && entry.terminal_at.is_none() {
                entry.terminal_at = Some(now);
            }
        }
    }

    fn prune_expired(&mut self, now: Instant) {
        let ttl = self.ttl;
        self.entries.retain(|_, entry| match entry.terminal_at {
            Some(finished) => now.saturating_duration_since(finished) < ttl,
            None => true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_identical_requests_rejects_conflicts_and_expires() {
        let mut store = IdempotencyStore::new(Duration::from_secs(60));
        let t0 = Instant::now();
        assert_eq!(
            store.check_and_insert("k1", b"req-a", "job-1", t0).unwrap(),
            IdempotencyOutcome::New
        );
        assert_eq!(
            store.check_and_insert("k1", b"req-a", "job-2", t0).unwrap(),
            IdempotencyOutcome::Existing("job-1".into())
        );
        assert_eq!(
            store
                .check_and_insert("k1", b"req-b", "job-3", t0)
                .unwrap_err()
                .code,
            ErrorCode::IdempotencyKeyConflict
        );
        store.mark_terminal("job-1", t0);
        let after = t0 + Duration::from_secs(61);
        assert_eq!(
            store
                .check_and_insert("k1", b"req-b", "job-4", after)
                .unwrap(),
            IdempotencyOutcome::New
        );
    }
}
