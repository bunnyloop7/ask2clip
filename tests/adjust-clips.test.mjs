import { describe, expect, test } from 'vitest';
import {
  adjustableClips,
  adjustNotice,
  adjustSummary,
  JOIN_GAP_MS,
  MAX_BOARD_CLIP_MS,
  MAX_CLIP_LABEL_CHARS,
  MIN_CLIP_MS,
  messagesFor,
  outsideRangeClips,
  parseTimeShift,
  planAutoLabel,
  planBatchLabel,
  planDeduplicate,
  planFit,
  planInvert,
  planJoin,
  planShift,
  planSplitClip,
} from '../packages/core/src/index.ts';

const t = messagesFor('en');

/** `[id, source, in, out, label]`; every video is 100 s long unless `durations` says otherwise. */
function board(rows, durations = {}) {
  const sources = [...new Set(rows.map((row) => row[1]))];
  return {
    sources: sources.map((id) => ({ source_id: id, duration_ms: durations[id] ?? 100_000 })),
    clips: rows.map(([clip_id, source_id, in_ms, out_ms, label = '']) => ({
      clip_id,
      source_id,
      in_ms,
      out_ms,
      label,
    })),
    sequence: rows.map((row) => row[0]),
  };
}

const clipsOf = (edl, chosen = []) => adjustableClips(edl, chosen);

/** What `edl_apply_ops` makes of the plan, with the checks of the board document. */
function apply(edl, plan) {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, { ...clip }]));
  let sequence = [...edl.sequence];
  for (const op of plan.ops) {
    const clip = clips.get(op.clip_id);
    expect(clip, `${op.op} of a clip that is not there`).toBeDefined();
    if (op.op === 'update_clip_range') Object.assign(clip, { in_ms: op.in_ms, out_ms: op.out_ms });
    else if (op.op === 'set_clip_label') clip.label = op.label;
    else if (op.op === 'remove_clip') {
      clips.delete(op.clip_id);
      sequence = sequence.filter((id) => id !== op.clip_id);
    } else throw new Error(`unexpected operation ${op.op}`);
  }
  for (const clip of clips.values()) {
    const source = edl.sources.find((s) => s.source_id === clip.source_id);
    expect(Number.isInteger(clip.in_ms) && Number.isInteger(clip.out_ms)).toBe(true);
    expect(clip.in_ms).toBeGreaterThanOrEqual(0);
    expect(clip.out_ms).toBeLessThanOrEqual(source.duration_ms);
    expect(clip.out_ms - clip.in_ms).toBeGreaterThanOrEqual(MIN_CLIP_MS);
    expect(clip.out_ms - clip.in_ms).toBeLessThanOrEqual(MAX_BOARD_CLIP_MS);
    expect(Array.from(clip.label).length).toBeLessThanOrEqual(MAX_CLIP_LABEL_CHARS);
  }
  return sequence.map((id) => clips.get(id));
}

const ranges = (clips) => clips.map((clip) => [clip.in_ms, clip.out_ms]);
const total = (clips) => clips.reduce((sum, clip) => sum + clip.out_ms - clip.in_ms, 0);

describe('which clips are adjusted', () => {
  const edl = board([
    ['a', 's', 0, 1_000],
    ['b', 's', 5_000, 6_000],
    ['c', 's', 9_000, 10_000],
  ]);
  const chosen = (ids) => clipsOf(edl, ids).map((clip) => clip.isChosen);

  test('the selected ones if several are selected, otherwise all', () => {
    expect(chosen([])).toEqual([true, true, true]);
    expect(chosen(['b'])).toEqual([true, true, true]);
    expect(chosen(['c', 'a'])).toEqual([true, false, true]);
  });

  test('in the order of the board', () => {
    const turned = { ...edl, sequence: ['c', 'a', 'b'] };
    expect(clipsOf(turned).map((clip) => clip.id)).toEqual(['c', 'a', 'b']);
  });
});

