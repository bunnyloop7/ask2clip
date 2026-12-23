use serde::Serialize;
use ts_rs::TS;

/// Every command fails with this. `detail_redacted` never holds home or cookie paths, keys or URL
/// tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, thiserror::Error)]
#[error("{code:?}: {detail_redacted}")]
pub struct AppError {
    pub code: ErrorCode,
    pub retryable: bool,
    pub detail_redacted: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, TS)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    ToolNotFound,
    ToolUnsupportedVersion,
    ToolRejectedShim,
    JsRuntimeMissing,
    DoctorPlanExpired,
    DoctorBusy,
    DoctorCommandFailed,
    UrlUnsupported,
    UrlNotDetected,
    SourceNotProbed,
    SourceUnavailable,
    SourceFormatUnavailable,
    SourceRateLimited,
    SourceBotCheck,
    SourceLoginRequired,
    SourceLiveUnsupported,
    SourceDrmProtected,
    SourceGeoBlocked,
    ExtractorFailed,
    NetworkUnavailable,
    RequestTimedOut,
    RequestCancelled,
    ToolOutputInvalid,
    TranscriptUnavailable,
    RangeInvalid,
    DiskSpaceLow,
    EncoderUnavailable,
    HdrConversionUnavailable,
    PreviewCodecUnsupported,
    JobCancelled,
    JobStalled,
    InputChangedDuringJob,
    IdempotencyKeyConflict,
    ProcessKillFailed,
    RollbackIncomplete,
    OutputVerifyFailed,
    OutputWriteFailed,
    EdlInvalid,
    EdlCorrupted,
    EdlVersionUnsupported,
    EdlRevisionConflict,
    AiGateLocked,
    AiConsentRequired,
    AiDlpBlocked,
    AiPreviewExpired,
    AiSchemaRejected,
    AiTruncated,
    AiProposalStale,
    AiContextTooSmall,
    AiProviderError,
    KeychainUnavailable,
    CookieFileInvalid,
    SettingsUnreadable,
    OnboardingRequired,
    ShortcutRegistrationFailed,
    WindowNotAllowed,
    InternalStateError,
}
