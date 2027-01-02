import * as fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import {
  adjacentPin,
  MAX_BOARD_CLIP_MS,
  MAX_PINS_PER_VIDEO,
  MIN_CLIP_MS,
  pinsToBoardClips,
  resolveShortcut,
  togglePin,
} from '../packages/core/src/index.ts';

describe('N-07: moment pins on the timeline', () => {
  test('toggles pins sorted ascending, removes nearby pins, and enforces 100-pin limit', () => {
    const r1 = togglePin([], 15_000, 60_000);
    expect(r1).toEqual({ pins: [15_000], action: 'added', atMs: 15_000 });

    const r2 = togglePin(r1.pins, 5_000, 60_000);
    expect(r2).toEqual({ pins: [5_000, 15_000], action: 'added', atMs: 5_000 });

    // Within 500ms tolerance removes the existing pin instead of duplicating.
    const r3 = togglePin(r2.pins, 15_400, 60_000);
    expect(r3).toEqual({ pins: [5_000], action: 'removed', atMs: 15_000 });

    // Clamps outside video duration.
    const r4 = togglePin([], 999_999, 60_000);
    expect(r4).toEqual({ pins: [60_000], action: 'added', atMs: 60_000 });

    // Enforces MAX_PINS_PER_VIDEO cap.
    const full = Array.from({ length: MAX_PINS_PER_VIDEO }, (_, i) => i * 2_000);
    const blocked = togglePin(full, 500_000, 600_000);
    expect(blocked.action).toBe('full');
    expect(blocked.pins).toHaveLength(MAX_PINS_PER_VIDEO);
  });

  test('cycles forward and backward across pins with tolerance at the current pin', () => {
    const pins = [10_000, 25_000, 40_000];
    expect(adjacentPin(pins, 0, 1)).toBe(10_000);
    expect(adjacentPin(pins, 10_000, 1)).toBe(25_000);
    expect(adjacentPin(pins, 40_000, 1)).toBe(10_000);
    expect(adjacentPin(pins, 40_000, -1)).toBe(25_000);
    expect(adjacentPin(pins, 10_100, -1)).toBe(40_000);
    expect(adjacentPin([], 10_000, 1)).toBeNull();
  });

  test('converts pins into contiguous board clips respecting min/max clip limits', () => {
    expect(pinsToBoardClips([30_000, 10_000], 60_000)).toEqual([
      { in_ms: 10_000, out_ms: 30_000, label: '' },
      { in_ms: 30_000, out_ms: 60_000, label: '' },
    ]);

    // Pin too close to the next pin (< 500ms) skips the tiny gap.
    expect(pinsToBoardClips([10_000, 10_300, 20_000], 30_000)).toEqual([
      { in_ms: 10_300, out_ms: 20_000, label: '' },
      { in_ms: 20_000, out_ms: 30_000, label: '' },
    ]);

    // Segments longer than 30 min are split automatically.
    const longClips = pinsToBoardClips([0], MAX_BOARD_CLIP_MS * 2 + 10_000);
    expect(longClips.length).toBe(3);
    for (const clip of longClips) {
      expect(clip.out_ms - clip.in_ms).toBeGreaterThanOrEqual(MIN_CLIP_MS);
      expect(clip.out_ms - clip.in_ms).toBeLessThanOrEqual(MAX_BOARD_CLIP_MS);
    }
  });

  test('property: pinsToBoardClips always emits valid non-overlapping clips inside duration', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: MIN_CLIP_MS, max: 3_600_000 }),
        fc.array(fc.integer({ min: 0, max: 3_600_000 }), { maxLength: 30 }),
        (durationMs, rawPins) => {
          const clips = pinsToBoardClips(rawPins, durationMs);
          for (let i = 0; i < clips.length; i += 1) {
            const clip = clips[i];
            expect(clip.in_ms).toBeGreaterThanOrEqual(0);
            expect(clip.out_ms).toBeLessThanOrEqual(durationMs);
            expect(clip.out_ms - clip.in_ms).toBeGreaterThanOrEqual(MIN_CLIP_MS);
            expect(clip.out_ms - clip.in_ms).toBeLessThanOrEqual(MAX_BOARD_CLIP_MS);
            if (i > 0) expect(clip.in_ms).toBeGreaterThanOrEqual(clips[i - 1].out_ms);
          }
        },
      ),
    );
  });
});

describe('N-07 & N-08 shortcuts', () => {
  const press = (code, extra = {}, scope = 'quick', os = 'windows') =>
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
      os,
    );

  test('maps K, G / Shift+G, and Y without breaking Windows Ctrl+Y redo or input guards', () => {
    for (const scope of ['quick', 'workbench']) {
      expect(press('KeyK', {}, scope)).toEqual({ kind: 'toggle_pin' });
      expect(press('KeyG', {}, scope)).toEqual({ kind: 'jump_pin', direction: 1 });
      expect(press('KeyG', { shiftKey: true }, scope)).toEqual({ kind: 'jump_pin', direction: -1 });
      expect(press('KeyY', {}, scope)).toEqual({ kind: 'copy_time_link' });
      expect(press('KeyY', { ctrlKey: true }, scope, 'windows')).toEqual({ kind: 'redo' });
    }
    expect(press('KeyK', { targetKind: 'text_input' })).toBeNull();
    expect(press('KeyG', { targetKind: 'interactive' })).toBeNull();
    expect(press('KeyY', { isComposing: true })).toBeNull();
    expect(press('KeyY', { targetKind: 'text_input' })).toBeNull();
  });
});
