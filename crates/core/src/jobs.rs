pub mod cleaner;
pub mod engine;
pub mod fetch_gate;
pub mod filename;
pub mod finalize;
pub mod idempotency;
pub mod slots;
pub mod state;
pub mod workspace;

pub use cleaner::{CleanupReport, StartupCleaner};
pub use engine::{
    Helper, ItemContext, ItemOutcome, JobEngine, JobEvent, JobProgress, JobRequest, JobSnapshot,
    JobSnapshotItem, ProgressReporter,
};
pub use fetch_gate::{FetchGate, FetchTurn};
pub use filename::{
    PARTIAL_SUFFIX, board_clip_output_name, clip_output_name, composite_output_name,
    numbered_candidate, partial_path, still_output_name,
};
pub use finalize::{CommitGate, CommittedOutput, FinalizeError, FinalizeRequest, Finalizer};
pub use idempotency::{IdempotencyOutcome, IdempotencyStore};
pub use slots::{SlotKind, SlotPermit, SlotPool};
pub use state::{is_batch_abort_error, is_terminal, terminal_batch_state, validate_transition};
pub use workspace::{
    DEFAULT_MIN_FREE_BYTES, JobWorkspace, SessionWorkspace, check_disk_space, required_free_bytes,
};
