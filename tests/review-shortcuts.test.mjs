import * as fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import {
  adjacentChapterStart,
  adjustRangeBoundary,
  buildFixedFrame,
  chapterToRange,
  clampClipRange,
  cropArea,
  describeCompositeOutput,
  extractDroppedUrls,
  findActiveCueIndex,
  findHeatmapPeaks,
  formatCitation,
  formatQuote,
  formatTranscriptText,
  hasReachedStop,
  isTargetInPreviewWindow,
  L_PREVIEW_WINDOW_MS,
  loopPositionMs,
  MAX_BOARD_CLIP_MS,
  MESSAGES,
  MIN_CLIP_MS,
  matchQuickExportPreset,
  nextHeatmapPeak,
  nextPlaybackJump,
  nextRangeAfterSend,
  nudgeRangeEdge,
  PLAYBACK_RATES,
  prevHeatmapPeak,
  previewWindowForTarget,
  QUICK_EXPORT_PRESETS,
  recordAcceleratorFromKey,
  reorderBeforeClipId,
  resolveShortcut,
  sanitizeInlineText,
  savesAsMkv,
  selectionPlaySpan,
  snapRangeToCues,
  snapRangeToSilences,
  spansToRange,
  splitHighlightSegments,
  stepPlaybackRate,
  storyboardTileAt,
} from '../packages/core/src';

test('says which exports become MKV', () => {
  const upTo = (edge) => ({ max_short_edge: edge });
  expect(savesAsMkv('mkv', 'fast', 'original')).toBe(true);
  expect(savesAsMkv('mkv', 'fast', upTo(1440))).toBe(true);
  expect(savesAsMkv('mkv', 'fast', upTo(1080))).toBe(false);
  expect(savesAsMkv('mkv', 'precise', 'original')).toBe(false);
  expect(savesAsMkv('mp4', 'fast', 'original')).toBe(false);
});

const baseKey = {
  code: 'KeyL',
  shiftKey: false,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  isComposing: false,
  keyCode: 76,
  targetKind: 'none',
};

describe('playback speed and A-B loop', () => {
  test('steps through playback rates within bounds', () => {
    expect(stepPlaybackRate(1, 1)).toBe(1.25);
    expect(stepPlaybackRate(1, -1)).toBe(0.75);
    expect(stepPlaybackRate(0.5, -1)).toBe(0.5);
    expect(stepPlaybackRate(2, 1)).toBe(2);
    expect(PLAYBACK_RATES).toEqual([0.5, 0.75, 1, 1.25, 1.5, 2]);
  });

  test('loops back to inMs outside [inMs, outMs)', () => {
    expect(loopPositionMs(5000, 2000, 8000)).toBeNull();
    expect(loopPositionMs(2000, 2000, 8000)).toBeNull();
    expect(loopPositionMs(1999, 2000, 8000)).toBe(2000);
    expect(loopPositionMs(8000, 2000, 8000)).toBe(2000);
    expect(loopPositionMs(9500, 2000, 8000)).toBe(2000);
    expect(loopPositionMs(5000, 8000, 2000)).toBeNull();
  });
});

describe('citation formatting', () => {
  test('formats canonical YouTube URL with integer second timestamp and sanitizes text', () => {
    const text = formatCitation(
      {
        platform: 'youtube',
        url: 'https://www.youtube.com/watch?v=EXAMPLE0001',
        title: 'Demo\n\u202e Title',
        channel: 'Channel\tOne',
      },
      90_999,
    );
    expect(text).toBe(
      'Demo Title · Channel One · https://www.youtube.com/watch?v=EXAMPLE0001&t=90',
    );
  });

  test('omits YouTube t parameter under 1 second and omits t on non-YouTube platforms', () => {
    expect(
      formatCitation(
        {
          platform: 'youtube',
          url: 'https://www.youtube.com/watch?v=EXAMPLE0001',
          title: 'Intro',
          channel: null,
        },
        999,
      ),
    ).toBe('Intro · https://www.youtube.com/watch?v=EXAMPLE0001');

    expect(
      formatCitation(
        {
          platform: 'tiktok',
          url: 'https://www.tiktok.com/@creator/video/7000000000000000001',
          title: 'Clip',
          channel: 'creator',
        },
        15_000,
      ),
    ).toBe('Clip · creator · https://www.tiktok.com/@creator/video/7000000000000000001');

    expect(
      formatCitation(
        {
          platform: 'x',
          url: 'https://x.com/i/status/1234567890/video/2',
          title: 'Post',
          channel: null,
        },
        5_000,
      ),
    ).toBe('Post · https://x.com/i/status/1234567890/video/2');
  });

  test('rejects non-canonical URLs or extra query parameters', () => {
    expect(
      formatCitation(
        {
          platform: 'youtube',
          url: 'https://www.youtube.com/watch?v=EXAMPLE0001&si=tracker',
          title: 'Leak',
          channel: null,
        },
        10_000,
      ),
    ).toBeNull();

    expect(
      formatCitation(
        {
          platform: 'x',
          url: 'https://x.com/user/status/12345?token=secret',
          title: 'Leak',
          channel: null,
        },
        10_000,
      ),
    ).toBeNull();
  });

  test('sanitized text never contains control or bidi characters', () => {
    fc.assert(
      fc.property(fc.string(), (raw) => {
        const clean = sanitizeInlineText(raw);
        return !/[\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u.test(clean);
      }),
    );
  });
});

describe('chapter and transcript cue range clamping', () => {
  test('clamps chapter to source duration and board 30-minute limit', () => {
    const longChapter = { start_ms: 10_000, end_ms: 2_500_000, title: 'Part 1' };
    expect(chapterToRange(longChapter, 2_000_000, MAX_BOARD_CLIP_MS)).toEqual({
      inMs: 10_000,
      outMs: 10_000 + MAX_BOARD_CLIP_MS,
      clamped: true,
      reasons: ['source_duration', 'max_clip_duration'],
    });
    expect(chapterToRange({ start_ms: 0, end_ms: 400, title: 'Too short' }, 10_000)).toBeNull();
  });

  test('builds range from a forward or reversed selection of lines or words', () => {
    const cues = [
      { start_ms: 1000, end_ms: 2500, text: 'first' },
      { start_ms: 2500, end_ms: 4200, text: 'second' },
      { start_ms: 4200, end_ms: 6000, text: 'third' },
    ];
    expect(spansToRange(cues[2], cues[0], 10_000, MAX_BOARD_CLIP_MS)).toEqual({
      inMs: 1000,
      outMs: 6000,
      clamped: false,
      reasons: [],
    });
    const word = { start_ms: 2700, end_ms: 2900 };
    expect(spansToRange(word, word, 10_000)).toMatchObject({ inMs: 2700, outMs: 3200 });
    expect(spansToRange(cues[0], word, 10_000)).toMatchObject({ inMs: 1000, outMs: 2900 });
  });

  test('clamped ranges always satisfy bounds and minimum length', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: -5000, max: 5_000_000 }),
        fc.integer({ min: -5000, max: 5_000_000 }),
        fc.integer({ min: 0, max: 5_000_000 }),
        (inMs, outMs, durationMs) => {
          const result = clampClipRange(inMs, outMs, durationMs, MAX_BOARD_CLIP_MS);
          if (result === null) return true;
          const length = result.outMs - result.inMs;
          return (
            result.inMs >= 0 &&
            result.outMs <= durationMs &&
            length >= MIN_CLIP_MS &&
            length <= MAX_BOARD_CLIP_MS
          );
        },
      ),
    );
  });
});

