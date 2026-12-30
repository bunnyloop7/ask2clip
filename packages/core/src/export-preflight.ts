/** What is worth knowing before the board is exported. */
import type { ClipEdl, Source, SourceInfo } from './generated/contracts';
import { savesAsMkv } from './review';

export type ExportPreflightWarning =
  | { kind: 'upscale'; lowestEdge: number; targetEdge: number }
  | { kind: 'login_full_download'; count: number }
  | { kind: 'crop_center_clipping' }
  | { kind: 'fast_mkv'; count: number };

/** `probedByKey` holds the videos that were looked up; nothing is guessed about the others. */
export function boardExportPreflight(
  edl: {
    sources: readonly Pick<Source, 'source_id' | 'platform' | 'media_id' | 'login_required'>[];
    clips: readonly Pick<ClipEdl['clips'][number], 'clip_id' | 'source_id'>[];
    sequence: ClipEdl['sequence'];
    export: ClipEdl['export'];
  },
  probedByKey: Readonly<
    Record<string, Pick<SourceInfo, 'short_edges' | 'original_container' | 'login_required'>>
  >,
): ExportPreflightWarning[] {
  const sources = new Map(edl.sources.map((source) => [source.source_id, source]));
  const clips = new Map(edl.clips.map((clip) => [clip.clip_id, clip]));
  const onBoard = edl.sequence.flatMap((id) => {
    const source = sources.get(clips.get(id)?.source_id ?? '');
    if (!source) return [];
    return [{ source, probed: probedByKey[`${source.platform}:${source.media_id}`] }];
  });
  if (onBoard.length === 0) return [];
  const { mode, cut, quality, composite } = edl.export;
  const joined = mode === 'composite' ? composite : null;
  const warnings: ExportPreflightWarning[] = [];

  if (joined) {
    const { frame } = joined;
    const targetEdge =
      frame.kind === 'fixed' ? Math.min(frame.width, frame.height) : frame.short_edge;
    const bestEdges = onBoard.flatMap(({ probed }) =>
      probed && probed.short_edges.length > 0 ? [Math.max(...probed.short_edges)] : [],
    );
    const lowestEdge = Math.min(...bestEdges);
    if (lowestEdge < targetEdge) warnings.push({ kind: 'upscale', lowestEdge, targetEdge });
  }

  const loginIds = new Set(
    onBoard
      .filter(({ source, probed }) => source.login_required || probed?.login_required === true)
      .map(({ source }) => source.source_id),
  );
  if (loginIds.size > 0) warnings.push({ kind: 'login_full_download', count: loginIds.size });

  if (joined?.fit === 'crop_center') warnings.push({ kind: 'crop_center_clipping' });

  if (mode === 'individual' && cut === 'fast') {
    const count = onBoard.filter(
      ({ probed }) => probed && savesAsMkv(probed.original_container, cut, quality),
    ).length;
    if (count > 0) warnings.push({ kind: 'fast_mkv', count });
  }
  return warnings;
}
