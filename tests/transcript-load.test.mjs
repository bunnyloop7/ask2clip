import { describe, expect, test } from 'vitest';
import { transcriptJobOutcome, watchJobEnd } from '../packages/core/src/index.ts';

const job = (job_id, state, error, itemError) => ({
  job_id,
  kind: 'transcripts',
  state,
  created_at: '',
  items: [{ index: 0, state: 'failed', error: itemError }],
  error,
});

describe('a job that ends before its id is known', () => {
  test('is not missed', () => {
    const ended = [];
    const watch = watchJobEnd((summary) => ended.push(summary.job_id));
    watch.seen(job('a', 'QUEUED'));
    watch.seen(job('other', 'COMPLETED'));
    watch.seen(job('a', 'FAILED'));
    expect(ended).toEqual([]);
    watch.expect('a');
    expect(ended).toEqual(['a']);
  });

  test('one that ends later is reported once, others not at all', () => {
    const ended = [];
    const watch = watchJobEnd((summary) => ended.push(summary.job_id));
    watch.expect('a');
    watch.seen(job('a', 'FETCHING'));
    watch.seen(job('b', 'COMPLETED'));
    watch.seen(job('a', 'COMPLETED'));
    watch.seen(job('a', 'COMPLETED'));
    expect(ended).toEqual(['a']);
  });
});

describe('what the end of a caption job means', () => {
  const error = (code, retryable) => ({ code, retryable, detail_redacted: '' });

  test('ready, none or failed with its reason', () => {
    expect(transcriptJobOutcome(job('a', 'COMPLETED'))).toEqual({ status: 'ready' });
    const missing = error('TRANSCRIPT_UNAVAILABLE', false);
    expect(transcriptJobOutcome(job('a', 'FAILED', missing))).toEqual({ status: 'none' });
    const download = error('TRANSCRIPT_UNAVAILABLE', true);
    expect(transcriptJobOutcome(job('a', 'FAILED', download))).toEqual({
      status: 'failed',
      code: 'TRANSCRIPT_UNAVAILABLE',
    });
    const limited = error('SOURCE_RATE_LIMITED', true);
    expect(transcriptJobOutcome(job('a', 'FAILED', undefined, limited))).toEqual({
      status: 'failed',
      code: 'SOURCE_RATE_LIMITED',
    });
    expect(transcriptJobOutcome(job('a', 'CANCELLED'))).toEqual({
      status: 'failed',
      code: 'JOB_CANCELLED',
    });
  });
});