describe('heatmap peak navigation', () => {
  const points = [
    { start_ms: 0, end_ms: 10_000, value_milli: 200 },
    { start_ms: 10_000, end_ms: 20_000, value_milli: 800 },
    { start_ms: 20_000, end_ms: 30_000, value_milli: 300 },
    { start_ms: 30_000, end_ms: 40_000, value_milli: 1000 },
    { start_ms: 40_000, end_ms: 50_000, value_milli: 1000 },
    { start_ms: 50_000, end_ms: 60_000, value_milli: 100 },
  ];

  test('extracts highest local maxima including plateaus', () => {
    expect(findHeatmapPeaks(points, 3)).toEqual([
      { start_ms: 30_000, end_ms: 40_000, value_milli: 1000 },
      { start_ms: 10_000, end_ms: 20_000, value_milli: 800 },
    ]);
  });

  test('cycles forward and backward through peaks', () => {
    expect(nextHeatmapPeak(points, 0, 1)?.start_ms).toBe(10_000);
    expect(nextHeatmapPeak(points, 10_000, 1)?.start_ms).toBe(30_000);
    expect(nextHeatmapPeak(points, 30_000, 1)?.start_ms).toBe(10_000);
    expect(nextHeatmapPeak(points, 10_000, -1)?.start_ms).toBe(30_000);
  });
});

describe('IME-safe shortcuts', () => {
  test('uses physical KeyboardEvent.code for review keys regardless of layout', () => {
    expect(resolveShortcut({ ...baseKey, code: 'KeyL' }, 'quick', 'macos')).toEqual({
      kind: 'toggle_ab_loop',
    });
    expect(
      resolveShortcut({ ...baseKey, code: 'Comma', shiftKey: true }, 'quick', 'windows'),
    ).toEqual({
      kind: 'step_playback_rate',
      delta: -1,
    });
    expect(
      resolveShortcut({ ...baseKey, code: 'Period', shiftKey: true }, 'workbench', 'macos'),
    ).toEqual({
      kind: 'step_playback_rate',
      delta: 1,
    });
  });

  test('blocks all actions while IME is composing or keyCode is 229', () => {
    for (const code of ['Enter', 'KeyL', 'Comma', 'Period', 'Space']) {
      expect(
        resolveShortcut({ ...baseKey, code, shiftKey: true, isComposing: true }, 'quick', 'macos'),
      ).toBeNull();
      expect(resolveShortcut({ ...baseKey, code, keyCode: 229 }, 'quick', 'windows')).toBeNull();
    }
  });

  test('respects text_input and interactive focus guards', () => {
    expect(
      resolveShortcut({ ...baseKey, code: 'KeyL', targetKind: 'text_input' }, 'quick', 'macos'),
    ).toBeNull();
    expect(
      resolveShortcut(
        { ...baseKey, code: 'Period', shiftKey: true, targetKind: 'text_input' },
        'quick',
        'macos',
      ),
    ).toBeNull();
    expect(
      resolveShortcut(
        { ...baseKey, code: 'Enter', metaKey: true, targetKind: 'text_input' },
        'quick',
        'macos',
      ),
    ).toEqual({ kind: 'export_now' });
    expect(
      resolveShortcut({ ...baseKey, code: 'Space', targetKind: 'interactive' }, 'quick', 'windows'),
    ).toBeNull();
    expect(
      resolveShortcut({ ...baseKey, code: 'Enter', targetKind: 'interactive' }, 'quick', 'windows'),
    ).toBeNull();
    expect(
      resolveShortcut({ ...baseKey, code: 'Tab', targetKind: 'none' }, 'workbench', 'macos'),
    ).toBeNull();
  });

  test('resolves Shift+/ (?) to toggle_shortcuts_help and records global accelerators', () => {
    expect(
      resolveShortcut({ ...baseKey, code: 'Slash', shiftKey: true }, 'quick', 'macos'),
    ).toEqual({ kind: 'toggle_shortcuts_help' });
    expect(
      resolveShortcut(
        { ...baseKey, code: 'Slash', shiftKey: true, targetKind: 'text_input' },
        'workbench',
        'windows',
      ),
    ).toBeNull();
    expect(
      recordAcceleratorFromKey(
        {
          code: 'KeyC',
          ctrlKey: true,
          altKey: true,
          shiftKey: false,
          metaKey: false,
          isComposing: false,
        },
        'macos',
      ),
    ).toBe('Ctrl+Option+C');
    expect(
      recordAcceleratorFromKey(
        {
          code: 'KeyC',
          ctrlKey: true,
          altKey: true,
          shiftKey: false,
          metaKey: false,
          isComposing: false,
        },
        'windows',
      ),
    ).toBe('Ctrl+Alt+C');
    expect(
      recordAcceleratorFromKey(
        {
          code: 'KeyC',
          ctrlKey: false,
          altKey: false,
          shiftKey: true,
          metaKey: false,
          isComposing: false,
        },
        'macos',
      ),
    ).toBeNull();
    expect(
      recordAcceleratorFromKey(
        {
          code: 'KeyK',
          ctrlKey: false,
          altKey: false,
          shiftKey: true,
          metaKey: true,
          isComposing: false,
        },
        'macos',
      ),
    ).toBe('Command+Shift+K');
    expect(
      recordAcceleratorFromKey(
        {
          code: 'ControlLeft',
          ctrlKey: true,
          altKey: false,
          shiftKey: false,
          metaKey: false,
          isComposing: false,
        },
        'macos',
      ),
    ).toBeNull();
    expect(
      recordAcceleratorFromKey(
        {
          code: 'KeyC',
          ctrlKey: true,
          altKey: true,
          shiftKey: false,
          metaKey: false,
          isComposing: true,
        },
        'macos',
      ),
    ).toBeNull();
    expect(
      recordAcceleratorFromKey(
        {
          code: 'KeyC',
          ctrlKey: true,
          altKey: true,
          shiftKey: false,
          metaKey: false,
          isComposing: false,
          keyCode: 229,
        },
        'windows',
      ),
    ).toBeNull();
  });
});

