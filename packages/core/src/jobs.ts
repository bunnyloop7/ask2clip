import type { JobState, JobSummary } from './generated/contracts';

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
