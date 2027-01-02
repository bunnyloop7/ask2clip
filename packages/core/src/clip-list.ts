/** The clips of a video as text, for the description of a compilation. */
import type { Clip, Cue, Platform, Source } from './generated/contracts';
import { cueTextInRange, joinLines, sanitizeInlineText, sourceLink } from './review';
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

/**
 * Timestamped lines for the chapters of a video description. As in the chapters of a joined video,
 * clips that continue each other under one name are one chapter.
 */
export function chaptersText(
  entries: readonly ClipListEntry[],
  startsMs?: readonly number[],
): string {
  const lines: string[] = [];
  let at = 0;
  let previous: { name: string; entry: ClipListEntry } | undefined;
  for (const [index, entry] of entries.entries()) {
    const start = startsMs?.[index] ?? at;
    at += entry.out_ms - entry.in_ms;
    const name = sanitizeInlineText(entry.label) || sanitizeInlineText(entry.title);
    const isContinued =
      previous !== undefined &&
      previous.name === name &&
      previous.entry.platform === entry.platform &&
      previous.entry.url === entry.url &&
      previous.entry.out_ms === entry.in_ms;
    previous = { name, entry };
    if (!isContinued) lines.push(`${formatClock(start)} ${name}`.trimEnd());
  }
  return lines.join('\n');
}

/** So that a name cannot turn into a link or end the emphasis around it. */
const escapeMarkdown = (text: string) => sanitizeInlineText(text).replace(/[\\[\]*`<]/g, '\\$&');

/** One Markdown list item per clip, with its time linked to the moment in the source. */
export function markdownNotesText(
  entries: readonly ClipListEntry[],
  startsMs?: readonly number[],
): string {
  let at = 0;
  return entries
    .map((entry, index) => {
      const clock = formatClock(startsMs?.[index] ?? at);
      at += entry.out_ms - entry.in_ms;
      const link = sourceLink(entry, entry.in_ms);
      const label = escapeMarkdown(entry.label);
      const title = escapeMarkdown(entry.title);
      const channel = escapeMarkdown(entry.channel ?? '');
      const name = [label && label !== title ? `**${label}**` : '', title]
        .filter(Boolean)
        .join(' \u2014 ');
      return ['-', link ? `[${clock}](${link})` : clock, name, channel && `(${channel})`]
        .filter(Boolean)
        .join(' ');
    })
    .join('\n');
}

/**
 * Transcript excerpts for every board clip whose source has loaded captions, in playing order.
 * Empty when no loaded cues overlap the clips.
 */
export function boardTranscriptText(
  edl: { sources: readonly Source[]; clips: readonly Clip[] },
  clipIds: readonly string[],
  cuesBySourceKey: Readonly<Record<string, readonly Cue[] | undefined>>,
  startsMs?: readonly number[],
): string {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const sources = new Map(edl.sources.map((source) => [source.source_id, source]));
  const sections: string[] = [];
  let at = 0;
  for (const [index, id] of clipIds.entries()) {
    const clip = clips.get(id);
    const source = clip && sources.get(clip.source_id);
    if (!clip || !source) continue;
    const start = startsMs?.[index] ?? at;
    at += clip.out_ms - clip.in_ms;
    const cues = cuesBySourceKey[`${source.platform}:${source.media_id}`];
    if (!cues || cues.length === 0) continue;
    const lines = cues.flatMap((cue) =>
      cueTextInRange(cue, clip.in_ms, clip.out_ms).split(/[\r\n]+/),
    );
    const speech = sanitizeInlineText(joinLines(lines));
    if (!speech) continue;
    const heading = sanitizeInlineText(clip.label) || sanitizeInlineText(source.title);
    const header = heading ? `[${formatClock(start)}] ${heading}` : `[${formatClock(start)}]`;
    sections.push(`${header}\n${speech}`);
  }
  return sections.join('\n\n');
}