describe('transcript boundary adjustment helper', () => {
  test('repairs missing, inverted, and over-length boundaries safely', () => {
    expect(adjustRangeBoundary(null, null, 'in', 5_000, 60_000)).toEqual({
      inMs: 5_000,
      outMs: 60_000,
    });
    expect(adjustRangeBoundary(10_000, 12_000, 'in', 15_000, 60_000)).toEqual({
      inMs: 15_000,
      outMs: 15_500,
    });
    expect(adjustRangeBoundary(20_000, 25_000, 'out', 10_000, 60_000)).toEqual({
      inMs: 9_500,
      outMs: 10_000,
    });
    expect(adjustRangeBoundary(0, 60_000, 'in', 1_000, 3_600_000, MAX_BOARD_CLIP_MS)).toEqual({
      inMs: 1_000,
      outMs: 60_000,
    });
    expect(adjustRangeBoundary(0, 3_000_000, 'in', 0, 3_600_000, MAX_BOARD_CLIP_MS)).toEqual({
      inMs: 0,
      outMs: MAX_BOARD_CLIP_MS,
    });
    expect(adjustRangeBoundary(0, 100, 'in', 0, 400)).toBeNull();
  });
});

describe('L-tier preview window navigation', () => {
  test('computes clamped 60s preview windows with 15s lead-in across source duration', () => {
    expect(previewWindowForTarget(0, 300_000)).toEqual({
      in_ms: 0,
      out_ms: L_PREVIEW_WINDOW_MS,
    });
    expect(previewWindowForTarget(125_000, 300_000)).toEqual({
      in_ms: 110_000,
      out_ms: 170_000,
    });
    expect(previewWindowForTarget(280_000, 300_000)).toEqual({
      in_ms: 240_000,
      out_ms: 300_000,
    });
    expect(previewWindowForTarget(10_000, 20_000)).toEqual({
      in_ms: 0,
      out_ms: 20_000,
    });
    expect(previewWindowForTarget(0, 0)).toBeNull();
  });

  test('detects in-window vs out-of-window seek targets', () => {
    const win = { in_ms: 0, out_ms: 60_000 };
    expect(isTargetInPreviewWindow(0, win, 300_000)).toBe(true);
    expect(isTargetInPreviewWindow(59_999, win, 300_000)).toBe(true);
    expect(isTargetInPreviewWindow(60_000, win, 300_000)).toBe(false);
    expect(isTargetInPreviewWindow(90_000, win, 300_000)).toBe(false);

    const tail = { in_ms: 240_000, out_ms: 300_000 };
    expect(isTargetInPreviewWindow(239_999, tail, 300_000)).toBe(false);
    expect(isTargetInPreviewWindow(300_000, tail, 300_000)).toBe(true);
    expect(isTargetInPreviewWindow(10_000, null, 300_000)).toBe(false);
  });

  test('plays a long video from one loaded part to the next', () => {
    const parts = [];
    let loaded = previewWindowForTarget(20_000, 200_000);
    for (let jump = nextPlaybackJump(20_000, loaded, 200_000, null); jump; ) {
      expect(jump.atMs).toBe(loaded.out_ms);
      expect(isTargetInPreviewWindow(jump.targetMs, jump.window, 200_000)).toBe(true);
      parts.push(jump.window);
      loaded = jump.window;
      jump = nextPlaybackJump(jump.targetMs, loaded, 200_000, null);
    }
    expect(parts).toEqual([
      { in_ms: 65_000, out_ms: 125_000 },
      { in_ms: 125_000, out_ms: 185_000 },
      { in_ms: 140_000, out_ms: 200_000 },
    ]);
  });

  test('loops over a range that is longer than a loaded part', () => {
    const loop = { in_ms: 100_000, out_ms: 190_000 };
    const first = previewWindowForTarget(100_000, 600_000);
    const forward = nextPlaybackJump(120_000, first, 600_000, loop);
    expect(forward).toEqual({
      atMs: 145_000,
      targetMs: 145_000,
      window: { in_ms: 145_000, out_ms: 205_000 },
    });
    expect(nextPlaybackJump(150_000, forward.window, 600_000, loop)).toEqual({
      atMs: 190_000,
      targetMs: 100_000,
      window: first,
    });
    const short = { in_ms: 100_000, out_ms: 110_000 };
    expect(nextPlaybackJump(105_000, first, 600_000, short)).toEqual({
      atMs: 110_000,
      targetMs: 100_000,
      window: null,
    });
  });

  test('stops at the end of the video unless a loop ends there', () => {
    const tail = { in_ms: 540_000, out_ms: 600_000 };
    expect(nextPlaybackJump(590_000, tail, 600_000, null)).toBeNull();
    expect(nextPlaybackJump(590_000, null, 600_000, null)).toBeNull();
    const all = { in_ms: 0, out_ms: 600_000 };
    expect(nextPlaybackJump(599_980, null, 600_000, all)?.targetMs).toBe(0);
    expect(nextPlaybackJump(Number.NaN, tail, 600_000, null)).toBeNull();
  });
});

