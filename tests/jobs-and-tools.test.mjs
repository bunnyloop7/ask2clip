import {
  ALL_ERROR_CODES,
  errorGuidance,
  isFixedInToolDoctor,
  isYtDlpOutdated,
  splitJobs,
  upsertJob,
} from '@ask2clip/core';
import { describe, expect, it } from 'vitest';

const job = (job_id, state) => ({ job_id, state, items: [] });
const ids = (jobs) => jobs.map((entry) => entry.job_id);

describe('job list', () => {
  it('replaces a known job in place and appends a new one', () => {
    const jobs = [job('a', 'FETCHING'), job('b', 'QUEUED')];
    const next = upsertJob(jobs, job('a', 'FAILED'));
    expect(ids(next)).toEqual(['a', 'b']);
    expect(next[0].state).toBe('FAILED');
    expect(jobs[0].state).toBe('FETCHING');
    expect(ids(upsertJob(jobs, job('c', 'QUEUED')))).toEqual(['a', 'b', 'c']);
  });

  it('never folds away a job that still runs', () => {
    const jobs = [
      job('a', 'FETCHING'),
      job('b', 'FAILED'),
      job('c', 'COMPLETED'),
      job('d', 'CANCELLED'),
      job('e', 'QUEUED'),
      job('f', 'COMPLETED'),
    ];
    const { recent, older } = splitJobs(jobs, 2);
    expect(ids(recent)).toEqual(['f', 'e', 'd', 'a']);
    expect(ids(older)).toEqual(['c', 'b']);
  });
});

describe('tool problems', () => {
  it('offers Tool Doctor exactly where the guidance names it', () => {
    const named = ALL_ERROR_CODES.filter((code) =>
      errorGuidance(code, 'en').nextAction.includes('Tool Doctor'),
    );
    expect(ALL_ERROR_CODES.filter(isFixedInToolDoctor)).toEqual(named);
  });

  it('calls yt-dlp old after 90 days', () => {
    const now = Date.UTC(2026, 11, 28);
    expect(isYtDlpOutdated('2026.09.29', now)).toBe(false);
    expect(isYtDlpOutdated('2026.09.28', now)).toBe(true);
    expect(isYtDlpOutdated('2026.09.28.232815', now)).toBe(true);
    expect(isYtDlpOutdated('2026.12.12', now)).toBe(false);
    expect(isYtDlpOutdated('nightly', now)).toBe(false);
    expect(isYtDlpOutdated(null, now)).toBe(false);
  });
});
