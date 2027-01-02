/** Choosing several clips of the board, and what can be done with them at once. */
import type { Clip, Os } from './generated/contracts';

export interface ClipSelection {
  /** The clips that were chosen together. Empty: only the current clip. */
  ids: readonly string[];
  /** Where a Shift selection starts. */
  anchor: string | null;
  /** Its other end, which the keys move. */
  lead: string | null;
}

export const NO_SELECTION: ClipSelection = { ids: [], anchor: null, lead: null };

export type SelectionEvent =
  | { type: 'toggle'; id: string }
  | { type: 'extend_to'; id: string }
  | { type: 'extend_by'; delta: -1 | 1 }
  | { type: 'all' }
  | { type: 'none' };

export interface SelectionContext {
  /** The board in its order. */
  order: readonly string[];
  /** The clip that is open in the player. */
  currentId: string | null;
}

export type ClipStep = 'previous' | 'next' | 'first' | 'last';

/** The clips that an action works on, in the order of the board. */
export function selectedClipIds(
  selection: ClipSelection,
  order: readonly string[],
  currentId: string | null,
): string[] {
  const chosen = new Set(selection.ids);
  const ids = order.filter((id) => chosen.has(id));
  if (ids.length > 0) return ids;
  return currentId !== null && order.includes(currentId) ? [currentId] : [];
}

/** The clip that the arrow keys, `Home` and `End` lead to. */
export function stepClipId(
  order: readonly string[],
  fromId: string | null,
  to: ClipStep,
): string | null {
  const from = fromId === null ? -1 : order.indexOf(fromId);
  const last = order.length - 1;
  let index: number;
  if (to === 'first') index = 0;
  else if (to === 'last') index = last;
  else if (to === 'next') index = Math.min(last, from + 1);
  else index = from < 0 ? last : Math.max(0, from - 1);
  return order[index] ?? null;
}

export function selectionReducer(
  selection: ClipSelection,
  event: SelectionEvent,
  { order, currentId }: SelectionContext,
): ClipSelection {
  const known = (id: string | null) => (id !== null && order.includes(id) ? id : null);
  const extendTo = (id: string): ClipSelection => {
    const anchor = known(selection.anchor) ?? known(currentId) ?? id;
    const [from, to] = [order.indexOf(anchor), order.indexOf(id)].sort((a, b) => a - b);
    return { ids: order.slice(from, (to ?? 0) + 1), anchor, lead: id };
  };

  switch (event.type) {
    case 'toggle': {
      const before = selectedClipIds(selection, order, currentId);
      const ids = before.includes(event.id)
        ? before.filter((id) => id !== event.id)
        : [...before, event.id];
      return { ids, anchor: event.id, lead: event.id };
    }
    case 'extend_to':
      return known(event.id) ? extendTo(event.id) : selection;
    case 'extend_by': {
      const from = known(selection.lead) ?? known(currentId);
      const id = stepClipId(order, from, event.delta > 0 ? 'next' : 'previous');
      return id === null ? selection : extendTo(id);
    }
    case 'all':
      return {
        ids: [...order],
        anchor: known(currentId) ?? order[0] ?? null,
        lead: order.at(-1) ?? null,
      };
    case 'none':
      return NO_SELECTION;
  }
}

export interface MoveClipOp extends Record<string, unknown> {
  op: 'move_clip';
  clip_id: string;
  before_clip_id: string | null;
}

/**
 * One step up or down for the chosen clips, which end up next to each other in the order they
 * had. Empty if that changes nothing.
 */
export function moveBlockOps(
  order: readonly string[],
  chosen: readonly string[],
  direction: -1 | 1,
): MoveClipOp[] {
  const isChosen = new Set(chosen);
  const block = order.filter((id) => isChosen.has(id));
  if (block.length === 0) return [];
  const rest = order.filter((id) => !isChosen.has(id));
  const at =
    direction < 0
      ? Math.max(0, order.indexOf(block[0] as string) - 1)
      : Math.min(rest.length, order.indexOf(block.at(-1) as string) - block.length + 2);
  const after = [...rest.slice(0, at), ...block, ...rest.slice(at)];
  if (after.every((id, index) => id === order[index])) return [];
  const before = rest[at] ?? null;
  return block.map((id) => ({ op: 'move_clip', clip_id: id, before_clip_id: before }));
}

