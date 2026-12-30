import {
  type ExportBarJob,
  errorGuidance,
  type Locale,
  type MessageCatalog,
  type Os,
} from '@ask2clip/core';
import type { ReactNode } from 'react';
import {
  JobOutputButtons,
  JobProgressBlock,
  type JobProgressView,
  JobRetryButton,
  labelJobState,
} from './JobStatusCard';

export interface ExportBarProps {
  os: Os;
  locale: Locale;
  t: MessageCatalog;
  range: string;
  /** How large the file will roughly be, if that can be told. */
  size: string | null;
  /** Why [Export] is disabled, in one short line. */
  reason: string | null;
  job: ExportBarJob | null;
  /** What the job is about, as long as it has no output file. */
  jobLabel?: string;
  progress: JobProgressView | null;
  isAutoCopied: boolean;
  isVideo: boolean;
  canExport: boolean;
  canSendToWorkbench: boolean;
  isTooLongForWorkbench: boolean;
  onExport: () => void;
  onSendToWorkbench: () => void;
  onExportFull: () => void;
  onCancel: (jobId: string) => void;
  onReveal: (jobId: string) => void;
  onCopy: (jobId: string) => Promise<boolean>;
  onRetry: (jobId: string) => Promise<void>;
  onDismiss: () => void;
  /** Stays above the bar, whatever its height. */
  notice: ReactNode;
}

export interface ExportJobLineProps
  extends Pick<
    ExportBarProps,
    'locale' | 't' | 'progress' | 'onCancel' | 'onReveal' | 'onCopy' | 'onRetry' | 'onDismiss'
  > {
  job: ExportBarJob;
  /** What a job with output is called. */
  doneText?: string;
  isAutoCopied?: boolean;
  /** [Copy file] is for a single file. */
  canCopy?: boolean;
}

/** One export in one line: its progress, its files or why it failed. */
export function ExportJobLine({
  job,
  locale,
  t,
  doneText = '',
  progress,
  isAutoCopied,
  canCopy,
  onCancel,
  onReveal,
  onCopy,
  onRetry,
  onDismiss,
}: ExportJobLineProps) {
  const { job_id: jobId, error, items, state } = job.job;
  if (job.kind === 'progress') {
    return (
      <div className="export-bar-job">
        <JobProgressBlock job={job.job} progress={progress} t={t} />
        <button type="button" className="btn-sm btn-danger" onClick={() => onCancel(jobId)}>
          {t.jobCancel}
        </button>
      </div>
    );
  }
  const code = (error ?? items.find((item) => item.error)?.error)?.code;
  const text =
    job.kind === 'done'
      ? doneText
      : code
        ? errorGuidance(code, locale).cause
        : labelJobState(state, t);
  return (
    <div className="export-bar-job">
      <span className={`grow ellipsis ${job.kind === 'done' ? '' : 'warn'}`} title={text}>
        {text}
      </span>
      {(job.kind === 'done' || job.kind === 'partial') && (
        <JobOutputButtons
          jobId={jobId}
          t={t}
          onCopy={onCopy}
          onReveal={onReveal}
          isAutoCopied={isAutoCopied}
          canCopy={canCopy}
        />
      )}
      {(job.kind === 'failed' || job.kind === 'partial') && job.canRetry && (
        <JobRetryButton job={job.job} t={t} onRetry={onRetry} />
      )}
      <button
        type="button"
        className="btn-ghost btn-sm"
        aria-label={t.dismissNotice}
        title={t.dismissNotice}
        onClick={onDismiss}
      >
        {'\u00d7'}
      </button>
    </div>
  );
}

/** The chosen range and the ways to save it, always in reach at the bottom of the popup. */
export function ExportBar({
  os,
  locale,
  t,
  range,
  size,
  reason,
  job,
  jobLabel,
  progress,
  isAutoCopied,
  isVideo,
  canExport,
  canSendToWorkbench,
  isTooLongForWorkbench,
  onExport,
  onSendToWorkbench,
  onExportFull,
  onCancel,
  onReveal,
  onCopy,
  onRetry,
  onDismiss,
  notice,
}: ExportBarProps) {
  return (
    <section className="export-bar" aria-label={t.exportBarLabel}>
      {notice}
      {job && (
        <ExportJobLine
          job={job}
          locale={locale}
          t={t}
          doneText={job.job.items[0]?.output_name ?? jobLabel ?? ''}
          progress={progress}
          isAutoCopied={isAutoCopied}
          onCancel={onCancel}
          onReveal={onReveal}
          onCopy={onCopy}
          onRetry={onRetry}
          onDismiss={onDismiss}
        />
      )}
      <div className="export-bar-main">
        <div className="export-bar-range">
          <span className="mono">
            {range}
            {size && (
              <span className="muted" title={t.estimatedSize}>
                {' \u00b7 '}
                {size}
              </span>
            )}
          </span>
          {reason && (
            <span className="warn ellipsis" title={reason}>
              {reason}
            </span>
          )}
        </div>
        <div className="export-bar-actions">
          <button
            type="button"
            className="btn-primary"
            disabled={!canExport}
            title={`${t.exportClip} (${os === 'macos' ? '⌘' : 'Ctrl'}+Enter)`}
            onClick={onExport}
          >
            <span className="ellipsis">{t.exportClip}</span>
          </button>
          <button
            type="button"
            disabled={!canSendToWorkbench}
            title={isTooLongForWorkbench ? t.boardClipTooLong : `${t.sendToWorkbench} (W)`}
            onClick={onSendToWorkbench}
          >
            <span className="ellipsis">{t.sendToWorkbench}</span>
          </button>
          {isVideo && (
            <button type="button" className="btn-ghost" title={t.exportFull} onClick={onExportFull}>
              <span className="ellipsis">{t.exportFull}</span>
            </button>
          )}
        </div>
      </div>
    </section>
  );
}
