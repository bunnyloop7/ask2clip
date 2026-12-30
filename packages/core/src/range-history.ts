/** Undo and redo of the selected range of one video. */

export const MAX_RANGE_HISTORY = 50;

export interface RangeEntry {
  inMs: number;
  outMs: number;
}

export interface RangeHistory {
  past: readonly RangeEntry[];
  present: RangeEntry | null;
  future: readonly RangeEntry[];
}

export interface RangeHistoryStep {
  history: RangeHistory;
  /** The range to show, or `null` if there was nothing to undo or redo. */
  entry: RangeEntry | null;
}

export function emptyRangeHistory(): RangeHistory {
  return { past: [], present: null, future: [] };
}

export function initRangeHistory(entry: RangeEntry): RangeHistory {
  return { past: [], present: entry, future: [] };
}

export function pushRangeHistory(history: RangeHistory, entry: RangeEntry): RangeHistory {
  const { past, present } = history;
  if (present && present.inMs === entry.inMs && present.outMs === entry.outMs) return history;
  return {
    past: present ? [...past, present].slice(-MAX_RANGE_HISTORY) : past,
    present: entry,
    future: [],
  };
}

export function canUndoRange(history: RangeHistory): boolean {
  return history.past.length > 0;
}

export function canRedoRange(history: RangeHistory): boolean {
  return history.future.length > 0;
}

export function undoRangeHistory(history: RangeHistory): RangeHistoryStep {
  const { past, present, future } = history;
  const entry = past.at(-1);
  if (!entry || !present) return { history, entry: null };
  return {
    history: { past: past.slice(0, -1), present: entry, future: [present, ...future] },
    entry,
  };
}

export function redoRangeHistory(history: RangeHistory): RangeHistoryStep {
  const { past, present, future } = history;
  const [entry, ...rest] = future;
  if (!entry || !present) return { history, entry: null };
  return { history: { past: [...past, present], present: entry, future: rest }, entry };
}
