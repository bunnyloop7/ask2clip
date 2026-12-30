import {
  ALL_ERROR_CODES,
  canRetryJob,
  errorGuidance,
  finishedJobIds,
  formatRemaining,
  isFixedInToolDoctor,
  isYtDlpOutdated,
  keepNewest,
  messagesFor,
  splitJobs,
  upsertJob,
  visibleJobs,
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

describe('retry', () => {
  const failed = (kind, state, ...items) => ({
    kind,
    state,
    items: items.map((item) => ({ state: item })),
  });

  it('offers it for exports with items that did not complete because of a failure', () => {
    for (const kind of ['quick_export', 'board_individual', 'board_composite']) {
      expect(canRetryJob(failed(kind, 'FAILED', 'failed'))).toBe(true);
      // Failed before anything ran.
      expect(canRetryJob(failed(kind, 'FAILED', 'pending', 'pending'))).toBe(true);
    }
    expect(
      canRetryJob(failed('board_individual', 'PARTIALLY_COMPLETED', 'completed', 'failed')),
    ).toBe(true);
  });

  it('does not offer it for anything else', () => {
    expect(canRetryJob(failed('quick_export', 'CANCELLED', 'cancelled'))).toBe(false);
    expect(canRetryJob(failed('quick_export', 'COMPLETED', 'completed'))).toBe(false);
    expect(canRetryJob(failed('quick_export', 'ROLLBACK_INCOMPLETE', 'failed'))).toBe(false);
    expect(canRetryJob(failed('quick_export', 'FETCHING', 'pending'))).toBe(false);
    expect(canRetryJob(failed('preview', 'FAILED', 'failed'))).toBe(false);
    expect(canRetryJob(failed('board_composite', 'FAILED', 'completed'))).toBe(false);
  });

  it('keeps only the newest remembered entries', () => {
    const two = keepNewest(keepNewest({}, 'a', 1, 2), 'b', 2, 2);
    expect(keepNewest(two, 'c', 3, 2)).toEqual({ b: 2, c: 3 });
    expect(Object.keys(keepNewest(two, 'a', 4, 2))).toEqual(['b', 'a']);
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

describe('formatRemaining', () => {
  it('rounds to 5 s under a minute and to minutes above', () => {
    const t = messagesFor('en');
    const text = (seconds) => formatRemaining(seconds, t);
    expect(text(0)).toBe('less than 5 s left');
    expect(text(4)).toBe('less than 5 s left');
    expect(text(5)).toBe('about 5 s left');
    expect(text(13)).toBe('about 15 s left');
    expect(text(57)).toBe('about 55 s left');
    expect(text(58)).toBe('about 1 min left');
    expect(text(89)).toBe('about 1 min left');
    expect(text(90)).toBe('about 2 min left');
    expect(text(3600)).toBe('about 60 min left');
  });
});

describe('clearing finished jobs', () => {
  const finished = [
    'COMPLETED',
    'PARTIALLY_COMPLETED',
    'FAILED',
    'CANCELLED',
    'ROLLBACK_INCOMPLETE',
  ];
  const running = ['QUEUED', 'FETCHING', 'PROCESSING'];
  const jobs = [...finished, ...running].map((state) => job(state.toLowerCase(), state));

  it('names every finished job and no other', () => {
    expect(finishedJobIds(jobs)).toEqual(finished.map((state) => state.toLowerCase()));
    expect(finishedJobIds([])).toEqual([]);
  });

  it('hides dismissed finished jobs, never one that still runs', () => {
    expect(ids(visibleJobs(jobs, new Set(ids(jobs))))).toEqual(
      running.map((state) => state.toLowerCase()),
    );
  });

  it('keeps finished jobs that were not dismissed', () => {
    expect(visibleJobs(jobs, new Set())).toEqual(jobs);
    expect(ids(visibleJobs(jobs, new Set(['failed'])))).toEqual(
      ids(jobs).filter((id) => id !== 'failed'),
    );
  });
});
