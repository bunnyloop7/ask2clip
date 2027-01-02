import * as fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import {
  adjustableClips,
  isSkimPointer,
  MAX_BOARD_CLIP_MS,
  MAX_BOARD_CLIPS,
  MAX_CLIP_LABEL_CHARS,
  MIN_CLIP_MS,
  planChunkClips,
  planSlip,
  resolveShortcut,
  splitRangeIntoChunks,
} from '../packages/core/src/index.ts';

function board(rows, durations = {}) {
  const sources = [...new Set(rows.map((row) => row[1]))];
  return {
    sources: sources.map((id) => ({ source_id: id, duration_ms: durations[id] ?? 120_000 })),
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

/** Simulates `edl_apply_ops` including `add_clip` ordering and board invariants. */
function applyBoardOps(edl, ops) {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, { ...clip }]));
  let sequence = [...edl.sequence];
  let nextId = 1;
  for (const op of ops) {
    if (op.op === 'update_clip_range') {
      const clip = clips.get(op.clip_id);
      expect(clip).toBeDefined();
      clip.in_ms = op.in_ms;
      clip.out_ms = op.out_ms;
    } else if (op.op === 'set_clip_label') {
      const clip = clips.get(op.clip_id);
      expect(clip).toBeDefined();
      clip.label = op.label;
    } else if (op.op === 'remove_clip') {
      clips.delete(op.clip_id);
      sequence = sequence.filter((id) => id !== op.clip_id);
    } else if (op.op === 'add_clip') {
      const id = `new_${nextId++}`;
      clips.set(id, {
        clip_id: id,
        source_id: op.source.source_id,
        in_ms: op.in_ms,
        out_ms: op.out_ms,
        label: op.label ?? '',
      });
      const at = op.before_clip_id ? sequence.indexOf(op.before_clip_id) : -1;
      if (at >= 0) sequence.splice(at, 0, id);
      else sequence.push(id);
    } else {
      throw new Error(`unexpected op ${op.op}`);
    }
  }
  expect(sequence.length).toBeLessThanOrEqual(MAX_BOARD_CLIPS);
  for (const id of sequence) {
    const clip = clips.get(id);
    const source = edl.sources.find((s) => s.source_id === clip.source_id);
    expect(clip.in_ms).toBeGreaterThanOrEqual(0);
    expect(clip.out_ms).toBeLessThanOrEqual(source.duration_ms);
    expect(clip.out_ms - clip.in_ms).toBeGreaterThanOrEqual(MIN_CLIP_MS);
    expect(clip.out_ms - clip.in_ms).toBeLessThanOrEqual(MAX_BOARD_CLIP_MS);
    expect(Array.from(clip.label).length).toBeLessThanOrEqual(MAX_CLIP_LABEL_CHARS);
  }
  return sequence.map((id) => clips.get(id));
}

