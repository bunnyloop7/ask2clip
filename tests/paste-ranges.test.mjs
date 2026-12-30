import { describe, expect, test } from 'vitest';
import {
  MAX_BOARD_CLIP_MS,
  MAX_BOARD_CLIPS,
  MAX_CLIP_LABEL_CHARS,
  parseChapterList,
  parseTimeRanges,
  pastedTimeRanges,
  rangeClips,
} from '../packages/core/src/index.ts';

const range = (inMs, outMs, label = '') => ({ inMs, outMs, label });
const one = (line) => parseTimeRanges(line)[0];

describe('time ranges in a pasted text', () => {
  test('one per line with its label', () => {
    expect(parseTimeRanges('12:05-13:40 the joke\n1:02:10 ~ 1:03:00')).toEqual([
      range(725_000, 820_000, 'the joke'),
      range(3_730_000, 3_780_000),
    ]);
  });

  test('every separator, with and without spaces', () => {
    const separators = [
      '-',
      '–',
      '—',
      '~',
      '〜',
      '～',
      '→',
      '->',
      '-->',
      'to',
      '부터',
      'から',
      '到',
      '至',
      '/',
    ];
    for (const separator of separators) {
      for (const text of [`1:00${separator}2:00`, `1:00 ${separator} 2:00`]) {
        expect(one(text), text).toEqual(range(60_000, 120_000));
      }
    }
    expect(one('1:00\t2:00\tintro')).toEqual(range(60_000, 120_000, 'intro'));
    expect(parseTimeRanges('1:00 2:00')).toEqual([]);
  });

  test('milliseconds, hours, full-width digits and colons, SRT commas', () => {
    expect(one('0:01.5-1:02:03.250')).toEqual(range(1500, 3_723_250));
    expect(one('１：００～２：３０　웃긴 장면 ２')).toEqual(range(60_000, 150_000, '웃긴 장면 ２'));
    expect(one('00:01:02,500 --> 00:01:05,000')).toEqual(range(62_500, 65_000));
  });

  test('in the four languages', () => {
    expect(one('1:00 to 2:00 the answer')).toEqual(range(60_000, 120_000, 'the answer'));
    expect(one('1:00부터 2:00까지 농담')).toEqual(range(60_000, 120_000, '농담'));
    expect(one('1:00から2:00まで 冗談')).toEqual(range(60_000, 120_000, '冗談'));
    expect(one('1:00到2:00 笑话')).toEqual(range(60_000, 120_000, '笑话'));
    expect(one('1:00 至 2:00：笑話')).toEqual(range(60_000, 120_000, '笑話'));
  });

  test('bullets, numbering and brackets are not part of the range', () => {
    for (const line of [
      '- 1:00-2:00 x',
      '* 1:00-2:00 x',
      '• 1:00-2:00 x',
      '・1:00-2:00 x',
      '1. 1:00-2:00 x',
      '2) 1:00-2:00 x',
      '#3 1:00-2:00 x',
      '- #3: 1:00-2:00 x',
      '[1:00-2:00] x',
      '(1:00 - 2:00) x',
      '[1:00] - [2:00] x',
      '【1:00～2:00】x',
      '（1:00～2:00）x',
    ]) {
      expect(one(line), line).toEqual(range(60_000, 120_000, 'x'));
    }
  });

  test('separators around the label are removed and it is limited', () => {
    expect(one('1:00-2:00 : the end |')).toEqual(range(60_000, 120_000, 'the end'));
    expect(one('1:00-2:00 - (laughs)')).toEqual(range(60_000, 120_000, '(laughs)'));
    const long = one(`1:00-2:00 ${'웃'.repeat(300)}`);
    expect(Array.from(long.label)).toHaveLength(MAX_CLIP_LABEL_CHARS);
  });

  test('pure numbers need a colon on both sides or an s on both', () => {
    expect(one('12s-20s')).toEqual(range(12_000, 20_000));
    expect(one('12.5s to 20s hi')).toEqual(range(12_500, 20_000, 'hi'));
    for (const text of ['2024-2025', '1-2', '1:00-90', '90-2:00', '12s-20', '1:00-90s']) {
      expect(parseTimeRanges(text), text).toEqual([]);
    }
  });

  test('lines without a range, reversed and empty ranges are skipped', () => {
    expect(
      parseTimeRanges('notes\n2:00-1:00\n1:00-1:00\n1:00\n1:00-2:00:00:00\n3:00-4:00'),
    ).toEqual([range(180_000, 240_000)]);
  });

  test('SRT text takes the label from the lines below', () => {
    const srt = [
      '1',
      '00:00:01,000 --> 00:00:02,000',
      '<i>first</i> line',
      'second line',
      '',
      '2',
      '00:00:03,000 --> 00:00:04,000',
      '00:00:05,000 --> 00:00:06,000 own label',
      'not used',
      '',
      'loose text',
    ].join('\r\n');
    expect(parseTimeRanges(srt)).toEqual([
      range(1000, 2000, 'first line second line'),
      range(3000, 4000),
      range(5000, 6000, 'own label'),
    ]);
    // Without the arrow, the next line is a note of its own.
    expect(parseTimeRanges('1:00-2:00\nbuy milk')).toEqual([range(60_000, 120_000)]);
  });

  test('at most 200 ranges', () => {
    const text = Array.from({ length: 250 }, (_, i) => `${i}:00-${i}:30`).join('\n');
    expect(parseTimeRanges(text)).toHaveLength(200);
  });

  test('an address wins over times in the same text', () => {
    expect(pastedTimeRanges('1:00-2:00')).toHaveLength(1);
    expect(pastedTimeRanges('https://youtu.be/EXAMPLE0001\n1:00-2:00')).toEqual([]);
  });
});

