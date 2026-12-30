/** Finding clips on the board. Only what is shown changes; the board stays as it is. */
import type { Clip, Source } from './generated/contracts';

/** Fullwidth and halfwidth forms are the same text, and so are upper and lower case. */
const folded = (text: string) => text.normalize('NFKC').toLowerCase();

/**
 * The clips in the order of the board that are of the video `sourceId`, if one is given, and have
 * `query` in their label or in the title of their video.
 */
export function filterBoardClipIds(
  edl: {
    sources: readonly Pick<Source, 'source_id' | 'title'>[];
    clips: readonly Pick<Clip, 'clip_id' | 'source_id' | 'label'>[];
    sequence: readonly string[];
  },
  query: string,
  sourceId: string,
): string[] {
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const titles = new Map(edl.sources.map((source) => [source.source_id, folded(source.title)]));
  const wanted = folded(query).trim();
  return edl.sequence.filter((id) => {
    const clip = clips.get(id);
    if (!clip || (sourceId && clip.source_id !== sourceId)) return false;
    return (
      !wanted ||
      folded(clip.label).includes(wanted) ||
      (titles.get(clip.source_id)?.includes(wanted) ?? false)
    );
  });
}