describe('typing a change of a time', () => {
  test('takes a sign, seconds, clock times and milliseconds', () => {
    expect(parseTimeShift('-0.5')).toBe(-500);
    expect(parseTimeShift('+1')).toBe(1_000);
    expect(parseTimeShift('500ms')).toBe(500);
    expect(parseTimeShift('- 2s')).toBe(-2_000);
    expect(parseTimeShift('+1:00')).toBe(60_000);
    expect(parseTimeShift('\u22121')).toBe(-1_000);
    expect(parseTimeShift('\uff0b\uff11')).toBe(1_000);
    expect(Object.is(parseTimeShift('-0'), 0)).toBe(true);
  });

  test('refuses everything else', () => {
    for (const text of ['', '+', '=5', '1-2', 'abc', '--1', '1.0001']) {
      expect(parseTimeShift(text), text).toBeNull();
    }
  });
});

describe('moving the edges', () => {
  test('adds to both ends and keeps the order', () => {
    const edl = board([
      ['b', 's', 20_000, 22_000],
      ['a', 'r', 5_000, 8_000],
    ]);
    const plan = planShift(clipsOf(edl), -500, 500, false);
    expect(plan.ops).toEqual([
      { op: 'update_clip_range', clip_id: 'b', in_ms: 19_500, out_ms: 22_500 },
      { op: 'update_clip_range', clip_id: 'a', in_ms: 4_500, out_ms: 8_500 },
    ]);
    expect(plan).toMatchObject({ changed: 2, beforeMs: 5_000, afterMs: 7_000, atEdge: 0 });
    expect(apply(edl, plan).map((clip) => clip.clip_id)).toEqual(['b', 'a']);
  });

  test('stays inside the video and counts the clips at its edge', () => {
    const edl = board(
      [
        ['a', 's', 200, 2_000],
        ['b', 's', 8_000, 10_000],
        ['c', 's', 4_000, 5_000],
      ],
      { s: 10_000 },
    );
    const plan = planShift(clipsOf(edl), -500, 500, false);
    expect(ranges(apply(edl, plan))).toEqual([
      [0, 2_500],
      [7_500, 10_000],
      [3_500, 5_500],
    ]);
    expect(plan.atEdge).toBe(2);
  });

  test('changes nothing where every clip is at its limits', () => {
    const edl = board([['a', 's', 0, 10_000]], { s: 10_000 });
    const plan = planShift(clipsOf(edl), -1_000, 1_000, true);
    expect(plan.ops).toEqual([]);
    expect(plan.atEdge).toBe(1);
  });

  test('keeps the shortest length around the middle where start and end would cross', () => {
    const edl = board([
      ['a', 's', 10_000, 10_800],
      ['b', 's', 20_000, 20_500],
      ['c', 's', 30_000, 34_000],
    ]);
    const plan = planShift(clipsOf(edl), 500, -500, false);
    expect(ranges(apply(edl, plan))).toEqual([
      [10_150, 10_650],
      [20_000, 20_500],
      [30_500, 33_500],
    ]);
    expect(plan.changed).toBe(2);
  });

  test('stops one edge before the other where only one is moved', () => {
    const edl = board([['a', 's', 10_000, 15_000]]);
    expect(ranges(apply(edl, planShift(clipsOf(edl), 9_000, 0, false)))).toEqual([
      [14_500, 15_000],
    ]);
    expect(ranges(apply(edl, planShift(clipsOf(edl), 0, -9_000, false)))).toEqual([
      [10_000, 10_500],
    ]);
  });

  test('stays inside the video where both edges leave it', () => {
    const edl = board([['a', 's', 1_000, 3_000]], { s: 10_000 });
    expect(ranges(apply(edl, planShift(clipsOf(edl), 20_000, 20_000, false)))).toEqual([
      [9_500, 10_000],
    ]);
    expect(ranges(apply(edl, planShift(clipsOf(edl), -20_000, -20_000, false)))).toEqual([
      [0, 500],
    ]);
  });

  test('does not make a clip longer than the board takes', () => {
    const edl = board([['a', 's', 1_000, 1_000 + MAX_BOARD_CLIP_MS]], {
      s: MAX_BOARD_CLIP_MS * 2,
    });
    expect(planShift(clipsOf(edl), -500, 500, false).ops).toEqual([]);
    expect(planShift(clipsOf(edl), -500, 0, false).ops).toEqual([]);
    expect(planShift(clipsOf(edl), 0, 500, false).ops).toEqual([]);
  });

  test('leaves the clips that are not selected', () => {
    const edl = board([
      ['a', 's', 1_000, 2_000],
      ['b', 's', 5_000, 6_000],
      ['c', 's', 9_000, 10_000],
    ]);
    const plan = planShift(clipsOf(edl, ['a', 'c']), 0, 100, true);
    expect(plan.ops.map((op) => op.clip_id)).toEqual(['a', 'c']);
    expect(plan.beforeMs).toBe(2_000);
  });

  test('does nothing without clips or without a change', () => {
    expect(planShift([], -500, 500, true).ops).toEqual([]);
    const edl = board([
      ['a', 's', 1_000, 3_000],
      ['b', 's', 2_000, 4_000],
    ]);
    // Clips that overlap already are not joined by empty fields.
    expect(planShift(clipsOf(edl), 0, 0, true).ops).toEqual([]);
  });

  test('joins what overlaps afterwards, in the same operation', () => {
    const edl = board([
      ['a', 's', 1_000, 2_000, 'one'],
      ['b', 's', 2_500, 3_000, 'two'],
    ]);
    const plan = planShift(clipsOf(edl), -500, 500, true);
    expect(apply(edl, plan)).toEqual([
      { clip_id: 'a', source_id: 's', in_ms: 500, out_ms: 3_500, label: 'one / two' },
    ]);
    expect(plan).toMatchObject({ changed: 2, joinedFrom: 2, joinedInto: 1, afterMs: 3_000 });
    expect(plan.joinedTo.get('b')).toBe('a');
    expect(planShift(clipsOf(edl), -500, 500, false).joinedFrom).toBe(0);
  });
});

