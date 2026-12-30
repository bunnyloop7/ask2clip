use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use ulid::Ulid;

use crate::dto::{
    AppError, ErrorCode, JobItem, JobItemState, JobKind, JobState, JobSummary, QcReceipt,
};
use crate::jobs::cleaner::{CleanupReport, StartupCleaner};
use crate::jobs::fetch_gate::FetchTurn;
use crate::jobs::finalize::{CommitGate, CommittedOutput, FinalizeRequest, Finalizer};
use crate::jobs::idempotency::{IdempotencyOutcome, IdempotencyStore};
use crate::jobs::slots::{SlotKind, SlotPermit, SlotPool};
use crate::jobs::state::{
    is_batch_abort_error, is_terminal, terminal_batch_state, validate_transition,
};
use crate::jobs::workspace::{JobWorkspace, check_disk_space};
use crate::process::{CancelToken, Finished, Running, StallMonitor};
use crate::storage::journal::{JOURNAL_SCHEMA_VERSION, JobJournal, JournalStore, JournalTarget};
use crate::storage::log::{LogLevel, LogRing};
use crate::storage::{StoragePaths, now_utc_rfc3339};

pub const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub struct JobProgress {
    pub job_id: String,
    pub item_index: u32,
    pub stage: JobState,
    pub pct: Option<f64>,
    pub bytes: Option<u64>,
    pub eta_s: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobEvent {
    State(JobSummary),
    Progress(JobProgress),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobSnapshotItem {
    pub index: u32,
    pub clip_id: Option<String>,
    pub source_key: Option<String>,
    pub output_dir: PathBuf,
    pub output_name: String,
    pub estimated_bytes: Option<u64>,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobSnapshot {
    pub kind: JobKind,
    pub edl_rev: Option<u64>,
    pub items: Vec<JobSnapshotItem>,
}

#[derive(Debug, Clone)]
pub struct JobRequest {
    pub idempotency_key: Option<String>,
    pub parent_job_id: Option<String>,
    pub snapshot: JobSnapshot,
    pub available_space_override: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ItemOutcome {
    pub output_name: Option<String>,
    pub actual_in_ms: Option<u64>,
    pub actual_out_ms: Option<u64>,
    pub qc: Option<QcReceipt>,
}

type EventListener = Arc<dyn Fn(JobEvent) + Send + Sync>;

/// Work beside the items of a job, on a thread of its own. It has ended before the job does.
pub type Helper = Box<dyn FnOnce(&mut ItemContext<'_>) + Send>;

/// Starts a helper with a folder of this name in the job folder.
type StartHelper<'a> = dyn Fn(&str, Helper) + Sync + 'a;

/// Stops the helpers, also if an item panics, so that the job can join them.
struct CancelOnDrop<'a>(&'a CancelToken);

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct ActiveJob {
    summary: JobSummary,
    snapshot: JobSnapshot,
    cancel: CancelToken,
    commit_gate: CommitGate,
}

struct EngineState {
    jobs: HashMap<String, ActiveJob>,
    order: Vec<String>,
    idempotency: IdempotencyStore,
    listeners: Vec<EventListener>,
}

#[derive(Clone)]
pub struct JobEngine {
    paths: StoragePaths,
    journals: JournalStore,
    slots: SlotPool,
    logs: LogRing,
    state: Arc<Mutex<EngineState>>,
}

impl JobEngine {
    pub fn new(paths: StoragePaths, logs: LogRing) -> Self {
        let journals = JournalStore::new(paths.journal_dir());
        Self {
            paths,
            journals,
            slots: SlotPool::new(),
            logs,
            state: Arc::new(Mutex::new(EngineState {
                jobs: HashMap::new(),
                order: Vec::new(),
                idempotency: IdempotencyStore::default(),
                listeners: Vec::new(),
            })),
        }
    }

    pub fn paths(&self) -> &StoragePaths {
        &self.paths
    }

    pub fn startup_cleanup(&self) -> CleanupReport {
        StartupCleaner::new(self.paths.clone()).run()
    }

    pub fn on_event(&self, listener: impl Fn(JobEvent) + Send + Sync + 'static) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.listeners.push(Arc::new(listener));
    }

    pub fn list(&self) -> Vec<JobSummary> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .order
            .iter()
            .filter_map(|id| guard.jobs.get(id).map(|job| job.summary.clone()))
            .collect()
    }

    pub fn summary(&self, job_id: &str) -> Option<JobSummary> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.jobs.get(job_id).map(|job| job.summary.clone())
    }

    pub fn cancel(&self, job_id: &str) -> bool {
        let (cancel, gate, has_remaining) = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(job) = guard.jobs.get(job_id) else {
                return false;
            };
            if is_terminal(job.summary.state) {
                return false;
            }
            let has_remaining = job
                .summary
                .items
                .iter()
                .any(|item| item.state == JobItemState::Pending);
            if has_remaining {
                job.cancel.cancel();
            }
            (job.cancel.clone(), job.commit_gate.clone(), has_remaining)
        };
        let gate_cancelled = gate.request_cancel();
        if gate_cancelled || has_remaining {
            cancel.cancel();
            true
        } else {
            false
        }
    }

    pub fn register(&self, request: &JobRequest) -> Result<(String, bool), AppError> {
        if request.snapshot.items.is_empty() {
            return Err(AppError {
                code: ErrorCode::RangeInvalid,
                retryable: false,
                detail_redacted: "job has no items".into(),
            });
        }
        let now = Instant::now();
        let candidate_id = Ulid::generate().to_string();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = &request.idempotency_key {
            let canonical = serde_json::to_vec(&(&request.parent_job_id, &request.snapshot))
                .map_err(|_| AppError {
                    code: ErrorCode::InternalStateError,
                    retryable: false,
                    detail_redacted: "failed to hash job request".into(),
                })?;
            match guard
                .idempotency
                .check_and_insert(key, &canonical, &candidate_id, now)?
            {
                IdempotencyOutcome::Existing(existing_id) => return Ok((existing_id, false)),
                IdempotencyOutcome::New => {}
            }
        }
        let items = request
            .snapshot
            .items
            .iter()
            .map(|item| JobItem {
                index: item.index,
                clip_id: item.clip_id.clone(),
                source_key: item.source_key.clone(),
                state: JobItemState::Pending,
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
                error: None,
            })
            .collect();
        let summary = JobSummary {
            job_id: candidate_id.clone(),
            parent_job_id: request.parent_job_id.clone(),
            kind: request.snapshot.kind,
            state: JobState::Queued,
            created_at: now_utc_rfc3339(),
            items,
            error: None,
        };
        guard.jobs.insert(
            candidate_id.clone(),
            ActiveJob {
                summary: summary.clone(),
                snapshot: request.snapshot.clone(),
                cancel: CancelToken::default(),
                commit_gate: CommitGate::new(),
            },
        );
        guard.order.push(candidate_id.clone());
        let listeners = guard.listeners.clone();
        drop(guard);
        emit(&listeners, JobEvent::State(summary));
        Ok((candidate_id, true))
    }

    pub fn build_retry_failed_request(
        &self,
        parent_job_id: &str,
        idempotency_key: Option<String>,
    ) -> Result<JobRequest, AppError> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(parent) = guard.jobs.get(parent_job_id) else {
            return Err(AppError {
                code: ErrorCode::InternalStateError,
                retryable: false,
                detail_redacted: "parent job not found".into(),
            });
        };
        let is_export = matches!(
            parent.summary.kind,
            JobKind::QuickExport | JobKind::BoardIndividual | JobKind::BoardComposite
        );
        if !is_export
            || !matches!(
                parent.summary.state,
                JobState::Failed | JobState::PartiallyCompleted
            )
        {
            return Err(AppError {
                code: ErrorCode::InternalStateError,
                retryable: false,
                detail_redacted: "only failed or partially completed exports can be retried".into(),
            });
        }
        // Items are still pending if the job failed before it could run them.
        let failed_items: Vec<JobSnapshotItem> = parent
            .summary
            .items
            .iter()
            .zip(parent.snapshot.items.iter())
            .filter(|(summary_item, _)| {
                matches!(
                    summary_item.state,
                    JobItemState::Failed | JobItemState::Pending
                )
            })
            .map(|(_, snap_item)| snap_item.clone())
            .collect();
        if failed_items.is_empty() {
            return Err(AppError {
                code: ErrorCode::InternalStateError,
                retryable: false,
                detail_redacted: "parent job has no failed items".into(),
            });
        }
        Ok(JobRequest {
            idempotency_key,
            parent_job_id: Some(parent_job_id.to_owned()),
            snapshot: JobSnapshot {
                kind: parent.summary.kind,
                edl_rev: parent.snapshot.edl_rev,
                items: failed_items,
            },
            available_space_override: None,
        })
    }

    pub fn execute_registered<F>(
        &self,
        job_id: &str,
        available_space_override: Option<u64>,
        mut execute_item: F,
    ) -> JobSummary
    where
        F: FnMut(&mut ItemContext<'_>, &JobSnapshotItem) -> Result<ItemOutcome, AppError>,
    {
        let (snapshot, cancel, created_at, parent_job_id) = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(job) = guard.jobs.get(job_id) else {
                return JobSummary {
                    job_id: job_id.to_owned(),
                    parent_job_id: None,
                    kind: JobKind::QuickExport,
                    state: JobState::Failed,
                    created_at: now_utc_rfc3339(),
                    items: Vec::new(),
                    error: Some(AppError {
                        code: ErrorCode::InternalStateError,
                        retryable: false,
                        detail_redacted: "job not registered".into(),
                    }),
                };
            };
            (
                job.snapshot.clone(),
                job.cancel.clone(),
                job.summary.created_at.clone(),
                job.summary.parent_job_id.clone(),
            )
        };

        let kind = snapshot.kind;
        if cancel.is_cancelled() {
            return self.finish_without_workspace(job_id, kind, true, None);
        }

        let _ = self.set_job_state(job_id, JobState::Preparing, None);

        let workspace = match JobWorkspace::create(&self.paths, job_id) {
            Ok(workspace) => workspace,
            Err(error) => return self.finish_without_workspace(job_id, kind, false, Some(error)),
        };

        let mut journal = JobJournal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            job_id: job_id.to_owned(),
            parent_job_id,
            kind,
            state: JobState::Preparing,
            created_at,
            processes: Vec::new(),
            targets: Vec::new(),
            remaining_paths: Vec::new(),
        };
        if let Err(error) = self.journals.write(&journal) {
            return self.rollback_and_finish(
                job_id,
                kind,
                workspace,
                &mut journal,
                false,
                Some(error),
            );
        }

        let total_estimated: Option<u64> = if snapshot
            .items
            .iter()
            .all(|item| item.estimated_bytes.is_some())
        {
            Some(
                snapshot
                    .items
                    .iter()
                    .filter_map(|item| item.estimated_bytes)
                    .fold(0u64, u64::saturating_add),
            )
        } else {
            None
        };
        if let Err(error) =
            check_disk_space(workspace.dir(), total_estimated, available_space_override)
        {
            return self.rollback_and_finish(
                job_id,
                kind,
                workspace,
                &mut journal,
                false,
                Some(error),
            );
        }

        let mut checked_dirs = vec![workspace.dir().to_path_buf()];
        for item in &snapshot.items {
            if let Some(target_dir) = crate::jobs::workspace::nearest_existing_dir(&item.output_dir)
                && !checked_dirs.contains(&target_dir)
            {
                if let Err(error) =
                    check_disk_space(&target_dir, total_estimated, available_space_override)
                {
                    return self.rollback_and_finish(
                        job_id,
                        kind,
                        workspace,
                        &mut journal,
                        false,
                        Some(error),
                    );
                }
                checked_dirs.push(target_dir);
            }
        }

        if cancel.is_cancelled() {
            return self.rollback_and_finish(job_id, kind, workspace, &mut journal, true, None);
        }

        let mut abort_batch_error: Option<AppError> = None;
        let mut last_error: Option<AppError> = None;
        let mut was_cancelled = false;
        // Shared with work that runs ahead of an item, which only records its processes here.
        let journal = Mutex::new(journal);

        // What the helpers have in place of the job's token and of an item's commit gate.
        let (helper_stop, helper_gate) = (CancelToken::default(), CommitGate::new());
        thread::scope(|scope| {
            let _stop = CancelOnDrop(&helper_stop);
            let start = |folder: &str, helper: Helper| {
                let mut ctx = ItemContext {
                    engine: self,
                    job_id,
                    item_index: 0,
                    later: &[],
                    workspace: &workspace,
                    own_dir: Some(workspace.dir().join(folder)),
                    journal: &journal,
                    cancel: &helper_stop,
                    commit_gate: &helper_gate,
                    helpers: None,
                    fetch_turn: None,
                };
                // A helper only saves time: the job goes on without it.
                scope.spawn(move || {
                    if catch_unwind(AssertUnwindSafe(|| helper(&mut ctx))).is_err() {
                        tracing::warn!("a helper of the job stopped unexpectedly");
                    }
                });
            };
            for (slot_idx, snap_item) in snapshot.items.iter().enumerate() {
                if cancel.is_cancelled() {
                    was_cancelled = true;
                    self.mark_remaining_items(job_id, slot_idx, JobItemState::Cancelled, None);
                    break;
                }
                if let Some(fatal) = &abort_batch_error {
                    self.mark_remaining_items(
                        job_id,
                        slot_idx,
                        JobItemState::Failed,
                        Some(fatal.clone()),
                    );
                    break;
                }

                let item_gate = self.reset_item_gate(job_id);
                self.set_item_state(job_id, slot_idx, JobItemState::Running, None, None);

                let mut ctx = ItemContext {
                    engine: self,
                    job_id,
                    item_index: snap_item.index,
                    later: &snapshot.items[slot_idx + 1..],
                    workspace: &workspace,
                    own_dir: None,
                    journal: &journal,
                    cancel: &cancel,
                    commit_gate: &item_gate,
                    helpers: Some(&start),
                    fetch_turn: None,
                };

                match execute_item(&mut ctx, snap_item) {
                    Ok(outcome) => {
                        self.set_item_state(
                            job_id,
                            slot_idx,
                            JobItemState::Completed,
                            Some(outcome),
                            None,
                        );
                    }
                    Err(error) => {
                        let item_cancelled = error.code == ErrorCode::JobCancelled
                            || error.code == ErrorCode::RequestCancelled;
                        if item_cancelled {
                            was_cancelled = true;
                            self.set_item_state(
                                job_id,
                                slot_idx,
                                JobItemState::Cancelled,
                                None,
                                None,
                            );
                            self.mark_remaining_items(
                                job_id,
                                slot_idx + 1,
                                JobItemState::Cancelled,
                                None,
                            );
                            break;
                        }
                        let mapped = map_job_error(error);
                        last_error = Some(mapped.clone());
                        self.set_item_state(
                            job_id,
                            slot_idx,
                            JobItemState::Failed,
                            None,
                            Some(mapped.clone()),
                        );
                        if kind != JobKind::BoardIndividual {
                            break;
                        }
                        if is_batch_abort_error(mapped.code) {
                            abort_batch_error = Some(mapped);
                        }
                    }
                }
            }
        });

        let mut journal = journal.into_inner().unwrap_or_else(|e| e.into_inner());
        let items_snapshot = self
            .summary(job_id)
            .map(|summary| summary.items)
            .unwrap_or_default();
        let target_terminal = if kind == JobKind::BoardIndividual {
            terminal_batch_state(&items_snapshot, was_cancelled)
        } else if was_cancelled {
            JobState::Cancelled
        } else if items_snapshot
            .iter()
            .all(|item| item.state == JobItemState::Completed)
        {
            JobState::Completed
        } else {
            JobState::Failed
        };

        if target_terminal == JobState::Completed {
            let needs_finalizing = self
                .summary(job_id)
                .is_some_and(|summary| summary.state != JobState::Finalizing);
            let complete_res = if needs_finalizing {
                self.set_job_state(job_id, JobState::Finalizing, None)
                    .and_then(|()| {
                        journal.state = JobState::Finalizing;
                        let _ = self.journals.write(&journal);
                        self.set_job_state(job_id, JobState::Completed, None)
                    })
            } else {
                self.set_job_state(job_id, JobState::Completed, None)
            };
            if let Err(err) = complete_res {
                let cancelled_now = cancel.is_cancelled();
                let (fallback_state, fallback_err) = if cancelled_now {
                    (
                        JobState::Cancelled,
                        Some(AppError {
                            code: ErrorCode::JobCancelled,
                            retryable: false,
                            detail_redacted: "job cancelled".into(),
                        }),
                    )
                } else {
                    (JobState::Failed, Some(err))
                };
                return self.rollback_and_finish_to(
                    job_id,
                    workspace,
                    &mut journal,
                    fallback_state,
                    cancelled_now,
                    fallback_err,
                );
            }
            journal.state = JobState::Completed;
            let _ = self.journals.write(&journal);
            match workspace.cleanup() {
                Ok(()) => {
                    let _ = self.journals.remove(job_id);
                }
                Err(_) => {
                    self.logs.record(
                        LogLevel::Warn,
                        "jobs",
                        Some(job_id),
                        "completed job left workspace for startup cleaner",
                    );
                }
            }
            self.mark_terminal(job_id);
            return self.summary(job_id).unwrap();
        }

        let final_error = if target_terminal == JobState::Cancelled {
            Some(AppError {
                code: ErrorCode::JobCancelled,
                retryable: false,
                detail_redacted: "job cancelled".into(),
            })
        } else {
            last_error
        };
        self.rollback_and_finish_to(
            job_id,
            workspace,
            &mut journal,
            target_terminal,
            was_cancelled,
            final_error,
        )
    }

    fn reset_item_gate(&self, job_id: &str) -> CommitGate {
        let gate = CommitGate::new();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = guard.jobs.get_mut(job_id) {
            if job.cancel.is_cancelled() {
                let _ = gate.request_cancel();
            }
            job.commit_gate = gate.clone();
        }
        gate
    }

    fn finish_without_workspace(
        &self,
        job_id: &str,
        _kind: JobKind,
        cancelled: bool,
        error: Option<AppError>,
    ) -> JobSummary {
        if cancelled {
            let _ = self.set_job_state(job_id, JobState::Cancelling, None);
        }
        let _ = self.set_job_state(job_id, JobState::RollingBack, None);
        let terminal = if cancelled {
            JobState::Cancelled
        } else {
            JobState::Failed
        };
        let err = if cancelled {
            Some(AppError {
                code: ErrorCode::JobCancelled,
                retryable: false,
                detail_redacted: "job cancelled".into(),
            })
        } else {
            error
        };
        let _ = self.set_job_state(job_id, terminal, err);
        self.mark_terminal(job_id);
        self.summary(job_id).unwrap()
    }

    fn rollback_and_finish(
        &self,
        job_id: &str,
        _kind: JobKind,
        workspace: JobWorkspace,
        journal: &mut JobJournal,
        cancelled: bool,
        error: Option<AppError>,
    ) -> JobSummary {
        let target = if cancelled {
            JobState::Cancelled
        } else {
            JobState::Failed
        };
        self.rollback_and_finish_to(job_id, workspace, journal, target, cancelled, error)
    }

    fn rollback_and_finish_to(
        &self,
        job_id: &str,
        workspace: JobWorkspace,
        journal: &mut JobJournal,
        target_terminal: JobState,
        cancelled: bool,
        error: Option<AppError>,
    ) -> JobSummary {
        if cancelled {
            let _ = self.set_job_state(job_id, JobState::Cancelling, None);
            journal.state = JobState::Cancelling;
            let _ = self.journals.write(journal);
        }
        let _ = self.set_job_state(job_id, JobState::RollingBack, None);
        journal.state = JobState::RollingBack;
        let _ = self.journals.write(journal);

        let mut remaining = Vec::new();
        for target in &journal.targets {
            if target.final_path.is_some() {
                continue;
            }
            let partial = PathBuf::from(&target.partial_path);
            if partial.exists() && fs::remove_file(&partial).is_err() {
                remaining.push(target.partial_path.clone());
            }
        }
        let workspace_dir = workspace.dir().to_path_buf();
        if workspace.cleanup().is_err() {
            remaining.push(workspace_dir.to_string_lossy().into_owned());
        }

        if remaining.is_empty() {
            let _ = self.journals.remove(job_id);
            let _ = self.set_job_state(job_id, target_terminal, error);
        } else {
            journal.state = JobState::RollbackIncomplete;
            journal.remaining_paths = remaining;
            let _ = self.journals.write(journal);
            let _ = self.set_job_state(
                job_id,
                JobState::RollbackIncomplete,
                Some(AppError {
                    code: ErrorCode::RollbackIncomplete,
                    retryable: true,
                    detail_redacted: "failed to remove temporary job files".into(),
                }),
            );
        }
        self.mark_terminal(job_id);
        self.summary(job_id).unwrap()
    }

    fn set_job_state(
        &self,
        job_id: &str,
        next: JobState,
        error: Option<AppError>,
    ) -> Result<(), AppError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = guard.jobs.get_mut(job_id) else {
            return Ok(());
        };
        validate_transition(job.summary.kind, job.summary.state, next)?;
        job.summary.state = next;
        if error.is_some() {
            job.summary.error = error;
        }
        let summary = job.summary.clone();
        let listeners = guard.listeners.clone();
        drop(guard);
        emit(&listeners, JobEvent::State(summary));
        Ok(())
    }

    fn set_item_state(
        &self,
        job_id: &str,
        slot_idx: usize,
        state: JobItemState,
        outcome: Option<ItemOutcome>,
        error: Option<AppError>,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = guard.jobs.get_mut(job_id) else {
            return;
        };
        if let Some(item) = job.summary.items.get_mut(slot_idx) {
            item.state = state;
            if let Some(outcome) = outcome {
                item.output_name = outcome.output_name;
                item.actual_in_ms = outcome.actual_in_ms;
                item.actual_out_ms = outcome.actual_out_ms;
                item.qc = outcome.qc;
            }
            if error.is_some() {
                item.error = error;
            }
        }
        let summary = job.summary.clone();
        let listeners = guard.listeners.clone();
        drop(guard);
        emit(&listeners, JobEvent::State(summary));
    }

    fn mark_remaining_items(
        &self,
        job_id: &str,
        from_idx: usize,
        state: JobItemState,
        error: Option<AppError>,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = guard.jobs.get_mut(job_id) else {
            return;
        };
        for item in job.summary.items.iter_mut().skip(from_idx) {
            if item.state == JobItemState::Pending {
                item.state = state;
                if error.is_some() {
                    item.error = error.clone();
                }
            }
        }
        let summary = job.summary.clone();
        let listeners = guard.listeners.clone();
        drop(guard);
        emit(&listeners, JobEvent::State(summary));
    }

    fn mark_terminal(&self, job_id: &str) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.idempotency.mark_terminal(job_id, Instant::now());
    }

    fn emit_progress(&self, progress: JobProgress) {
        let listeners = {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.listeners.clone()
        };
        emit(&listeners, JobEvent::Progress(progress));
    }
}

