/** Changing many clips of the board at once. One `edl_apply_ops` call, so one undo. */
import { boardClipParts, MAX_BOARD_CLIPS, MAX_CLIP_LABEL_CHARS } from './board';
import type { Chapter, Clip, ClipEdl, Cue, Source } from './generated/contracts';
import type { MessageCatalog } from './i18n';
import {
  joinLines,
  MAX_BOARD_CLIP_MS,
  MIN_CLIP_MS,
  overlapMs,
  sanitizeInlineText,
  truncateAtWord,
} from './review';
import { formatTime } from './time';
import { slipTimelineRange } from './timeline';

/** Clips of one video that are this close are one moment. */
export const JOIN_GAP_MS = 100;

export interface AdjustClip {
  id: string;
  sourceId: string;
  /** Of the video. */
  durationMs: number;
  in_ms: number;
  out_ms: number;
  label: string;
  /** Only these are changed. */
  isChosen: boolean;
}

export interface AdjustPlan {
  /** For one `edl_apply_ops` call. */
  ops: Record<string, unknown>[];
  /** Clips that get another range or label, or become part of another one. */
  changed: number;
  /** The total length of the chosen clips. */
  beforeMs: number;
  afterMs: number;
  joinedFrom: number;
  joinedInto: number;
  atEdge: number;
  isOffTarget: boolean;
  /** Each removed clip and the one that it became part of. */
  joinedTo: ReadonlyMap<string, string>;
}

/** All clips in the order of the board. Fewer than two selected clips mean all of them. */
export function adjustableClips(
  edl: {
    sources: readonly Pick<Source, 'source_id' | 'duration_ms'>[];
    clips: readonly Pick<Clip, 'clip_id' | 'source_id' | 'in_ms' | 'out_ms' | 'label'>[];
    sequence: readonly string[];
  },
  selectedIds: readonly string[],
): AdjustClip[] {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const durations = new Map(edl.sources.map((source) => [source.source_id, source.duration_ms]));
  const selected = selectedIds.length >= 2 ? new Set(selectedIds) : null;
  return edl.sequence.flatMap((id) => {
    const clip = clips.get(id);
    const durationMs = clip && durations.get(clip.source_id);
    if (!clip || durationMs === undefined) return [];
    const { source_id: sourceId, in_ms, out_ms, label } = clip;
    const isChosen = selected?.has(id) ?? true;
    return [{ id, sourceId, durationMs, in_ms, out_ms, label, isChosen }];
  });
}

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
const lengthOf = (clip: AdjustClip) => clip.out_ms - clip.in_ms;
const chosenTotal = (clips: readonly AdjustClip[]) =>
  clips.reduce((sum, clip) => (clip.isChosen ? sum + lengthOf(clip) : sum), 0);

interface Joined {
  clips: readonly AdjustClip[];
  joinedTo: Map<string, string>;
  joinedInto: number;
}

function isSameMoment(head: AdjustClip, next: AdjustClip): boolean {
  return (
    head.isChosen &&
    next.isChosen &&
    head.sourceId === next.sourceId &&
    next.in_ms >= head.in_ms &&
    next.in_ms - head.out_ms <= JOIN_GAP_MS &&
    Math.max(head.out_ms, next.out_ms) - head.in_ms <= MAX_BOARD_CLIP_MS
  );
}

function joinedLabel(labels: readonly string[]): string {
  const text = [...new Set(labels.filter(Boolean))].join(' / ');
  return Array.from(text)
    .slice(0, MAX_CLIP_LABEL_CHARS)
    .join('')
    .replace(/[\s/]+$/, '');
}

