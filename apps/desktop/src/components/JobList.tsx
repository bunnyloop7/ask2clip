import {
  finishedJobIds,
  type JobSummary,
  type Locale,
  type MessageCatalog,
  splitJobs,
  wasRetried,
} from '@ask2clip/core';
import { type JobProgressView, JobStatusCard } from './JobStatusCard';

export interface JobListProps {
  /** In the order in which they were started. */
  jobs: readonly JobSummary[];
  progressById: Readonly<Record<string, JobProgressView>>;
  /** What a job is about, as long as it has no output file. */
  labels?: Readonly<Record<string, string>>;
  /** The clip list of a joined video as text, by job id. */
  clipLists?: Readonly<Record<string, string>>;
  locale: Locale;
  t: MessageCatalog;
  onCancel: (jobId: string) => void;
  onReveal: (jobId: string) => void;
  onCopy: (jobId: string) => Promise<boolean>;
  onRetryFailed?: (jobId: string) => Promise<void>;
  onAdjustRange?: (jobId: string) => void;
  /** The jobs whose range can be adjusted again, by id, with the speed they were saved at. */
  ranges?: Readonly<Record<string, { speedPct: number }>>;
  /** The job whose file the app has put on the clipboard on its own. */
  autoCopiedJobId?: string | null;
  /** Takes the finished jobs off the list. */
  onClearFinished?: () => void;
}

export function JobList({
  jobs,
  progressById,
  labels,
  clipLists,
  ranges,
  onRetryFailed,
  onAdjustRange,
  autoCopiedJobId,
  onClearFinished,
  ...actions
}: JobListProps) {
  const { recent, older } = splitJobs(jobs);
  const card = (job: JobSummary) => (
    <JobStatusCard
      key={job.job_id}
      job={job}
      label={labels?.[job.job_id]}
      speedPct={ranges?.[job.job_id]?.speedPct}
      clipList={clipLists?.[job.job_id]}
      progress={progressById[job.job_id] ?? null}
      onRetryFailed={wasRetried(job.job_id, jobs) ? undefined : onRetryFailed}
      onAdjustRange={ranges?.[job.job_id] ? onAdjustRange : undefined}
      isAutoCopied={job.job_id === autoCopiedJobId}
      {...actions}
    />
  );
  return (
    <>
      {onClearFinished && finishedJobIds(jobs).length > 0 && (
        <div className="row job-list-tools">
          <button type="button" className="btn-ghost btn-sm" onClick={onClearFinished}>
            {actions.t.jobsClearFinished}
          </button>
        </div>
      )}
      {recent.map(card)}
      {older.length > 0 && (
        <details className="job-history">
          <summary>
            {actions.t.jobsOlder} ({older.length})
          </summary>
          <div className="job-history-list">{older.map(card)}</div>
        </details>
      )}
    </>
  );
}
