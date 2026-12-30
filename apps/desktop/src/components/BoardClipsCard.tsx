import {
  type AdjustPlan,
  type ClipEdl,
  formatClock,
  formatTime,
  type MessageCatalog,
  type Os,
  type StoryboardSprite,
} from '@ask2clip/core';
import { useRef, useState } from 'react';
import type { useClipPictures } from '../useClipPictures';
import { AdjustClipsPanel } from './AdjustClipsPanel';
import { ClipRow, type ClipRowActions } from './ClipRow';
import { MenuButton, type MenuItem } from './MenuButton';

const NO_SPRITES: readonly StoryboardSprite[] = [];

export interface BoardClipsCardProps {
  os: Os;
  t: MessageCatalog;
  edl: ClipEdl | null;
  totalMs: number;
  /** Where playing the board stands, or `null` while it does not play. */
  run: { index: number; count: number } | null;
  chosenIds: readonly string[];
  chosenDurationMs: number;
  currentClipId: string | null;
  draggedClipId: string | null;
  dropTarget: { clipId: string; after: boolean } | null;
  rowActions: ClipRowActions;
  pictures: ReturnType<typeof useClipPictures>;
  thumbTokenOf: (sourceKey: string) => string | null;
  notice: string | null;
  onTogglePlay: () => void;
  onUndo: () => void;
  onRedo: () => void;
  onSort: () => void;
  /** Changes many clips in one step. `false` if the board has not changed. */
  onAdjust: (plan: AdjustPlan) => Promise<boolean>;
  onClear: () => void;
  onDeleteChosen: () => void;
  onDuplicateChosen: () => void;
  onSaveChosen: () => void;
  onSelectNone: () => void;
  onSaveProject: () => void;
  onLoadProject: () => void;
  onExportFcpxml: () => void;
  onExportSrt: () => void;
  onCopyList: () => void;
}

