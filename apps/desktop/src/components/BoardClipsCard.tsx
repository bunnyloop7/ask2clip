import {
  type AdjustPlan,
  type ClipEdl,
  type ClipLabelContext,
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
/** From this many clips on, the list can be searched. */
const FILTER_FROM_CLIPS = 4;

/** What of the board is shown. */
export interface BoardFilter {
  query: string;
  /** Empty for the clips of all videos. */
  sourceId: string;
}

export const NO_BOARD_FILTER: BoardFilter = { query: '', sourceId: '' };

export interface BoardClipsCardProps {
  os: Os;
  t: MessageCatalog;
  edl: ClipEdl | null;
  /** By source id, for filling blank labels. */
  labelContext: Readonly<Record<string, ClipLabelContext>>;
  totalMs: number;
  /** Where playing the board stands, or `null` while it does not play. */
  run: { index: number; count: number } | null;
  chosenIds: readonly string[];
  chosenDurationMs: number;
  filter: BoardFilter;
  isFiltered: boolean;
  /** The clips that the filter lets through, in the order of the board. */
  shownIds: readonly string[];
  onFilterChange: (filter: BoardFilter) => void;
  onSelectShown: () => void;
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
  onSortByDuration: () => void;
  onReverse: () => void;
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
  onExportVtt: () => void;
  onExportCsv: () => void;
  onExportEdl: () => void;
  onExportOtio: () => void;
  onCopyList: () => void;
  onCopyChapters: () => void;
  onCopyNotes: () => void;
  onCopyBoardTranscript: () => void;
}

/** The clips of the board. In a wide window only the list scrolls. */
export function BoardClipsCard({
  os,
  t,
  edl,
  labelContext,
  totalMs,
  run,
  chosenIds,
  chosenDurationMs,
  filter,
  isFiltered,
  shownIds,
  onFilterChange,
  onSelectShown,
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
  onSortByDuration,
  onReverse,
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
  onExportVtt,
  onExportCsv,
  onExportEdl,
  onExportOtio,
  onCopyList,
  onCopyChapters,
  onCopyNotes,
  onCopyBoardTranscript,
}: BoardClipsCardProps) {
  const sequence = edl?.sequence ?? [];
  const hasClips = sequence.length > 0;
  const chosen = new Set(chosenIds);
  const clipById = new Map((edl?.clips ?? []).map((clip) => [clip.clip_id, clip]));
  const isMultiSelection = chosenIds.length >= 2;
  const mod = os === 'macos' ? '\u2318+' : 'Ctrl+';
  const playLabel = run ? t.stopBoardBtn : t.playBoardBtn;
  const shown = new Set(shownIds);
  const clearFilter = (
    <button
      type="button"
      className="btn-ghost btn-sm"
      onClick={() => onFilterChange(NO_BOARD_FILTER)}
    >
      {t.clearSearch}
    </button>
  );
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
    { label: t.boardExportVtt, disabled: !hasClips, onSelect: onExportVtt },
    { label: t.boardExportCsv, disabled: !hasClips, onSelect: onExportCsv },
    { label: t.boardExportEdl, disabled: !hasClips, onSelect: onExportEdl },
    { label: t.boardExportOtio, disabled: !hasClips, onSelect: onExportOtio },
    { label: t.copyClipList, disabled: !hasClips, onSelect: onCopyList },
    { label: t.copyChapters, disabled: !hasClips, onSelect: onCopyChapters },
    { label: t.copyMarkdownNotes, disabled: !hasClips, onSelect: onCopyNotes },
    { label: t.copyBoardTranscript, disabled: !hasClips, onSelect: onCopyBoardTranscript },
    { label: t.sortBySource, disabled: !hasClips, isSeparated: true, onSelect: onSort },
    { label: t.sortByDuration, disabled: sequence.length < 2, onSelect: onSortByDuration },
    { label: t.reverseOrder, disabled: sequence.length < 2, onSelect: onReverse },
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
              labelContext={labelContext}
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
          {(sequence.length >= FILTER_FROM_CLIPS || isFiltered) && (
            <search className="clip-filter row wrap row-tight">
              <input
                type="search"
                placeholder={t.boardFilterPlaceholder}
                aria-label={t.boardFilterPlaceholder}
                value={filter.query}
                onChange={(event) => onFilterChange({ ...filter, query: event.target.value })}
              />
              {edl.sources.length >= 2 && (
                <select
                  aria-label={t.boardFilterSource}
                  value={filter.sourceId}
                  onChange={(event) => onFilterChange({ ...filter, sourceId: event.target.value })}
                >
                  <option value="">{t.boardFilterAllSources}</option>
                  {edl.sources.map((source) => (
                    <option key={source.source_id} value={source.source_id}>
                      {source.title || source.url}
                    </option>
                  ))}
                </select>
              )}
              {isFiltered && (
                <>
                  <span className="badge mono" role="status">
                    {shownIds.length}/{sequence.length}
                  </span>
                  {shownIds.length > 0 && (
                    <button type="button" className="btn-sm" onClick={onSelectShown}>
                      {t.boardFilterSelectShown.replace('{n}', String(shownIds.length))}
                    </button>
                  )}
                  {clearFilter}
                </>
              )}
            </search>
          )}
          {isFiltered && shownIds.length === 0 && (
            <div className="row wrap row-tight">
              <span className="muted">{t.boardFilterNoMatch}</span>
              {clearFilter}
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
              // The number stays that of the board, also while clips are hidden.
              if (!clip || !shown.has(clipId)) return null;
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
                  // Moving a clip past hidden ones would not do what it looks like.
                  canReorder={!isFiltered}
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