describe('fitting the total length', () => {
  test('changes every clip in proportion, keeps the start and reaches the target exactly', () => {
    const edl = board([
      ['a', 's', 1_000, 3_000],
      ['b', 'r', 5_000, 9_000],
      ['c', 's', 20_000, 26_000],
    ]);
    const plan = planFit(clipsOf(edl), 6_000);
    expect(ranges(apply(edl, plan))).toEqual([
      [1_000, 2_000],
      [5_000, 7_000],
      [20_000, 23_000],
    ]);
    expect(plan).toMatchObject({ beforeMs: 12_000, afterMs: 6_000, isOffTarget: false });
  });

  test('reaches totals that do not divide, to the millisecond', () => {
    const edl = board([
      ['a', 's', 0, 1_001],
      ['b', 's', 10_000, 11_003],
      ['c', 's', 20_000, 21_007],
    ]);
    for (const target of [2_000, 2_999, 3_012, 3_334, 10_000, 100_000]) {
      const plan = planFit(clipsOf(edl), target);
      expect(total(apply(edl, plan)), String(target)).toBe(target);
      expect(plan.isOffTarget).toBe(false);
    }
  });

  test('gives what one clip cannot take to the others', () => {
    const edl = board(
      [
        ['a', 's', 0, 600],
        ['b', 's', 10_000, 14_000],
        ['c', 'r', 8_000, 9_000],
      ],
      { r: 9_500 },
    );
    const short = planFit(clipsOf(edl), 3_000);
    expect(ranges(apply(edl, short))).toEqual([
      [0, 500],
      [10_000, 12_000],
      [8_000, 8_500],
    ]);
    const long = planFit(clipsOf(edl), 20_000);
    const after = apply(edl, long);
    expect(total(after)).toBe(20_000);
    expect(after[2].out_ms).toBe(9_500);
    expect(long.atEdge).toBe(1);
  });

  test('uses the nearest total where the target cannot be reached', () => {
    const edl = board(
      [
        ['a', 's', 1_000, 3_000],
        ['b', 's', 5_000, 9_000],
      ],
      { s: 10_000 },
    );
    const short = planFit(clipsOf(edl), 200);
    expect(short).toMatchObject({ afterMs: 1_000, isOffTarget: true, atEdge: 0 });
    apply(edl, short);
    const long = planFit(clipsOf(edl), 60_000);
    expect(long).toMatchObject({ afterMs: 14_000, isOffTarget: true, atEdge: 2 });
    apply(edl, long);
    const atLimit = board([['a', 's', 0, 10_000]], { s: 10_000 });
    expect(planFit(clipsOf(atLimit), 20_000)).toMatchObject({ ops: [], isOffTarget: true });
  });

  test('does not go past the longest clip of the board', () => {
    const edl = board([['a', 's', 0, 1_000]], { s: MAX_BOARD_CLIP_MS * 3 });
    expect(planFit(clipsOf(edl), MAX_BOARD_CLIP_MS * 2).afterMs).toBe(MAX_BOARD_CLIP_MS);
  });

  test('changes nothing where the total is there already, or without clips', () => {
    const edl = board([
      ['a', 's', 0, 1_001],
      ['b', 's', 10_000, 11_003],
      ['c', 's', 20_000, 21_007],
    ]);
    expect(planFit(clipsOf(edl), total(edl.clips)).ops).toEqual([]);
    expect(planFit([], 1_000).ops).toEqual([]);
  });

  test('takes one clip', () => {
    const edl = board([['a', 's', 1_000, 3_000]]);
    expect(ranges(apply(edl, planFit(clipsOf(edl), 30_000)))).toEqual([[1_000, 31_000]]);
  });
});

