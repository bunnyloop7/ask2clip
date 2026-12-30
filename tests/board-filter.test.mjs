import { describe, expect, test } from 'vitest';
import { filterBoardClipIds } from '../packages/core/src/index.ts';

const edl = {
  sources: [
    { source_id: 's1', title: 'Morning Interview' },
    { source_id: 's2', title: '東京の夜景 サマー' },
  ],
  clips: [
    { clip_id: 'a', source_id: 's1', label: 'Opening joke' },
    { clip_id: 'b', source_id: 's2', label: '' },
    { clip_id: 'c', source_id: 's1', label: 'ＡＢＣ 결승골' },
    { clip_id: 'd', source_id: 's2', label: 'Closing' },
  ],
  sequence: ['d', 'c', 'b', 'a'],
};

describe('filterBoardClipIds', () => {
  test('no query and no video keep every clip in board order', () => {
    expect(filterBoardClipIds(edl, '', '')).toEqual(['d', 'c', 'b', 'a']);
    expect(filterBoardClipIds(edl, '   ', '')).toEqual(['d', 'c', 'b', 'a']);
  });

  test('matches the label or the title of the video, whatever the case', () => {
    expect(filterBoardClipIds(edl, 'JOKE', '')).toEqual(['a']);
    expect(filterBoardClipIds(edl, ' interview ', '')).toEqual(['c', 'a']);
    expect(filterBoardClipIds(edl, 'clos', '')).toEqual(['d']);
  });

  test('matches fullwidth, halfwidth and CJK text', () => {
    expect(filterBoardClipIds(edl, 'abc', '')).toEqual(['c']);
    expect(filterBoardClipIds(edl, 'ｊｏｋｅ', '')).toEqual(['a']);
    expect(filterBoardClipIds(edl, '결승', '')).toEqual(['c']);
    expect(filterBoardClipIds(edl, '夜景', '')).toEqual(['d', 'b']);
    expect(filterBoardClipIds(edl, 'ｻﾏｰ', '')).toEqual(['d', 'b']);
  });

  test('keeps the clips of one video, also together with a query', () => {
    expect(filterBoardClipIds(edl, '', 's1')).toEqual(['c', 'a']);
    expect(filterBoardClipIds(edl, 'closing', 's2')).toEqual(['d']);
    expect(filterBoardClipIds(edl, 'closing', 's1')).toEqual([]);
  });

  test('can find nothing', () => {
    expect(filterBoardClipIds(edl, 'nowhere', '')).toEqual([]);
    expect(filterBoardClipIds(edl, '', 's9')).toEqual([]);
  });
});