/** Neighbours on the board that follow each other in the video become one. */
function join(clips: readonly AdjustClip[]): Joined {
  const groups: { head: AdjustClip; labels: string[] }[] = [];
  const joinedTo = new Map<string, string>();
  for (const clip of clips) {
    const group = groups.at(-1);
    if (group && isSameMoment(group.head, clip)) {
      group.head = { ...group.head, out_ms: Math.max(group.head.out_ms, clip.out_ms) };
      group.labels.push(clip.label);
      joinedTo.set(clip.id, group.head.id);
    } else {
      groups.push({ head: clip, labels: [clip.label] });
    }
  }
  return {
    clips: groups.map(({ head, labels }) =>
      labels.length > 1 ? { ...head, label: joinedLabel(labels) } : head,
    ),
    joinedTo,
    joinedInto: new Set(joinedTo.values()).size,
  };
}

function plan(
  before: readonly AdjustClip[],
  after: Joined,
  atEdge = 0,
  isOffTarget = false,
): AdjustPlan {
  const kept = new Map(after.clips.map((clip) => [clip.id, clip]));
  const ops: Record<string, unknown>[] = [];
  let changed = 0;
  for (const clip of before) {
    const next = kept.get(clip.id);
    const count = ops.length;
    if (!next) {
      ops.push({ op: 'remove_clip', clip_id: clip.id });
    } else {
      if (next.in_ms !== clip.in_ms || next.out_ms !== clip.out_ms) {
        const { in_ms, out_ms } = next;
        ops.push({ op: 'update_clip_range', clip_id: clip.id, in_ms, out_ms });
      }
      if (next.label !== clip.label) {
        ops.push({ op: 'set_clip_label', clip_id: clip.id, label: next.label });
      }
    }
    if (ops.length > count) changed += 1;
  }
  return {
    ops,
    changed,
    beforeMs: chosenTotal(before),
    afterMs: chosenTotal(after.clips),
    joinedFrom: after.joinedTo.size + after.joinedInto,
    joinedInto: after.joinedInto,
    atEdge,
    isOffTarget,
    joinedTo: after.joinedTo,
  };
}

const unjoined = (clips: readonly AdjustClip[]): Joined => ({
  clips,
  joinedTo: new Map(),
  joinedInto: 0,
});

export function planJoin(clips: readonly AdjustClip[]): AdjustPlan {
  return plan(clips, join(clips));
}

/** The range after both edges have moved, inside the video and the limits of the board. */
function shifted(clip: AdjustClip, startMs: number, endMs: number): AdjustClip {
  const total = clip.durationMs;
  const wantedIn = clip.in_ms + startMs;
  const wantedOut = clip.out_ms + endMs;
  let inMs = clamp(wantedIn, 0, total);
  let outMs = clamp(wantedOut, 0, total);
  if (outMs - inMs < MIN_CLIP_MS) {
    // An edge that was not moved stays. Two moving edges leave the shortest clip between them.
    if (endMs === 0) inMs = outMs - MIN_CLIP_MS;
    else if (startMs !== 0) inMs = Math.round((wantedIn + wantedOut - MIN_CLIP_MS) / 2);
    inMs = clamp(inMs, 0, total - MIN_CLIP_MS);
    outMs = inMs + MIN_CLIP_MS;
  } else if (outMs - inMs > MAX_BOARD_CLIP_MS) {
    // The end gives way first, as far as it has grown.
    outMs = Math.max(inMs + MAX_BOARD_CLIP_MS, Math.min(outMs, clip.out_ms));
    inMs = outMs - MAX_BOARD_CLIP_MS;
  }
  return { ...clip, in_ms: inMs, out_ms: outMs };
}

/** `joinAfter` also joins what overlaps once the edges have moved. */
export function planShift(
  clips: readonly AdjustClip[],
  startMs: number,
  endMs: number,
  joinAfter: boolean,
): AdjustPlan {
  if (startMs === 0 && endMs === 0) return plan(clips, unjoined(clips));
  let atEdge = 0;
  const moved = clips.map((clip) => {
    if (!clip.isChosen) return clip;
    if (clip.in_ms + startMs < 0 || clip.out_ms + endMs > clip.durationMs) atEdge += 1;
    return shifted(clip, startMs, endMs);
  });
  return plan(clips, joinAfter ? join(moved) : unjoined(moved), atEdge);
}

