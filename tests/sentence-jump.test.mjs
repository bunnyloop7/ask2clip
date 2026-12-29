import { describe, expect, test } from 'vitest';
import {
  MESSAGES,
  pauseSpeechStarts,
  resolveShortcut,
  sentenceStartFrom,
  snapRangeToSilences,
} from '../packages/core/src';

describe('jumping from sentence to sentence', () => {
  const starts = [2000, 6000, 10_000];
  const next = (at, from = starts) => sentenceStartFrom(from, at, 1);
  const previous = (at, from = starts) => sentenceStartFrom(from, at, -1);

  test('goes to the neighbouring start from between two', () => {
    expect(next(4000)).toBe(6000);
    expect(previous(8000)).toBe(6000);
  });

  test('goes on from a start, also from 50 ms around it', () => {
    expect(next(6000)).toBe(10_000);
    expect(next(5950)).toBe(10_000);
    expect(next(5949)).toBe(6000);
    expect(previous(6000)).toBe(2000);
    expect(previous(5950)).toBe(2000);
  });

  test('goes back to the start of this sentence, or to the one before within 1.5 s', () => {
    expect(previous(7500)).toBe(2000);
    expect(previous(7501)).toBe(6000);
  });

  test('has nothing before the first and after the last start', () => {
    expect(next(0)).toBe(2000);
    expect(previous(0)).toBeNull();
    expect(previous(3000)).toBeNull();
    expect(previous(4000)).toBe(2000);
    expect(next(10_000)).toBeNull();
    expect(next(15_000)).toBeNull();
    expect(previous(15_000)).toBe(10_000);
  });

  test('has nothing without starts', () => {
    expect(next(0, [])).toBeNull();
    expect(previous(5000, [])).toBeNull();
  });

  test('takes unsorted and doubled starts', () => {
    const from = [10_000, 2000, 6000, 6000, 2000];
    expect(next(2000, from)).toBe(6000);
    expect(next(6000, from)).toBe(10_000);
    expect(previous(6000, from)).toBe(2000);
    expect(previous(6000, [2000, 5980, 6000])).toBe(2000);
  });

  test('finds speech after a pause where snapping puts a start', () => {
    const coverage = { start_ms: 0, end_ms: 10_000 };
    const silences = [
      { start_ms: 1000, end_ms: 2000 },
      { start_ms: 5000, end_ms: 5100 },
      { start_ms: 9000, end_ms: 10_000 },
    ];
    expect(pauseSpeechStarts(silences, coverage)).toEqual([1920, 5050]);
    expect(snapRangeToSilences(silences, 2300, 8000, 10_000, coverage)?.inMs).toBe(1920);
    expect(pauseSpeechStarts([], coverage)).toEqual([]);
  });

  test('has N and Shift+N in both windows', () => {
    const key = (scope, extra = {}) =>
      resolveShortcut(
        {
          code: 'KeyN',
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
      expect(key(scope)).toEqual({ kind: 'jump_sentence', direction: 1 });
      expect(key(scope, { shiftKey: true })).toEqual({ kind: 'jump_sentence', direction: -1 });
      expect(key(scope, { targetKind: 'button' })).toEqual({
        kind: 'jump_sentence',
        direction: 1,
      });
      expect(key(scope, { targetKind: 'text_input' })).toBeNull();
      expect(key(scope, { isComposing: true })).toBeNull();
      expect(key(scope, { ctrlKey: true })).toBeNull();
    }
    for (const messages of Object.values(MESSAGES)) {
      expect(messages.shortcutSentence).toBeTruthy();
      expect(messages.sentenceNone).toBeTruthy();
    }
  });
});
