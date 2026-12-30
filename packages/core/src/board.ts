import type {
  Chapter,
  Clip,
  ExportSettings,
  Proposal,
  Source,
  SourceInfo,
} from './generated/contracts';
import type { MessageCatalog } from './i18n';
import { MAX_BOARD_CLIP_MS, MIN_CLIP_MS, sanitizeInlineText } from './review';
import { formatClock, parseTime } from './time';

/** The limits of the board document. */
export const MAX_BOARD_CLIPS = 200;
export const MAX_CLIP_LABEL_CHARS = 120;

export interface NewBoardClip {
  in_ms: number;
  out_ms: number;
  label: string;
}

function cutText(text: string, maxChars: number): string {
  return Array.from(text).slice(0, maxChars).join('').trimEnd();
}

/** A range that is longer than a clip may be becomes numbered parts of equal length. */
export function boardClipParts(inMs: number, outMs: number, title: string): NewBoardClip[] {
  const count = Math.ceil((outMs - inMs) / MAX_BOARD_CLIP_MS);
  const at = (part: number) => inMs + Math.round(((outMs - inMs) * part) / count);
  return Array.from({ length: count }, (_, part) => {
    const number = count > 1 && title ? ` (${part + 1}/${count})` : '';
    const label = cutText(title, MAX_CLIP_LABEL_CHARS - number.length) + number;
    return { in_ms: at(part), out_ms: at(part + 1), label };
  });
}

/** Chapters that are too short for a clip are left out. */
export function chapterClips(chapters: readonly Chapter[], durationMs: number): NewBoardClip[] {
  return chapters.flatMap((chapter) => {
    const inMs = Math.max(0, Math.floor(chapter.start_ms));
    const outMs = Math.min(Math.floor(durationMs), Math.floor(chapter.end_ms));
    return outMs - inMs < MIN_CLIP_MS
      ? []
      : boardClipParts(inMs, outMs, sanitizeInlineText(chapter.title));
  });
}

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
  /** Clips that were removed during the run. The board may still show them for a moment. */
  removed?: readonly string[];
}

export type BoardRunEvent =
  | { type: 'start'; clips: readonly BoardRunClip[]; fromId: string | null }
  | { type: 'ended' }
  /** The clip cannot be played. It is skipped. */
  | { type: 'failed' }
  | { type: 'next' }
  | { type: 'previous' }
  /** The clip that plays is being removed from the board. */
  | { type: 'removed' }
  | { type: 'stop' }
  | { type: 'board'; clips: readonly BoardRunClip[] };

export interface BoardStep {
  run: BoardRun | null;
  /** The clip to load and play now. */
  playId: string | null;
  /** The clip to select, after the last one of the run was removed. */
  selectId?: string | null;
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

function playAt(
  clips: readonly BoardRunClip[],
  index: number,
  removed?: readonly string[],
): BoardStep {
  const clip = clips[index];
  if (!clip) return { run: null, playId: null };
  return { run: { clips, index, ...(removed && { removed }) }, playId: clip.id };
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
    return playAt(run.clips, run.index + 1, run.removed);
  }
  if (run && (event.type === 'next' || event.type === 'previous')) {
    const index = run.index + (event.type === 'next' ? 1 : -1);
    return run.clips[index] ? playAt(run.clips, index, run.removed) : { run, playId: null };
  }
  if (run && event.type === 'removed') {
    const gone = run.clips[run.index]?.id ?? '';
    const left = run.clips.filter((clip) => clip.id !== gone);
    if (run.index < left.length) return playAt(left, run.index, [...(run.removed ?? []), gone]);
    return { run: null, playId: null, selectId: left.at(-1)?.id ?? null };
  }
  if (run && event.type === 'board') {
    const clips = event.clips.filter((clip) => !run.removed?.includes(clip.id));
    const isSame =
      run.clips.length === clips.length &&
      run.clips.every((clip, i) => {
        const now = clips[i];
        return now?.id === clip.id && now.in_ms === clip.in_ms && now.out_ms === clip.out_ms;
      });
    if (isSame) return { run, playId: null };
  }
  return { run: null, playId: null };
}