describe('ranges that become clips of a video', () => {
  const clip = (in_ms, out_ms, label = '') => ({ in_ms, out_ms, label });

  test('cut at the end of the video or left out', () => {
    const ranges = [range(1000, 5000, 'a'), range(9000, 20_000), range(9800, 12_000)];
    expect(rangeClips([...ranges, range(15_000, 16_000)], 10_000)).toEqual([
      clip(1000, 5000, 'a'),
      clip(9000, 10_000),
    ]);
  });

  test('too short ones are left out, long ones split and equal ones kept once', () => {
    expect(rangeClips([range(0, 400), range(0, 1000), range(0, 1000)], 10_000)).toEqual([
      clip(0, 1000),
    ]);
    const parts = rangeClips([range(0, MAX_BOARD_CLIP_MS + 2000, 'long')], 4 * MAX_BOARD_CLIP_MS);
    expect(parts.map((part) => part.label)).toEqual(['long (1/2)', 'long (2/2)']);
  });
});

describe('a chapter list with one time per line', () => {
  const list = '0:00 Intro\n1:23 Setup\n4:50 Demo';
  const chapters = [
    range(0, 83_000, 'Intro'),
    range(83_000, 290_000, 'Setup'),
    range(290_000, 600_000, 'Demo'),
  ];

  test('each chapter ends where the next starts, the last at the end of the video', () => {
    expect(parseChapterList(list, 600_000.9)).toEqual(chapters);
    expect(pastedTimeRanges(list, 600_000)).toEqual(chapters);
  });

  test('full-width digits, bullets, numbering, brackets, hours and milliseconds', () => {
    expect(parseChapterList('０：００　Intro\n１：２３：Setup\n４：５０ Demo', 600_000)).toEqual(
      chapters,
    );
    expect(parseChapterList('- [0:00] Intro\n2. (1:23) - Setup\n• 4:50 | Demo', 600_000)).toEqual(
      chapters,
    );
    expect(parseChapterList('Chapters\n\n00:00:00 — a\n0:10.500\n1:02:03 – c', 4_000_000)).toEqual([
      range(0, 10_500, 'a'),
      range(10_500, 3_723_000),
      range(3_723_000, 4_000_000, 'c'),
    ]);
  });

  test('explicit pairs win', () => {
    expect(pastedTimeRanges('0:00 Intro\n1:00-2:00 x\n4:50 Demo', 600_000)).toEqual([
      range(60_000, 120_000, 'x'),
    ]);
  });

  test('no chapters from numbered lists, years, one line or times out of order', () => {
    for (const text of [
      '1. Intro\n2. Body',
      '1 Intro\n2 Body',
      '2024 Summary\n2025 Summary',
      '0:00 Intro',
      '1:00 a\n0:30 b',
      '1:00 a\n1:00 b',
      '0:00 a\n2:00 b\n1:00 c',
      '2:00-1:00 a\n4:00-3:00 b',
      'meet at 1:00\nleave at 2:00',
      '1:00pm a\n2:00pm b',
    ]) {
      expect(parseChapterList(text, 600_000), text).toEqual([]);
    }
  });

  test('only times inside the video, and only with a known length', () => {
    expect(parseChapterList('0:00 a\n1:00 b\n20:00 c', 600_000)).toEqual([
      range(0, 60_000, 'a'),
      range(60_000, 600_000, 'b'),
    ]);
    for (const duration of [0, 499, Number.NaN, Number.POSITIVE_INFINITY]) {
      expect(parseChapterList(list, duration)).toEqual([]);
    }
    expect(pastedTimeRanges(list)).toEqual([]);
    expect(parseTimeRanges(list)).toEqual([]);
  });

  test('an address wins over a chapter list', () => {
    expect(pastedTimeRanges(`https://youtu.be/EXAMPLE0001\n${list}`, 600_000)).toEqual([]);
  });

  test('at most as many as the board holds', () => {
    const text = Array.from({ length: 250 }, (_, i) => `${i}:00 c`).join('\n');
    const ranges = parseChapterList(text, 20_000_000);
    expect(ranges).toHaveLength(MAX_BOARD_CLIPS);
    expect(ranges.at(-1)).toEqual(range(199 * 60_000, 200 * 60_000, 'c'));
  });
});
