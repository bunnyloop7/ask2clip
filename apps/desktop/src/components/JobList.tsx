import { type JobSummary, type Locale, type MessageCatalog, splitJobs } from '@ask2clip/core';
import { type JobProgressView, JobStatusCard } from './JobStatusCard';

export interface JobListProps {
  /** In the order in which they were started. */
  jobs: readonly JobSummary[];
  progressById: Readonly<Record<string, JobProgressView>>;
  /** What a job is about, as long as it has no output file. */
  labels?: Readonly<Record<string, string>>;
  locale: Locale;
  t: MessageCatalog;
  onCancel: (jobId: string) => void;
  onReveal: (jobId: string) => void;
  onCopy: (jobId: string) => Promise<boolean>;
  onRetryFailed?: (jobId: string) => void;
}

export function JobList({ jobs, progressById, labels, ...actions }: JobListProps) {
  const { recent, older } = splitJobs(jobs);
  const card = (job: JobSummary) => (
    <JobStatusCard
      key={job.job_id}
      job={job}
      label={labels?.[job.job_id]}
      progress={progressById[job.job_id] ?? null}
      {...actions}
    />
  );
  return (
    <>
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
