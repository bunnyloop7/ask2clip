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

export interface BoardRunClip {
  id: string;
  in_ms: number;
  out_ms: number;
}

/** The board being played in its order. `clips` is the board as it was at the start. */
export interface BoardRun {
  clips: readonly BoardRunClip[];
  index: number;
}

export type BoardRunEvent =
  | { type: 'start'; clips: readonly BoardRunClip[]; fromId: string | null }
  | { type: 'ended' }
  /** The clip cannot be played. It is skipped. */
  | { type: 'failed' }
  | { type: 'stop' }
  | { type: 'board'; clips: readonly BoardRunClip[] };

export interface BoardStep {
  run: BoardRun | null;
  /** The clip to load and play now. */
  playId: string | null;
}

export function boardClipsInOrder(edl: {
  sequence: readonly string[];
  clips: readonly Clip[];
}): BoardRunClip[] {
  const byId = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  return edl.sequence.flatMap((id) => {
    const clip = byId.get(id);
    return clip ? [{ id, in_ms: clip.in_ms, out_ms: clip.out_ms }] : [];
  });
}

function playAt(clips: readonly BoardRunClip[], index: number): BoardStep {
  const clip = clips[index];
  return clip ? { run: { clips, index }, playId: clip.id } : { run: null, playId: null };
}

export function nextBoardStep(run: BoardRun | null, event: BoardRunEvent): BoardStep {
  if (event.type === 'start') {
    return playAt(
      event.clips,
      Math.max(
        0,
        event.clips.findIndex((c) => c.id === event.fromId),
      ),
    );
  }
  if (run && (event.type === 'ended' || event.type === 'failed')) {
    return playAt(run.clips, run.index + 1);
  }
  if (run && event.type === 'board') {
    const isSame =
      run.clips.length === event.clips.length &&
      run.clips.every((clip, i) => {
        const now = event.clips[i];
        return now?.id === clip.id && now.in_ms === clip.in_ms && now.out_ms === clip.out_ms;
      });
    if (isSame) return { run, playId: null };
  }
  return { run: null, playId: null };
}
