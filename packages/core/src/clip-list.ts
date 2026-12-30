/** The clips of a video as text, for the description of a compilation. */
import type { Clip, Platform, Source } from './generated/contracts';
import { sanitizeInlineText, sourceLink } from './review';
import { formatClock } from './time';

export interface ClipListEntry {
  label: string;
  title: string;
  channel: string | null;
  platform: Platform;
  url: string;
  in_ms: number;
  out_ms: number;
}

export function clipListEntries(
  edl: { sources: readonly Source[]; clips: readonly Clip[] },
  clipIds: readonly string[],
  channelOf: (sourceKey: string) => string | null | undefined,
): ClipListEntry[] {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const sources = new Map(edl.sources.map((source) => [source.source_id, source]));
  return clipIds.flatMap((id) => {
    const clip = clips.get(id);
    const source = clip && sources.get(clip.source_id);
    if (!clip || !source) return [];
    return [
      {
        label: clip.label,
        title: source.title,
        channel: channelOf(`${source.platform}:${source.media_id}`) ?? null,
        platform: source.platform,
        url: source.url,
        in_ms: clip.in_ms,
        out_ms: clip.out_ms,
      },
    ];
  });
}

/**
 * One line per clip. `startsMs` are where the clips begin in a finished video; without them the
 * lengths of the clips are added up.
 */
export function clipListText(
  entries: readonly ClipListEntry[],
  startsMs?: readonly number[],
): string {
  let at = 0;
  return entries
    .map((entry, index) => {
      const start = startsMs?.[index] ?? at;
      at += entry.out_ms - entry.in_ms;
      const label = sanitizeInlineText(entry.label);
      const title = sanitizeInlineText(entry.title);
      const channel = sanitizeInlineText(entry.channel ?? '');
      return [
        formatClock(start),
        label && label !== title ? [label, title].filter(Boolean).join(' – ') : title,
        channel && `(${channel})`,
        sourceLink(entry, entry.in_ms),
      ]
        .filter(Boolean)
        .join(' ');
    })
    .join('\n');
}
