import {
  type Chapter,
  formatTime,
  type HeatmapPoint,
  type MessageCatalog,
  MIN_CLIP_MS,
  type Os,
  type PreviewWindow,
  type StoryboardSprite,
  storyboardTileAt,
} from '@ask2clip/core';
import { useCallback, useRef, useState } from 'react';

export interface TimelineProposalMarker {
  id: string;
  in_ms: number;
  out_ms: number;
  label: string;
}

export interface TrimTimelineProps {
  os: Os;
  durationMs: number;
  currentMs: number;
  inMs: number;
  outMs: number;
  activeHandle: 'in' | 'out';
  maxClipMs?: number | null;
  heatmap?: readonly HeatmapPoint[] | null;
  chapters?: readonly Chapter[];
  previewWindow?: PreviewWindow | null;
  storyboards?: readonly StoryboardSprite[];
  markers?: readonly TimelineProposalMarker[];
  t: MessageCatalog;
  onActiveHandleChange: (edge: 'in' | 'out') => void;
  onSeek: (targetMs: number) => void;
  onRangeChange: (inMs: number, outMs: number) => void;
  onRangeCommit?: (inMs: number, outMs: number) => void;
  onMarkerClick?: (marker: TimelineProposalMarker) => void;
}

export function mediaUrlForToken(os: Os, token: string): string {
  return os === 'macos' ? `a2cmedia://localhost/${token}` : `http://a2cmedia.localhost/${token}`;
}

