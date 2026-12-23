import { readFileSync } from 'node:fs';
import * as fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import { formatTime, frameCount, outputSize, parseTime, sampleAt } from '../packages/core/src';

// `crates/core/tests/vectors.rs` checks the same files.
const vectors = (name) =>
  JSON.parse(readFileSync(new URL(`fixtures/vectors/${name}.json`, import.meta.url), 'utf8'));
const { frames, timelines } = vectors('time');
const rates = timelines.slice(0, 8).map(({ num, den }) => ({ num, den }));

describe('shared vectors', () => {
  test('frames', () => {
    for (const { length_ms, frames: expected, ...rate } of frames) {
      expect(frameCount(length_ms, rate), `${length_ms} ms at ${rate.num}`).toBe(expected);
    }
  });

  test('samples at the end of every clip', () => {
    for (const { lengths_ms, samples_at_end, ...rate } of timelines) {
      let total = 0;
      const samples = lengths_ms.map((length) => {
        total += frameCount(length, rate);
        return sampleAt(total, rate);
      });
      expect(samples).toEqual(samples_at_end);
    }
  });

  test('output sizes', () => {
    for (const { ratio, short_edge, size } of vectors('size')) {
      expect(outputSize(ratio, short_edge), `${ratio} ${short_edge}`).toEqual(size);
    }
  });
});

test('frames are never more than half a frame off', () => {
  const length = fc.integer({ min: 500, max: 360_000_000 });
  fc.assert(
    fc.property(length, fc.constantFrom(...rates), (ms, rate) => {
      const second = 1000n * BigInt(rate.den);
      const off = BigInt(frameCount(ms, rate)) * second - BigInt(ms) * BigInt(rate.num);
      return -second < 2n * off && 2n * off <= second;
    }),
  );
});

test.each([
  [0, '0:00.000'],
  [5250, '0:05.250'],
  [59_999, '0:59.999'],
  [60_000, '1:00.000'],
  [754_000, '12:34.000'],
  [3_599_999, '59:59.999'],
  [3_723_500, '1:02:03.500'],
  [360_000_000, '100:00:00.000'],
])('shows %i as %s', (ms, text) => {
  expect(formatTime(ms)).toBe(text);
});

test.each([
  ['0', 0],
  ['90', 90_000],
  ['1:30', 90_000],
  ['1:5', 65_000],
  ['90:00', 5_400_000],
  ['1:02:03', 3_723_000],
  ['1:02:03.500', 3_723_500],
  ['12.5', 12_500],
  ['12.05', 12_050],
  [' 1:30 ', 90_000],
  ['１：３０．５', 90_500],
])('reads "%s"', (text, ms) => {
  expect(parseTime(text)).toBe(ms);
});

test.each([
  '',
  ' ',
  ':30',
  '1:',
  '1::30',
  '1:60',
  '1:60:00',
  '1:2:3:4',
  '1:030',
  '1.',
  '.5',
  '1.2345',
  '1:30.5:10',
  '-1',
  '+1',
  '1e3',
  '0x10',
  '1,5',
  '1 30',
  '90s',
  '1:30\n2:30',
  '٣',
  '9'.repeat(400),
])('refuses "%s"', (text) => {
  expect(parseTime(text)).toBeNull();
});

test('a shown time reads back as the same time', () => {
  fc.assert(fc.property(fc.nat(), (ms) => parseTime(formatTime(ms)) === ms));
});

test('any text gives a whole number of milliseconds or nothing', () => {
  const text = fc.oneof(fc.string(), fc.stringMatching(/^[0-9:.０-９：．]{0,20}$/));
  fc.assert(
    fc.property(text, (input) => {
      const ms = parseTime(input);
      return ms === null || (Number.isSafeInteger(ms) && ms >= 0);
    }),
  );
});
