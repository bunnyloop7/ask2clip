import { errorGuidance } from './errors';
import type { JobKind, JobState, JobSummary, Locale } from './generated/contracts';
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

export function finishedJobIds(jobs: readonly JobSummary[]): string[] {
  return jobs.filter((job) => isJobFinished(job.state)).map((job) => job.job_id);
}

/** Without the finished jobs that were cleared from the list. One that runs is always shown. */
export function visibleJobs(
  jobs: readonly JobSummary[],
  dismissedIds: ReadonlySet<string>,
): JobSummary[] {
  return jobs.filter((job) => !(dismissedIds.has(job.job_id) && isJobFinished(job.state)));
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

/** Another job repeats this one, unless that one was cancelled. */
export function wasRetried(jobId: string, jobs: readonly JobSummary[]): boolean {
  return jobs.some((child) => child.parent_job_id === jobId && child.state !== 'CANCELLED');
}

export function hasJobOutput(job: JobSummary): boolean {
  return (
    job.state === 'COMPLETED' ||
    (job.state === 'PARTIALLY_COMPLETED' && job.items.some((item) => item.state === 'completed'))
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

export function jobKindLabel(kind: JobKind, t: MessageCatalog): string {
  switch (kind) {
    case 'quick_export':
      return t.jobKindQuickExport;
    case 'board_individual':
      return t.jobKindBoardIndividual;
    case 'board_composite':
      return t.jobKindBoardComposite;
    default:
      return kind;
  }
}

/** What a screen reader says about a job that has ended, and nothing while it runs. */
export function jobAnnouncement(
  job: JobSummary,
  label: string | undefined,
  locale: Locale,
  t: MessageCatalog,
): string | null {
  if (!isJobFinished(job.state)) return null;
  const file = job.items.length === 1 ? job.items[0]?.output_name : null;
  const error = job.error ?? job.items.find((item) => item.error)?.error;
  const outcome: Partial<Record<JobState, string>> = {
    COMPLETED: t.jobAnnounceDone,
    PARTIALLY_COMPLETED: t.jobPartiallyCompleted,
    CANCELLED: t.jobStateCancelled,
    ROLLBACK_INCOMPLETE: t.jobStateRollbackIncomplete,
    FAILED: error ? errorGuidance(error.code, locale).cause : t.jobStateFailed,
  };
  return `${file ?? label ?? jobKindLabel(job.kind, t)}: ${outcome[job.state]}`;
}

/** Coarse on purpose: the estimate behind it is no better. */
export function formatRemaining(seconds: number, t: MessageCatalog): string {
  if (seconds < 5) return t.remainingFewSeconds;
  const rounded = Math.round(seconds / 5) * 5;
  if (rounded < 60) return t.remainingSeconds.replace('{n}', String(rounded));
  return t.remainingMinutes.replace('{n}', String(Math.max(1, Math.round(seconds / 60))));
}