/** The clips of the board. In a wide window only the list scrolls. */
export function BoardClipsCard({
  os,
  t,
  edl,
  totalMs,
  run,
  chosenIds,
  chosenDurationMs,
  currentClipId,
  draggedClipId,
  dropTarget,
  rowActions,
  pictures,
  thumbTokenOf,
  notice,
  onTogglePlay,
  onUndo,
  onRedo,
  onSort,
  onAdjust,
  onClear,
  onDeleteChosen,
  onDuplicateChosen,
  onSaveChosen,
  onSelectNone,
  onSaveProject,
  onLoadProject,
  onExportFcpxml,
  onExportSrt,
  onCopyList,
}: BoardClipsCardProps) {
  const sequence = edl?.sequence ?? [];
  const hasClips = sequence.length > 0;
  const chosen = new Set(chosenIds);
  const clipById = new Map((edl?.clips ?? []).map((clip) => [clip.clip_id, clip]));
  const isMultiSelection = chosenIds.length >= 2;
  const mod = os === 'macos' ? '\u2318+' : 'Ctrl+';
  const playLabel = run ? t.stopBoardBtn : t.playBoardBtn;
  const [isAdjusting, setIsAdjusting] = useState(false);
  const adjustButtonRef = useRef<HTMLButtonElement>(null);
  const closeAdjust = () => {
    setIsAdjusting(false);
    adjustButtonRef.current?.focus();
  };

  const menu: MenuItem[] = [
    { label: t.boardExport, onSelect: onSaveProject },
    { label: t.boardImport, onSelect: onLoadProject },
    { label: t.boardExportFcpxml, disabled: !hasClips, onSelect: onExportFcpxml },
    { label: t.boardExportSrt, disabled: !hasClips, onSelect: onExportSrt },
    { label: t.copyClipList, disabled: !hasClips, onSelect: onCopyList },
    { label: t.sortBySource, disabled: !hasClips, isSeparated: true, onSelect: onSort },
    {
      label: t.clearBoard,
      title: t.clearBoardHint,
      disabled: !hasClips,
      isDanger: true,
      onSelect: onClear,
    },
  ];

  return (
    <section className="card board-clips">
      <div className="header-row wrap">
        <div className="row row-tight">
          <h2>
            {t.boardClipsHeading} ({sequence.length})
          </h2>
          <span className="badge mono">
            {t.boardTotalDuration}: {formatTime(totalMs)}
          </span>
        </div>
        <div className="row wrap row-tight board-actions">
          {run && (
            <>
              <span className="badge mono">
                {run.index + 1}/{run.count}
              </span>
              <span className="muted">{t.boardPlayHint}</span>
            </>
          )}
          <button
            type="button"
            className="btn-sm"
            title={`${playLabel} (Shift+Space)`}
            disabled={!hasClips}
            onClick={onTogglePlay}
          >
            {playLabel}
          </button>
          <button
            type="button"
            className="btn-sm"
            title={`${t.boardUndo} (${mod}Z)`}
            onClick={onUndo}
          >
            {t.boardUndo}
          </button>
          <button
            type="button"
            className="btn-sm"
            title={`${t.boardRedo} (${os === 'macos' ? `${mod}Shift+Z` : `${mod}Y`})`}
            onClick={onRedo}
          >
            {t.boardRedo}
          </button>
          <button
            ref={adjustButtonRef}
            type="button"
            className="btn-sm"
            aria-expanded={isAdjusting && hasClips}
            disabled={!hasClips}
            onClick={() => setIsAdjusting((open) => !open)}
          >
            {t.adjustClipsBtn}
          </button>
          <MenuButton label={t.boardMoreMenu} items={menu} />
        </div>
      </div>

      {edl && hasClips ? (
        <>
          {isAdjusting && (
            <AdjustClipsPanel
              t={t}
              edl={edl}
              selectedIds={chosenIds}
              onApply={onAdjust}
              onClose={closeAdjust}
            />
          )}
          {isMultiSelection && (
            <div className="selection-bar row wrap row-tight">
              <strong role="status">
                {t.selectedCount.replace('{n}', String(chosenIds.length))} {'\u00b7'}{' '}
                {formatClock(chosenDurationMs)}
              </strong>
              <button type="button" className="btn-sm btn-danger" onClick={onDeleteChosen}>
                {t.deleteSelected}
              </button>
              <button type="button" className="btn-sm" onClick={onDuplicateChosen}>
                {t.duplicateClip}
              </button>
              <button type="button" className="btn-sm" onClick={onSaveChosen}>
                {t.saveSelected}
              </button>
              {!isAdjusting && (
                <button type="button" className="btn-sm" onClick={() => setIsAdjusting(true)}>
                  {t.adjustClipsBtn}
                </button>
              )}
              <button type="button" className="btn-ghost btn-sm" onClick={onSelectNone}>
                {t.selectNone}
              </button>
            </div>
          )}
          {/* biome-ignore lint/a11y/useSemanticElements: a table cannot be laid out so. */}
          <div
            role="grid"
            aria-multiselectable="true"
            aria-label={t.boardClipsHeading}
            className={`wb-scroll-list wb-clip-list ${isMultiSelection ? 'clip-list-multi' : ''}`}
          >
            {sequence.map((clipId, index) => {
              const clip = clipById.get(clipId);
              if (!clip) return null;
              const src = edl.sources.find((s) => s.source_id === clip.source_id);
              const sourceKey = src ? `${src.platform}:${src.media_id}` : '';
              return (
                <ClipRow
                  key={clipId}
                  clipId={clipId}
                  number={index + 1}
                  label={clip.label}
                  title={src?.title ?? ''}
                  inMs={clip.in_ms}
                  outMs={clip.out_ms}
                  os={os}
                  sprites={pictures.sprites[sourceKey] ?? NO_SPRITES}
                  thumbToken={sourceKey ? thumbTokenOf(sourceKey) : null}
                  stillToken={pictures.stills[sourceKey] ?? null}
                  isSelected={chosen.has(clipId)}
                  isCurrent={currentClipId === clipId}
                  isDragging={draggedClipId === clipId}
                  drop={
                    dropTarget?.clipId === clipId ? (dropTarget.after ? 'after' : 'before') : null
                  }
                  isFirst={index === 0}
                  isLast={index === sequence.length - 1}
                  t={t}
                  actions={rowActions}
                />
              );
            })}
          </div>
        </>
      ) : (
        <p className="muted">{t.boardClipsEmpty}</p>
      )}
      {notice && (
        <p className="muted" role="status">
          {notice}
        </p>
      )}
    </section>
  );
}
