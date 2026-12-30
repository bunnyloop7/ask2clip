import {
  type ClipPick,
  formatTime,
  type MessageCatalog,
  type Os,
  rowPick,
  type StoryboardSprite,
} from '@ask2clip/core';
import { type MouseEvent, memo, useRef } from 'react';
import { ClipPicture } from './ClipPicture';

/** What a row holds that does something of its own. */
function isOnControl(target: EventTarget): boolean {
  return (target as Element).closest('button, input') !== null;
}

export interface ClipRowActions {
  pick(clipId: string, how: ClipPick): void;
  drag(clipId: string): void;
  move(clipId: string, direction: -1 | 1): void;
  duplicate(clipId: string): void;
  remove(clipId: string): void;
}

export interface ClipRowProps {
  clipId: string;
  number: number;
  label: string;
  title: string;
  inMs: number;
  outMs: number;
  os: Os;
  sprites: readonly StoryboardSprite[];
  thumbToken: string | null;
  stillToken: string | null;
  isSelected: boolean;
  /** The clip that is open in the player. */
  isCurrent: boolean;
  isDragging: boolean;
  drop: 'before' | 'after' | null;
  /** `false` while the list is filtered. */
  canReorder: boolean;
  isFirst: boolean;
  isLast: boolean;
  t: MessageCatalog;
  /** Must not change between renders, or every row renders again. */
  actions: ClipRowActions;
}

/** Memoised: the board holds up to 200 clips, and the workbench renders while a video plays. */
export const ClipRow = memo(function ClipRow({
  clipId,
  number,
  label,
  title,
  inMs,
  outMs,
  os,
  sprites,
  thumbToken,
  stillToken,
  isSelected,
  isCurrent,
  isDragging,
  drop,
  canReorder,
  isFirst,
  isLast,
  t,
  actions,
}: ClipRowProps) {
  const name = label || title || clipId;
  /** A press on the grip that ends elsewhere in the row still clicks the row. */
  const pressedOnControlRef = useRef(false);
  const className = [
    'clip-row',
    'board-clip',
    isSelected && 'clip-row-selected',
    isCurrent && 'clip-row-current',
    isDragging && 'clip-row-dragging',
    drop && `clip-drop-${drop}`,
  ]
    .filter(Boolean)
    .join(' ');

  return (
    // biome-ignore lint/a11y/useSemanticElements: a table cannot be laid out as these rows are.
    // biome-ignore lint/a11y/useKeyWithClickEvents: the keys are handled for the whole window.
    <div
      role="row"
      tabIndex={-1}
      data-clip-id={clipId}
      aria-label={name}
      aria-selected={isSelected}
      aria-current={isCurrent || undefined}
      className={className}
      onPointerDownCapture={(event) => {
        pressedOnControlRef.current = isOnControl(event.target);
      }}
      onClick={(event) => {
        const onControl = pressedOnControlRef.current || isOnControl(event.target);
        pressedOnControlRef.current = false;
        const how: ClipPick | null = rowPick(event, os, onControl);
        if (how) actions.pick(clipId, how);
      }}
    >
      {/* biome-ignore lint/a11y/useSemanticElements: a cell of the grid above. */}
      {/* biome-ignore lint/a11y/useFocusableInteractive: its controls take the focus. */}
      <div role="gridcell" className="clip-cell">
        <button
          type="button"
          className="btn-ghost drag-grip"
          aria-label={t.dragClipHandle}
          title={t.dragClipHandle}
          disabled={!canReorder}
          onPointerDown={(event) => {
            event.preventDefault();
            actions.drag(clipId);
          }}
        >
          ⋮⋮
        </button>
        <input
          type="checkbox"
          className="clip-check"
          aria-label={`${t.selectClip}: ${name}`}
          checked={isSelected}
          onChange={(event) =>
            actions.pick(
              clipId,
              (event.nativeEvent as unknown as MouseEvent).shiftKey ? 'range' : 'toggle',
            )
          }
        />
        <strong className="mono muted">#{number}</strong>
        <ClipPicture
          os={os}
          sprites={sprites}
          atMs={inMs}
          thumbToken={thumbToken}
          stillToken={stillToken}
        />
      </div>
      {/* biome-ignore lint/a11y/useSemanticElements: a cell of the grid above. */}
      {/* biome-ignore lint/a11y/useFocusableInteractive: its controls take the focus. */}
      <div role="gridcell" className="clip-info-col">
        <button
          type="button"
          className="clip-title-btn ellipsis"
          title={name}
          onClick={(event) => actions.pick(clipId, rowPick(event, os, false) ?? 'open')}
        >
          {name}
        </button>
        <div className="row row-tight muted mono">
          <span>
            {formatTime(inMs)}–{formatTime(outMs)}
          </span>
          <span className="badge mono">{formatTime(Math.max(0, outMs - inMs))}</span>
        </div>
      </div>
      {/* biome-ignore lint/a11y/useSemanticElements: a cell of the grid above. */}
      {/* biome-ignore lint/a11y/useFocusableInteractive: its controls take the focus. */}
      <div role="gridcell" className="row row-tight">
        <button
          type="button"
          className="btn-ghost btn-sm"
          aria-label={t.moveUp}
          title={t.moveUp}
          disabled={!canReorder || isFirst}
          onClick={() => actions.move(clipId, -1)}
        >
          ↑
        </button>
        <button
          type="button"
          className="btn-ghost btn-sm"
          aria-label={t.moveDown}
          title={t.moveDown}
          disabled={!canReorder || isLast}
          onClick={() => actions.move(clipId, 1)}
        >
          ↓
        </button>
        <button
          type="button"
          className="btn-ghost btn-sm"
          aria-label={t.duplicateClip}
          title={t.duplicateClip}
          onClick={() => actions.duplicate(clipId)}
        >
          ⧉
        </button>
        <button
          type="button"
          className="btn-ghost btn-sm btn-danger"
          aria-label={t.removeClip}
          title={t.removeClip}
          onClick={() => actions.remove(clipId)}
        >
          ×
        </button>
      </div>
    </div>
  );
});
