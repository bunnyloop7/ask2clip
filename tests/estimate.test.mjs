import { describe, expect, test } from 'vitest';
import { estimateExportBytes, formatApproxBytes } from '../packages/core/src/index.ts';

const video = {
  durationMs: 100_000,
  rangeMs: 10_000,
  estSourceBytes: 50_000_000,
  format: 'video',
  targetSize: null,
  speedPct: 100,
};

describe('estimateExportBytes', () => {
  test('a video takes its share of the size of the source', () => {
    expect(estimateExportBytes(video)).toEqual({ bytes: 5_000_000, isCap: false });
  });

  test('the saved speed changes how long the video is', () => {
    expect(estimateExportBytes({ ...video, speedPct: 200 })?.bytes).toBe(2_500_000);
    expect(estimateExportBytes({ ...video, speedPct: 50 })?.bytes).toBe(10_000_000);
  });

  test('a target size is a cap, also without a size of the source', () => {
    const capped = { ...video, targetSize: 'mb25', estSourceBytes: null };
    expect(estimateExportBytes(capped)).toEqual({ bytes: 25_000_000, isCap: true });
    expect(estimateExportBytes({ ...video, targetSize: 'mb10' })?.bytes).toBe(10_000_000);
  });

  test('sound is estimated from its length alone', () => {
    for (const format of ['m4a', 'mp3']) {
      const sound = { ...video, format, estSourceBytes: null };
      expect(estimateExportBytes(sound)).toEqual({ bytes: 240_000, isCap: false });
      expect(estimateExportBytes({ ...sound, speedPct: 200 })?.bytes).toBe(120_000);
      expect(estimateExportBytes({ ...sound, rangeMs: 0 })).toBeNull();
    }
  });

  test('nothing is said of pictures or without the numbers', () => {
    expect(estimateExportBytes({ ...video, format: 'gif' })).toBeNull();
    expect(estimateExportBytes({ ...video, format: 'png' })).toBeNull();
    expect(estimateExportBytes({ ...video, estSourceBytes: null })).toBeNull();
    expect(estimateExportBytes({ ...video, estSourceBytes: 0 })).toBeNull();
    expect(estimateExportBytes({ ...video, durationMs: 0 })).toBeNull();
    expect(estimateExportBytes({ ...video, rangeMs: 0 })).toBeNull();
  });
});

describe('formatApproxBytes', () => {
  const approx = (bytes, isCap = false) => formatApproxBytes({ bytes, isCap });

  test('writes a short size with the sign of an estimate or a cap', () => {
    expect(approx(25_000_000, true)).toBe('≤ 25 MB');
    expect(approx(4_230_000)).toBe('~4.2 MB');
    expect(approx(850_000)).toBe('~850 KB');
    expect(approx(1_200_000_000)).toBe('~1.2 GB');
    expect(approx(240)).toBe('~1 KB');
  });

  test('goes to the next unit instead of writing a thousand', () => {
    expect(approx(999_900)).toBe('~1 MB');
    expect(approx(999_990_000)).toBe('~1 GB');
  });
});
