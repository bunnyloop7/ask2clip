import { readFileSync } from 'node:fs';
import { describe, expect, test } from 'vitest';
import {
  buildAcceptProposalsOp,
  chapterClips,
  findOccurrences,
  isSearchablePhrase,
  MAX_BOARD_CLIPS,
  MAX_CLIP_LABEL_CHARS,
  occurrenceClips,
  planBoardAdd,
  rememberRange,
  rememberVideo,
} from '../packages/core/src/index.ts';

const cue = (start_ms, end_ms, text, words) => ({ start_ms, end_ms, text, words });
const word = (start_ms, end_ms, text) => ({ start_ms, end_ms, text });
const clipsOf = (cues, query, durationMs = 3_600_000) =>
  occurrenceClips(cues, findOccurrences(cues, query), durationMs);

describe('places where a phrase is said', () => {
  test('whole cues where there are no word times, also inside a longer word', () => {
    const cues = [cue(5000, 7000, 'Sorting algorithms'), cue(9000, 11_000, 'and more')];
    expect(findOccurrences(cues, 'algorithm')).toEqual([
      { startMs: 5000, endMs: 7000, clipInMs: 5000, clipOutMs: 7000, firstCue: 0, lastCue: 0 },
    ]);
  });

  test('across the border of two cues', () => {
    const cues = [cue(1000, 3000, 'we use machine'), cue(3000, 5000, 'learning here')];
    expect(findOccurrences(cues, 'machine  learning')).toMatchObject([
      { clipInMs: 1000, clipOutMs: 5000, firstCue: 0, lastCue: 1 },
    ]);
  });

  test('one second around the matched words', () => {
    const cues = [
      cue(10_000, 14_000, 'so today we begin', [
        word(10_000, 10_500, 'so'),
        word(10_500, 11_000, ' today'),
        word(11_000, 12_000, ' we'),
        word(12_000, 14_000, ' begin'),
      ]),
    ];
    expect(findOccurrences(cues, 'today we')).toMatchObject([
      { startMs: 10_500, endMs: 12_000, clipInMs: 9500, clipOutMs: 13_000 },
    ]);
  });

  test('every place in one cue', () => {
    expect(findOccurrences([cue(0, 1000, 'na na na')], 'na')).toHaveLength(3);
  });

  test('Korean keeps the space between cues', () => {
    const cues = [cue(0, 2000, '오늘은 검색'), cue(2000, 4000, '엔진 이야기')];
    expect(findOccurrences(cues, '검색 엔진')).toMatchObject([{ firstCue: 0, lastCue: 1 }]);
    expect(findOccurrences(cues, '검색엔진')).toEqual([]);
  });

  test('Japanese is joined without spaces, also over a line break', () => {
    const cues = [cue(0, 2000, '今日は東京'), cue(2000, 4000, 'タワーに\n行きます')];
    expect(findOccurrences(cues, '東京タワー')).toMatchObject([{ firstCue: 0, lastCue: 1 }]);
    expect(findOccurrences(cues, 'に行きます')).toMatchObject([{ firstCue: 1, lastCue: 1 }]);
  });

  test('case and full width do not matter', () => {
    const cues = [cue(0, 1000, 'ＧＰＴ is Great！　OK')];
    expect(findOccurrences(cues, 'gpt')).toHaveLength(1);
    expect(findOccurrences(cues, 'ＧＲＥＡＴ！ ok')).toHaveLength(1);
    expect(findOccurrences([cue(0, 1000, 'a　b')], 'A B')).toHaveLength(1);
    expect(findOccurrences([cue(0, 1000, 'ＡＢ　ＣＤ')], 'ab cd')).toHaveLength(1);
  });

  test('nothing for no match or a query that is too short', () => {
    const cues = [cue(0, 1000, 'abc 노래')];
    expect(findOccurrences(cues, 'zzz')).toEqual([]);
    expect(findOccurrences(cues, 'a')).toEqual([]);
    expect(findOccurrences(cues, '   ')).toEqual([]);
    expect(findOccurrences(cues, '노')).toHaveLength(1);
    expect(isSearchablePhrase('a ')).toBe(false);
    expect(isSearchablePhrase('ab')).toBe(true);
    expect(isSearchablePhrase('歌')).toBe(true);
  });
});