export interface BoardAddPlan {
  /** For one `edl_apply_ops` call, so that one undo removes all. */
  ops: Record<string, unknown>[];
  /** Ranges that do not fit on the board any more. */
  leftOut: number;
}

/** Ranges that this video has on the board exactly like that are not added again. */
export function planBoardAdd(
  edl: { sources: readonly Source[]; clips: readonly Clip[] },
  video: Pick<SourceInfo, 'source_key' | 'platform' | 'media_id'>,
  clips: readonly NewBoardClip[],
): BoardAddPlan {
  const onBoard = new Set(
    boardRangesOfSource(edl, video).map((range) => `${range.in_ms}-${range.out_ms}`),
  );
  const fresh = clips.filter((clip) => !onBoard.has(`${clip.in_ms}-${clip.out_ms}`));
  const fitting = fresh.slice(0, Math.max(0, MAX_BOARD_CLIPS - edl.clips.length));
  return {
    ops: fitting.map((clip) => ({
      op: 'add_clip',
      source: { source_key: video.source_key },
      in_ms: clip.in_ms,
      out_ms: clip.out_ms,
      label: clip.label || null,
      before_clip_id: null,
    })),
    leftOut: fresh.length - fitting.length,
  };
}

export type AcceptProposalsPlan =
  | { ok: true; op: Record<string, unknown>; count: number }
  | { ok: false; reason: 'empty' | 'board_full' };

/**
 * One operation that puts all proposals on the board, so that one undo removes them. A range the
 * user changed goes with it if it makes a clip; otherwise the proposed range is taken.
 */
export function buildAcceptProposalsOp(
  requestId: string,
  proposals: readonly Pick<Proposal, 'proposal_id' | 'in_ms' | 'out_ms'>[],
  edits: Readonly<Record<string, { start: string; end: string }>>,
  currentBoardCount: number,
): AcceptProposalsPlan {
  if (proposals.length === 0) return { ok: false, reason: 'empty' };
  if (currentBoardCount + proposals.length > MAX_BOARD_CLIPS) {
    return { ok: false, reason: 'board_full' };
  }
  const items = proposals.map(({ proposal_id, in_ms, out_ms }) => {
    const edit = edits[proposal_id];
    const start = edit ? parseTime(edit.start) : null;
    const end = edit ? parseTime(edit.end) : null;
    const isChanged =
      start !== null &&
      end !== null &&
      (start !== in_ms || end !== out_ms) &&
      end - start >= MIN_CLIP_MS &&
      end - start <= MAX_BOARD_CLIP_MS;
    return { proposal_id, user_range: isChanged ? { in_ms: start, out_ms: end } : null };
  });
  return {
    ok: true,
    op: { op: 'accept_proposal', request_id: requestId, items },
    count: items.length,
  };
}

/** What [Export] of the board will do, for the closed settings above it. */
export function boardExportSummary(
  settings: ExportSettings,
  clipCount: number,
  totalMs: number,
  t: MessageCatalog,
): string {
  const { mode, cut, quality, composite } = settings;
  if (mode === 'individual' || !composite) {
    return [
      t.modeIndividual,
      cut === 'fast' ? t.cutShortFast : t.cutShortPrecise,
      quality === 'original' ? t.qualityOriginal : `${quality.max_short_edge}p`,
    ].join(' \u00b7 ');
  }
  const { frame } = composite;
  return [
    t.modeComposite,
    clipCount === 1 ? t.clipCountOne : t.clipCount.replace('{n}', String(clipCount)),
    formatClock(totalMs),
    frame.kind === 'fixed'
      ? `${frame.aspect} ${Math.min(frame.width, frame.height)}p`
      : `${t.aspectMatchShort} ${frame.short_edge}p`,
  ].join(' \u00b7 ');
}

/** One move less than there are clips: each goes in front of the one that was before it. */
export function reverseOrderOps(sequence: readonly string[]): Record<string, unknown>[] {
  return sequence.slice(1).map((id, index) => ({
    op: 'move_clip',
    clip_id: id,
    before_clip_id: sequence[index],
  }));
}
