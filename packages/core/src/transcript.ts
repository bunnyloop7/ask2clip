import type { ErrorCode, JobSummary } from './generated/contracts';
import { isJobFinished } from './jobs';

/**
 * Reports the end of the job given to `expect`, once. A short job can end before the command that
 * started it has returned its id, so ends that nobody waits for are kept.
 */
export function watchJobEnd(onEnd: (job: JobSummary) => void) {
  const wanted = new Set<string>();
  const ended = new Map<string, JobSummary>();
  return {
    seen(job: JobSummary): void {
      if (!isJobFinished(job.state)) return;
      if (wanted.delete(job.job_id)) onEnd(job);
      else ended.set(job.job_id, job);
    },
    expect(jobId: string): void {
      const job = ended.get(jobId);
      if (!job) wanted.add(jobId);
      else if (ended.delete(jobId)) onEnd(job);
    },
  };
}

export type TranscriptJobOutcome =
  | { status: 'ready' }
  /** The video has no captions. Trying again would not find any. */
  | { status: 'none' }
  | { status: 'failed'; code: ErrorCode };

export function transcriptJobOutcome(job: JobSummary): TranscriptJobOutcome {
  if (job.state === 'COMPLETED') return { status: 'ready' };
  if (job.state === 'CANCELLED') return { status: 'failed', code: 'JOB_CANCELLED' };
  const error = job.error ?? job.items[0]?.error;
  if (error?.code === 'TRANSCRIPT_UNAVAILABLE' && !error.retryable) return { status: 'none' };
  return { status: 'failed', code: error?.code ?? 'INTERNAL_STATE_ERROR' };
}