describe('clips of the places', () => {
  test('ranges that overlap or touch become one clip', () => {
    const cues = [
      cue(1000, 3000, 'go one'),
      cue(3000, 5000, 'go two'),
      cue(4000, 6000, 'go three'),
      cue(8000, 9000, 'go four'),
    ];
    expect(clipsOf(cues, 'go')).toEqual([
      { in_ms: 1000, out_ms: 6000, label: 'go one go two go three' },
      { in_ms: 8000, out_ms: 9000, label: 'go four' },
    ]);
  });

  test('limited to the video and at least 500 ms', () => {
    const words = [word(200, 300, 'hi'), word(9800, 9900, ' yo')];
    const cues = [cue(200, 9900, 'hi yo', words)];
    expect(clipsOf(cues, 'hi', 10_000)).toMatchObject([{ in_ms: 0, out_ms: 1300 }]);
    expect(clipsOf(cues, 'yo', 10_000)).toMatchObject([{ in_ms: 8800, out_ms: 10_000 }]);
    expect(clipsOf([cue(9900, 9950, 'end')], 'end', 10_000)).toMatchObject([
      { in_ms: 9500, out_ms: 10_000 },
    ]);
  });

  test('the label is cut to the limit', () => {
    const [clip] = clipsOf([cue(0, 1000, `key ${'가'.repeat(200)}`)], 'key');
    expect([...clip.label]).toHaveLength(MAX_CLIP_LABEL_CHARS);
  });
});

describe('clips of the chapters', () => {
  const chapter = (start_ms, end_ms, title) => ({ start_ms, end_ms, title });

  test('titled, short ones left out, long ones split', () => {
    const chapters = [
      chapter(0, 400, 'blip'),
      chapter(400, 60_400, 'Intro'),
      chapter(60_400, 60_400 + 40 * 60_000, 'Talk'),
    ];
    expect(chapterClips(chapters, 3_000_000)).toEqual([
      { in_ms: 400, out_ms: 60_400, label: 'Intro' },
      { in_ms: 60_400, out_ms: 1_260_400, label: 'Talk (1/2)' },
      { in_ms: 1_260_400, out_ms: 2_460_400, label: 'Talk (2/2)' },
    ]);
  });

  test('the number of a part stays on a long title', () => {
    const clips = chapterClips([chapter(0, 31 * 60_000, 'x'.repeat(200))], 40 * 60_000);
    expect(clips[0].label.endsWith(' (1/2)')).toBe(true);
    expect([...clips[0].label]).toHaveLength(MAX_CLIP_LABEL_CHARS);
  });
});

describe('adding many clips to the board', () => {
  const video = { source_key: 'youtube:abc', platform: 'youtube', media_id: 'abc' };
  const wanted = (count) =>
    Array.from({ length: count }, (_, i) => ({
      in_ms: i * 1000,
      out_ms: i * 1000 + 600,
      label: '',
    }));
  const board = (onBoard) => ({
    sources: [{ source_id: 's1', platform: 'youtube', media_id: 'abc' }],
    clips: onBoard,
  });

  test('ranges that are there already are left out', () => {
    const plan = planBoardAdd(
      board([{ clip_id: 'c', source_id: 's1', in_ms: 0, out_ms: 600, label: 'x' }]),
      video,
      wanted(2),
    );
    expect(plan.ops).toEqual([
      {
        op: 'add_clip',
        source: { source_key: 'youtube:abc' },
        in_ms: 1000,
        out_ms: 1600,
        label: null,
        before_clip_id: null,
      },
    ]);
    expect(plan.leftOut).toBe(0);
  });

  test('as many as fit', () => {
    const full = Array.from({ length: MAX_BOARD_CLIPS - 3 }, (_, i) => ({
      clip_id: `c${i}`,
      source_id: 'other',
      in_ms: 0,
      out_ms: 500,
    }));
    const plan = planBoardAdd(board(full), video, wanted(5));
    expect(plan.ops).toHaveLength(3);
    expect(plan.leftOut).toBe(2);
  });

  test('the limits are those of the document', () => {
    const schema = JSON.parse(readFileSync('schemas/clip-edl.v1.schema.json', 'utf8'));
    expect(schema.properties.clips.maxItems).toBe(MAX_BOARD_CLIPS);
    expect(schema.$defs.clip.properties.label.maxLength).toBe(MAX_CLIP_LABEL_CHARS);
  });
});

