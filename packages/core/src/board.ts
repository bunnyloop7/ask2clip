import type { Clip, Source, SourceInfo } from './generated/contracts';

export type BoardRange = Pick<Clip, 'in_ms' | 'out_ms' | 'label'> & { id: string };

/** The clips on the board that were taken from this video, in the order of `clips`. */
export function boardRangesOfSource(
  edl: { sources: readonly Source[]; clips: readonly Clip[] },
  video: Pick<SourceInfo, 'platform' | 'media_id'>,
): BoardRange[] {
  const ids = new Set(
    edl.sources
      .filter((source) => source.platform === video.platform && source.media_id === video.media_id)
      .map((source) => source.source_id),
  );
  return edl.clips
    .filter((clip) => ids.has(clip.source_id))
    .map(({ clip_id, in_ms, out_ms, label }) => ({ id: clip_id, in_ms, out_ms, label }));
}