export function TrimTimeline({
  os,
  durationMs,
  currentMs,
  inMs,
  outMs,
  activeHandle,
  maxClipMs,
  heatmap,
  chapters,
  previewWindow,
  storyboards,
  markers,
  t,
  onActiveHandleChange,
  onSeek,
  onRangeChange,
  onRangeCommit,
  onMarkerClick,
}: TrimTimelineProps) {
  const trackRef = useRef<HTMLElement | null>(null);
  const [hoverMs, setHoverMs] = useState<number | null>(null);
  const [hoverPct, setHoverPct] = useState<number>(0);

  const safeDuration = Math.max(1, durationMs);
  const clampedIn = Math.max(0, Math.min(safeDuration, inMs));
  const clampedOut = Math.max(clampedIn, Math.min(safeDuration, outMs));
  const clampedCurrent = Math.max(0, Math.min(safeDuration, currentMs));

  const toPct = (ms: number) =>
    `${Math.max(0, Math.min(100, (ms / safeDuration) * 100)).toFixed(3)}%`;

  const msFromClientX = useCallback(
    (clientX: number): number => {
      const rect = trackRef.current?.getBoundingClientRect();
      if (!rect || rect.width <= 0) return 0;
      const frac = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
      return Math.round(frac * safeDuration);
    },
    [safeDuration],
  );

  const beginHandleDrag = useCallback(
    (edge: 'in' | 'out', event: React.PointerEvent<HTMLButtonElement>) => {
      event.preventDefault();
      event.stopPropagation();
      onActiveHandleChange(edge);
      const startBound = edge === 'in' ? clampedIn : clampedOut;
      const grabDelta = msFromClientX(event.clientX) - startBound;
      const maxLen = maxClipMs && maxClipMs >= MIN_CLIP_MS ? maxClipMs : safeDuration;

      let latestIn = clampedIn;
      let latestOut = clampedOut;

      const onMove = (ev: PointerEvent) => {
        const raw = msFromClientX(ev.clientX) - grabDelta;
        if (edge === 'in') {
          const minAllowed = Math.max(0, clampedOut - maxLen);
          const maxAllowed = Math.max(0, clampedOut - MIN_CLIP_MS);
          latestIn = Math.max(minAllowed, Math.min(maxAllowed, raw));
          latestOut = clampedOut;
          onRangeChange(latestIn, latestOut);
          onSeek(latestIn);
        } else {
          const minAllowed = Math.min(safeDuration, clampedIn + MIN_CLIP_MS);
          const maxAllowed = Math.min(safeDuration, clampedIn + maxLen);
          latestIn = clampedIn;
          latestOut = Math.max(minAllowed, Math.min(maxAllowed, raw));
          onRangeChange(latestIn, latestOut);
          onSeek(latestOut);
        }
      };

      const onUp = () => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        onRangeCommit?.(latestIn, latestOut);
      };

      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
    },
    [
      clampedIn,
      clampedOut,
      maxClipMs,
      msFromClientX,
      onActiveHandleChange,
      onRangeChange,
      onRangeCommit,
      onSeek,
      safeDuration,
    ],
  );

  const onTrackPointerDown = useCallback(
    (event: React.PointerEvent<HTMLElement>) => {
      const targetMs = msFromClientX(event.clientX);
      onSeek(targetMs);
    },
    [msFromClientX, onSeek],
  );

  const onTrackPointerMove = useCallback(
    (event: React.PointerEvent<HTMLElement>) => {
      const rect = trackRef.current?.getBoundingClientRect();
      if (!rect || rect.width <= 0) return;
      const frac = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
      setHoverPct(frac * 100);
      setHoverMs(Math.round(frac * safeDuration));
    },
    [safeDuration],
  );

  const hoverTile =
    hoverMs !== null && storyboards && storyboards.length > 0
      ? storyboardTileAt(storyboards, hoverMs)
      : null;

  return (
    <div className="timeline-wrap">
      <div className="header-row timeline-meta">
        <span className="mono">{formatTime(clampedCurrent)}</span>
        <div className="row">
          <button
            type="button"
            className={`pill-btn ${activeHandle === 'in' ? 'pill-active' : ''}`}
            onClick={() => onActiveHandleChange('in')}
          >
            {t.activeHandleIn}
          </button>
          <button
            type="button"
            className={`pill-btn ${activeHandle === 'out' ? 'pill-active' : ''}`}
            onClick={() => onActiveHandleChange('out')}
          >
            {t.activeHandleOut}
          </button>
        </div>
        <span className="muted">{t.nudgeHint}</span>
      </div>

      <section
        ref={trackRef}
        className="timeline-track"
        aria-label={t.timelineLabel}
        onPointerDown={onTrackPointerDown}
        onPointerMove={onTrackPointerMove}
        onPointerLeave={() => setHoverMs(null)}
      >
        {heatmap && heatmap.length > 0 && (
          <svg
            viewBox="0 0 200 36"
            preserveAspectRatio="none"
            className="timeline-heatmap"
            role="img"
            aria-label={t.heatmapAvailable}
          >
            <polyline
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
              points={heatmap
                .map((pt) => {
                  const mid = (pt.start_ms + pt.end_ms) / 2;
                  const x = (mid / safeDuration) * 200;
                  const y = 34 - (pt.value_milli / 1000) * 30;
                  return `${x.toFixed(1)},${y.toFixed(1)}`;
                })
                .join(' ')}
            />
          </svg>
        )}

        {previewWindow && (
          <div
            className="timeline-preview-window"
            style={{
              left: toPct(previewWindow.in_ms),
              width: toPct(previewWindow.out_ms - previewWindow.in_ms),
            }}
          />
        )}

        {chapters?.map((ch) => (
          <div
            key={`ch-${ch.start_ms}`}
            className="timeline-chapter-tick"
            style={{ left: toPct(ch.start_ms) }}
            title={`${formatTime(ch.start_ms)} ${ch.title}`}
          />
        ))}

        {markers?.map((m) => (
          <button
            key={m.id}
            type="button"
            className="timeline-ai-marker"
            style={{
              left: toPct(m.in_ms),
              width: toPct(Math.max(MIN_CLIP_MS, m.out_ms - m.in_ms)),
            }}
            title={`${m.label} (${formatTime(m.in_ms)} - ${formatTime(m.out_ms)})`}
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              onMarkerClick?.(m);
            }}
          />
        ))}

        <div
          className="timeline-selection"
          style={{
            left: toPct(clampedIn),
            width: toPct(clampedOut - clampedIn),
          }}
        />

        <div className="timeline-playhead" style={{ left: toPct(clampedCurrent) }} />

        <button
          type="button"
          className={`timeline-handle timeline-handle-in ${activeHandle === 'in' ? 'handle-active' : ''}`}
          style={{ left: toPct(clampedIn) }}
          aria-label={`${t.startTime} ${formatTime(clampedIn)}`}
          title={`${t.startTime}: ${formatTime(clampedIn)}`}
          onPointerDown={(e) => beginHandleDrag('in', e)}
        />
        <button
          type="button"
          className={`timeline-handle timeline-handle-out ${activeHandle === 'out' ? 'handle-active' : ''}`}
          style={{ left: toPct(clampedOut) }}
          aria-label={`${t.endTime} ${formatTime(clampedOut)}`}
          title={`${t.endTime}: ${formatTime(clampedOut)}`}
          onPointerDown={(e) => beginHandleDrag('out', e)}
        />

        {hoverMs !== null && (
          <div
            className="timeline-hover-tooltip"
            style={{ left: `${Math.max(8, Math.min(92, hoverPct))}%` }}
          >
            {hoverTile && (
              <div
                className="storyboard-thumb"
                style={{
                  width: `${hoverTile.sprite.tile_w}px`,
                  height: `${hoverTile.sprite.tile_h}px`,
                  zoom: Math.min(1, 160 / hoverTile.sprite.tile_w),
                  backgroundImage: `url(${mediaUrlForToken(os, hoverTile.sprite.media_token)})`,
                  backgroundPosition: `-${hoverTile.col * hoverTile.sprite.tile_w}px -${hoverTile.row * hoverTile.sprite.tile_h}px`,
                  backgroundSize: `${hoverTile.sprite.cols * hoverTile.sprite.tile_w}px ${hoverTile.sprite.rows * hoverTile.sprite.tile_h}px`,
                }}
              />
            )}
            <span className="mono">{formatTime(hoverMs)}</span>
          </div>
        )}
      </section>
    </div>
  );
}