/**
 * Moves every chosen clip by `deltaMs` while keeping its exact duration inside the video.
 * `joinAfter` also joins neighbours that overlap once they have moved.
 */
export function planSlip(
  clips: readonly AdjustClip[],
  deltaMs: number,
  joinAfter: boolean,
): AdjustPlan {
  if (!Number.isFinite(deltaMs) || Math.round(deltaMs) === 0) return plan(clips, unjoined(clips));
  const step = Math.round(deltaMs);
  let atEdge = 0;
  const moved = clips.map((clip) => {
    if (!clip.isChosen) return clip;
    const span = clip.out_ms - clip.in_ms;
    const maxStart = Math.max(0, clip.durationMs - span);
    const wantedIn = clip.in_ms + step;
    if (wantedIn < 0 || wantedIn > maxStart) atEdge += 1;
    const next = slipTimelineRange(clip.in_ms, clip.out_ms, step, clip.durationMs);
    return { ...clip, in_ms: next.inMs, out_ms: next.outMs };
  });
  return plan(clips, joinAfter ? join(moved) : unjoined(moved), atEdge);
}

/**
 * Lengths in proportion to `lengths`, within `[min, max]` each, that add up to `target`. What one
 * cannot take goes to the others. `target` has to lie between the sums of the limits.
 */
function proportional(
  items: readonly { length: number; min: number; max: number }[],
  target: number,
): number[] {
  const scaled = (factor: number) =>
    items.map(({ length, min, max }) => clamp(length * factor, min, max));
  const sum = (values: readonly number[]) => values.reduce((total, value) => total + value, 0);
  let low = 0;
  let high = Math.max(...items.map(({ length, max }) => max / length));
  for (let step = 0; step < 100; step += 1) {
    const middle = (low + high) / 2;
    if (sum(scaled(middle)) <= target) low = middle;
    else high = middle;
  }
  const exact = scaled(low);
  const whole = exact.map(Math.floor);
  // The milliseconds that rounding down has left go to those that have lost the most.
  const byLoss = exact
    .map((value, index) => ({ index, loss: value - Math.floor(value) }))
    .sort((a, b) => b.loss - a.loss);
  let left = target - sum(whole);
  while (left > 0) {
    const before = left;
    for (const { index } of byLoss) {
      const value = whole[index] as number;
      if (left > 0 && value < (items[index]?.max ?? 0)) {
        whole[index] = value + 1;
        left -= 1;
      }
    }
    if (left === before) break;
  }
  return whole;
}

/** Every start stays and the ends move, so that the chosen clips are `targetMs` long together. */
export function planFit(clips: readonly AdjustClip[], targetMs: number): AdjustPlan {
  const items = clips
    .filter((clip) => clip.isChosen)
    .map((clip) => {
      const length = lengthOf(clip);
      const room = Math.min(clip.durationMs - clip.in_ms, MAX_BOARD_CLIP_MS);
      return { length, min: Math.min(length, MIN_CLIP_MS), max: Math.max(length, room) };
    });
  if (items.length === 0) return plan(clips, unjoined(clips));
  const reachable = clamp(
    targetMs,
    items.reduce((sum, item) => sum + item.min, 0),
    items.reduce((sum, item) => sum + item.max, 0),
  );
  const lengths = proportional(items, reachable);
  const isLonger = targetMs > chosenTotal(clips);
  let atEdge = 0;
  let next = 0;
  const fitted = clips.map((clip) => {
    if (!clip.isChosen) return clip;
    const outMs = clip.in_ms + (lengths[next++] as number);
    if (isLonger && outMs === clip.durationMs) atEdge += 1;
    return { ...clip, out_ms: outMs };
  });
  return plan(clips, unjoined(fitted), atEdge, reachable !== targetMs);
}

