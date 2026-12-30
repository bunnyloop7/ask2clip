import type { ErrorCode } from './generated/contracts';
import { canonicalVideoUrl } from './links';

export const MAX_LINKS = 10;
export const LINK_LOOKUPS_AT_ONCE = 2;

/** After these, more requests would only make it worse (docs/03 §4.2). */
const STOPS_THE_LIST: readonly ErrorCode[] = ['SOURCE_BOT_CHECK', 'SOURCE_RATE_LIMITED'];

export type LinkState = 'waiting' | 'looking' | 'ready' | 'failed';

export interface LinkRow {
  id: number;
  url: string;
  /** The video the link names, or the link itself. */
  key: string;
  state: LinkState;
  /** Set when ready. */
  sourceKey?: string;
  /** Set when failed. */
  errorCode?: ErrorCode;
  /** Counted by the progress line. */
  inRun: boolean;
  /** Came with the newest list, of which the first link that works is opened. */
  latest: boolean;
}

export interface LinkList {
  /** As they are shown: the newest list on top, each in its own order. */
  rows: LinkRow[];
  leftOut: number;
  opened: boolean;
  nextId: number;
}

export interface NewLink {
  url: string;
  /** Set for a video that is already known. */
  sourceKey?: string;
}

export type LinkListAction =
  | { type: 'load'; links: readonly NewLink[]; leftOut?: number }
  | { type: 'start'; id: number }
  | { type: 'ready'; id: number; sourceKey: string }
  | { type: 'failed'; id: number; errorCode: ErrorCode }
  | { type: 'retry'; id: number }
  | { type: 'retry_all' }
  | { type: 'remove'; id: number }
  | { type: 'stop' }
  | { type: 'opened' }
  | { type: 'dismiss_left_out' }
  | { type: 'clear' };

export const EMPTY_LINK_LIST: LinkList = { rows: [], leftOut: 0, opened: false, nextId: 1 };

const isPending = (row: LinkRow) => row.state === 'waiting' || row.state === 'looking';

function loadLinks(list: LinkList, links: readonly NewLink[], alreadyLeftOut: number): LinkList {
  const unique = new Map<string, NewLink>();
  for (const link of links) {
    const key = canonicalVideoUrl(link.url) ?? link.url;
    if (!unique.has(key)) unique.set(key, link);
  }
  if (unique.size === 0) return list;
  let nextId = list.nextId;
  const added = [...unique].slice(0, MAX_LINKS).map(([key, { url, sourceKey }]): LinkRow => {
    const known = list.rows.find((row) => row.key === key);
    const fresh = { url, key, inRun: true, latest: true };
    if (sourceKey) return { ...fresh, id: known?.id ?? nextId++, state: 'ready', sourceKey };
    // A lookup that is running or done is not asked for again.
    if (known && (known.state === 'looking' || known.state === 'ready')) {
      return { ...known, inRun: true, latest: true };
    }
    return { ...fresh, id: known?.id ?? nextId++, state: 'waiting' };
  });
  const older = list.rows
    .filter(
      (row) =>
        !added.some(
          (a) => a.key === row.key || (a.sourceKey !== undefined && a.sourceKey === row.sourceKey),
        ),
    )
    .map((row) => ({ ...row, inRun: isPending(row), latest: false }));
  return {
    rows: [...added, ...older],
    leftOut: alreadyLeftOut + Math.max(0, unique.size - MAX_LINKS),
    opened: false,
    nextId,
  };
}

function requeue(list: LinkList, again: (row: LinkRow) => boolean): LinkList {
  const running = list.rows.some(isPending);
  return {
    ...list,
    rows: list.rows.map((row) => {
      if (again(row)) return { ...row, state: 'waiting', errorCode: undefined, inRun: true };
      // A retry after the end starts a count of its own.
      return running ? row : { ...row, inRun: false };
    }),
  };
}

export function failedLinkCount(list: LinkList): number {
  return list.rows.filter((row) => row.state === 'failed').length;
}

export function retryAllFailedLinks(list: LinkList): LinkList {
  return failedLinkCount(list) === 0 ? list : requeue(list, (row) => row.state === 'failed');
}

export function linkListReducer(list: LinkList, action: LinkListAction): LinkList {
  switch (action.type) {
    case 'load':
      return loadLinks(list, action.links, action.leftOut ?? 0);
    case 'clear':
      return { ...EMPTY_LINK_LIST, nextId: list.nextId };
    case 'opened':
      return { ...list, opened: true };
    case 'dismiss_left_out':
      return { ...list, leftOut: 0 };
    case 'retry_all':
      return retryAllFailedLinks(list);
    case 'stop':
      return { ...list, rows: list.rows.filter((row) => row.state !== 'waiting') };
    default:
      break;
  }
  const at = list.rows.findIndex((row) => row.id === action.id);
  const row = list.rows[at];
  if (!row) return list;
  const replace = (next: LinkRow) => list.rows.map((other, i) => (i === at ? next : other));
  switch (action.type) {
    case 'start':
      return { ...list, rows: replace({ ...row, state: 'looking' }) };
    case 'ready': {
      const rows = replace({ ...row, state: 'ready', sourceKey: action.sourceKey });
      // Two links of one video show as the one that stands first.
      const first = rows.findIndex((other) => other.sourceKey === action.sourceKey);
      return {
        ...list,
        rows: rows.filter((other, i) => i === first || other.sourceKey !== action.sourceKey),
      };
    }
    case 'failed': {
      const { errorCode } = action;
      const stops = STOPS_THE_LIST.includes(errorCode);
      return {
        ...list,
        rows: list.rows.map((other, i) =>
          i === at || (stops && other.state === 'waiting')
            ? { ...other, state: 'failed', errorCode }
            : other,
        ),
      };
    }
    case 'retry':
      return row.state === 'failed' ? requeue(list, (other) => other === row) : list;
    case 'remove':
      return { ...list, rows: list.rows.filter((other) => other.id !== row.id) };
  }
}

/**
 * The candidate list: first the links in their order, each as its video once that is known, then
 * the other candidates.
 */
export function linkListEntries<T extends { source_key: string }>(
  list: LinkList,
  candidates: readonly T[],
): ({ link: LinkRow; video?: undefined } | { video: T; link?: undefined })[] {
  const listed = new Set<T>();
  const links = list.rows.map((link) => {
    const video =
      link.state === 'ready' ? candidates.find((c) => c.source_key === link.sourceKey) : undefined;
    if (!video) return { link };
    listed.add(video);
    return { video };
  });
  return [...links, ...candidates.filter((c) => !listed.has(c)).map((video) => ({ video }))];
}

/** The rows whose lookup is to start now. */
export function linksToStart(list: LinkList): LinkRow[] {
  const free = LINK_LOOKUPS_AT_ONCE - list.rows.filter((row) => row.state === 'looking').length;
  return list.rows.filter((row) => row.state === 'waiting').slice(0, Math.max(0, free));
}

/** The first link of the newest list that works, once everything before it has failed. */
export function linkToOpen(list: LinkList): LinkRow | null {
  if (list.opened) return null;
  const first = list.rows.find((row) => row.latest && row.state !== 'failed');
  return first?.state === 'ready' ? first : null;
}

export function linkProgress(list: LinkList): { running: boolean; loaded: number; total: number } {
  const run = list.rows.filter((row) => row.inRun);
  return {
    running: list.rows.some(isPending),
    loaded: run.filter((row) => row.state === 'ready').length,
    total: run.length,
  };
}