describe('joining overlapping clips', () => {
  test('joins neighbours that overlap or nearly touch', () => {
    const edl = board([
      ['a', 's', 1_000, 3_000, 'one'],
      ['b', 's', 2_000, 4_000, 'two'],
      ['c', 's', 4_000 + JOIN_GAP_MS, 5_000, 'one'],
      ['d', 's', 5_000 + JOIN_GAP_MS + 1, 6_000, 'far'],
    ]);
    const plan = planJoin(clipsOf(edl));
    expect(
      apply(edl, plan).map((clip) => [clip.clip_id, clip.in_ms, clip.out_ms, clip.label]),
    ).toEqual([
      ['a', 1_000, 5_000, 'one / two'],
      ['d', 5_101, 6_000, 'far'],
    ]);
    expect(plan).toMatchObject({ joinedFrom: 3, joinedInto: 1, changed: 3 });
  });

  test('counts every group, and keeps a clip that already holds the others', () => {
    const edl = board([
      ['a', 's', 1_000, 9_000],
      ['b', 's', 2_000, 3_000],
      ['c', 's', 20_000, 21_000],
      ['d', 's', 20_500, 22_000],
      ['e', 's', 22_000, 23_000],
    ]);
    const plan = planJoin(clipsOf(edl));
    expect(plan).toMatchObject({ joinedFrom: 5, joinedInto: 2 });
    expect(ranges(apply(edl, plan))).toEqual([
      [1_000, 9_000],
      [20_000, 23_000],
    ]);
    // Only the clips that are removed or grow are touched.
    expect(plan.ops.map((op) => `${op.op} ${op.clip_id}`)).toEqual([
      'remove_clip b',
      'update_clip_range c',
      'remove_clip d',
      'remove_clip e',
    ]);
  });

  test('never joins different videos, a reversed order or clips that are apart on the board', () => {
    for (const rows of [
      [
        ['a', 's', 1_000, 3_000],
        ['b', 'r', 2_000, 4_000],
      ],
      [
        ['a', 's', 2_000, 4_000],
        ['b', 's', 1_000, 3_000],
      ],
      [
        ['a', 's', 1_000, 3_000],
        ['x', 'r', 1_000, 3_000],
        ['b', 's', 2_000, 4_000],
      ],
    ]) {
      expect(planJoin(clipsOf(board(rows))).ops).toEqual([]);
    }
  });

  test('joins only selected clips that are neighbours', () => {
    const edl = board([
      ['a', 's', 1_000, 3_000],
      ['b', 's', 2_000, 4_000],
      ['c', 's', 3_000, 5_000],
    ]);
    expect(planJoin(clipsOf(edl, ['a', 'c'])).ops).toEqual([]);
    expect(planJoin(clipsOf(edl, ['b', 'c'])).joinedTo.get('c')).toBe('b');
  });

  test('stays within the longest clip and the longest label', () => {
    const long = board(
      [
        ['a', 's', 0, MAX_BOARD_CLIP_MS],
        ['b', 's', MAX_BOARD_CLIP_MS, MAX_BOARD_CLIP_MS + 1_000],
      ],
      { s: MAX_BOARD_CLIP_MS * 2 },
    );
    expect(planJoin(clipsOf(long)).ops).toEqual([]);
    const wordy = board([
      ['a', 's', 1_000, 3_000, `${'\u{1f600}'.repeat(MAX_CLIP_LABEL_CHARS - 2)}`],
      ['b', 's', 2_000, 4_000, 'next'],
    ]);
    const [joined] = apply(wordy, planJoin(clipsOf(wordy)));
    expect(joined.label).toBe('\u{1f600}'.repeat(MAX_CLIP_LABEL_CHARS - 2));
  });

  test('does nothing for no clip or one', () => {
    expect(planJoin([]).ops).toEqual([]);
    expect(planJoin(clipsOf(board([['a', 's', 0, 1_000]]))).ops).toEqual([]);
  });

  test('fits a full board into one call', () => {
    const rows = Array.from({ length: 200 }, (_, i) => [
      `c${i}`,
      's',
      i * 1_000,
      i * 1_000 + 900,
      `${i}`,
    ]);
    const edl = board(rows, { s: 1_000_000 });
    const plan = planShift(clipsOf(edl), -100, 100, true);
    expect(apply(edl, plan)).toHaveLength(1);
    expect(plan.ops).toHaveLength(201);
    expect(plan).toMatchObject({ joinedFrom: 200, joinedInto: 1 });
  });
});

