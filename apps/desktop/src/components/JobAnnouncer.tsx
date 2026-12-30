import { type JobSummary, jobAnnouncement, type Locale, type MessageCatalog } from '@ask2clip/core';
import { useEffect, useRef, useState } from 'react';

interface JobAnnouncerProps {
  jobs: readonly JobSummary[];
  labels?: Readonly<Record<string, string>>;
  locale: Locale;
  t: MessageCatalog;
}

/**
 * Tells a screen reader once how a job has ended. It stays mounted, unlike the job cards, and says
 * nothing about jobs that had ended before it saw them.
 */
export function JobAnnouncer({ jobs, labels, locale, t }: JobAnnouncerProps) {
  const runningRef = useRef(new Set<string>());
  const [ended, setEnded] = useState<{ id: string; text: string }[]>([]);

  useEffect(() => {
    const next: { id: string; text: string }[] = [];
    for (const job of jobs) {
      const text = jobAnnouncement(job, labels?.[job.job_id], locale, t);
      if (text === null) runningRef.current.add(job.job_id);
      else if (runningRef.current.delete(job.job_id)) next.push({ id: job.job_id, text });
    }
    if (next.length > 0) setEnded(next);
  }, [jobs, labels, locale, t]);

  return (
    <div className="sr-only" aria-live="polite">
      {ended.map((job) => (
        <p key={job.id}>{job.text}</p>
      ))}
    </div>
  );
}
