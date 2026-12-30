import type { ExportBarJob, Locale, MessageCatalog } from '@ask2clip/core';
import { ExportJobLine } from './ExportBar';
import { type JobProgressView, labelJobState } from './JobStatusCard';

export interface BoardExportBarProps {
  locale: Locale;
  t: MessageCatalog;
  job: ExportBarJob | null;
  progress: JobProgressView | null;
  canExport: boolean;
  onExport: () => void;
  onCancel: (jobId: string) => void;
  onReveal: (jobId: string) => void;
  onCopy: (jobId: string) => Promise<boolean>;
  onRetry: (jobId: string) => Promise<void>;
  onDismiss: (jobId: string) => void;
}

/** [Export] of the board and what became of the last one, always in reach. */
export function BoardExportBar({
  locale,
  t,
  job,
  progress,
  canExport,
  onExport,
  onCancel,
  onReveal,
  onCopy,
  onRetry,
  onDismiss,
}: BoardExportBarProps) {
  const files = job?.job.items.flatMap((item) => item.output_name ?? []) ?? [];
  // Separate clips make several files, and no one name stands for them.
  const fileText =
    job && files.length > 1
      ? `${labelJobState(job.job.state, t)} \u00b7 ${t.clipCount.replace('{n}', String(files.length))}`
      : files[0];

  return (
    <section className="board-export-bar" aria-label={t.boardExportHeading}>
      {job && (
        <ExportJobLine
          key={job.job.job_id}
          job={job}
          locale={locale}
          t={t}
          doneText={fileText}
          canCopy={files.length === 1}
          progress={progress}
          onCancel={onCancel}
          onReveal={onReveal}
          onCopy={onCopy}
          onRetry={onRetry}
          onDismiss={() => onDismiss(job.job.job_id)}
        />
      )}
      <button
        type="button"
        className="btn-primary btn-block"
        disabled={!canExport}
        onClick={onExport}
      >
        {t.exportClip}
      </button>
    </section>
  );
}
