import {
  canRetryJob,
  errorGuidance,
  formatRemaining,
  formatTime,
  hasJobOutput,
  isJobFinished,
  type JobSummary,
  jobKindLabel,
  type Locale,
  type MessageCatalog,
  type QcCheck,
  type QcCheckId,
  qcMessage,
  speedLabel,
} from '@ask2clip/core';
import { useState } from 'react';

export interface JobProgressView {
  stage: string;
  pct: number | null;
  bytes: number | null;
  eta_s: number | null;
}

export interface JobStatusCardProps {
  job: JobSummary;
  /** Shown until there is a file name. */
  label?: string;
  /** Of the saved file, in percent. The range stays that of the source. */
  speedPct?: number;
  /** The clips of a joined video as text, to be copied once the video is there. */
  clipList?: string;
  locale: Locale;
  progress: JobProgressView | null;
  t: MessageCatalog;
  onCancel: (jobId: string) => void;
  onReveal: (jobId: string) => void;
  /** Resolves to whether the files are on the clipboard. */
  onCopy: (jobId: string) => Promise<boolean>;
  /** Resolves when the command has run. */
  onRetryFailed?: (jobId: string) => Promise<void>;
  onAdjustRange?: (jobId: string) => void;
  /** The app has copied the files on its own. */
  isAutoCopied?: boolean;
}