export interface BatchLabelPlan {
  /** For one `edl_apply_ops` call. */
  ops: Record<string, unknown>[];
  changed: number;
  /** The new labels of the first and the last clip that changes. */
  sampleFirst: string;
  sampleLast: string;
}

/**
 * The chosen clips get the same label, or `base 1`, `base 2`, … in the order of the board. An empty
 * label without numbers clears them.
 */
export function planBatchLabel(
  clips: readonly AdjustClip[],
  baseLabel: string,
  numbered: boolean,
): BatchLabelPlan {
  const base = sanitizeInlineText(baseLabel);
  const changes = clips
    .filter((clip) => clip.isChosen)
    .flatMap((clip, index) => {
      const text = numbered ? `${base} ${index + 1}`.trim() : base;
      // As the board keeps it: it cuts off by code points and drops a space at the end.
      const label = Array.from(text).slice(0, MAX_CLIP_LABEL_CHARS).join('').trimEnd();
      return label === clip.label ? [] : [{ op: 'set_clip_label', clip_id: clip.id, label }];
    });
  return {
    ops: changes,
    changed: changes.length,
    sampleFirst: changes[0]?.label ?? '',
    sampleLast: changes.at(-1)?.label ?? '',
  };
}

function escapeRegExp(literal: string): string {
  return literal.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/**
 * Replaces every literal occurrence of `findText` with `replaceText` in chosen clip labels.
 * Safe against regex injection and replacement `$` patterns.
 */
export function planReplaceLabels(
  clips: readonly AdjustClip[],
  findText: string,
  replaceText: string,
  options: { ignoreCase?: boolean } = {},
): BatchLabelPlan {
  const needle = sanitizeInlineText(findText);
  if (!needle) return { ops: [], changed: 0, sampleFirst: '', sampleLast: '' };
  const replacement = sanitizeInlineText(replaceText);
  const pattern = options.ignoreCase ? new RegExp(escapeRegExp(needle), 'giu') : null;
  const changes = clips
    .filter((clip) => clip.isChosen && clip.label.length > 0)
    .flatMap((clip) => {
      const replaced = pattern
        ? clip.label.replace(pattern, () => replacement)
        : clip.label.split(needle).join(replacement);
      const clean = sanitizeInlineText(replaced);
      const label = Array.from(clean).slice(0, MAX_CLIP_LABEL_CHARS).join('').trimEnd();
      return label === clip.label ? [] : [{ op: 'set_clip_label', clip_id: clip.id, label }];
    });
  return {
    ops: changes,
    changed: changes.length,
    sampleFirst: changes[0]?.label ?? '',
    sampleLast: changes.at(-1)?.label ?? '',
  };
}

/** A label that was taken from the transcript is this long at most. */
const MAX_CUE_LABEL_CHARS = 80;

/** What is known about a video without asking for it. */
export interface ClipLabelContext {
  chapters?: readonly Chapter[];
  cues?: readonly Cue[];
}

/** The title of the chapter that shares most with the clip, or else what is said in it. */
function foundLabel(clip: AdjustClip, context: ClipLabelContext | undefined): string {
  const { in_ms, out_ms } = clip;
  let chapter: Chapter | undefined;
  let most = 0;
  for (const candidate of context?.chapters ?? []) {
    const shared = overlapMs(candidate, in_ms, out_ms);
    if (shared > most) {
      chapter = candidate;
      most = shared;
    }
  }
  const title = sanitizeInlineText(chapter?.title ?? '');
  // As the board keeps it: it cuts off by code points and drops a space at the end.
  if (title) return Array.from(title).slice(0, MAX_CLIP_LABEL_CHARS).join('').trimEnd();
  const lines = (context?.cues ?? [])
    .filter((cue) => overlapMs(cue, in_ms, out_ms) > 0)
    .flatMap((cue) => cue.text.split(/[\r\n]+/))
    .map(sanitizeInlineText);
  return truncateAtWord(joinLines(lines), MAX_CUE_LABEL_CHARS);
}

/** Chosen clips without a label get one from their video. A label that is there stays. */
export function planAutoLabel(
  clips: readonly AdjustClip[],
  contextBySourceId: Readonly<Record<string, ClipLabelContext>>,
): BatchLabelPlan {
  const changes = clips
    .filter((clip) => clip.isChosen && clip.label.trim() === '')
    .flatMap((clip) => {
      const label = foundLabel(clip, contextBySourceId[clip.sourceId]);
      return label ? [{ op: 'set_clip_label', clip_id: clip.id, label }] : [];
    });
  return {
    ops: changes,
    changed: changes.length,
    sampleFirst: changes[0]?.label ?? '',
    sampleLast: changes.at(-1)?.label ?? '',
  };
}

export interface DeduplicatePlan {
  /** For one `edl_apply_ops` call. */
  ops: Record<string, unknown>[];
  removed: number;
}

/** Of chosen clips with the same video and range, only the first on the board stays. */
export function planDeduplicate(clips: readonly AdjustClip[]): DeduplicatePlan {
  const seen = new Set<string>();
  const ops: Record<string, unknown>[] = [];
  for (const clip of clips) {
    if (!clip.isChosen) continue;
    const key = JSON.stringify([clip.sourceId, clip.in_ms, clip.out_ms]);
    if (seen.has(key)) ops.push({ op: 'remove_clip', clip_id: clip.id });
    else seen.add(key);
  }
  return { ops, removed: ops.length };
}

/** `1:00` or `1:12.5`: fractions only where there are some. */
function shortTime(ms: number): string {
  return formatTime(ms)
    .replace(/(\.\d*?)0+$/, '$1')
    .replace(/\.$/, '');
}

interface Range {
  inMs: number;
  outMs: number;
}

/** What of the video is not in `ranges`, in parts that each can be a clip. */
function gaps(ranges: readonly Range[], durationMs: number): Range[] {
  const total = Math.floor(durationMs);
  const found: Range[] = [];
  let at = 0;
  const add = (end: number) => {
    if (end - at < MIN_CLIP_MS) return;
    for (const part of boardClipParts(at, end, '')) {
      found.push({ inMs: part.in_ms, outMs: part.out_ms });
    }
  };
  for (const range of [...ranges].sort((a, b) => a.inMs - b.inMs)) {
    add(clamp(range.inMs, 0, total));
    at = Math.max(at, clamp(range.outMs, 0, total));
  }
  add(total);
  return found;
}

/** What of the video lies before and after the range. */
export function outsideRangeClips(inMs: number, outMs: number, durationMs: number): Range[] {
  return gaps([{ inMs, outMs }], durationMs);
}

export interface InvertPlan {
  /** For one `edl_apply_ops` call. */
  ops: Record<string, unknown>[];
  /** The chosen clips and those that take their place. */
  beforeCount: number;
  afterCount: number;
  beforeMs: number;
  afterMs: number;
  /** The board would hold more clips than it takes. */
  tooMany: boolean;
}

/**
 * Per video, the chosen clips become what they leave out, where the first of them was. The board
 * checks its limits after all operations, so adding before removing is safe.
 */
export function planInvert(
  clips: readonly AdjustClip[],
  maxBoardClips = MAX_BOARD_CLIPS,
): InvertPlan {
  const groups = new Map<string, AdjustClip[]>();
  for (const clip of clips) {
    if (!clip.isChosen) continue;
    const group = groups.get(clip.sourceId);
    if (group) group.push(clip);
    else groups.set(clip.sourceId, [clip]);
  }
  const adds: Record<string, unknown>[] = [];
  const removes: Record<string, unknown>[] = [];
  let afterMs = 0;
  for (const [sourceId, group] of groups) {
    const first = group[0] as AdjustClip;
    const ranges = group.map((clip) => ({ inMs: clip.in_ms, outMs: clip.out_ms }));
    for (const { inMs, outMs } of gaps(ranges, first.durationMs)) {
      afterMs += outMs - inMs;
      adds.push({
        op: 'add_clip',
        source: { source_id: sourceId },
        in_ms: inMs,
        out_ms: outMs,
        before_clip_id: first.id,
      });
    }
    for (const clip of group) removes.push({ op: 'remove_clip', clip_id: clip.id });
  }
  const tooMany = clips.length - removes.length + adds.length > maxBoardClips;
  return {
    // Nothing outside any of the chosen clips: the board is not just emptied.
    ops: tooMany || adds.length === 0 ? [] : [...adds, ...removes],
    beforeCount: removes.length,
    afterCount: adds.length,
    beforeMs: chosenTotal(clips),
    afterMs,
    tooMany,
  };
}

export type SplitPlan =
  | { ok: true; splitMs: number; ops: Record<string, unknown>[] }
  | { ok: false; reason: 'no_clip' | 'too_close_to_edge' | 'board_full' };

/** One clip becomes two that meet at `atMs`. One `edl_apply_ops` call, so one undo. */
export function planSplitClip(
  edl: Pick<ClipEdl, 'sequence'> & {
    clips: readonly Pick<Clip, 'clip_id' | 'source_id' | 'in_ms' | 'out_ms' | 'label'>[];
  },
  clipId: string,
  atMs: number,
): SplitPlan {
  const clip = edl.clips.find((c) => c.clip_id === clipId);
  const index = edl.sequence.indexOf(clipId);
  if (!clip || index < 0) return { ok: false, reason: 'no_clip' };
  if (edl.sequence.length >= MAX_BOARD_CLIPS) return { ok: false, reason: 'board_full' };
  const splitMs = Math.round(atMs);
  const { clip_id, source_id, in_ms, out_ms, label } = clip;
  if (!(splitMs - in_ms >= MIN_CLIP_MS && out_ms - splitMs >= MIN_CLIP_MS)) {
    return { ok: false, reason: 'too_close_to_edge' };
  }
  return {
    ok: true,
    splitMs,
    ops: [
      { op: 'update_clip_range', clip_id, in_ms, out_ms: splitMs },
      {
        op: 'add_clip',
        source: { source_id },
        in_ms: splitMs,
        out_ms,
        label: label || undefined,
        before_clip_id: edl.sequence[index + 1] ?? null,
      },
    ],
  };
}

/** What the plan does, one short statement each. Empty if there is nothing to say. */
export function adjustSummary(plan: AdjustPlan, t: MessageCatalog): string[] {
  const lines: string[] = [];
  if (plan.beforeMs !== plan.afterMs) {
    lines.push(
      t.adjustTotal
        .replace('{from}', shortTime(plan.beforeMs))
        .replace('{to}', shortTime(plan.afterMs)),
    );
  }
  if (plan.joinedFrom > 0) {
    lines.push(
      t.adjustJoined
        .replace('{n}', String(plan.joinedFrom))
        .replace('{m}', String(plan.joinedInto)),
    );
  }
  if (lines.length === 0 && plan.changed > 0) {
    lines.push(t.adjustChanged.replace('{n}', String(plan.changed)));
  }
  if (plan.atEdge > 0) {
    lines.push(
      plan.atEdge === 1 ? t.adjustAtEdgeOne : t.adjustAtEdge.replace('{n}', String(plan.atEdge)),
    );
  }
  if (plan.isOffTarget) lines.push(t.adjustOffTarget);
  return lines;
}

/** For the notice of the board, after the plan was applied. */
export function adjustNotice(plan: AdjustPlan, t: MessageCatalog): string {
  return t.adjustDone.replace('{changes}', adjustSummary(plan, t).join(' \u00b7 '));
}
