import { readFileSync } from 'node:fs';
import { describe, expect, test } from 'vitest';
import {
  canonicalVideoUrl,
  outputLengthMs,
  rangeSummary,
  SAVED_FADES_MS,
  SAVED_SPEEDS,
  savedFade,
  savedSpeed,
  speedLabel,
  supportedLinks,
} from '../packages/core/src';

describe('speed of the saved clip', () => {
  test('offers the speeds by which sound can be changed in one step', () => {
    expect(SAVED_SPEEDS).toEqual([50, 75, 100, 125, 150, 200]);
    expect(SAVED_SPEEDS.map(speedLabel)).toEqual(['0.5x', '0.75x', '1x', '1.25x', '1.5x', '2x']);
  });

  // The same numbers as in the tests of `Speed::output_length`.
  test('says how long the saved file is', () => {
    expect(outputLengthMs(5000, 200)).toBe(2500);
    expect(outputLengthMs(5000, 50)).toBe(10_000);
    expect(outputLengthMs(1000, 150)).toBe(667);
    expect(outputLengthMs(1, 75)).toBe(1);
    expect(outputLengthMs(5000, 100)).toBe(5000);
  });

  test('a fast cut keeps the speed of the source', () => {
    expect(savedSpeed('video', 'fast', 200)).toBe(100);
    expect(savedSpeed('video', 'precise', 200)).toBe(200);
    for (const format of ['gif', 'm4a', 'mp3']) {
      expect(savedSpeed(format, 'fast', 50)).toBe(50);
    }
  });

  test('only what is encoded again can fade', () => {
    expect(SAVED_FADES_MS).toEqual([0, 500, 1000]);
    expect(savedFade('video', 'precise', 500)).toBe(500);
    expect(savedFade('video', 'fast', 500)).toBe(0);
    for (const format of ['m4a', 'mp3']) expect(savedFade(format, 'fast', 1000)).toBe(1000);
    for (const format of ['gif', 'png']) expect(savedFade(format, 'precise', 1000)).toBe(0);
  });

  test('writes the length of the result at another speed', () => {
    expect(rangeSummary(41_000, 46_000, 200)).toBe('0:41.000 – 0:46.000 · 0:02.500 at 2x');
    expect(rangeSummary(41_000, 46_000, 50, '{speed} / {length}')).toBe(
      '0:41.000 – 0:46.000 · 0.5x / 0:10.000',
    );
    expect(rangeSummary(41_000, 46_000, 100)).toBe('0:41.000 – 0:46.000 · 0:05.000');
    expect(rangeSummary(null, 46_000, 200)).toBe('—');
  });
});

describe('several links', () => {
  const vectors = JSON.parse(
    readFileSync(new URL('fixtures/vectors/url.json', import.meta.url), 'utf8'),
  );

  test('knows the same addresses as the Rust side', () => {
    for (const { input, canonical } of vectors) {
      expect(canonicalVideoUrl(input), input).toBe(canonical);
    }
  });

  test('counts only supported links, each video once', () => {
    const text = [
      'https://example.com/page',
      'https://youtu.be/dQw4w9WgXcQ?t=5',
      '# a comment',
      'https://www.youtube.com/watch?v=dQw4w9WgXcQ',
      'some words',
      '  https://x.com/user/status/20  ',
    ].join('\r\n');
    expect(supportedLinks(text)).toEqual([
      'https://youtu.be/dQw4w9WgXcQ?t=5',
      'https://x.com/user/status/20',
    ]);
    expect(supportedLinks('https://example.com/a\nhttps://example.com/b')).toEqual([]);
    expect(supportedLinks('')).toEqual([]);
  });

  test('takes status and statuses of one post as one video', () => {
    const text = 'https://x.com/user/statuses/20\nhttps://x.com/user/status/20';
    expect(supportedLinks(text)).toEqual(['https://x.com/user/statuses/20']);
  });

  test('counts more links than can be handed over', () => {
    const text = Array.from({ length: 12 }, (_, i) => `https://x.com/user/status/${i + 1}`);
    expect(supportedLinks(text.join('\n'))).toHaveLength(12);
  });
});
