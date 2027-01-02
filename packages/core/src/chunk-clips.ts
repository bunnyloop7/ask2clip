/** Splitting a range or board clips into contiguous chunks of equal length or count. */
import type { AdjustClip } from './adjust-clips';
import { boardClipParts, MAX_BOARD_CLIPS, MAX_CLIP_LABEL_CHARS, type NewBoardClip } from './board';
import { MAX_BOARD_CLIP_MS, MIN_CLIP_MS, sanitizeInlineText } from './review';

export const CHUNK_DURATION_PRESETS_MS = [15_000, 30_000, 60_000] as const;
export const CHUNK_COUNT_PRESETS = [2, 3, 4] as const;

export type ChunkMode = { kind: 'duration'; chunkMs: number } | { kind: 'count'; count: number };

function numberedLabel(base: string, part: number, total: number): string {
  const clean = sanitizeInlineText(base);
  if (!clean) return '';
  if (total <= 1) return Array.from(clean).slice(0, MAX_CLIP_LABEL_CHARS).join('').trimEnd();
  const suffix = ` (${part + 1}/${total})`;
  const head = Array.from(clean)
    .slice(0, Math.max(0, MAX_CLIP_LABEL_CHARS - suffix.length))
    .join('')
    .trimEnd();
  return head ? `${head}${suffix}` : '';
}

function labelParts(
  spans: readonly { inMs: number; outMs: number }[],
  label: string,
): NewBoardClip[] {
  return spans.map((span, index) => ({
    in_ms: span.inMs,
    out_ms: span.outMs,
    label: numberedLabel(label, index, spans.length),
  }));
}

/**
 * Splits `[inMs, outMs]` into contiguous parts by target duration or equal part count.
 * Every returned part stays inside `[MIN_CLIP_MS, MAX_BOARD_CLIP_MS]`.
 */
export function splitRangeIntoChunks(
  inMs: number,
  outMs: number,
  mode: ChunkMode,
  label = '',
): NewBoardClip[] {
  if (!Number.isFinite(inMs) || !Number.isFinite(outMs)) return [];
  const from = Math.max(0, Math.round(inMs));
  const to = Math.round(outMs);
  const span = to - from;
  if (span < MIN_CLIP_MS) return [];

  if (mode.kind === 'duration') {
    if (!Number.isFinite(mode.chunkMs)) return [];
    const chunkMs = Math.round(mode.chunkMs);
    if (chunkMs < MIN_CLIP_MS || chunkMs > MAX_BOARD_CLIP_MS) return [];
    if (span <= chunkMs) return boardClipParts(from, to, sanitizeInlineText(label));

    const full = Math.floor(span / chunkMs);
    const remainder = span - full * chunkMs;
    const spans: { inMs: number; outMs: number }[] = [];

    if (remainder === 0) {
      for (let i = 0; i < full; i += 1) {
        spans.push({ inMs: from + i * chunkMs, outMs: from + (i + 1) * chunkMs });
      }
    } else if (remainder < MIN_CLIP_MS) {
      if (chunkMs + remainder <= MAX_BOARD_CLIP_MS) {
        // Fold a tiny tail (< 500 ms) into the last full chunk when it still fits the board limit.
        for (let i = 0; i < full; i += 1) {
          spans.push({
            inMs: from + i * chunkMs,
            outMs: i === full - 1 ? to : from + (i + 1) * chunkMs,
          });
        }
      } else {
        // The last chunk is already near MAX_BOARD_CLIP_MS: borrow just enough so the tail is valid.
        const splitAt = to - MIN_CLIP_MS;
        for (let i = 0; i < full - 1; i += 1) {
          spans.push({ inMs: from + i * chunkMs, outMs: from + (i + 1) * chunkMs });
        }
        spans.push({ inMs: from + (full - 1) * chunkMs, outMs: splitAt });
        spans.push({ inMs: splitAt, outMs: to });
      }
    } else {
      for (let i = 0; i < full; i += 1) {
        spans.push({ inMs: from + i * chunkMs, outMs: from + (i + 1) * chunkMs });
      }
      spans.push({ inMs: from + full * chunkMs, outMs: to });
    }
    return labelParts(spans, label);
  }

  if (!Number.isFinite(mode.count)) return [];
  const count = Math.floor(mode.count);
  if (count < 2 || count > MAX_BOARD_CLIPS) return [];
  if (Math.floor(span / count) < MIN_CLIP_MS) return [];

  const at = (index: number) => from + Math.round((span * index) / count);
  const rawSpans: { inMs: number; outMs: number }[] = [];
  for (let i = 0; i < count; i += 1) {
    const start = at(i);
    const end = at(i + 1);
    if (end - start < MIN_CLIP_MS) return [];
    if (end - start > MAX_BOARD_CLIP_MS) {
      for (const sub of boardClipParts(start, end, '')) {
        rawSpans.push({ inMs: sub.in_ms, outMs: sub.out_ms });
      }
    } else {
      rawSpans.push({ inMs: start, outMs: end });
    }
  }
  return labelParts(rawSpans, label);
}

export interface ChunkPlan {
  /** For one `edl_apply_ops` call, so that one undo restores every split clip. */
  ops: Record<string, unknown>[];
  beforeCount: number;
  afterCount: number;
  tooMany: boolean;
}

/**
 * Splits every chosen board clip that divides into 2+ parts in place, preserving board order.
 * Leaves clips that are already shorter than the requested duration untouched.
 */
export function planChunkClips(
  clips: readonly AdjustClip[],
  mode: ChunkMode,
  maxBoardClips = MAX_BOARD_CLIPS,
): ChunkPlan {
  const ops: Record<string, unknown>[] = [];
  let beforeCount = 0;
  let afterCount = 0;

  for (let index = 0; index < clips.length; index += 1) {
    const clip = clips[index];
    if (!clip?.isChosen) continue;
    const parts = splitRangeIntoChunks(clip.in_ms, clip.out_ms, mode, clip.label);
    if (parts.length < 2) continue;
    const [first, ...rest] = parts;
    if (!first || rest.length === 0) continue;

    beforeCount += 1;
    afterCount += parts.length;
    const beforeClipId = clips[index + 1]?.id ?? null;

    ops.push({
      op: 'update_clip_range',
      clip_id: clip.id,
      in_ms: first.in_ms,
      out_ms: first.out_ms,
    });
    if (first.label !== clip.label) {
      ops.push({ op: 'set_clip_label', clip_id: clip.id, label: first.label });
    }
    for (const part of rest) {
      ops.push({
        op: 'add_clip',
        source: { source_id: clip.sourceId },
        in_ms: part.in_ms,
        out_ms: part.out_ms,
        label: part.label || undefined,
        before_clip_id: beforeClipId,
      });
    }
  }

  const tooMany = clips.length - beforeCount + afterCount > maxBoardClips;
  return {
    ops: tooMany || beforeCount === 0 ? [] : ops,
    beforeCount,
    afterCount,
    tooMany,
  };
}