describe('transcript sync, snap, handle nudging, storyboards, and composite presets', () => {
  const sampleCues = [
    { start_ms: 1_000, end_ms: 3_200, text: 'First sentence' },
    { start_ms: 3_500, end_ms: 6_800, text: 'Second sentence' },
    { start_ms: 7_200, end_ms: 10_400, text: 'Third sentence' },
  ];

  test('finds active cue index via binary search', () => {
    expect(findActiveCueIndex(sampleCues, 500)).toBe(-1);
    expect(findActiveCueIndex(sampleCues, 1_000)).toBe(0);
    expect(findActiveCueIndex(sampleCues, 3_199)).toBe(0);
    expect(findActiveCueIndex(sampleCues, 3_300)).toBe(-1);
    expect(findActiveCueIndex(sampleCues, 7_200)).toBe(2);
    expect(findActiveCueIndex(sampleCues, 10_400)).toBe(-1);
  });

  test('snaps clip edges to enclosing or nearby cue boundaries', () => {
    expect(snapRangeToCues(sampleCues, 1_500, 6_000, 20_000, MAX_BOARD_CLIP_MS)).toEqual({
      inMs: 1_000,
      outMs: 6_800,
      clamped: false,
      reasons: [],
    });
  });

  test('nudges active handle while preserving min and max bounds', () => {
    expect(nudgeRangeEdge(2_000, 5_000, 'in', -100, 10_000)).toEqual({
      inMs: 1_900,
      outMs: 5_000,
    });
    expect(nudgeRangeEdge(4_800, 5_000, 'in', 500, 10_000)).toEqual({
      inMs: 4_500,
      outMs: 5_000,
    });
    expect(nudgeRangeEdge(2_000, 9_800, 'out', 1_000, 10_000)).toEqual({
      inMs: 2_000,
      outMs: 10_000,
    });
  });

  test('resolves storyboard sprite grid coordinates for hover timestamps', () => {
    const sprites = [
      {
        media_token: 'tok1',
        cols: 5,
        rows: 5,
        tile_w: 160,
        tile_h: 90,
        start_ms: 0,
        interval_ms: 2_000,
        count: 25,
      },
    ];
    expect(storyboardTileAt(sprites, 13_000)).toMatchObject({
      col: 1,
      row: 1,
      tileIndex: 6,
    });
  });

  test('builds fixed aspect frames and formats composite output summary', () => {
    const frame = buildFixedFrame('4:5', 1080);
    expect(frame).toEqual({ kind: 'fixed', aspect: '4:5', width: 1080, height: 1350 });
    expect(
      describeCompositeOutput(
        {
          frame,
          fps: { kind: 'fixed', num: 30000, den: 1001 },
          fit: 'blur_pad',
          video_codec: 'h264',
          audio_codec: 'aac',
          container: 'mp4',
        },
        MESSAGES.en,
      ),
    ).toBe('1080×1350 (4:5) · 29.97fps · Blur pad');
  });

  test.each(Object.keys(MESSAGES))('writes the output summary in %s', (locale) => {
    const t = MESSAGES[locale];
    const fits = {
      blur_pad: t.fitBlurPad,
      letterbox: t.fitLetterbox,
      crop_center: t.fitCropCenter,
    };
    for (const [fit, fitText] of Object.entries(fits)) {
      const line = describeCompositeOutput(
        {
          frame: { kind: 'match_first_clip', short_edge: 1080 },
          fps: { kind: 'match_first_clip' },
          fit,
          video_codec: 'h264',
          audio_codec: 'aac',
          container: 'mp4',
        },
        t,
        720,
      );
      expect(line).toBe(
        `${t.fpsMatchFirst} (1080p, ${t.outputSourceEdge} 720p) · ${t.frameRateLabel}: ${t.aspectMatchShort} · ${fitText}`,
      );
      expect(line).not.toMatch(/match_first|blur_pad|crop_center/);
      if (locale !== 'en') {
        // Only the units stay.
        expect(line.replace(/\d+(p|fps)/g, '')).not.toMatch(/[A-Za-z]/);
      }
    }
  });
});

