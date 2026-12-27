import * as fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import {
  followTimelinePosition,
  fullTimelineView,
  MIN_TIMELINE_SPAN_MS,
  panTimeline,
  resolveShortcut,
  slipTimelineRange,
  stepFrameMs,
  TARGET_SIZES,
  targetSizeMaxMs,
  timelineViewOfRange,
  zoomTimeline,
} from '../packages/core/src';

const HOUR = 3_600_000;

describe('timeline zoom', () => {
  test('keeps the point under the pointer in place', () => {
    const view = zoomTimeline(fullTimelineView(HOUR), HOUR, 900_000, 4);
    expect(view.endMs - view.startMs).toBeCloseTo(HOUR / 4);
    expect((900_000 - view.startMs) / (view.endMs - view.startMs)).toBeCloseTo(0.25);
    expect(zoomTimeline(view, HOUR, 900_000, 1 / 4)).toEqual(fullTimelineView(HOUR));
  });

  test('never leaves the video', () => {
    const duration = fc.integer({ min: 1, max: 12 * HOUR });
    const steps = fc.array(
      fc.record({
        kind: fc.constantFrom('zoom', 'pan'),
        at: fc.double({ min: 0, max: 1, noNaN: true }),
        amount: fc.double({ min: 0.05, max: 20, noNaN: true }),
      }),
      { maxLength: 20 },
    );
    fc.assert(
      fc.property(duration, steps, (durationMs, moves) => {
        let view = fullTimelineView(durationMs);
        for (const { kind, at, amount } of moves) {
          view =
            kind === 'zoom'
              ? zoomTimeline(view, durationMs, at * durationMs, amount)
              : panTimeline(view, durationMs, (at - 0.5) * amount * durationMs);
          const span = view.endMs - view.startMs;
          expect(view.startMs).toBeGreaterThanOrEqual(0);
          expect(view.endMs).toBeLessThanOrEqual(durationMs + 1e-3);
          expect(span).toBeGreaterThanOrEqual(Math.min(durationMs, MIN_TIMELINE_SPAN_MS) - 1e-3);
        }
      }),
    );
  });

  test('shows a clip with room on both sides', () => {
    const view = timelineViewOfRange(600_000, 640_000, HOUR);
    expect(view).toEqual({ startMs: 595_000, endMs: 645_000 });
    expect(timelineViewOfRange(0, 1_000, HOUR)).toEqual({ startMs: 0, endMs: 2_000 });
    expect(timelineViewOfRange(0, 500, 1_500)).toEqual({ startMs: 0, endMs: 1_500 });
  });

  test('follows playback and jumps, but not while looking elsewhere', () => {
    const view = { startMs: 100_000, endMs: 110_000 };
    const follow = (previous, current) => followTimelinePosition(view, HOUR, previous, current);
    expect(follow(105_000, 105_250)).toBe(view);
    expect(follow(109_900, 110_150).startMs).toBeCloseTo(109_150);
    expect(follow(300_000, 300_250)).toBe(view);
    expect(follow(300_000, 500_000).startMs).toBeCloseTo(499_000);
  });
});

describe('frame steps', () => {
  test('every step reaches the next frame, and back again', () => {
    for (const fpsMilli of [23_976, 24_000, 25_000, 29_970, 30_000, 50_000, 59_940, 60_000]) {
      const frameAt = (ms) => Math.floor((ms * fpsMilli) / 1_000_000 + 1e-6);
      let ms = 0;
      for (let frame = 1; frame <= 500; frame += 1) {
        ms = stepFrameMs(ms, fpsMilli, 1, HOUR);
        expect(frameAt(ms)).toBe(frame);
      }
      for (let frame = 499; frame >= 0; frame -= 1) {
        ms = stepFrameMs(ms, fpsMilli, -1, HOUR);
        expect(frameAt(ms)).toBe(frame);
      }
      expect(ms).toBe(0);
    }
  });

  test('stays inside the video and works without a known rate', () => {
    expect(stepFrameMs(0, 30_000, -1, 10_000)).toBe(0);
    expect(stepFrameMs(9_990, 30_000, 1, 10_000)).toBe(10_000);
    expect(stepFrameMs(1_000, null, 1, 10_000)).toBe(1_034);
  });

  test('uses the plain comma and period keys', () => {
    const press = (code, extra = {}) =>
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
        'quick',
        'windows',
      );
    expect(press('Comma')).toEqual({ kind: 'step_frame', delta: -1 });
    expect(press('Period')).toEqual({ kind: 'step_frame', delta: 1 });
    expect(press('Period', { shiftKey: true })).toEqual({ kind: 'step_playback_rate', delta: 1 });
    expect(press('Comma', { targetKind: 'text_input' })).toBeNull();
    expect(press('Comma', { ctrlKey: true })).toBeNull();
  });
});

test('the longest clip grows with the file size', () => {
  expect(TARGET_SIZES.map((size) => targetSizeMaxMs(size.value))).toEqual([
    360_000, 900_000, 1_800_000,
  ]);
});

describe('timeline range slip', () => {
  test('shifts a range while preserving exact span and video bounds', () => {
    expect(slipTimelineRange(10_000, 25_000, 5_000, 60_000)).toEqual({
      inMs: 15_000,
      outMs: 30_000,
    });
    expect(slipTimelineRange(10_000, 25_000, -50_000, 60_000)).toEqual({
      inMs: 0,
      outMs: 15_000,
    });
    expect(slipTimelineRange(10_000, 25_000, 90_000, 60_000)).toEqual({
      inMs: 45_000,
      outMs: 60_000,
    });
  });

  test('always preserves span inside [0, durationMs]', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 500, max: HOUR }),
        fc.integer({ min: 0, max: HOUR }),
        fc.integer({ min: 0, max: HOUR }),
        fc.integer({ min: -HOUR, max: HOUR }),
        (durationMs, a, b, deltaMs) => {
          const inMs = Math.min(a, b) % durationMs;
          const outMs = Math.min(durationMs, inMs + Math.max(500, Math.abs(a - b) % durationMs));
          const shifted = slipTimelineRange(inMs, outMs, deltaMs, durationMs);
          expect(shifted.inMs).toBeGreaterThanOrEqual(0);
          expect(shifted.outMs).toBeLessThanOrEqual(durationMs);
          expect(shifted.outMs - shifted.inMs).toBe(outMs - inMs);
        },
      ),
    );
  });
});
