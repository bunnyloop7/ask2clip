import type { JobSummary } from './generated/contracts';
import { canRetryJob, hasJobOutput, isJobFinished, wasRetried } from './jobs';
import { formatTime } from './time';

/** Why the chosen range cannot be exported, in the order in which the reasons are named. */
export type ExportBlock = 'invalid_range' | 'too_long_for_size' | 'too_long_for_gif';

export type ExportBarJob =
  | { kind: 'progress'; job: JobSummary }
  | { kind: 'done'; job: JobSummary }
  | { kind: 'failed'; job: JobSummary; canRetry: boolean };

/** The export that the bar reports on once nothing runs, and the video it was started for. */
export interface StartedExport {
  jobId: string;
  sourceKey: string;
}

export interface ExportBarInput {
  rangeValid: boolean;
  isTooLongForTarget: boolean;
  isTooLongForGif: boolean;
  /** In the order in which they were started. */
  jobs: readonly JobSummary[];
  last: StartedExport | null;
  /** The video that is open. */
  sourceKey: string;
}

export function exportBarState({
  rangeValid,
  isTooLongForTarget,
  isTooLongForGif,
  jobs,
  last,
  sourceKey,
}: ExportBarInput): { block: ExportBlock | null; job: ExportBarJob | null } {
  const block: ExportBlock | null = !rangeValid
    ? 'invalid_range'
    : isTooLongForTarget
      ? 'too_long_for_size'
      : isTooLongForGif
        ? 'too_long_for_gif'
        : null;

  const running = [...jobs].reverse().find((job) => !isJobFinished(job.state));
  if (running) return { block, job: { kind: 'progress', job: running } };

  const ended =
    last?.sourceKey === sourceKey ? jobs.find((job) => job.job_id === last.jobId) : undefined;
  if (!ended || ended.state === 'CANCELLED') return { block, job: null };
  if (hasJobOutput(ended)) return { block, job: { kind: 'done', job: ended } };
  const canRetry = canRetryJob(ended) && !wasRetried(ended.job_id, jobs);
  return { block, job: { kind: 'failed', job: ended, canRetry } };
}

/** The range as it stands above the export buttons: start, end and length. */
export function rangeSummary(inMs: number | null, outMs: number | null): string {
  if (inMs === null || outMs === null) return '—';
  return `${formatTime(inMs)} – ${formatTime(outMs)} · ${formatTime(Math.max(0, outMs - inMs))}`;
}