function formatBytesShort(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

function summarizeQc(checks: readonly QcCheck[]): { warnings: QcCheck[]; failures: QcCheck[] } {
  return {
    warnings: checks.filter((c) => c.result === 'warn'),
    failures: checks.filter((c) => c.result === 'fail'),
  };
}

export function labelJobState(state: string, t: MessageCatalog): string {
  switch (state.toUpperCase()) {
    case 'QUEUED':
    case 'PENDING':
      return t.jobStateQueued;
    case 'PREPARING':
      return t.jobStatePreparing;
    case 'FETCHING':
      return t.jobStateFetching;
    case 'PROCESSING':
    case 'RUNNING':
      return t.jobStateProcessing;
    case 'CONCATENATING':
      return t.jobStateConcatenating;
    case 'FINALIZING':
      return t.jobStateFinalizing;
    case 'COMPLETED':
      return t.jobStateCompleted;
    case 'PARTIALLY_COMPLETED':
      return t.jobPartiallyCompleted;
    case 'FAILED':
      return t.jobStateFailed;
    case 'CANCELLED':
      return t.jobStateCancelled;
    case 'ROLLBACK_INCOMPLETE':
      return t.jobStateRollbackIncomplete;
    default:
      return state;
  }
}

function badgeToneForState(state: string): string {
  switch (state.toUpperCase()) {
    case 'COMPLETED':
      return 'badge-success';
    case 'PARTIALLY_COMPLETED':
    case 'ROLLBACK_INCOMPLETE':
      return 'badge-warn';
    case 'FAILED':
      return 'badge-danger';
    case 'CANCELLED':
      return '';
    default:
      return 'badge-accent';
  }
}

function labelQcCheck(id: QcCheckId, t: MessageCatalog): string {
  switch (id) {
    case 'start_shift':
      return t.qcCheckStartShift;
    case 'audio_lead_gap':
      return t.qcCheckAudioLeadGap;
    case 'eof_adjusted':
      return t.qcCheckEofAdjusted;
    case 'boundary_rms':
      return t.qcCheckBoundarySpeech;
    case 'black_or_freeze':
      return t.qcCheckBlackFrames;
    case 'silent_output':
      return t.qcCheckSilentOutput;
    case 'dead_tail':
      return t.qcCheckDeadTail;
    case 'cloned_frames':
      return t.qcCheckClonedFrames;
    case 'av_length':
      return t.qcCheckAvLength;
    case 'color_tags':
      return t.qcCheckColorTags;
    case 'frame_count':
      return t.qcCheckFrameCount;
    case 'decode':
      return t.qcCheckDecode;
    default:
      return id;
  }
}

export function JobProgressBlock({
  job,
  progress,
  t,
}: Pick<JobStatusCardProps, 'job' | 'progress' | 't'>) {
  const pct = progress?.pct ?? null;
  return (
    <div className="progress-block">
      <div className="progress-bar-track">
        <div
          className={`progress-bar-fill ${pct === null ? 'progress-indeterminate' : ''}`}
          style={pct !== null ? { width: `${Math.round(pct * 100)}%` } : undefined}
        />
      </div>
      <div className="row wrap muted mono">
        <span>{labelJobState(progress?.stage ?? job.state, t)}</span>
        {pct !== null && <span>{Math.round(pct * 100)}%</span>}
        {progress?.bytes != null && <span>{formatBytesShort(progress.bytes)}</span>}
        {/* An estimate of a stage that is over says nothing about this one. */}
        {progress?.eta_s != null && progress.stage === job.state && (
          <span>{formatRemaining(progress.eta_s, t)}</span>
        )}
      </div>
    </div>
  );
}

/** Copy the files and show them, for a job that has made some. */
export function JobOutputButtons({
  jobId,
  t,
  onCopy,
  onReveal,
  isAutoCopied,
  canCopy = true,
}: Pick<JobStatusCardProps, 't' | 'onCopy' | 'onReveal' | 'isAutoCopied'> & {
  jobId: string;
  canCopy?: boolean;
}) {
  const [copiedJobId, setCopiedJobId] = useState<string | null>(null);
  return (
    <>
      {canCopy && (
        <button
          type="button"
          className="btn-sm btn-primary"
          onClick={() =>
            void onCopy(jobId).then((isCopied) => setCopiedJobId(isCopied ? jobId : null))
          }
        >
          {isAutoCopied || copiedJobId === jobId ? t.outputCopied : t.copyOutput}
        </button>
      )}
      <button type="button" className="btn-sm" onClick={() => onReveal(jobId)}>
        {t.revealOutput}
      </button>
    </>
  );
}

export function JobRetryButton({
  job,
  t,
  onRetry,
}: Pick<JobStatusCardProps, 'job' | 't'> & { onRetry: (jobId: string) => Promise<void> }) {
  const [isRetrying, setIsRetrying] = useState(false);
  const failedCount = job.items.filter((item) => item.state === 'failed').length;
  return (
    <button
      type="button"
      className="btn-sm"
      disabled={isRetrying}
      onClick={() => {
        setIsRetrying(true);
        void onRetry(job.job_id).finally(() => setIsRetrying(false));
      }}
    >
      {job.state === 'FAILED' ? t.jobRetry : `${t.jobRetryFailed} (${failedCount})`}
    </button>
  );
}

export function JobStatusCard({
  job,
  label,
  speedPct = 100,
  clipList,
  locale,
  progress,
  t,
  onCancel,
  onReveal,
  onCopy,
  onRetryFailed,
  onAdjustRange,
  isAutoCopied,
}: JobStatusCardProps) {
  const [isListCopied, setIsListCopied] = useState(false);
  const isTerminal = isJobFinished(job.state);
  const completedCount = job.items.filter((item) => item.state === 'completed').length;
  const hasOutput = hasJobOutput(job);

  return (
    <section className="job-card">
      <div className="header-row wrap">
        <div className="row">
          <span className="badge">{jobKindLabel(job.kind, t)}</span>
          <span className={`badge ${badgeToneForState(job.state)}`}>
            {labelJobState(job.state, t)}
          </span>
          {job.items.length > 1 && (
            <span className="muted mono">
              {completedCount}/{job.items.length}
            </span>
          )}
        </div>
        <div className="row wrap">
          {!isTerminal && (
            <button
              type="button"
              className="btn-sm btn-danger"
              onClick={() => onCancel(job.job_id)}
            >
              {t.jobCancel}
            </button>
          )}
          {hasOutput && (
            <JobOutputButtons
              jobId={job.job_id}
              t={t}
              onCopy={onCopy}
              onReveal={onReveal}
              isAutoCopied={isAutoCopied}
            />
          )}
          {hasOutput && job.kind === 'board_composite' && clipList && (
            <button
              type="button"
              className="btn-sm"
              onClick={() =>
                void navigator.clipboard.writeText(clipList).then(
                  () => setIsListCopied(true),
                  () => setIsListCopied(false),
                )
              }
            >
              {isListCopied ? t.clipListCopied : t.copyClipList}
            </button>
          )}
          {canRetryJob(job) && onRetryFailed && (
            <JobRetryButton job={job} t={t} onRetry={onRetryFailed} />
          )}
          {isTerminal && onAdjustRange && (
            <button type="button" className="btn-sm" onClick={() => onAdjustRange(job.job_id)}>
              {t.jobAdjustRange}
            </button>
          )}
        </div>
      </div>

      {!isTerminal && <JobProgressBlock job={job} progress={progress} t={t} />}

      {job.error && <p className="warn">{errorGuidance(job.error.code, locale).cause}</p>}

      {job.items.map((item) => {
        const qcSummary = item.qc ? summarizeQc(item.qc.checks) : null;
        return (
          <div key={`${job.job_id}-${item.index}`} className="job-item-row">
            <div className="header-row wrap">
              <span className="ellipsis">
                {item.output_name ?? label ?? item.clip_id ?? `#${item.index + 1}`}
              </span>
              {job.items.length > 1 && (
                <span className={`badge ${badgeToneForState(item.state)}`}>
                  {labelJobState(item.state, t)}
                </span>
              )}
            </div>
            {item.actual_in_ms != null && item.actual_out_ms != null && (
              <p className="muted mono">
                {t.actualCutRange}: {formatTime(item.actual_in_ms)} –{' '}
                {formatTime(item.actual_out_ms)}
                {speedPct !== 100 && ` · ${speedLabel(speedPct)}`}
              </p>
            )}
            {/* A picture has a time and no range. */}
            {item.actual_in_ms != null && item.actual_out_ms == null && (
              <p className="muted mono">{formatTime(item.actual_in_ms)}</p>
            )}
            {qcSummary && (
              <div className="qc-block">
                {qcSummary.warnings.length === 0 && qcSummary.failures.length === 0 ? (
                  <span className="muted">
                    {t.qcReceiptTitle}: {t.qcPassSummary}
                  </span>
                ) : (
                  <ul className="qc-list">
                    {[...qcSummary.failures, ...qcSummary.warnings].map((check) => (
                      <li
                        key={`${item.index}-${check.id}`}
                        className={check.result === 'fail' ? 'qc-fail' : 'warn'}
                        // The developer text, for a bug report.
                        title={[labelQcCheck(check.id, t), check.reason].filter(Boolean).join(': ')}
                      >
                        {qcMessage(check, locale)}
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}
          </div>
        );
      })}
    </section>
  );
}