describe('quick export presets and dropped URL parsing', () => {
  test('matches every built-in preset and returns null for custom settings', () => {
    for (const preset of QUICK_EXPORT_PRESETS) {
      expect(matchQuickExportPreset(preset.cut, preset.quality, preset.targetSize)).toBe(preset.id);
    }
    expect(matchQuickExportPreset('precise', { max_short_edge: 720 }, null)).toBeNull();
    expect(matchQuickExportPreset('fast', 'original', 'mb10')).toBe('fast_original');
  });

  test('extracts clean standalone https URLs and rejects prose, http, and oversized text', () => {
    const raw = [
      '# comment from uri-list',
      'https://www.youtube.com/watch?v=EXAMPLE0001',
      'http://insecure.example.com/v',
      'check out https://www.youtube.com/watch?v=PROSE000001 in text',
      'https://www.youtube.com/watch?v=EXAMPLE0001',
      'https://x.com/i/status/1234567890',
    ].join('\n');
    expect(extractDroppedUrls(raw)).toEqual([
      'https://www.youtube.com/watch?v=EXAMPLE0001',
      'https://x.com/i/status/1234567890',
    ]);
    expect(extractDroppedUrls(`https://www.youtube.com/${'a'.repeat(9000)}`)).toEqual([]);
  });

  test('computes exact move_clip before_clip_id for drag reordering', () => {
    const seq = ['a', 'b', 'c', 'd'];
    expect(reorderBeforeClipId(seq, 'a', 'b', true)).toBe('c');
    expect(reorderBeforeClipId(seq, 'a', 'd', true)).toBeNull();
    expect(reorderBeforeClipId(seq, 'd', 'a', false)).toBe('a');
    expect(reorderBeforeClipId(seq, 'a', 'b', false)).toBeUndefined();
    expect(reorderBeforeClipId(seq, 'b', 'b', true)).toBeUndefined();
  });

  test('splits plain text highlight segments safely across multiple terms', () => {
    expect(splitHighlightSegments('Hello World hello', 'hello world')).toEqual([
      { offset: 0, text: 'Hello', matched: true },
      { offset: 5, text: ' ', matched: false },
      { offset: 6, text: 'World', matched: true },
      { offset: 11, text: ' ', matched: false },
      { offset: 12, text: 'hello', matched: true },
    ]);
    expect(splitHighlightSegments('<script>alert(1)</script>', 'script')).toEqual([
      { offset: 0, text: '<', matched: false },
      { offset: 1, text: 'script', matched: true },
      { offset: 7, text: '>alert(1)</', matched: false },
      { offset: 18, text: 'script', matched: true },
      { offset: 24, text: '>', matched: false },
    ]);
    expect(splitHighlightSegments('No match here', '   ')).toEqual([
      { offset: 0, text: 'No match here', matched: false },
    ]);
  });
});

describe('crop', () => {
  test('keeps the largest part and moves along the free side', () => {
    const wide = (position) => cropArea(1600, 900, { aspect: '9:16', position });
    expect(wide(0)).toEqual({ x: 0, y: 0, width: 506.25, height: 900 });
    expect(wide(1000).x).toBe(1600 - 506.25);
    expect(cropArea(900, 1600, { aspect: '1:1', position: 500 })).toEqual({
      x: 0,
      y: 350,
      width: 900,
      height: 900,
    });
  });
});

describe('snapping to pauses', () => {
  const silences = [
    { start_ms: 1000, end_ms: 2000 },
    { start_ms: 5000, end_ms: 6000 },
    { start_ms: 9000, end_ms: 9100 },
  ];
  const all = { start_ms: 0, end_ms: 20_000 };
  const snap = (inMs, outMs, coverage = all, spans = silences) =>
    snapRangeToSilences(spans, inMs, outMs, 20_000, coverage);

  test('starts just before speech and ends just after it', () => {
    expect(snap(2300, 4600)).toEqual({ inMs: 1920, outMs: 5080 });
  });

  test('never passes the middle of a short pause', () => {
    expect(snap(9300, 12_000)).toEqual({ inMs: 9050, outMs: 12_000 });
    expect(snap(7000, 8800)).toEqual({ inMs: 5920, outMs: 9050 });
  });

  test('prefers the pause that an edge lies in', () => {
    const spans = [
      { start_ms: 1000, end_ms: 1400 },
      { start_ms: 1700, end_ms: 3000 },
    ];
    expect(snap(1750, 8000, all, spans)).toEqual({ inMs: 2920, outMs: 8000 });
  });

  test('keeps an edge without a pause within 1.5 s', () => {
    expect(snap(3600, 4600)).toEqual({ inMs: 3600, outMs: 5080 });
    expect(snap(12_000, 15_000)).toBeNull();
  });

  test('keeps an edge outside of the analysed part', () => {
    expect(snap(2300, 4600, { start_ms: 2500, end_ms: 20_000 })).toEqual({
      inMs: 2300,
      outMs: 5080,
    });
    expect(snap(2300, 4600, { start_ms: 0, end_ms: 4000 })).toEqual({ inMs: 1920, outMs: 4600 });
  });

  test('ignores the side of a pause that the analysed part cuts off', () => {
    const cut = [
      { start_ms: 30_000, end_ms: 31_000 },
      { start_ms: 39_000, end_ms: 40_000 },
    ];
    const part = { start_ms: 30_000, end_ms: 40_000 };
    expect(snapRangeToSilences(cut, 39_900, 30_100, 60_000, part)).toBeNull();
  });

  test('gives nothing if the clip would become too short', () => {
    expect(snap(5000, 6000)).toBeNull();
    expect(snap(1000, 2000, all, [])).toBeNull();
  });

  test('stays inside the video', () => {
    const spans = [{ start_ms: 19_500, end_ms: 20_000 }];
    expect(snapRangeToSilences(spans, 10_000, 19_900, 19_540, all)?.outMs).toBe(19_540);
  });
});

