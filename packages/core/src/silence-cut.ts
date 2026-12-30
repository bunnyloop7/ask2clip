/** Cutting the pauses out of a range, so that only the speaking parts remain. */
import { boardClipParts, MAX_BOARD_CLIPS } from './board';
import type { Clip, ClipEdl } from './generated/contracts';
import { MIN_CLIP_MS } from './review';

/** Only pauses at least this long are cut. */
export const MIN_CUT_SILENCE_MS = 1_000;
/** What stays of a pause on each side of the speech. */
export const SPEECH_PADDING_MS = 150;

export interface Silence {
  start_ms: number;
  end_ms: number;
}

export interface SpeechPart {
  inMs: number;
  outMs: number;
}

export interface SpeechParts {
  /** A single part is the range as it is. Empty if the range is too short for a clip. */
  parts: SpeechPart[];
  savedMs: number;
}

const lengthOf = (part: SpeechPart) => part.outMs - part.inMs;

export function speechPartsWithoutSilences(
  inMs: number,
  outMs: number,
  silences: readonly Silence[],
  durationMs: number,
  options: { minSilenceMs?: number; paddingMs?: number } = {},
): SpeechParts {
  const { minSilenceMs = MIN_CUT_SILENCE_MS, paddingMs = SPEECH_PADDING_MS } = options;
  const from = Math.max(0, Math.round(inMs));
  const to = Math.min(Math.floor(durationMs), Math.round(outMs));
  if (!(to - from >= MIN_CLIP_MS)) return { parts: [], savedMs: 0 };
  const unchanged: SpeechParts = { parts: [{ inMs: from, outMs: to }], savedMs: 0 };

  const long = silences
    .filter((s) => Math.min(s.end_ms, to) - Math.max(s.start_ms, from) >= minSilenceMs)
    .sort((a, b) => a.start_ms - b.start_ms);
  const kept: SpeechPart[] = [];
  let at = from;
  const keep = (end: number) => {
    // What lies inside a pause is only its padding at an edge of the range: there is no speech.
    const isPause = long.some((s) => s.start_ms <= at && end <= s.end_ms);
    if (end > at && !isPause) kept.push({ inMs: at, outMs: end });
  };
  for (const silence of long) {
    const cutIn = Math.max(from, Math.round(silence.start_ms) + paddingMs);
    const cutOut = Math.min(to, Math.round(silence.end_ms) - paddingMs);
    if (cutOut <= cutIn) continue;
    keep(cutIn);
    at = Math.max(at, cutOut);
  }
  keep(to);

  // A piece that is too short for a clip joins its nearest neighbor, across the gap.
  while (kept.length > 1) {
    const i = kept.findIndex((part) => lengthOf(part) < MIN_CLIP_MS);
    const part = kept[i];
    if (!part) break;
    const before = kept[i - 1];
    const after = kept[i + 1];
    const gapBefore = before ? part.inMs - before.outMs : Number.POSITIVE_INFINITY;
    const gapAfter = after ? after.inMs - part.outMs : Number.POSITIVE_INFINITY;
    const first = gapBefore <= gapAfter ? i - 1 : i;
    const head = kept[first] as SpeechPart;
    const tail = kept[first + 1] as SpeechPart;
    kept.splice(first, 2, { inMs: head.inMs, outMs: tail.outMs });
  }
  if (kept.some((part) => lengthOf(part) < MIN_CLIP_MS)) return unchanged;

  const parts = kept.flatMap((part) =>
    boardClipParts(part.inMs, part.outMs, '').map((p) => ({ inMs: p.in_ms, outMs: p.out_ms })),
  );
  const savedMs = to - from - parts.reduce((sum, part) => sum + lengthOf(part), 0);
  return parts.length < 2 || savedMs <= 0 ? unchanged : { parts, savedMs };
}

export type RemoveSilencesPlan =
  | { ok: true; parts: SpeechPart[]; savedMs: number; ops: Record<string, unknown>[] }
  | { ok: false; reason: 'no_clip' | 'no_silences' | 'board_full' };

/** The clip becomes its speaking parts, in its place. One `edl_apply_ops` call, so one undo. */
export function planRemoveSilences(
  edl: Pick<ClipEdl, 'sequence'> & {
    clips: readonly Pick<Clip, 'clip_id' | 'source_id' | 'in_ms' | 'out_ms' | 'label'>[];
  },
  clipId: string,
  silences: readonly Silence[],
  durationMs: number,
): RemoveSilencesPlan {
  const clip = edl.clips.find((c) => c.clip_id === clipId);
  const index = edl.sequence.indexOf(clipId);
  if (!clip || index < 0) return { ok: false, reason: 'no_clip' };
  const { parts, savedMs } = speechPartsWithoutSilences(
    clip.in_ms,
    clip.out_ms,
    silences,
    durationMs,
  );
  const [first, ...rest] = parts;
  if (!first || rest.length === 0) return { ok: false, reason: 'no_silences' };
  if (edl.sequence.length + rest.length > MAX_BOARD_CLIPS) {
    return { ok: false, reason: 'board_full' };
  }
  const before = edl.sequence[index + 1] ?? null;
  return {
    ok: true,
    parts,
    savedMs,
    ops: [
      { op: 'update_clip_range', clip_id: clipId, in_ms: first.inMs, out_ms: first.outMs },
      ...rest.map((part) => ({
        op: 'add_clip',
        source: { source_id: clip.source_id },
        in_ms: part.inMs,
        out_ms: part.outMs,
        label: clip.label || undefined,
        before_clip_id: before,
      })),
    ],
  };
}
