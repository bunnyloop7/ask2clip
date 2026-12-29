const MAX_RECENT_VIDEOS = 8;

interface RecentRange {
  sourceKey: string;
  inMs: number;
  outMs: number;
}

/** Newest first, each video once. */
export function rememberVideo<T extends RecentRange>(list: readonly T[], video: T): T[] {
  const others = list.filter((known) => known.sourceKey !== video.sourceKey);
  return [video, ...others].slice(0, MAX_RECENT_VIDEOS);
}

/** The same list if nothing changes. */
export function rememberRange<T extends RecentRange>(
  list: readonly T[],
  sourceKey: string,
  inMs: number,
  outMs: number,
): readonly T[] {
  const at = list.findIndex((known) => known.sourceKey === sourceKey);
  const known = list[at];
  if (!known || (known.inMs === inMs && known.outMs === outMs)) return list;
  return list.with(at, { ...known, inMs, outMs });
}
