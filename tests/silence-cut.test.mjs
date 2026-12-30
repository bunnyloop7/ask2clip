import { describe, expect, test } from 'vitest';
import {
  MAX_BOARD_CLIP_MS,
  MIN_CUT_SILENCE_MS,
  planRemoveSilences,
  SPEECH_PADDING_MS,
  speechPartsWithoutSilences,
} from '../packages/core/src/index.ts';

const s = (start_ms, end_ms) => ({ start_ms, end_ms });
const cut = (inMs, outMs, silences, durationMs = 100_000) =>
  speechPartsWithoutSilences(inMs, outMs, silences, durationMs);
const whole = (inMs, outMs) => ({ parts: [{ inMs, outMs }], savedMs: 0 });

describe('speaking parts', () => {
  test('constants', () => {
    expect([MIN_CUT_SILENCE_MS, SPEECH_PADDING_MS]).toEqual([1_000, 150]);
  });

  test('keeps the range without silences or with short pauses only', () => {
    expect(cut(0, 10_000, [])).toEqual(whole(0, 10_000));
    expect(cut(0, 10_000, [s(2_000, 2_999), s(5_000, 5_400)])).toEqual(whole(0, 10_000));
  });

  test('cuts long pauses and keeps the padding', () => {
    expect(cut(0, 10_000, [s(2_000, 3_000), s(6_000, 8_000)])).toEqual({
      parts: [
        { inMs: 0, outMs: 2_150 },
        { inMs: 2_850, outMs: 6_150 },
        { inMs: 7_850, outMs: 10_000 },
      ],
      savedMs: 2_400,
    });
  });

  test('ignores silences outside the range and short overlaps', () => {
    expect(cut(5_000, 10_000, [s(1_000, 3_000), s(9_500, 12_000), s(20_000, 25_000)])).toEqual(
      whole(5_000, 10_000),
    );
  });

  test('merges a tiny remnant of speech back instead of dropping it', () => {
    // 100 ms of speech between two pauses leaves a 400 ms piece.
    const result = cut(0, 10_000, [s(2_000, 4_000), s(4_100, 7_000)]);
    expect(result.parts).toEqual([
      { inMs: 0, outMs: 4_250 },
      { inMs: 6_850, outMs: 10_000 },
    ]);
    expect(result.savedMs).toBe(2_600);
  });

  test('does not keep the padding of a silence at the edge as a part', () => {
    expect(cut(0, 10_000, [s(0, 2_000), s(5_000, 7_000), s(9_000, 10_000)]).parts).toEqual([
      { inMs: 1_850, outMs: 5_150 },
      { inMs: 6_850, outMs: 9_150 },
    ]);
  });

  test('offers nothing where only one part would remain', () => {
    expect(cut(0, 10_000, [s(0, 3_000)])).toEqual(whole(0, 10_000));
    expect(cut(0, 10_000, [s(0, 10_000)])).toEqual(whole(0, 10_000));
  });

  test('clamps to the video and rejects too short ranges', () => {
    expect(cut(-100, 20_000, [], 10_000)).toEqual(whole(0, 10_000));
    expect(cut(0, 499, [])).toEqual({ parts: [], savedMs: 0 });
  });

  test('splits a part that is longer than a clip may be', () => {
    const end = MAX_BOARD_CLIP_MS + 20_000;
    const { parts, savedMs } = cut(0, end, [s(MAX_BOARD_CLIP_MS + 10_000, end - 5_000)], end);
    expect(parts).toHaveLength(3);
    expect(parts.every((p) => p.outMs - p.inMs <= MAX_BOARD_CLIP_MS)).toBe(true);
    expect(parts[0].outMs).toBe(parts[1].inMs);
    expect(savedMs).toBe(4_700);
  });
});

describe('removing pauses of a board clip', () => {
  const clip = (clip_id, label = '') => ({
    clip_id,
    source_id: 's',
    in_ms: 0,
    out_ms: 10_000,
    label,
  });
  const edl = { clips: [clip('a', 'Talk'), clip('b')], sequence: ['a', 'b'] };
  const silences = [s(2_000, 3_000), s(6_000, 8_000)];

  test('replaces the clip in place, in one call', () => {
    const add = (in_ms, out_ms) => ({
      op: 'add_clip',
      source: { source_id: 's' },
      in_ms,
      out_ms,
      label: 'Talk',
      before_clip_id: 'b',
    });
    expect(planRemoveSilences(edl, 'a', silences, 100_000)).toMatchObject({
      ok: true,
      savedMs: 2_400,
      ops: [
        { op: 'update_clip_range', clip_id: 'a', in_ms: 0, out_ms: 2_150 },
        add(2_850, 6_150),
        add(7_850, 10_000),
      ],
    });
    expect(planRemoveSilences(edl, 'b', silences, 100_000).ops[1].before_clip_id).toBeNull();
  });

  test('says why it cannot', () => {
    expect(planRemoveSilences(edl, 'x', silences, 100_000)).toEqual({
      ok: false,
      reason: 'no_clip',
    });
    expect(planRemoveSilences(edl, 'a', [], 100_000)).toEqual({
      ok: false,
      reason: 'no_silences',
    });
    const full = (count) => {
      const clips = Array.from({ length: count }, (_, i) => clip(`c${i}`));
      return { clips, sequence: clips.map((c) => c.clip_id) };
    };
    expect(planRemoveSilences(full(198), 'c0', silences, 100_000).ok).toBe(true);
    expect(planRemoveSilences(full(199), 'c0', silences, 100_000)).toEqual({
      ok: false,
      reason: 'board_full',
    });
  });
});