describe('recent videos', () => {
  const video = (key, inMs = 0) => ({ sourceKey: key, inMs, outMs: inMs + 1000 });

  test('newest first, each once, at most eight', () => {
    let list = [];
    for (let i = 0; i < 10; i += 1) list = rememberVideo(list, video(`v${i}`));
    list = rememberVideo(list, video('v5', 7000));
    expect(list.map((v) => v.sourceKey)).toEqual(['v5', 'v9', 'v8', 'v7', 'v6', 'v4', 'v3', 'v2']);
    expect(list[0].inMs).toBe(7000);
  });

  test('a new range keeps the order', () => {
    const list = [video('a'), video('b')];
    expect(rememberRange(list, 'b', 2000, 5000)).toEqual([
      video('a'),
      { sourceKey: 'b', inMs: 2000, outMs: 5000 },
    ]);
    expect(rememberRange(list, 'b', 0, 1000)).toBe(list);
    expect(rememberRange(list, 'z', 0, 1000)).toBe(list);
  });
});

describe('accepting all AI proposals', () => {
  const proposals = [
    { proposal_id: 'p1', in_ms: 1000, out_ms: 5000 },
    { proposal_id: 'p2', in_ms: 8000, out_ms: 12_000 },
  ];
  const accept = (edits = {}, count = 0, list = proposals) =>
    buildAcceptProposalsOp('req_1', list, edits, count);
  const rangesOf = (result) => result.op.items.map((item) => item.user_range);

  test('one operation with all proposals in their order', () => {
    const untouched = { p1: { start: '0:01.000', end: '0:05.000' } };
    expect(accept(untouched)).toEqual({
      ok: true,
      count: 2,
      op: {
        op: 'accept_proposal',
        request_id: 'req_1',
        items: [
          { proposal_id: 'p1', user_range: null },
          { proposal_id: 'p2', user_range: null },
        ],
      },
    });
  });

  test('keeps a changed range', () => {
    expect(rangesOf(accept({ p2: { start: '0:09.000', end: '0:09.500' } }))).toEqual([
      null,
      { in_ms: 9000, out_ms: 9500 },
    ]);
  });

  test('an edit that makes no clip keeps the proposed range', () => {
    for (const [start, end] of [
      ['0:09.000', '0:09.499'],
      ['0:09.000', '0:08.000'],
      ['soon', '0:12.000'],
      ['0:09.000', ''],
      ['0:00.000', '30:00.001'],
    ]) {
      expect(rangesOf(accept({ p2: { start, end } })), `${start}-${end}`).toEqual([null, null]);
    }
  });

  test('all or nothing on a board with too little room', () => {
    expect(accept({}, MAX_BOARD_CLIPS - 2)).toMatchObject({ ok: true, count: 2 });
    expect(accept({}, MAX_BOARD_CLIPS - 1)).toEqual({ ok: false, reason: 'board_full' });
  });

  test('nothing to accept', () => {
    expect(accept({}, 0, [])).toEqual({ ok: false, reason: 'empty' });
    expect(accept({}, MAX_BOARD_CLIPS, [])).toEqual({ ok: false, reason: 'empty' });
  });
});
