import { describe, expect, test } from 'vitest';
import {
  addSceneSheet,
  formatDurationSeconds,
  formatViewCount,
  isScenePictureShown,
  MAX_SCENE_SHEETS,
  qcMessage,
  sceneTileAt,
  sheetCovers,
} from '../packages/core/src';

const locales = ['en', 'zh', 'ja', 'ko'];
const ids = [
  'opens',
  'stream_count',
  'duration',
  'covers_range',
  'start_shift',
  'audio_lead_gap',
  'decode',
  'frame_count',
  'stream_start',
  'av_length',
  'geometry',
  'fps',
  'pixel_format',
  'color_tags',
  'audio_format',
  'boundary_rms',
  'black_or_freeze',
  'cloned_frames',
  'dead_tail',
  'silent_output',
  'eof_adjusted',
];

describe('quality check messages', () => {
  test('every check has a sentence in all four languages without placeholders', () => {
    for (const id of ids) {
      for (const locale of locales) {
        for (const measured of [undefined, 2.5]) {
          const text = qcMessage({ id, result: 'warn', measured }, locale);
          expect(text.trim().length, `${locale}.${id}`).toBeGreaterThan(0);
          expect(text, `${locale}.${id}`).not.toMatch(/[{}]/);
        }
      }
    }
  });

  test('shows the measured value the way a person reads it', () => {
    const say = (id, measured, locale = 'en') =>
      qcMessage({ id, result: 'warn', measured }, locale);
    expect(say('start_shift', 1.47)).toContain('1.5 s');
    expect(say('dead_tail', 4.04)).toContain('4 s');
    expect(say('cloned_frames', 3)).toContain('3');
    expect(say('av_length', 120)).toContain('0.12 s');
    expect(say('stream_start', 35)).not.toContain('35');
    expect(say('boundary_rms', -21.6)).not.toContain('21');
  });
});

describe('scene picture while loading', () => {
  const state = {
    isPreparing: false,
    isScrubbingOutside: false,
    isAwaitingFrame: false,
    isPlaying: false,
  };

  test('shows while something is missing and never over a playing video', () => {
    expect(isScenePictureShown(state)).toBe(false);
    for (const key of ['isPreparing', 'isScrubbingOutside', 'isAwaitingFrame']) {
      expect(isScenePictureShown({ ...state, [key]: true }), key).toBe(true);
    }
    expect(isScenePictureShown({ ...state, isPreparing: true, isPlaying: true })).toBe(false);
    // `play()` was called, but the new file has no picture yet.
    expect(isScenePictureShown({ ...state, isAwaitingFrame: true, isPlaying: true })).toBe(true);
  });

  const sheet = (start_ms, extra = {}) => ({
    media_token: `t${start_ms}`,
    cols: 3,
    rows: 3,
    tile_w: 320,
    tile_h: 180,
    start_ms,
    interval_ms: 5000,
    count: 9,
    ...extra,
  });

  test('prefers the sharp sheet of the shown time', () => {
    const small = [sheet(0, { media_token: 'small', count: 100 })];
    const sharp = [sheet(45_000)];
    expect(sceneTileAt(small, sharp, 50_000).sprite.media_token).toBe('t45000');
    expect(sceneTileAt(small, sharp, 10_000).sprite.media_token).toBe('small');
    expect(sceneTileAt(small, sharp, 91_000).sprite.media_token).toBe('small');
    expect(sceneTileAt([], sharp, 10_000)).toBeNull();
    expect(sheetCovers(sharp[0], 89_999)).toBe(true);
    expect(sheetCovers(sharp[0], 44_999)).toBe(false);
  });

  test('keeps the newest sheets only, one per start', () => {
    let kept = [];
    for (let i = 0; i < 20; i += 1) kept = addSceneSheet(kept, sheet(i * 45_000));
    expect(kept).toHaveLength(MAX_SCENE_SHEETS);
    expect(MAX_SCENE_SHEETS).toBe(12);
    const again = addSceneSheet(kept, sheet(19 * 45_000, { media_token: 'new' }));
    expect(again).toHaveLength(MAX_SCENE_SHEETS);
    expect(again.at(-1).media_token).toBe('new');
  });
});

describe('search results', () => {
  test('whole seconds and short view counts', () => {
    expect(formatDurationSeconds(635_000)).toBe('10:35');
    expect(formatDurationSeconds(3_723_999)).toBe('1:02:03');
    expect(formatViewCount(1_234_567, 'en')).toBe('1.2M');
    expect(formatViewCount(12_000, 'ko')).toBe('1.2만');
  });
});