#[derive(Clone)]
pub struct ProgressReporter {
    engine: JobEngine,
    job_id: String,
    item_index: u32,
    is_silent: bool,
}

impl ProgressReporter {
    pub fn report(
        &self,
        stage: JobState,
        pct: Option<f64>,
        bytes: Option<u64>,
        eta_s: Option<u64>,
    ) {
        if self.is_silent {
            return;
        }
        self.engine.emit_progress(JobProgress {
            job_id: self.job_id.clone(),
            item_index: self.item_index,
            stage,
            pct,
            bytes,
            eta_s,
        });
    }
}

pub struct ItemContext<'a> {
    engine: &'a JobEngine,
    job_id: &'a str,
    item_index: u32,
    later: &'a [JobSnapshotItem],
    workspace: &'a JobWorkspace,
    /// Set for work that runs ahead of an item.
    own_dir: Option<PathBuf>,
    journal: &'a Mutex<JobJournal>,
    cancel: &'a CancelToken,
    commit_gate: &'a CommitGate,
    helpers: Option<&'a StartHelper<'a>>,
    /// Set while a download runs that another one of the job may run beside.
    fetch_turn: Option<FetchTurn>,
}

impl<'a> ItemContext<'a> {
    pub fn job_id(&self) -> &str {
        self.job_id
    }