describe('playing the selection', () => {
  test('plays all of it, or only the last or first 1.5 s', () => {
    expect(selectionPlaySpan(1000, 9000, null)).toEqual({ fromMs: 1000, toMs: 9000 });
    expect(selectionPlaySpan(1000, 9000, 'out')).toEqual({ fromMs: 7500, toMs: 9000 });
    expect(selectionPlaySpan(1000, 9000, 'in')).toEqual({ fromMs: 1000, toMs: 2500 });
    expect(selectionPlaySpan(1000, 1800, 'out')).toEqual({ fromMs: 1000, toMs: 1800 });
    expect(selectionPlaySpan(1000, 1800, 'in')).toEqual({ fromMs: 1000, toMs: 1800 });
    expect(selectionPlaySpan(9000, 1000, null)).toBeNull();
    expect(selectionPlaySpan(Number.NaN, 1000, null)).toBeNull();
  });

  test('stops at the end point, not a frame later', () => {
    expect(hasReachedStop(8900, 9000)).toBe(false);
    expect(hasReachedStop(8995, 9000)).toBe(true);
    expect(hasReachedStop(9200, 9000)).toBe(true);
  });

  test('has keys for playing and snapping', () => {
    const key = (code, extra = {}, scope = 'quick') =>
      resolveShortcut(
        {
          code,
          shiftKey: false,
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetKind: 'none',
          ...extra,
        },
        scope,
        'windows',
      );
    for (const scope of ['quick', 'workbench']) {
      expect(key('KeyP', {}, scope)).toEqual({ kind: 'play_selection', edgeOnly: false });
      expect(key('KeyP', { shiftKey: true }, scope)).toEqual({
        kind: 'play_selection',
        edgeOnly: true,
      });
      expect(key('KeyS', {}, scope)).toEqual({ kind: 'snap_to_pauses' });
    }
    expect(key('KeyS', { ctrlKey: true })).toBeNull();
    expect(key('KeyS', { targetKind: 'text_input' })).toBeNull();
    expect(key('KeyP', { isComposing: true })).toBeNull();
  });
});

describe('formatQuote', () => {
  const source = {
    platform: 'youtube',
    url: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ',
    title: 'Talk',
    channel: 'Chan',
  };
  const cite = 'Talk · Chan · https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1';
  const quoted = (text) => `“${text}”\n${cite}`;
  const cue = (start_ms, end_ms, text, words) => ({ start_ms, end_ms, text, words });
  const word = (start_ms, end_ms, text) => ({ start_ms, end_ms, text });

  test('takes the words that are inside the range by more than half', () => {
    const cues = [
      cue(0, 3000, 'one two three', [
        word(500, 1500, 'one'),
        word(1500, 2000, ' two'),
        word(2000, 3000, ' three'),
      ]),
      cue(3000, 4000, 'four', [word(3000, 4000, 'four')]),
    ];
    expect(formatQuote(source, cues, 1000, 3600)).toBe(quoted('two three four'));
    expect(formatQuote(source, cues, 1000, 3500)).toBe(quoted('two three'));
  });

  test('takes cues without words that overlap by more than half of the cue or the range', () => {
    const cues = [
      cue(0, 1500, 'before'),
      cue(1500, 2500, 'first\nline\u202e'),
      cue(2500, 3500, 'second'),
      cue(3500, 9000, 'after'),
    ];
    expect(formatQuote(source, cues, 1000, 3200)).toBe(quoted('first line second'));
    expect(formatQuote(source, [cue(0, 10_000, 'long line')], 1000, 2000)).toBe(
      quoted('long line'),
    );
  });

  test('joins Korean with spaces and Japanese without', () => {
    const range = [1000, 3000];
    expect(
      formatQuote(source, [cue(1000, 2000, '안녕하세요'), cue(2000, 3000, '여러분')], ...range),
    ).toBe(quoted('안녕하세요 여러분'));
    expect(
      formatQuote(
        source,
        [cue(1000, 2000, 'こんにちは、'), cue(2000, 3000, '皆さん\nです')],
        ...range,
      ),
    ).toBe(quoted('こんにちは、皆さんです'));
  });

  test('is null without a range or without words in it', () => {
    const cues = [cue(5000, 6000, 'later')];
    expect(formatQuote(source, cues, null, null)).toBeNull();
    expect(formatQuote(source, cues, 1000, 1000)).toBeNull();
    expect(formatQuote(source, cues, 1000, 2000)).toBeNull();
    expect(formatQuote(source, [], 1000, 2000)).toBeNull();
    expect(formatQuote({ ...source, platform: 'threads' }, cues, 5000, 6000)).toBeNull();
  });

  test('cuts long quotes at a word', () => {
    const text = 'word '.repeat(2000);
    const result = formatQuote(source, [cue(1000, 2000, text)], 1000, 2000);
    const quote = result.slice(1, result.indexOf('”'));
    expect(quote.length).toBeLessThanOrEqual(5000);
    expect(quote.endsWith('word…')).toBe(true);
    const japanese = formatQuote(source, [cue(1000, 2000, 'あ'.repeat(6000))], 1000, 2000);
    const kept = japanese.slice(1, japanese.indexOf('\u201d'));
    expect(kept.length).toBeLessThanOrEqual(5000);
    expect(kept.length).toBeGreaterThan(4990);
    expect(kept.endsWith('\u2026')).toBe(true);
  });
});

describe('playing the board', () => {
  test('Shift+Space plays or stops the board in the workbench only', () => {
    const key = { ...baseKey, code: 'Space', shiftKey: true, keyCode: 32 };
    for (const os of ['windows', 'macos']) {
      expect(resolveShortcut(key, 'workbench', os)).toEqual({ kind: 'play_board' });
      expect(resolveShortcut(key, 'quick', os)).toBeNull();
      expect(resolveShortcut({ ...key, targetKind: 'text_input' }, 'workbench', os)).toBeNull();
      expect(resolveShortcut({ ...key, targetKind: 'interactive' }, 'workbench', os)).toBeNull();
      expect(resolveShortcut({ ...key, isComposing: true }, 'workbench', os)).toBeNull();
    }
  });
});

