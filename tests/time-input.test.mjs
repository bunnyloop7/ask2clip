import { describe, expect, test } from 'vitest';
import { isTimeEdit, resolveTimeInput } from '../packages/core/src';

const base = { edge: 'out', inMs: 10_000, outMs: 20_000, durationMs: 600_000 };
const start = (text, over) => resolveTimeInput(text, { ...base, edge: 'in', ...over });
const end = (text, over) => resolveTimeInput(text, { ...base, ...over });

describe('relative time input', () => {
  test('moves the edited time from where it was', () => {
    expect(end('+5')).toEqual({ inMs: 10_000, outMs: 25_000 });
    expect(start('-0.5')).toEqual({ inMs: 9_500, outMs: 20_000 });
    expect(end('+1:30')).toEqual({ inMs: 10_000, outMs: 110_000 });
    expect(end(' +500ms ')).toEqual({ inMs: 10_000, outMs: 20_500 });
    expect(end('+5s')).toEqual({ inMs: 10_000, outMs: 25_000 });
    expect(end('-2.5 s')).toEqual({ inMs: 10_000, outMs: 17_500 });
  });

  test('reads full-width signs, digits and the minus sign', () => {
    expect(end('＋５')).toEqual({ inMs: 10_000, outMs: 25_000 });
    expect(start('－０．５')).toEqual({ inMs: 9_500, outMs: 20_000 });
    expect(start('−1')).toEqual({ inMs: 9_000, outMs: 20_000 });
    expect(end('＝３０')).toEqual({ inMs: 10_000, outMs: 40_000 });
  });

  test('sets the length of the range with =', () => {
    expect(end('=30')).toEqual({ inMs: 10_000, outMs: 40_000 });
    expect(end('=1:00')).toEqual({ inMs: 10_000, outMs: 70_000 });
    expect(start('=5')).toEqual({ inMs: 15_000, outMs: 20_000 });
  });

  test('keeps the limits of the handles and never moves the other edge', () => {
    expect(start('-60')).toEqual({ inMs: 0, outMs: 20_000 });
    expect(start('=30')).toEqual({ inMs: 0, outMs: 20_000 });
    expect(start('+60')).toEqual({ inMs: 19_500, outMs: 20_000 });
    expect(end('-60')).toEqual({ inMs: 10_000, outMs: 10_500 });
    expect(end('=0')).toEqual({ inMs: 10_000, outMs: 10_500 });
    expect(end('+1:00:00')).toEqual({ inMs: 10_000, outMs: 600_000 });
    expect(end('=2:00', { maxClipMs: 60_000 })).toEqual({ inMs: 10_000, outMs: 70_000 });
    expect(start('-2:00', { inMs: 100_000, outMs: 110_000, maxClipMs: 60_000 })).toEqual({
      inMs: 50_000,
      outMs: 110_000,
    });
  });

  test('leaves absolute times and unreadable text alone', () => {
    for (const text of ['12', '1:00', '', '+', '=', '+abc', '+1.5ms', '+-5', '=-5', '+1:00s']) {
      expect(end(text), text).toBeNull();
    }
    expect(end('+5', { inMs: null })).toBeNull();
    expect(start('+5', { outMs: null })).toBeNull();
  });

  test('knows which texts change the value that was there', () => {
    for (const text of ['+', '-1', ' =30', '＋', '－', '−', '＝']) {
      expect(isTimeEdit(text), text).toBe(true);
    }
    for (const text of ['', '1', '0:05', 'a+1']) {
      expect(isTimeEdit(text), text).toBe(false);
    }
  });
});