    pub fn item_index(&self) -> u32 {
        self.item_index
    }

    /// The indexes of the items that run after this one, in their order.
    pub fn later_item_indices(&self) -> impl Iterator<Item = u32> + use<'a> {
        self.later.iter().map(|item| item.index)
    }

    /// Runs `helper` on a thread that lives no longer than the items of the job. It has this job's
    /// journal and a folder of its own, is cancelled when the items are over, and has no say in
    /// the state or progress of the job. `false` if this context cannot start one.
    pub fn start_helper(&self, folder: &str, helper: Helper) -> bool {
        self.helpers.map(|start| start(folder, helper)).is_some()
    }

    pub(crate) fn set_fetch_turn(&mut self, turn: Option<FetchTurn>) {
        self.fetch_turn = turn;
    }

    /// Before a download asks the platform again: waits until it is the only one of the job.
    pub(crate) fn go_alone(&self) -> Result<(), AppError> {
        match &self.fetch_turn {
            Some(turn) => turn.go_alone(self.cancel),
            None => Ok(()),
        }
    }

    pub fn workspace_dir(&self) -> &Path {
        self.own_dir.as_deref().unwrap_or(self.workspace.dir())
    }

    /// A context for work next to this item on another thread: the same job, journal and cancel
    /// token, a folder of its own, and no say in the state or progress of the job.
    pub fn ahead(&self, dir: PathBuf) -> ItemContext<'a> {
        ItemContext {
            engine: self.engine,
            job_id: self.job_id,
            item_index: self.item_index,
            later: &[],
            workspace: self.workspace,
            own_dir: Some(dir),
            journal: self.journal,
            cancel: self.cancel,
            commit_gate: self.commit_gate,
            helpers: None,
            fetch_turn: None,
        }
    }

    fn journal(&self) -> MutexGuard<'a, JobJournal> {
        self.journal.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn temp_dir(&self) -> &Path {
        self.workspace.temp_dir()
    }

    pub fn cancel_token(&self) -> &CancelToken {
        self.cancel
    }

    pub fn check_cancelled(&self) -> Result<(), AppError> {
        if self.cancel.is_cancelled() {
            Err(AppError {
                code: ErrorCode::JobCancelled,
                retryable: false,
                detail_redacted: "job cancelled".into(),
            })
        } else {
            Ok(())
        }
    }

    pub fn set_stage(&mut self, stage: JobState) -> Result<(), AppError> {
        self.check_cancelled()?;
        if self.own_dir.is_some() {
            return Ok(());
        }
        self.engine.set_job_state(self.job_id, stage, None)?;
        let mut journal = self.journal();
        journal.state = stage;
        self.engine.journals.write(&journal)?;
        Ok(())
    }

    pub fn acquire_slot(&self, kind: SlotKind) -> Result<SlotPermit, AppError> {
        self.engine.slots.acquire(kind, self.cancel)
    }

    /// A slot that is free and that nobody waits for.
    pub fn try_acquire_slot(&self, kind: SlotKind) -> Option<SlotPermit> {
        self.engine.slots.try_acquire(kind)
    }

    pub fn progress_reporter(&self) -> ProgressReporter {
        ProgressReporter {
            engine: self.engine.clone(),
            job_id: self.job_id.to_owned(),
            item_index: self.item_index,
            is_silent: self.own_dir.is_some(),
        }
    }

    pub fn report_progress(
        &self,
        stage: JobState,
        pct: Option<f64>,
        bytes: Option<u64>,
        eta_s: Option<u64>,
    ) {
        self.progress_reporter().report(stage, pct, bytes, eta_s);
    }

    pub fn run_process(
        &mut self,
        program: &Path,
        args: impl IntoIterator<Item = OsString>,
        timeout: Option<Duration>,
        stall: Option<StallMonitor>,
        on_line: impl FnMut(&str) + Send + 'static,
    ) -> Result<Finished, AppError> {
        self.check_cancelled()?;
        let running = Running::start(program, args, self.workspace_dir())?;
        let record = running.record();
        if let Some(rec) = &record {
            let mut journal = self.journal();
            journal.processes.push(rec.clone());
            self.engine.journals.write(&journal)?;
        }
        let result = running.wait_with_monitor(self.cancel, timeout, stall, on_line);
        if let Some(rec) = &record {
            let mut journal = self.journal();
            journal.processes.retain(|existing| existing != rec);
            let _ = self.engine.journals.write(&journal);
        }
        result.map_err(map_job_error)
    }

    pub fn register_partial_target(&mut self, partial: &Path) -> Result<(), AppError> {
        let mut journal = self.journal();
        journal.targets.push(JournalTarget {
            item: self.item_index,
            partial_path: partial.to_string_lossy().into_owned(),
            final_path: None,
        });
        self.engine.journals.write(&journal)
    }

    pub fn commit_output(
        &mut self,
        staged_source: &Path,
        output_dir: &Path,
        final_name: &str,
        protected_inputs: &[PathBuf],
    ) -> Result<CommittedOutput, AppError> {
        self.set_stage(JobState::Finalizing)?;
        let protected_dirs = vec![self.engine.paths.cache_root()];
        let item_index = self.item_index;
        let result = Finalizer::commit_file(
            &FinalizeRequest {
                staged_source,
                output_dir,
                final_name,
                job_id: self.job_id,
                protected_files: protected_inputs,
                protected_dirs: &protected_dirs,
                gate: self.commit_gate,
            },
            |partial| {
                let mut journal = self.journal();
                journal.targets.push(JournalTarget {
                    item: item_index,
                    partial_path: partial.to_string_lossy().into_owned(),
                    final_path: None,
                });
                self.engine.journals.write(&journal)
            },
        );
        match result {
            Ok(committed) => {
                let mut journal = self.journal();
                if let Some(target) = journal
                    .targets
                    .iter_mut()
                    .rev()
                    .find(|t| t.item == item_index && t.final_path.is_none())
                {
                    target.final_path = Some(committed.final_path.to_string_lossy().into_owned());
                    let _ = self.engine.journals.write(&journal);
                }
                Ok(committed)
            }
            Err(failure) => {
                if failure.remaining_partial.is_none() {
                    let mut journal = self.journal();
                    journal
                        .targets
                        .retain(|t| !(t.item == item_index && t.final_path.is_none()));
                    let _ = self.engine.journals.write(&journal);
                }
                Err(failure.error)
            }
        }
    }
}