describe('saying what happens', () => {
  const edl = board(
    [
      ['a', 's', 0, 36_000],
      ['b', 's', 35_000, 71_000],
    ],
    { s: 100_000 },
  );

  test('names the total, the joined clips and those at the edge', () => {
    expect(adjustSummary(planFit(clipsOf(edl), 60_000), t)).toEqual(['Total 1:12 \u2192 1:00']);
    expect(adjustSummary(planJoin(clipsOf(edl)), t)).toEqual([
      'Total 1:12 \u2192 1:11',
      '2 clips joined into 1',
    ]);
    expect(adjustSummary(planShift(clipsOf(edl), -500, 0, false), t)).toEqual([
      'Total 1:12 \u2192 1:12.5',
      '1 clip is at the edge of its video',
    ]);
  });

  test('says when the target is out of reach and when nothing changes', () => {
    expect(adjustSummary(planFit(clipsOf(edl), 900_000), t)).toContain(t.adjustOffTarget);
    expect(adjustSummary(planShift(clipsOf(edl), 0, 0, true), t)).toEqual([]);
  });

  test('counts the clips where the total stays', () => {
    const moved = planShift(clipsOf(edl), 1_000, 1_000, false);
    expect(adjustSummary(moved, t)).toEqual(['Clips changed: 2']);
    expect(adjustNotice(moved, t)).toBe('Clips changed: 2. One undo takes it back.');
    expect(adjustNotice(planJoin(clipsOf(edl)), t)).toBe(
      'Total 1:12 \u2192 1:11 \u00b7 2 clips joined into 1. One undo takes it back.',
    );
  });
});

