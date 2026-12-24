use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    QuickExport,
    BoardIndividual,
    BoardComposite,
    Preview,
    Transcripts,
    Doctor,
}

/// docs/02 §2.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobState {
    Queued,
    Preparing,
    Fetching,
    Processing,
    Concatenating,
    Finalizing,
    Completed,
    PartiallyCompleted,
    Cancelling,
    RollingBack,
    Cancelled,
    Failed,
    RollbackIncomplete,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct JobSummary {
    pub job_id: String,
    pub parent_job_id: Option<String>,
    pub kind: JobKind,
    pub state: JobState,
    pub created_at: String,
    pub items: Vec<JobItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(optional_fields)]
pub struct JobItem {
    pub index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_key: Option<String>,
    pub state: JobItemState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_in_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_out_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qc: Option<QcReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JobItemState {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
pub struct QcReceipt {
    pub checks: Vec<QcCheck>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(optional_fields)]
pub struct QcCheck {
    pub id: QcCheckId,
    pub result: QcResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measured: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QcResult {
    Pass,
    Warn,
    Fail,
    Skipped,
}

/// docs/02 §6.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum QcCheckId {
    Opens,
    StreamCount,
    Duration,
    CoversRange,
    StartShift,
    AudioLeadGap,
    Decode,
    FrameCount,
    StreamStart,
    AvLength,
    Geometry,
    Fps,
    PixelFormat,
    ColorTags,
    AudioFormat,
    BoundaryRms,
    BlackOrFreeze,
    ClonedFrames,
    DeadTail,
    SilentOutput,
    EofAdjusted,
}