fn map_job_error(error: AppError) -> AppError {
    if error.code == ErrorCode::RequestCancelled {
        AppError {
            code: ErrorCode::JobCancelled,
            retryable: false,
            detail_redacted: error.detail_redacted,
        }
    } else {
        error
    }
}

fn emit(listeners: &[EventListener], event: JobEvent) {
    for listener in listeners {
        listener(event.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::log::RedactionConfig;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_engine() -> (JobEngine, PathBuf) {
        let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ask2clip_engine_test_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = StoragePaths::under_root(&root);
        let engine = JobEngine::new(paths, LogRing::new(RedactionConfig::default()));
        (engine, root)
    }

    fn simple_request(kind: JobKind, out_dir: &Path) -> JobRequest {
        JobRequest {
            idempotency_key: None,
            parent_job_id: None,
            snapshot: JobSnapshot {
                kind,
                edl_rev: None,
                items: vec![JobSnapshotItem {
                    index: 0,
                    clip_id: None,
                    source_key: Some("youtube:dQw4w9WgXcQ".into()),
                    output_dir: out_dir.to_path_buf(),
                    output_name: "preview.mp4".into(),
                    estimated_bytes: None,
                    payload: "{}".into(),
                }],
            },
            available_space_override: Some(1024 * 1024 * 1024),
        }
    }

    const PLENTY: u64 = 100 * 1024 * 1024 * 1024;

    fn failed_run(engine: &JobEngine, request: &JobRequest, space: u64) -> String {
        let (job_id, _) = engine.register(request).unwrap();
        engine.execute_registered(&job_id, Some(space), |_, _| {
            Err(AppError {
                code: ErrorCode::NetworkUnavailable,
                retryable: true,
                detail_redacted: "offline".into(),
            })
        });
        job_id
    }

    #[test]
    fn failed_export_jobs_retry_with_the_kind_of_their_parent() {
        let (engine, root) = temp_engine();
        let kinds = [
            JobKind::QuickExport,
            JobKind::BoardIndividual,
            JobKind::BoardComposite,
        ];
        for kind in kinds {
            let parent = failed_run(&engine, &simple_request(kind, &root.join("out")), PLENTY);
            let summary = engine.summary(&parent).unwrap();
            assert_eq!(summary.state, JobState::Failed);
            assert_eq!(summary.items[0].state, JobItemState::Failed);
            let retry = engine.build_retry_failed_request(&parent, None).unwrap();
            assert_eq!(retry.snapshot.kind, kind);
            assert_eq!(retry.parent_job_id.as_deref(), Some(parent.as_str()));
            assert_eq!(retry.snapshot.items.len(), 1);
            let again = failed_run(&engine, &retry, PLENTY);
            assert!(engine.build_retry_failed_request(&again, None).is_ok());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_job_that_failed_before_any_item_ran_retries_all_items() {
        let (engine, root) = temp_engine();
        let mut request = simple_request(JobKind::BoardIndividual, &root.join("out"));
        let mut second = request.snapshot.items[0].clone();
        second.index = 1;
        request.snapshot.items.push(second);
        let parent = failed_run(&engine, &request, 0);
        let summary = engine.summary(&parent).unwrap();
        assert_eq!(summary.state, JobState::Failed);
        assert!(
            summary
                .items
                .iter()
                .all(|item| item.state == JobItemState::Pending)
        );
        let retry = engine.build_retry_failed_request(&parent, None).unwrap();
        assert_eq!(retry.snapshot.items.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancelled_completed_and_other_jobs_are_not_retried() {
        let (engine, root) = temp_engine();
        let out = root.join("out");

        let (cancelled, _) = engine
            .register(&simple_request(JobKind::QuickExport, &out))
            .unwrap();
        engine.cancel(&cancelled);
        engine.execute_registered(&cancelled, None, |_, _| unreachable!());

        let (completed, _) = engine
            .register(&simple_request(JobKind::QuickExport, &out))
            .unwrap();
        engine.execute_registered(&completed, Some(PLENTY), |ctx, _| {
            ctx.set_stage(JobState::Processing)?;
            Ok(ItemOutcome {
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });

        assert_eq!(
            engine.summary(&completed).unwrap().state,
            JobState::Completed
        );

        let preview = failed_run(&engine, &simple_request(JobKind::Preview, &out), PLENTY);

        for job_id in [cancelled, completed, preview] {
            assert!(engine.build_retry_failed_request(&job_id, None).is_err());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn non_export_jobs_finalize_and_clear_active_count_from_every_active_stage() {
        let (engine, root) = temp_engine();
        let out_dir = root.join("out");
        fs::create_dir_all(&out_dir).unwrap();

        let cases = [
            (JobKind::Preview, None),
            (JobKind::Preview, Some(JobState::Fetching)),
            (JobKind::Preview, Some(JobState::Processing)),
            (JobKind::Transcripts, Some(JobState::Fetching)),
        ];

        for (kind, stage) in cases {
            let (job_id, is_new) = engine.register(&simple_request(kind, &out_dir)).unwrap();
            assert!(is_new);
            let summary = engine.execute_registered(&job_id, None, |ctx, _| {
                if let Some(target_stage) = stage {
                    ctx.set_stage(target_stage)?;
                }
                Ok(ItemOutcome {
                    output_name: None,
                    actual_in_ms: None,
                    actual_out_ms: None,
                    qc: None,
                })
            });
            assert_eq!(summary.state, JobState::Completed);
            assert!(summary.error.is_none());
            let active = engine
                .list()
                .iter()
                .filter(|job| !is_terminal(job.state))
                .count();
            assert_eq!(active, 0);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn progress_reporter_emits_live_events_from_item_context() {
        let (engine, root) = temp_engine();
        let out_dir = root.join("out");
        fs::create_dir_all(&out_dir).unwrap();
        let received: Arc<Mutex<Vec<JobProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = Arc::clone(&received);
        engine.on_event(move |ev| {
            if let JobEvent::Progress(p) = ev {
                rec_clone.lock().unwrap().push(p);
            }
        });

        let (job_id, _) = engine
            .register(&simple_request(JobKind::QuickExport, &out_dir))
            .unwrap();
        let summary = engine.execute_registered(&job_id, None, |ctx, _| {
            ctx.set_stage(JobState::Fetching)?;
            let reporter = ctx.progress_reporter();
            reporter.report(JobState::Fetching, Some(0.5), Some(1024), Some(2));
            Ok(ItemOutcome {
                output_name: None,
                actual_in_ms: None,
                actual_out_ms: None,
                qc: None,
            })
        });
        assert_eq!(summary.state, JobState::Completed);
        let events = received.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].pct, Some(0.5));
        assert_eq!(events[0].bytes, Some(1024));
        assert_eq!(events[0].eta_s, Some(2));

        let _ = fs::remove_dir_all(&root);
    }
}