describe('splitting a clip at the playhead', () => {
  const edl = board([
    ['a', 'x', 10_000, 20_000, 'Intro'],
    ['b', 'x', 30_000, 40_000],
  ]);

  test('shortens the clip and adds the rest before the next one', () => {
    expect(planSplitClip(edl, 'a', 14_999.6)).toEqual({
      ok: true,
      splitMs: 15_000,
      ops: [
        { op: 'update_clip_range', clip_id: 'a', in_ms: 10_000, out_ms: 15_000 },
        {
          op: 'add_clip',
          source: { source_id: 'x' },
          in_ms: 15_000,
          out_ms: 20_000,
          label: 'Intro',
          before_clip_id: 'b',
        },
      ],
    });
  });

  test('adds the rest of the last clip at the end, without an empty label', () => {
    const plan = planSplitClip(edl, 'b', 35_000);
    expect(plan.ok && plan.ops[1]).toEqual({
      op: 'add_clip',
      source: { source_id: 'x' },
      in_ms: 35_000,
      out_ms: 40_000,
      label: undefined,
      before_clip_id: null,
    });
  });

  test('leaves both parts at least the shortest clip', () => {
    for (const atMs of [10_000 + MIN_CLIP_MS, 20_000 - MIN_CLIP_MS]) {
      expect(planSplitClip(edl, 'a', atMs).ok, String(atMs)).toBe(true);
    }
    for (const atMs of [10_499, 19_501, 0, 25_000, Number.NaN]) {
      expect(planSplitClip(edl, 'a', atMs), String(atMs)).toEqual({
        ok: false,
        reason: 'too_close_to_edge',
      });
    }
  });

  test('needs a clip of the board and room for one more', () => {
    expect(planSplitClip(edl, 'z', 15_000)).toEqual({ ok: false, reason: 'no_clip' });
    const rows = Array.from({ length: 200 }, (_, i) => [`c${i}`, 'x', 0, 2_000]);
    expect(planSplitClip(board(rows), 'c0', 1_000)).toEqual({ ok: false, reason: 'board_full' });
    expect(planSplitClip(board(rows.slice(1)), 'c1', 1_000).ok).toBe(true);
  });
});

describe('the ranges outside a range', () => {
  const outside = (a, b, total = 100_000) =>
    outsideRangeClips(a, b, total).map((p) => [p.inMs, p.outMs]);

  test('are both sides, without what is too short for a clip', () => {
    expect(outside(10_000, 20_000)).toEqual([
      [0, 10_000],
      [20_000, 100_000],
    ]);
    expect(outside(0, 20_000)).toEqual([[20_000, 100_000]]);
    expect(outside(10_000, 100_000)).toEqual([[0, 10_000]]);
    expect(outside(0, 100_000)).toEqual([]);
    expect(outside(499, 99_600)).toEqual([]);
  });

  test('are split at 30 minutes', () => {
    const total = MAX_BOARD_CLIP_MS * 2 + 10_000;
    const parts = outsideRangeClips(0, 5_000, total);
    expect(parts).toHaveLength(3);
    expect(parts[0].inMs).toBe(5_000);
    expect(parts.at(-1).outMs).toBe(total);
    expect(parts.every((p) => p.outMs - p.inMs <= MAX_BOARD_CLIP_MS)).toBe(true);
  });
});

/** As `BoardManager::apply_ops`: in order, the limits are checked at the end. */
function applyInvert(edl, ops) {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const sequence = [...edl.sequence];
  let added = 0;
  for (const op of ops) {
    if (op.op === 'add_clip') {
      const id = `new${added++}`;
      clips.set(id, { source_id: op.source.source_id, in_ms: op.in_ms, out_ms: op.out_ms });
      const at = sequence.indexOf(op.before_clip_id);
      sequence.splice(at < 0 ? sequence.length : at, 0, id);
    } else {
      expect(op.op).toBe('remove_clip');
      sequence.splice(sequence.indexOf(op.clip_id), 1);
    }
  }
  expect(sequence.length).toBeLessThanOrEqual(200);
  return sequence.map((id) => {
    const clip = clips.get(id);
    return [clip.source_id, clip.in_ms, clip.out_ms];
  });
}

