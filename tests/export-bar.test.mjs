import { describe, expect, test } from 'vitest';
import { exportBarState, rangeSummary } from '../packages/core/src';

const job = (id, state, over = {}) => ({
  job_id: id,
  kind: 'quick_export',
  state,
  parent_job_id: null,
  error: null,
  items: [
    {
      index: 0,
      state: state === 'COMPLETED' ? 'completed' : state === 'FAILED' ? 'failed' : 'pending',
    },
  ],
  ...over,
});

const bar = (over) =>
  exportBarState({
    rangeValid: true,
    isTooLongForTarget: false,
    isTooLongForGif: false,
    jobs: [],
    last: null,
    sourceKey: 'youtube:a',
    ...over,
  });

const lastIs = (jobId) => ({ jobId, sourceKey: 'youtube:a' });

describe('export bar', () => {
  test('writes the chosen range with its length', () => {
    expect(rangeSummary(41_000, 46_000)).toBe('0:41.000 – 0:46.000 · 0:05.000');
    expect(rangeSummary(46_000, 41_000)).toBe('0:46.000 – 0:41.000 · 0:00.000');
    expect(rangeSummary(null, 46_000)).toBe('—');
  });

  test('names the most important reason why the range cannot be exported', () => {
    expect(bar({}).block).toBeNull();
    expect(bar({ isTooLongForGif: true }).block).toBe('too_long_for_gif');
    expect(bar({ isTooLongForTarget: true }).block).toBe('too_long_for_size');
    expect(bar({ rangeValid: false, isTooLongForTarget: true, isTooLongForGif: true }).block).toBe(
      'invalid_range',
    );
  });

  test('shows the newest running export, also over a finished newer one', () => {
    const jobs = [job('a', 'FETCHING'), job('b', 'PROCESSING')];
    expect(bar({ jobs }).job).toMatchObject({ kind: 'progress', job: { job_id: 'b' } });

    const mixed = [job('a', 'FETCHING'), job('b', 'COMPLETED')];
    expect(bar({ jobs: mixed, last: lastIs('b') }).job).toMatchObject({
      kind: 'progress',
      job: { job_id: 'a' },
    });
  });

  test('shows the result of the export that was started last', () => {
    const jobs = [job('a', 'COMPLETED'), job('b', 'COMPLETED')];
    expect(bar({ jobs, last: lastIs('b') }).job).toMatchObject({
      kind: 'done',
      job: { job_id: 'b' },
    });
  });

  test('has no result without an export of this video', () => {
    const jobs = [job('a', 'COMPLETED')];
    expect(bar({ jobs }).job).toBeNull();
    expect(bar({ jobs, last: lastIs('a'), sourceKey: 'youtube:b' }).job).toBeNull();
    expect(bar({ jobs, last: lastIs('gone') }).job).toBeNull();
  });

  test('says nothing about a cancelled export', () => {
    expect(bar({ jobs: [job('a', 'CANCELLED')], last: lastIs('a') }).job).toBeNull();
  });

  test('offers to try a failed export again, once', () => {
    const failed = job('a', 'FAILED');
    expect(bar({ jobs: [failed], last: lastIs('a') }).job).toMatchObject({
      kind: 'failed',
      canRetry: true,
    });
    const retried = job('b', 'CANCELLED', { parent_job_id: 'a' });
    expect(bar({ jobs: [failed, retried], last: lastIs('a') }).job).toMatchObject({
      canRetry: true,
    });
    const again = job('b', 'COMPLETED', { parent_job_id: 'a' });
    expect(bar({ jobs: [failed, again], last: lastIs('a') }).job).toMatchObject({
      kind: 'failed',
      canRetry: false,
    });
  });
});