describe('splitting, edge jumps, mute and timeline zoom keys', () => {
  const key = (code, more = {}, scope = 'quick') =>
    resolveShortcut({ ...baseKey, code, ...more }, scope, 'macos');
  const zoom = [
    ['Equal', 'in'],
    ['Minus', 'out'],
    ['Digit0', 'reset'],
  ];

  test('B splits in the workbench only', () => {
    expect(key('KeyB', {}, 'workbench')).toEqual({ kind: 'split_clip' });
    expect(key('KeyB')).toBeNull();
  });

  test('work in both windows', () => {
    for (const scope of ['quick', 'workbench']) {
      expect(key('KeyI', { shiftKey: true }, scope)).toEqual({ kind: 'jump_to_edge', edge: 'in' });
      expect(key('KeyO', { shiftKey: true }, scope)).toEqual({ kind: 'jump_to_edge', edge: 'out' });
      expect(key('KeyM', {}, scope)).toEqual({ kind: 'toggle_mute' });
      for (const [code, mode] of zoom) {
        expect(key(code, {}, scope)).toEqual({ kind: 'zoom_timeline', mode });
        expect(key(code, { targetKind: 'interactive' }, scope)).toBeNull();
      }
    }
  });

  test('Home and End seek in the popup and select clips in the workbench', () => {
    expect(key('Home')).toEqual({ kind: 'seek_bound', to: 'start' });
    expect(key('End')).toEqual({ kind: 'seek_bound', to: 'end' });
    expect(key('Home', {}, 'workbench')).toEqual({
      kind: 'select_clip',
      to: 'first',
      extend: false,
    });
    expect(key('End', {}, 'workbench')).toEqual({ kind: 'select_clip', to: 'last', extend: false });
    expect(key('Home', { targetKind: 'interactive' })).toBeNull();
  });

  test('stay quiet while composing, in text fields and with modifiers', () => {
    const keys = [
      ['KeyB', {}],
      ['KeyI', { shiftKey: true }],
      ['KeyO', { shiftKey: true }],
      ['KeyM', {}],
      ['Home', {}],
      ['End', {}],
      ...zoom.map(([code]) => [code, {}]),
    ];
    for (const [code, more] of keys) {
      for (const scope of ['quick', 'workbench']) {
        for (const blocked of [
          { isComposing: true },
          { keyCode: 229 },
          { targetKind: 'text_input' },
          { metaKey: true },
          { ctrlKey: true },
          { altKey: true },
        ]) {
          expect(key(code, { ...more, ...blocked }, scope), `${code} ${scope}`).toBeNull();
        }
      }
    }
  });
});

describe('range undo and redo, and send and advance', () => {
  const key = (code, more = {}, scope = 'quick', os = 'windows') =>
    resolveShortcut({ ...baseKey, code, ...more }, scope, os);
  const undoKeys = [
    ['windows', 'KeyZ', { ctrlKey: true }, 'undo'],
    ['windows', 'KeyZ', { ctrlKey: true, shiftKey: true }, 'redo'],
    ['windows', 'KeyY', { ctrlKey: true }, 'redo'],
    ['macos', 'KeyZ', { metaKey: true }, 'undo'],
    ['macos', 'KeyZ', { metaKey: true, shiftKey: true }, 'redo'],
  ];

  test('undo and redo work in the popup', () => {
    for (const [os, code, more, kind] of undoKeys) {
      expect(key(code, more, 'quick', os)).toEqual({ kind });
      expect(key(code, more, 'workbench', os)).toEqual({ kind });
    }
    expect(key('KeyY', { metaKey: true }, 'quick', 'macos')).toBeNull();
  });

  test('leave the undo of text fields and of input methods alone', () => {
    for (const [os, code, more] of undoKeys) {
      for (const blocked of [
        { targetKind: 'text_input' },
        { isComposing: true },
        { keyCode: 229 },
        { altKey: true },
      ]) {
        expect(key(code, { ...more, ...blocked }, 'quick', os)).toBeNull();
      }
    }
  });

  test('Shift+W sends and advances in the popup only', () => {
    expect(key('KeyW', { shiftKey: true })).toEqual({ kind: 'send_to_workbench', advance: true });
    expect(key('KeyW')).toEqual({ kind: 'send_to_workbench' });
    expect(key('KeyW', { shiftKey: true }, 'workbench')).toBeNull();
    for (const blocked of [
      { targetKind: 'text_input' },
      { isComposing: true },
      { keyCode: 229 },
      { ctrlKey: true },
      { metaKey: true },
      { altKey: true },
    ]) {
      expect(key('KeyW', { shiftKey: true, ...blocked })).toBeNull();
    }
  });

  test('the next range follows the sent one with the same length', () => {
    expect(nextRangeAfterSend(1000, 4000, 60_000)).toEqual({ inMs: 4000, outMs: 7000 });
  });

  test('the next range stops at the end of the video', () => {
    expect(nextRangeAfterSend(0, 40_000, 60_000)).toEqual({ inMs: 40_000, outMs: 60_000 });
    expect(nextRangeAfterSend(0, 59_500, 60_000)).toEqual({ inMs: 59_500, outMs: 60_000 });
  });

  test('there is no next range with less than 500 ms left', () => {
    expect(nextRangeAfterSend(0, 59_501, 60_000)).toBeNull();
    expect(nextRangeAfterSend(0, 60_000, 60_000)).toBeNull();
  });
});