describe('inverting clips', () => {
  test('replaces one clip with what is outside it', () => {
    const edl = board([['a', 's', 10_000, 20_000]]);
    const plan = planInvert(clipsOf(edl));
    expect(applyInvert(edl, plan.ops)).toEqual([
      ['s', 0, 10_000],
      ['s', 20_000, 100_000],
    ]);
    expect(plan).toMatchObject({
      beforeCount: 1,
      afterCount: 2,
      beforeMs: 10_000,
      afterMs: 90_000,
      tooMany: false,
    });
  });

  test('merges overlapping and touching clips of one video', () => {
    const edl = board([
      ['b', 's', 30_000, 50_000],
      ['a', 's', 10_000, 35_000],
      ['c', 's', 50_000, 60_000],
    ]);
    expect(applyInvert(edl, planInvert(clipsOf(edl)).ops)).toEqual([
      ['s', 0, 10_000],
      ['s', 60_000, 100_000],
    ]);
  });

  test('keeps the clips that are not selected, and the order', () => {
    const edl = board([
      ['x', 't', 0, 1_000],
      ['a', 's', 10_000, 20_000],
      ['y', 's', 40_000, 41_000],
      ['b', 't', 50_000, 100_000],
      ['z', 't', 2_000, 3_000],
    ]);
    expect(applyInvert(edl, planInvert(clipsOf(edl, ['a', 'b'])).ops)).toEqual([
      ['t', 0, 1_000],
      ['s', 0, 10_000],
      ['s', 20_000, 100_000],
      ['s', 40_000, 41_000],
      ['t', 0, 50_000],
      ['t', 2_000, 3_000],
    ]);
  });

  test('does nothing where nothing is outside', () => {
    const plan = planInvert(clipsOf(board([['a', 's', 0, 99_600]])));
    expect(plan).toMatchObject({ ops: [], afterCount: 0, afterMs: 0, tooMany: false });
  });

  test('respects the limit of the board', () => {
    const rows = (count) =>
      Array.from({ length: count }, (_, i) => [`c${i}`, `s${i}`, 10_000, 20_000]);
    const fits = board(rows(100));
    expect(applyInvert(fits, planInvert(clipsOf(fits)).ops)).toHaveLength(200);
    expect(planInvert(clipsOf(board(rows(101))))).toMatchObject({
      ops: [],
      tooMany: true,
      afterCount: 202,
    });
  });
});

describe('a label for many clips', () => {
  const edl = board([
    ['a', 's', 0, 1_000, 'old'],
    ['b', 's', 5_000, 6_000],
    ['c', 's', 9_000, 10_000, 'Goal 3'],
  ]);
  const labels = (plan) => apply(edl, plan).map((clip) => clip.label);

  test('numbers the clips in the order of the board', () => {
    const plan = planBatchLabel(clipsOf(edl), 'Goal', true);
    expect(labels(plan)).toEqual(['Goal 1', 'Goal 2', 'Goal 3']);
    // The third one already has this label.
    expect(plan.ops.map((op) => op.clip_id)).toEqual(['a', 'b']);
    expect(plan.changed).toBe(2);
    expect([plan.sampleFirst, plan.sampleLast]).toEqual(['Goal 1', 'Goal 2']);
  });

  test('numbers alone without a text', () => {
    expect(labels(planBatchLabel(clipsOf(edl), '  ', true))).toEqual(['1', '2', '3']);
  });

  test('gives every clip the same text, as the board keeps it', () => {
    const plan = planBatchLabel(clipsOf(edl), ' Best\t\tof\u202e ', false);
    expect(labels(plan)).toEqual(['Best of', 'Best of', 'Best of']);
    expect(plan.changed).toBe(3);
  });

  test('an empty text clears the labels', () => {
    const plan = planBatchLabel(clipsOf(edl), '', false);
    expect(labels(plan)).toEqual(['', '', '']);
    expect(plan.ops.map((op) => op.clip_id)).toEqual(['a', 'c']);
  });

  test('cuts off after 120 characters, without a space at the end', () => {
    const long = planBatchLabel(clipsOf(edl), '😀'.repeat(130), false);
    expect(labels(long)[0]).toBe('😀'.repeat(MAX_CLIP_LABEL_CHARS));
    const spaced = planBatchLabel(clipsOf(edl), 'x'.repeat(119), true);
    expect(labels(spaced)[0]).toBe('x'.repeat(119));
  });

  test('does nothing if the labels are already so', () => {
    const same = board([['a', 's', 0, 1_000, 'Goal 1']]);
    expect(planBatchLabel(clipsOf(same), 'Goal', true)).toEqual({
      ops: [],
      changed: 0,
      sampleFirst: '',
      sampleLast: '',
    });
  });

  test('leaves the clips that are not selected, and numbers only the selected ones', () => {
    const plan = planBatchLabel(clipsOf(edl, ['a', 'c']), 'Cut', true);
    expect(labels(plan)).toEqual(['Cut 1', '', 'Cut 2']);
  });
});

