import { describe, expect, test } from 'vitest';
import { boardBarJob, boardExportSummary, messagesFor, rowPick } from '../packages/core/src';

const t = messagesFor('en');

const item = (state, index = 0) => ({ index, state });
const job = (id, state, over = {}) => ({
  job_id: id,
  kind: 'board_individual',
  state,
  parent_job_id: null,
  items: [item(state === 'COMPLETED' ? 'completed' : state === 'FAILED' ? 'failed' : 'pending')],
  ...over,
});

const shown = (jobs, lastEndedId = null, dismissedId = null) => {
  const line = boardBarJob(jobs, lastEndedId, dismissedId);
  return line && [line.kind, line.job.job_id];
};

describe('the job of the board that the export bar shows', () => {
  test('is nothing without a job', () => {
    expect(shown([])).toBeNull();
  });

  test('prefers the newest job that runs over one that waits and one that has ended', () => {
    const jobs = [job('a', 'PROCESSING'), job('b', 'QUEUED'), job('c', 'COMPLETED')];
    expect(shown(jobs, 'c')).toEqual(['progress', 'a']);
    expect(shown([job('a', 'FETCHING'), job('b', 'PROCESSING')])).toEqual(['progress', 'b']);
    expect(shown([job('b', 'QUEUED'), job('c', 'COMPLETED')])).toEqual(['progress', 'b']);
  });

  test('is otherwise the one that ended last, also if another was started after it', () => {
    const jobs = [job('a', 'COMPLETED'), job('b', 'COMPLETED')];
    expect(shown(jobs, 'a')).toEqual(['done', 'a']);
    expect(shown(jobs)).toEqual(['done', 'b']);
    expect(shown(jobs, 'gone')).toEqual(['done', 'b']);
  });

  test('says nothing about a cancelled or a dismissed job, and does not fall back', () => {
    const jobs = [job('a', 'COMPLETED'), job('b', 'CANCELLED')];
    expect(shown(jobs, 'b')).toBeNull();
    expect(shown(jobs, 'a', 'a')).toBeNull();
    // A dismissal is about one job only.
    expect(shown(jobs, 'a', 'b')).toEqual(['done', 'a']);
  });

  test('offers to try a failed job again, once', () => {
    const failed = job('a', 'FAILED');
    expect(boardBarJob([failed], 'a', null)).toMatchObject({ kind: 'failed', canRetry: true });
    const retry = job('b', 'COMPLETED', { parent_job_id: 'a' });
    expect(boardBarJob([failed, retry], 'a', null)).toMatchObject({
      kind: 'failed',
      canRetry: false,
    });
  });

  test('names a job of which only a part was saved', () => {
    const partial = job('a', 'PARTIALLY_COMPLETED', {
      items: [item('completed', 0), item('failed', 1)],
    });
    expect(boardBarJob([partial], 'a', null)).toMatchObject({ kind: 'partial', canRetry: true });
  });
});

const settings = (over = {}) => ({
  mode: 'individual',
  cut: 'precise',
  quality: 'original',
  composite: null,
  ...over,
});
const composite = (frame) => ({ mode: 'composite', composite: { frame, fit: 'blur_pad' } });

describe('the line that says what the export will do', () => {
  test('names mode, cut and quality for separate clips', () => {
    expect(boardExportSummary(settings(), 9, 26_000, t)).toBe(
      'Individual clips \u00b7 Precise cut \u00b7 Original',
    );
    const small = settings({ cut: 'fast', quality: { max_short_edge: 720 } });
    expect(boardExportSummary(small, 9, 26_000, t)).toBe(
      'Individual clips \u00b7 Fast cut \u00b7 720p',
    );
  });

  test('names count, length and picture of a joined video', () => {
    const fixed = settings(composite({ kind: 'fixed', aspect: '16:9', width: 1920, height: 1080 }));
    expect(boardExportSummary(fixed, 9, 26_400, t)).toBe(
      'Composite video \u00b7 9 clips \u00b7 0:26 \u00b7 16:9 1080p',
    );
    const tall = settings(composite({ kind: 'fixed', aspect: '9:16', width: 720, height: 1280 }));
    expect(boardExportSummary(tall, 1, 3_000, t)).toBe(
      'Composite video \u00b7 1 clip \u00b7 0:03 \u00b7 9:16 720p',
    );
    const first = settings(composite({ kind: 'match_first_clip', short_edge: 1080 }));
    expect(boardExportSummary(first, 0, 0, t)).toBe(
      'Composite video \u00b7 0 clips \u00b7 0:00 \u00b7 Auto 1080p',
    );
  });
});

describe('a click in a clip row', () => {
  const keys = (over = {}) => ({ shiftKey: false, ctrlKey: false, metaKey: false, ...over });

  test('opens the clip, also away from the title', () => {
    expect(rowPick(keys(), 'windows', false)).toBe('open');
  });

  test('toggles with the command key of the system and selects a range with Shift', () => {
    expect(rowPick(keys({ ctrlKey: true }), 'windows', false)).toBe('toggle');
    expect(rowPick(keys({ metaKey: true }), 'macos', false)).toBe('toggle');
    expect(rowPick(keys({ ctrlKey: true }), 'macos', false)).toBe('open');
    expect(rowPick(keys({ shiftKey: true, ctrlKey: true }), 'windows', false)).toBe('range');
  });

  test('does nothing on another control', () => {
    expect(rowPick(keys(), 'windows', true)).toBeNull();
    expect(rowPick(keys({ shiftKey: true }), 'windows', true)).toBeNull();
  });
});
