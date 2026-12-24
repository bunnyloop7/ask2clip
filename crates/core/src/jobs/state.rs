use crate::dto::{AppError, ErrorCode, JobItem, JobItemState, JobKind, JobState};

pub fn is_terminal(state: JobState) -> bool {
    matches!(
        state,
        JobState::Completed
            | JobState::PartiallyCompleted
            | JobState::Cancelled
            | JobState::Failed
            | JobState::RollbackIncomplete
    )
}

pub fn is_batch_abort_error(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::DiskSpaceLow | ErrorCode::OutputWriteFailed | ErrorCode::ToolNotFound
    )
}

pub fn validate_transition(kind: JobKind, from: JobState, to: JobState) -> Result<(), AppError> {
    if from == to {
        return Ok(());
    }
    let allowed = match (from, to) {
        (JobState::Queued, JobState::Preparing | JobState::Cancelling | JobState::RollingBack) => {
            true
        }
        (
            JobState::Preparing,
            JobState::Fetching
            | JobState::Processing
            | JobState::Finalizing
            | JobState::Cancelling
            | JobState::RollingBack,
        ) => true,
        (
            JobState::Fetching,
            JobState::Processing
            | JobState::Concatenating
            | JobState::Finalizing
            | JobState::Cancelling
            | JobState::RollingBack,
        ) => true,
        (
            JobState::Processing,
            JobState::Finalizing | JobState::Cancelling | JobState::RollingBack,
        ) => true,
        (JobState::Processing, JobState::Concatenating) => kind == JobKind::BoardComposite,
        (JobState::Processing, JobState::Fetching) => kind == JobKind::BoardIndividual,
        (
            JobState::Concatenating,
            JobState::Finalizing | JobState::Cancelling | JobState::RollingBack,
        ) => kind == JobKind::BoardComposite,
        (
            JobState::Finalizing,
            JobState::Completed
            | JobState::PartiallyCompleted
            | JobState::Cancelling
            | JobState::RollingBack,
        ) => true,
        (JobState::Finalizing, JobState::Fetching | JobState::Processing) => {
            kind == JobKind::BoardIndividual
        }
        (JobState::Cancelling, JobState::RollingBack) => true,
        (
            JobState::RollingBack,
            JobState::Cancelled
            | JobState::Failed
            | JobState::PartiallyCompleted
            | JobState::RollbackIncomplete,
        ) => true,
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(AppError {
            code: ErrorCode::InternalStateError,
            retryable: false,
            detail_redacted: format!("invalid job state transition: {from:?} -> {to:?}"),
        })
    }
}

pub fn terminal_batch_state(items: &[JobItem], cancelled: bool) -> JobState {
    if cancelled {
        return JobState::Cancelled;
    }
    let completed = items
        .iter()
        .filter(|item| item.state == JobItemState::Completed)
        .count();
    let failed = items
        .iter()
        .filter(|item| item.state == JobItemState::Failed)
        .count();
    if completed == items.len() && !items.is_empty() {
        JobState::Completed
    } else if completed > 0 && failed > 0 {
        JobState::PartiallyCompleted
    } else {
        JobState::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_state_transitions_and_batch_terminal_rules() {
        assert!(
            validate_transition(JobKind::QuickExport, JobState::Queued, JobState::Preparing)
                .is_ok()
        );
        assert!(
            validate_transition(
                JobKind::QuickExport,
                JobState::Processing,
                JobState::Concatenating
            )
            .is_err()
        );
        assert!(
            validate_transition(
                JobKind::BoardComposite,
                JobState::Processing,
                JobState::Concatenating
            )
            .is_ok()
        );
        assert!(
            validate_transition(
                JobKind::BoardIndividual,
                JobState::Finalizing,
                JobState::Fetching
            )
            .is_ok()
        );
        assert!(
            validate_transition(JobKind::QuickExport, JobState::Completed, JobState::Failed)
                .is_err()
        );

        let item = |index, state| JobItem {
            index,
            clip_id: None,
            source_key: None,
            state,
            output_name: None,
            actual_in_ms: None,
            actual_out_ms: None,
            qc: None,
            error: None,
        };
        assert_eq!(
            terminal_batch_state(
                &[
                    item(0, JobItemState::Completed),
                    item(1, JobItemState::Failed),
                ],
                false
            ),
            JobState::PartiallyCompleted
        );
        assert_eq!(
            terminal_batch_state(
                &[
                    item(0, JobItemState::Completed),
                    item(1, JobItemState::Cancelled),
                ],
                true
            ),
            JobState::Cancelled
        );
    }
}