describe('filling blank labels', () => {
  const chapter = (start_ms, end_ms, title) => ({ start_ms, end_ms, title });
  const cue = (start_ms, end_ms, text) => ({ start_ms, end_ms, text });

  test('takes the chapter with the largest overlap, before the transcript', () => {
    const edl = board([['a', 'v', 8_000, 20_000]]);
    const found = planAutoLabel(clipsOf(edl), {
      v: {
        chapters: [chapter(0, 10_000, 'Intro'), chapter(10_000, 40_000, ' Main\n point ')],
        cues: [cue(8_000, 12_000, 'spoken')],
      },
    });
    expect(found.ops).toEqual([{ op: 'set_clip_label', clip_id: 'a', label: 'Main point' }]);
    expect([found.changed, found.sampleFirst, found.sampleLast]).toEqual([
      1,
      'Main point',
      'Main point',
    ]);
    apply(edl, found);
  });

  test('falls back to the overlapping cues where no chapter title helps', () => {
    const edl = board([['a', 'v', 1_000, 5_000]]);
    const found = planAutoLabel(clipsOf(edl), {
      v: {
        chapters: [chapter(0, 10_000, '  ')],
        cues: [cue(0, 1_000, 'before'), cue(1_000, 3_000, 'one\ntwo'), cue(3_000, 9_000, 'three')],
      },
    });
    expect(found.ops[0].label).toBe('one two three');
  });

  test('cuts a long transcript at a word, within 80 characters', () => {
    const edl = board([['a', 'v', 0, 5_000]]);
    const text = 'wonderful '.repeat(20);
    const { ops } = planAutoLabel(clipsOf(edl), { v: { cues: [cue(0, 5_000, text)] } });
    expect(ops[0].label).toBe(`${'wonderful '.repeat(8).trim()}\u2026`);
    expect(ops[0].label.length).toBeLessThanOrEqual(80);
  });

  test('keeps a chapter title within the limit of a label', () => {
    const edl = board([['a', 'v', 0, 5_000]]);
    const context = { v: { chapters: [chapter(0, 5_000, 'x'.repeat(200))] } };
    const { ops } = planAutoLabel(clipsOf(edl), context);
    expect(ops[0].label).toHaveLength(MAX_CLIP_LABEL_CHARS);
  });

  test('never overwrites a label and only changes the chosen clips', () => {
    const edl = board([
      ['a', 'v', 0, 5_000, 'mine'],
      ['b', 'v', 0, 5_000],
      ['c', 'v', 0, 5_000, '  '],
      ['d', 'v', 0, 5_000],
    ]);
    const context = { v: { chapters: [chapter(0, 5_000, 'Intro')] } };
    const found = planAutoLabel(clipsOf(edl, ['a', 'c', 'd']), context);
    expect(found.ops.map((op) => op.clip_id)).toEqual(['c', 'd']);
  });

  test('does nothing without chapters or cues', () => {
    const edl = board([
      ['a', 'v', 0, 5_000],
      ['b', 'w', 0, 5_000],
    ]);
    const found = planAutoLabel(clipsOf(edl), { v: { cues: [cue(5_000, 6_000, 'after')] } });
    expect(found).toEqual({ ops: [], changed: 0, sampleFirst: '', sampleLast: '' });
  });
});

describe('removing duplicate clips', () => {
  test('keeps the first of each exact range of a video', () => {
    const edl = board([
      ['a', 'v', 0, 5_000],
      ['b', 'v', 0, 5_000, 'other label'],
      ['c', 'v', 0, 6_000],
      ['d', 'w', 0, 5_000],
      ['e', 'v', 0, 5_000],
    ]);
    const found = planDeduplicate(clipsOf(edl));
    expect(found).toEqual({
      ops: [
        { op: 'remove_clip', clip_id: 'b' },
        { op: 'remove_clip', clip_id: 'e' },
      ],
      removed: 2,
    });
    apply(edl, found);
  });

  test('only looks at the chosen clips', () => {
    const edl = board([
      ['a', 'v', 0, 5_000],
      ['b', 'v', 0, 5_000],
      ['c', 'v', 0, 5_000],
    ]);
    expect(planDeduplicate(clipsOf(edl, ['b', 'c'])).ops).toEqual([
      { op: 'remove_clip', clip_id: 'c' },
    ]);
  });
});