describe('copying the transcript', () => {
  const cue = (start_ms, text) => ({ start_ms, end_ms: start_ms + 1000, text });

  test('writes one line per cue with its time', () => {
    expect(
      formatTranscriptText([cue(0, 'first'), cue(65_900, 'second'), cue(3_600_000, 'x')]),
    ).toBe('0:00 first\n1:05 second\n1:00:00 x');
  });

  test('keeps each cue on one clean line', () => {
    expect(formatTranscriptText([cue(1000, '  a\r\n b\tc\u202e  ')])).toBe('0:01 a b c');
  });

  test('leaves out blank cues', () => {
    expect(formatTranscriptText([cue(0, '  '), cue(1000, 'said'), cue(2000, '\n')])).toBe(
      '0:01 said',
    );
    expect(formatTranscriptText([cue(0, '')])).toBe('');
    expect(formatTranscriptText([])).toBe('');
  });
});

describe('heatmap peak key', () => {
  const key = (more = {}, scope = 'quick', os = 'windows') =>
    resolveShortcut({ ...baseKey, code: 'KeyH', ...more }, scope, os);

  test('H jumps to a peak in the quick view only', () => {
    for (const os of ['windows', 'macos']) {
      expect(key({}, 'quick', os)).toEqual({ kind: 'jump_heatmap_peak', direction: 1 });
      expect(key({ shiftKey: true }, 'quick', os)).toEqual({
        kind: 'jump_heatmap_peak',
        direction: -1,
      });
      expect(key({ shiftKey: true }, 'workbench', os)).toBeNull();
      expect(key({}, 'workbench', os)).toBeNull();
    }
  });

  test('not while typing, composing or on a control, and not with a modifier', () => {
    for (const blocked of [
      { isComposing: true },
      { keyCode: 229 },
      { targetKind: 'text_input' },
      { targetKind: 'interactive' },
      { ctrlKey: true },
      { metaKey: true },
      { altKey: true },
    ]) {
      expect(key(blocked)).toBeNull();
      expect(key({ ...blocked, shiftKey: true })).toBeNull();
    }
  });
});

describe('chapter jump keys', () => {
  const key = (code, more = {}, scope = 'quick', os = 'windows') =>
    resolveShortcut({ ...baseKey, code, ...more }, scope, os);
  const keys = [
    ['PageUp', -1],
    ['PageDown', 1],
  ];

  test('PageUp and PageDown in both views on both systems', () => {
    for (const os of ['windows', 'macos']) {
      for (const scope of ['quick', 'workbench']) {
        for (const [code, direction] of keys) {
          const action = { kind: 'jump_chapter', direction };
          expect(key(code, {}, scope, os)).toEqual(action);
          expect(key(code, { targetKind: 'button' }, scope, os)).toEqual(action);
        }
      }
    }
  });

  test('not while typing, composing or on a control, and not with a modifier', () => {
    for (const blocked of [
      { isComposing: true },
      { keyCode: 229 },
      { targetKind: 'text_input' },
      { targetKind: 'interactive' },
      { shiftKey: true },
      { ctrlKey: true },
      { metaKey: true },
      { altKey: true },
    ]) {
      for (const [code] of keys) {
        expect(key(code, blocked)).toBeNull();
        expect(key(code, blocked, 'workbench')).toBeNull();
      }
    }
  });
});

describe('the previous heatmap peak', () => {
  const point = (start_ms, value_milli) => ({ start_ms, end_ms: start_ms + 10_000, value_milli });
  const points = [point(0, 100), point(10_000, 900), point(20_000, 100), point(30_000, 800)];

  test('goes back, past the peak just landed on, and wraps', () => {
    expect(prevHeatmapPeak(points, 45_000)?.start_ms).toBe(30_000);
    expect(prevHeatmapPeak(points, 30_000)?.start_ms).toBe(10_000);
    expect(prevHeatmapPeak(points, 30_500)?.start_ms).toBe(10_000);
    expect(prevHeatmapPeak(points, 30_501)?.start_ms).toBe(30_000);
    expect(prevHeatmapPeak(points, 10_400)?.start_ms).toBe(30_000);
    expect(prevHeatmapPeak(points, 0)?.start_ms).toBe(30_000);
    expect(prevHeatmapPeak([], 0)).toBeNull();
    expect(prevHeatmapPeak(points, Number.NaN)).toBeNull();
  });
});

describe('the adjacent chapter', () => {
  const chapter = (start_ms) => ({ title: 'c', start_ms, end_ms: start_ms + 10_000 });
  const chapters = [chapter(20_000), chapter(0), chapter(10_000)];

  test('forward', () => {
    expect(adjacentChapterStart(chapters, 0, 1)).toBe(10_000);
    expect(adjacentChapterStart(chapters, 9_749, 1)).toBe(10_000);
    expect(adjacentChapterStart(chapters, 9_750, 1)).toBe(20_000);
    expect(adjacentChapterStart(chapters, 20_000, 1)).toBeNull();
  });

  test('back to the start of this chapter, and within its first 1.5 s to the one before', () => {
    expect(adjacentChapterStart(chapters, 15_000, -1)).toBe(10_000);
    expect(adjacentChapterStart(chapters, 11_501, -1)).toBe(10_000);
    expect(adjacentChapterStart(chapters, 11_500, -1)).toBe(0);
    expect(adjacentChapterStart(chapters, 9_900, -1)).toBe(0);
    expect(adjacentChapterStart(chapters, 500, -1)).toBeNull();
    expect(adjacentChapterStart([chapter(5_000)], 1_000, -1)).toBeNull();
    expect(adjacentChapterStart([], 1_000, -1)).toBeNull();
    expect(adjacentChapterStart([], 1_000, 1)).toBeNull();
  });
});