describe('N-01: keyboard range slip and batch duration-preserving slip', () => {
  const key = (code, extra = {}, scope = 'quick', os = 'macos') =>
    resolveShortcut(
      {
        code,
        shiftKey: false,
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        isComposing: false,
        targetKind: 'none',
        ...extra,
      },
      scope,
      os,
    );

  test('maps Alt+[ / ] and Alt+Shift+[ / ] in both views while respecting guards', () => {
    for (const scope of ['quick', 'workbench']) {
      for (const os of ['macos', 'windows']) {
        expect(key('BracketLeft', { altKey: true }, scope, os)).toEqual({
          kind: 'slip_range',
          deltaMs: -100,
        });
        expect(key('BracketRight', { altKey: true }, scope, os)).toEqual({
          kind: 'slip_range',
          deltaMs: 100,
        });
        expect(key('BracketLeft', { altKey: true, shiftKey: true }, scope, os)).toEqual({
          kind: 'slip_range',
          deltaMs: -1000,
        });
        expect(key('BracketRight', { altKey: true, shiftKey: true }, scope, os)).toEqual({
          kind: 'slip_range',
          deltaMs: 1000,
        });
      }
    }
    expect(key('BracketLeft', { altKey: true, targetKind: 'text_input' })).toBeNull();
    expect(key('BracketRight', { altKey: true, targetKind: 'interactive' })).toBeNull();
    expect(key('BracketLeft', { altKey: true, isComposing: true })).toBeNull();
    expect(key('BracketLeft', { altKey: true, ctrlKey: true })).toBeNull();
    expect(key('BracketRight', { altKey: true, metaKey: true })).toBeNull();
    expect(key('BracketLeft', { altKey: true, targetKind: 'button' })).toEqual({
      kind: 'slip_range',
      deltaMs: -100,
    });
  });

  test('planSlip preserves exact duration at video boundaries and optionally joins overlaps', () => {
    const edl = board(
      [
        ['a', 's', 1_000, 11_000, 'Start'],
        ['b', 's', 50_000, 60_000, 'Mid'],
        ['c', 's', 95_000, 100_000, 'End'],
      ],
      { s: 100_000 },
    );

    // Slip backward past 0: clip 'a' clamps to [0, 10_000] instead of shrinking.
    const back = planSlip(adjustableClips(edl, []), -5_000, false);
    expect(back.atEdge).toBe(1);
    const afterBack = applyBoardOps(edl, back.ops);
    expect(afterBack.map((c) => [c.in_ms, c.out_ms])).toEqual([
      [0, 10_000],
      [45_000, 55_000],
      [90_000, 95_000],
    ]);

    // Slip forward past duration: clip 'c' stays at [95_000, 100_000] with exact 5 s length.
    const forward = planSlip(adjustableClips(edl, []), 10_000, false);
    expect(forward.atEdge).toBe(1);
    const afterForward = applyBoardOps(edl, forward.ops);
    expect(afterForward.map((c) => [c.in_ms, c.out_ms])).toEqual([
      [11_000, 21_000],
      [60_000, 70_000],
      [95_000, 100_000],
    ]);

    // Slip only selected clips and join overlaps when enabled.
    const closeEdl = board(
      [
        ['a', 's', 10_000, 20_000, 'One'],
        ['b', 's', 25_000, 35_000, 'Two'],
        ['c', 's', 60_000, 70_000, 'Stay'],
      ],
      { s: 100_000 },
    );
    const joined = planSlip(adjustableClips(closeEdl, ['a', 'b']), 0, true);
    expect(joined.ops).toEqual([]);
    const edgeCollide = board(
      [
        ['a', 's', 82_000, 92_000, 'One'],
        ['b', 's', 90_000, 100_000, 'Two'],
      ],
      { s: 100_000 },
    );
    const merged = planSlip(adjustableClips(edgeCollide, []), 10_000, true);
    const afterMerged = applyBoardOps(edgeCollide, merged.ops);
    expect(afterMerged).toHaveLength(1);
    expect([afterMerged[0].in_ms, afterMerged[0].out_ms]).toEqual([90_000, 100_000]);
  });
});

describe('N-02: Shift+hover skim pointer guard', () => {
  test('activates only when Shift is held without other modifiers, buttons, or active drag', () => {
    const base = {
      shiftKey: true,
      ctrlKey: false,
      metaKey: false,
      altKey: false,
      buttons: 0,
      isDragging: false,
    };
    expect(isSkimPointer(base)).toBe(true);
    expect(isSkimPointer({ ...base, shiftKey: false })).toBe(false);
    expect(isSkimPointer({ ...base, ctrlKey: true })).toBe(false);
    expect(isSkimPointer({ ...base, metaKey: true })).toBe(false);
    expect(isSkimPointer({ ...base, altKey: true })).toBe(false);
    expect(isSkimPointer({ ...base, buttons: 1 })).toBe(false);
    expect(isSkimPointer({ ...base, isDragging: true })).toBe(false);
  });
});