/** Sources in the order of their first clip on the board, then the start time. */
export function sortBySourceAndTimeOps(
  clips: readonly Pick<Clip, 'clip_id' | 'source_id' | 'in_ms'>[],
): MoveClipOp[] {
  const rank = new Map<string, number>();
  for (const clip of clips) {
    if (!rank.has(clip.source_id)) rank.set(clip.source_id, rank.size);
  }
  const sorted = [...clips].sort(
    (a, b) => (rank.get(a.source_id) ?? 0) - (rank.get(b.source_id) ?? 0) || a.in_ms - b.in_ms,
  );
  if (sorted.every((clip, index) => clip === clips[index])) return [];
  return sorted.map((clip) => ({ op: 'move_clip', clip_id: clip.clip_id, before_clip_id: null }));
}

/**
 * Sorts clips by duration (shortest first; if already in ascending duration order, toggles to
 * longest first). Preserves relative order of equal-duration clips.
 */
export function sortByDurationOps(
  clips: readonly Pick<Clip, 'clip_id' | 'in_ms' | 'out_ms'>[],
  direction?: 'asc' | 'desc',
): { ops: MoveClipOp[]; direction: 'asc' | 'desc' } {
  const lengthOf = (clip: Pick<Clip, 'in_ms' | 'out_ms'>) => clip.out_ms - clip.in_ms;
  const orderWith = (dir: 'asc' | 'desc') =>
    [...clips].sort((a, b) =>
      dir === 'asc' ? lengthOf(a) - lengthOf(b) : lengthOf(b) - lengthOf(a),
    );
  const initialDir = direction ?? 'asc';
  let chosenDir = initialDir;
  let sorted = orderWith(chosenDir);
  if (direction === undefined && sorted.every((clip, index) => clip === clips[index])) {
    chosenDir = 'desc';
    sorted = orderWith('desc');
  }
  if (sorted.every((clip, index) => clip === clips[index])) {
    return { ops: [], direction: chosenDir };
  }
  return {
    ops: sorted.map((clip) => ({ op: 'move_clip', clip_id: clip.clip_id, before_clip_id: null })),
    direction: chosenDir,
  };
}

/** The current clip after a removal: the one that follows, if the current one is among them. */
export function clipAfterRemoval(
  order: readonly string[],
  removed: readonly string[],
  currentId: string | null,
): string | null {
  const gone = new Set(removed);
  if (currentId !== null && !gone.has(currentId) && order.includes(currentId)) return currentId;
  const current = currentId === null ? -1 : order.indexOf(currentId);
  const at = current >= 0 ? current : order.findIndex((id) => gone.has(id));
  const stays = (id: string) => !gone.has(id);
  return order.slice(at + 1).find(stays) ?? order.slice(0, Math.max(0, at)).findLast(stays) ?? null;
}

/** A copy of every chosen clip behind its original, as far as `room` goes. */
export function duplicateClipOps(
  edl: { clips: readonly Clip[]; sequence: readonly string[] },
  chosen: readonly string[],
  room: number,
): { ops: Record<string, unknown>[]; leftOut: number } {
  const byId = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const clips = chosen.flatMap((id) => byId.get(id) ?? []);
  const fitting = clips.slice(0, Math.max(0, room));
  return {
    ops: fitting.map((clip) => ({
      op: 'add_clip',
      source: { source_id: clip.source_id },
      in_ms: clip.in_ms,
      out_ms: clip.out_ms,
      label: clip.label || null,
      before_clip_id: edl.sequence[edl.sequence.indexOf(clip.clip_id) + 1] ?? null,
    })),
    leftOut: clips.length - fitting.length,
  };
}

/** Open the clip in the player, add or remove it from the selection, or select up to it. */
export type ClipPick = 'open' | 'toggle' | 'range';

/** What a click in a clip row does. `onControl`: it belongs to another control of the row. */
export function rowPick(
  keys: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean },
  os: Os,
  onControl: boolean,
): ClipPick | null {
  if (onControl) return null;
  if (keys.shiftKey) return 'range';
  return (os === 'macos' ? keys.metaKey : keys.ctrlKey) ? 'toggle' : 'open';
}
