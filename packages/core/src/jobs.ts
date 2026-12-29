import type { JobKind, JobState, JobSummary } from './generated/contracts';
import type { MessageCatalog } from './i18n';

const TERMINAL_STATES: ReadonlySet<JobState> = new Set<JobState>([
  'COMPLETED',
  'PARTIALLY_COMPLETED',
  'FAILED',
  'CANCELLED',
  'ROLLBACK_INCOMPLETE',
]);

export const RECENT_JOBS = 3;

export function isJobFinished(state: JobState): boolean {
  return TERMINAL_STATES.has(state);
}

const EXPORT_KINDS: ReadonlySet<JobKind> = new Set<JobKind>([
  'quick_export',
  'board_individual',
  'board_composite',
]);

/** Cancelled items are not repeated. Pending ones are those of a job that failed before them. */
export function canRetryJob(job: JobSummary): boolean {
  return (
    EXPORT_KINDS.has(job.kind) &&
    (job.state === 'FAILED' || job.state === 'PARTIALLY_COMPLETED') &&
    job.items.some((item) => item.state === 'failed' || item.state === 'pending')
  );
}

/** `record` with `key` as its newest entry. Keys must not look like array indexes. */
export function keepNewest<T>(
  record: Readonly<Record<string, T>>,
  key: string,
  value: T,
  limit: number,
): Record<string, T> {
  const others = Object.entries(record).filter(([name]) => name !== key);
  return Object.fromEntries([...others, [key, value] as const].slice(-limit));
}

/** Replaces the job in place, so that the order stays that of the starts. */
export function upsertJob(jobs: readonly JobSummary[], next: JobSummary): JobSummary[] {
  const known = jobs.some((job) => job.job_id === next.job_id);
  return known ? jobs.map((job) => (job.job_id === next.job_id ? next : job)) : [...jobs, next];
}

/** Newest first. `recent` holds everything that still runs and the last finished jobs. */
export function splitJobs(
  jobs: readonly JobSummary[],
  limit = RECENT_JOBS,
): { recent: JobSummary[]; older: JobSummary[] } {
  const recent: JobSummary[] = [];
  const older: JobSummary[] = [];
  let finished = 0;
  for (const job of [...jobs].reverse()) {
    if (isJobFinished(job.state)) finished += 1;
    (!isJobFinished(job.state) || finished <= limit ? recent : older).push(job);
  }
  return { recent, older };
}

/** Coarse on purpose: the estimate behind it is no better. */
export function formatRemaining(seconds: number, t: MessageCatalog): string {
  if (seconds < 5) return t.remainingFewSeconds;
  const rounded = Math.round(seconds / 5) * 5;
  if (rounded < 60) return t.remainingSeconds.replace('{n}', String(rounded));
  return t.remainingMinutes.replace('{n}', String(Math.max(1, Math.round(seconds / 60))));
}