describe('N-03: segment chunking by duration and part count', () => {
  test('splits a range by duration, folding sub-500ms tails and numbering labels', () => {
    expect(splitRangeIntoChunks(0, 90_000, { kind: 'duration', chunkMs: 30_000 }, 'Intro')).toEqual(
      [
        { in_ms: 0, out_ms: 30_000, label: 'Intro (1/3)' },
        { in_ms: 30_000, out_ms: 60_000, label: 'Intro (2/3)' },
        { in_ms: 60_000, out_ms: 90_000, label: 'Intro (3/3)' },
      ],
    );

    // 60.3 s split by 30 s folds the 300 ms tail into the second part.
    expect(splitRangeIntoChunks(0, 60_300, { kind: 'duration', chunkMs: 30_000 })).toEqual([
      { in_ms: 0, out_ms: 30_000, label: '' },
      { in_ms: 30_000, out_ms: 60_300, label: '' },
    ]);

    // 60.5 s keeps a valid 500 ms tail as the third part.
    expect(splitRangeIntoChunks(0, 60_500, { kind: 'duration', chunkMs: 30_000 })).toEqual([
      { in_ms: 0, out_ms: 30_000, label: '' },
      { in_ms: 30_000, out_ms: 60_000, label: '' },
      { in_ms: 60_000, out_ms: 60_500, label: '' },
    ]);

    // Near MAX_BOARD_CLIP_MS with a sub-500ms tail: borrows so no part exceeds 30 min.
    const nearMax = MAX_BOARD_CLIP_MS + 200;
    const parts = splitRangeIntoChunks(0, nearMax, {
      kind: 'duration',
      chunkMs: MAX_BOARD_CLIP_MS,
    });
    expect(parts).toHaveLength(2);
    expect(parts[0].out_ms - parts[0].in_ms).toBe(nearMax - MIN_CLIP_MS);
    expect(parts[1].out_ms - parts[1].in_ms).toBe(MIN_CLIP_MS);
  });

  test('splits a range by equal count and enforces board bounds', () => {
    expect(splitRangeIntoChunks(10_000, 40_000, { kind: 'count', count: 3 }, 'Part')).toEqual([
      { in_ms: 10_000, out_ms: 20_000, label: 'Part (1/3)' },
      { in_ms: 20_000, out_ms: 30_000, label: 'Part (2/3)' },
      { in_ms: 30_000, out_ms: 40_000, label: 'Part (3/3)' },
    ]);

    // Too short to divide into 3 valid >=500ms clips.
    expect(splitRangeIntoChunks(0, 1_400, { kind: 'count', count: 3 })).toEqual([]);
    expect(splitRangeIntoChunks(0, 10_000, { kind: 'count', count: 1 })).toEqual([]);
    expect(splitRangeIntoChunks(0, 10_000, { kind: 'duration', chunkMs: 200 })).toEqual([]);

    // Very long range split by 2 still subdivides chunks exceeding MAX_BOARD_CLIP_MS.
    const longParts = splitRangeIntoChunks(0, MAX_BOARD_CLIP_MS * 3, { kind: 'count', count: 2 });
    expect(longParts.length).toBe(4);
    for (const part of longParts) {
      expect(part.out_ms - part.in_ms).toBeLessThanOrEqual(MAX_BOARD_CLIP_MS);
      expect(part.out_ms - part.in_ms).toBeGreaterThanOrEqual(MIN_CLIP_MS);
    }
  });

  test('planChunkClips replaces chosen clips in place, preserves order, and enforces 200-clip cap', () => {
    const edl = board([
      ['a', 's', 0, 60_000, 'First'],
      ['b', 's', 70_000, 80_000, 'Short'],
      ['c', 's', 80_000, 120_000, 'Last'],
    ]);
    const plan = planChunkClips(adjustableClips(edl, []), { kind: 'duration', chunkMs: 30_000 });
    expect(plan.tooMany).toBe(false);
    expect(plan.beforeCount).toBe(2);
    expect(plan.afterCount).toBe(4);

    const after = applyBoardOps(edl, plan.ops);
    expect(after.map((c) => [c.in_ms, c.out_ms, c.label])).toEqual([
      [0, 30_000, 'First (1/2)'],
      [30_000, 60_000, 'First (2/2)'],
      [70_000, 80_000, 'Short'],
      [80_000, 110_000, 'Last (1/2)'],
      [110_000, 120_000, 'Last (2/2)'],
    ]);

    // Enforces board cap without mutating.
    const blocked = planChunkClips(adjustableClips(edl, []), { kind: 'count', count: 5 }, 5);
    expect(blocked.tooMany).toBe(true);
    expect(blocked.ops).toEqual([]);
  });

  test('chunking always tiles [inMs, outMs] seamlessly with valid clip durations', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 0, max: 3_600_000 }),
        fc.integer({ min: MIN_CLIP_MS, max: 3_600_000 }),
        fc.integer({ min: MIN_CLIP_MS, max: MAX_BOARD_CLIP_MS }),
        (inMs, span, chunkMs) => {
          const outMs = inMs + span;
          const parts = splitRangeIntoChunks(inMs, outMs, { kind: 'duration', chunkMs }, 'Clip');
          expect(parts.length).toBeGreaterThanOrEqual(1);
          expect(parts[0].in_ms).toBe(inMs);
          expect(parts.at(-1).out_ms).toBe(outMs);
          for (let i = 0; i < parts.length; i += 1) {
            const p = parts[i];
            expect(p.out_ms - p.in_ms).toBeGreaterThanOrEqual(MIN_CLIP_MS);
            expect(p.out_ms - p.in_ms).toBeLessThanOrEqual(MAX_BOARD_CLIP_MS);
            expect(Array.from(p.label).length).toBeLessThanOrEqual(MAX_CLIP_LABEL_CHARS);
            if (i > 0) expect(p.in_ms).toBe(parts[i - 1].out_ms);
          }
        },
      ),
    );
  });
});
