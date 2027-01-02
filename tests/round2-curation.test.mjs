import { describe, expect, test } from 'vitest';
import {
  adjustableClips,
  boardTranscriptText,
  formatTranscriptText,
  MAX_CLIP_LABEL_CHARS,
  planReplaceLabels,
  sortByDurationOps,
} from '../packages/core/src/index.ts';

describe('N-05: plain transcript copy and board transcript excerpts', () => {
  test('formats transcript with or without timestamps and respects CJK spacing', () => {
    const latin = [
      { start_ms: 1_000, end_ms: 2_500, text: 'Hello\nworld' },
      { start_ms: 3_000, end_ms: 4_500, text: 'second line\u202e' },
    ];
    expect(formatTranscriptText(latin)).toBe('0:01 Hello world\n0:03 second line');
    expect(formatTranscriptText(latin, { includeTimestamps: false })).toBe(
      'Hello world second line',
    );

    const japanese = [
      { start_ms: 0, end_ms: 1_000, text: 'こんにちは' },
      { start_ms: 1_000, end_ms: 2_000, text: '世界' },
    ];
    expect(formatTranscriptText(japanese, { includeTimestamps: false })).toBe('こんにちは世界');
  });

  test('collects board transcript excerpts across loaded sources in playing order', () => {
    const edl = {
      sources: [
        {
          source_id: 's1',
          platform: 'youtube',
          media_id: 'VID00000001',
          url: 'https://www.youtube.com/watch?v=VID00000001',
          title: 'Talk One',
          duration_ms: 60_000,
          login_required: false,
        },
        {
          source_id: 's2',
          platform: 'youtube',
          media_id: 'VID00000002',
          url: 'https://www.youtube.com/watch?v=VID00000002',
          title: 'Talk Two',
          duration_ms: 60_000,
          login_required: false,
        },
      ],
      clips: [
        {
          clip_id: 'c1',
          source_id: 's1',
          in_ms: 10_000,
          out_ms: 15_000,
          origin: 'user',
          label: 'Hook',
          ai: null,
        },
        {
          clip_id: 'c2',
          source_id: 's2',
          in_ms: 5_000,
          out_ms: 9_000,
          origin: 'user',
          label: '',
          ai: null,
        },
      ],
    };
    const cuesByKey = {
      'youtube:VID00000001': [
        { start_ms: 10_200, end_ms: 13_000, text: 'First point' },
        { start_ms: 13_100, end_ms: 14_800, text: 'and detail.' },
      ],
      'youtube:VID00000002': [{ start_ms: 5_500, end_ms: 8_500, text: 'Closing thought.' }],
    };

    expect(boardTranscriptText(edl, ['c1', 'c2'], cuesByKey)).toBe(
      '[0:00] Hook\nFirst point and detail.\n\n[0:05] Talk Two\nClosing thought.',
    );
    expect(boardTranscriptText(edl, ['c1', 'c2'], {})).toBe('');
  });
});

describe('N-06: batch find/replace in clip labels and sort by duration', () => {
  test('replaces literal text safely without regex or $& expansion and clamps length', () => {
    const edl = {
      sources: [{ source_id: 's', duration_ms: 100_000 }],
      clips: [
        { clip_id: 'a', source_id: 's', in_ms: 0, out_ms: 5_000, label: '[Draft] Intro [draft]' },
        { clip_id: 'b', source_id: 's', in_ms: 10_000, out_ms: 20_000, label: 'Final Cut' },
        { clip_id: 'c', source_id: 's', in_ms: 30_000, out_ms: 40_000, label: '' },
      ],
      sequence: ['a', 'b', 'c'],
    };
    const clips = adjustableClips(edl, []);

    const ci = planReplaceLabels(clips, '[draft]', '$1', { ignoreCase: true });
    expect(ci.changed).toBe(1);
    expect(ci.ops).toEqual([{ op: 'set_clip_label', clip_id: 'a', label: '$1 Intro $1' }]);

    const cs = planReplaceLabels(clips, '[Draft]', 'Final', { ignoreCase: false });
    expect(cs.ops).toEqual([{ op: 'set_clip_label', clip_id: 'a', label: 'Final Intro [draft]' }]);

    const long = planReplaceLabels(clips, 'Final', 'X'.repeat(200), { ignoreCase: false });
    expect(Array.from(long.ops[0].label).length).toBe(MAX_CLIP_LABEL_CHARS);

    expect(planReplaceLabels(clips, '   ', 'ignored').ops).toEqual([]);
  });

  test('sorts clips shortest-first and toggles to longest-first when already ascending', () => {
    const clips = [
      { clip_id: 'a', in_ms: 0, out_ms: 10_000 },
      { clip_id: 'b', in_ms: 0, out_ms: 3_000 },
      { clip_id: 'c', in_ms: 0, out_ms: 3_000 },
      { clip_id: 'd', in_ms: 0, out_ms: 20_000 },
    ];
    const asc = sortByDurationOps(clips);
    expect(asc.direction).toBe('asc');
    expect(asc.ops.map((op) => op.clip_id)).toEqual(['b', 'c', 'a', 'd']);

    const ascending = [clips[1], clips[2], clips[0], clips[3]];
    const desc = sortByDurationOps(ascending);
    expect(desc.direction).toBe('desc');
    expect(desc.ops.map((op) => op.clip_id)).toEqual(['d', 'a', 'b', 'c']);

    const equal = [
      { clip_id: 'x', in_ms: 0, out_ms: 5_000 },
      { clip_id: 'y', in_ms: 10_000, out_ms: 15_000 },
    ];
    expect(sortByDurationOps(equal).ops).toEqual([]);
  });
});
