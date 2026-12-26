import { formatTime, type JobSummary, type MessageCatalog, type QcCheck } from '@ask2clip/core';
import { useState } from 'react';

export interface JobProgressView {
  stage: string;
  pct: number | null;
  bytes: number | null;
  eta_s: number | null;
}

export interface JobStatusCardProps {
  job: JobSummary;
  progress: JobProgressView | null;
  t: MessageCatalog;
  onCancel: (jobId: string) => void;
  onReveal: (jobId: string) => void;
  /** Resolves to whether the files are on the clipboard. */
  onCopy: (jobId: string) => Promise<boolean>;
  onRetryFailed?: (jobId: string) => void;
}

const TERMINAL_STATES = new Set([
  'COMPLETED',
  'PARTIALLY_COMPLETED',
  'FAILED',
  'CANCELLED',
  'ROLLBACK_INCOMPLETE',
]);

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

export function JobStatusCard({
  job,
  progress,
  t,
  onCancel,
  onReveal,
  onCopy,
  onRetryFailed,
}: JobStatusCardProps) {
  const [copiedJobId, setCopiedJobId] = useState<string | null>(null);
  const isTerminal = TERMINAL_STATES.has(job.state);
  const pct = progress?.pct ?? null;
  const completedCount = job.items.filter((item) => item.state === 'completed').length;
  const failedCount = job.items.filter((item) => item.state === 'failed').length;
  const hasOutput =
    job.state === 'COMPLETED' || (job.state === 'PARTIALLY_COMPLETED' && completedCount > 0);

  return (
    <section className="job-card">
      <div className="header-row wrap">
        <div className="row">
          <span className="badge">{job.kind}</span>
          <strong className="mono">
            {job.state === 'PARTIALLY_COMPLETED' ? t.jobPartiallyCompleted : job.state}
          </strong>
          {job.items.length > 1 && (
            <span className="muted mono">
              {completedCount}/{job.items.length}
            </span>
          )}
        </div>
        <div className="row wrap">
          {!isTerminal && (
            <button type="button" onClick={() => onCancel(job.job_id)}>
              {t.jobCancel}
            </button>
          )}
          {hasOutput && (
            <button type="button" onClick={() => onReveal(job.job_id)}>
              {t.revealOutput}
            </button>
          )}
          {hasOutput && (
            <button
              type="button"
              onClick={() =>
                void onCopy(job.job_id).then((isCopied) =>
                  setCopiedJobId(isCopied ? job.job_id : null),
                )
              }
            >
              {copiedJobId === job.job_id ? t.outputCopied : t.copyOutput}
            </button>
          )}
          {job.state === 'PARTIALLY_COMPLETED' && failedCount > 0 && onRetryFailed && (
            <button type="button" onClick={() => onRetryFailed(job.job_id)}>
              {t.jobRetryFailed} ({failedCount})
            </button>
          )}
        </div>
      </div>

      {!isTerminal && (
        <div className="progress-block">
          <div className="progress-bar-track">
            <div
              className={`progress-bar-fill ${pct === null ? 'progress-indeterminate' : ''}`}
              style={pct !== null ? { width: `${Math.round(pct * 100)}%` } : undefined}
            />
          </div>
          <div className="row wrap muted mono">
            <span>{progress?.stage ?? job.state}</span>
            {pct !== null && <span>{Math.round(pct * 100)}%</span>}
            {progress?.bytes != null && <span>{formatBytesShort(progress.bytes)}</span>}
            {progress?.eta_s != null && <span>ETA {progress.eta_s}s</span>}
          </div>
        </div>
      )}

      {job.items.map((item) => {
        const qcSummary = item.qc ? summarizeQc(item.qc.checks) : null;
        return (
          <div key={`${job.job_id}-${item.index}`} className="job-item-row">
            <div className="header-row wrap">
              <span className="ellipsis">
                {item.output_name ?? item.clip_id ?? `#${item.index + 1}`}
              </span>
              <span className="badge mono">{item.state}</span>
            </div>
            {item.actual_in_ms != null && item.actual_out_ms != null && (
              <p className="muted mono">
                {t.actualCutRange}: {formatTime(item.actual_in_ms)} –{' '}
                {formatTime(item.actual_out_ms)}
              </p>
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
                      >
                        <strong className="mono">{check.id}</strong>
                        {check.reason ? ` — ${check.reason}` : ''}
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
