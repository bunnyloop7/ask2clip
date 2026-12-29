import {
  type Chapter,
  followTimelinePosition,
  formatTime,
  fullTimelineView,
  type HeatmapPoint,
  type MessageCatalog,
  MIN_CLIP_MS,
  type Os,
  type PreviewWindow,
  panTimeline,
  type StoryboardSprite,
  slipTimelineRange,
  storyboardTileAt,
  TIMELINE_ZOOM_STEP,
  type TimelineView,
  timelineViewOfRange,
  zoomTimeline,
} from '@ask2clip/core';
import { useCallback, useEffect, useRef, useState } from 'react';

export interface TimelineProposalMarker {
  id: string;
  in_ms: number;
  out_ms: number;
  label: string;
}

export interface TimelineWaveform {
  start_ms: number;
  end_ms: number;
  peaks: readonly number[];
  silences: readonly { start_ms: number; end_ms: number }[];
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
  waveform?: TimelineWaveform | null;
  chapters?: readonly Chapter[];
  previewWindow?: PreviewWindow | null;
  storyboards?: readonly StoryboardSprite[];
  markers?: readonly TimelineProposalMarker[];
  /** Ranges of this video that are on the board already. */
  boardMarks?: readonly TimelineProposalMarker[];
  t: MessageCatalog;
  onActiveHandleChange: (edge: 'in' | 'out') => void;
  onSeek: (targetMs: number) => void;
  /** Comes for every move of a handle. `onSeek` follows once at the end. */
  onScrub: (targetMs: number) => void;
  onRangeChange: (inMs: number, outMs: number) => void;
  onRangeCommit?: (inMs: number, outMs: number) => void;
  onMarkerClick?: (marker: TimelineProposalMarker) => void;
  onSetIn?: () => void;
  onSetOut?: () => void;
  onStepFrame?: (delta: -1 | 1) => void;
  onPlaySelection?: () => void;
  /** `null` if no pause is near either edge. */
  onSnapToPauses?: (() => void) | null;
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
  waveform,
  chapters,
  previewWindow,
  storyboards,
  markers,
  boardMarks,
  t,
  onActiveHandleChange,
  onSeek,
  onScrub,
  onRangeChange,
  onRangeCommit,
  onMarkerClick,
  onSetIn,
  onSetOut,
  onStepFrame,
  onPlaySelection,
  onSnapToPauses,
}: TrimTimelineProps) {
  const trackRef = useRef<HTMLElement | null>(null);
  const isDraggingRef = useRef(false);
  const [slipping, setSlipping] = useState(false);
  // A drag outlives the render in which it began.
  const seekersRef = useRef({ onSeek, onScrub });
  useEffect(() => {
    seekersRef.current = { onSeek, onScrub };
  }, [onSeek, onScrub]);
  const [hoverMs, setHoverMs] = useState<number | null>(null);

  const safeDuration = Math.max(1, durationMs);
  const [view, setView] = useState<TimelineView>(() => fullTimelineView(safeDuration));
  const viewSpan = view.endMs - view.startMs;
  const isZoomed = viewSpan < safeDuration;
  const clampedIn = Math.max(0, Math.min(safeDuration, inMs));
  const clampedOut = Math.max(clampedIn, Math.min(safeDuration, outMs));
  const clampedCurrent = Math.max(0, Math.min(safeDuration, currentMs));
  const clipDurationMs = Math.max(0, clampedOut - clampedIn);

  const isInView = (ms: number) => ms >= view.startMs && ms <= view.endMs;
  const pctOf = (ms: number) => Math.max(0, Math.min(100, ((ms - view.startMs) / viewSpan) * 100));
  const toPct = (ms: number) => `${pctOf(ms).toFixed(3)}%`;
  const toWidth = (fromMs: number, toMs: number) => `${(pctOf(toMs) - pctOf(fromMs)).toFixed(3)}%`;

  const msFromClientX = useCallback(
    (clientX: number): number => {
      const rect = trackRef.current?.getBoundingClientRect();
      if (!rect || rect.width <= 0) return 0;
      const frac = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
      return Math.round(view.startMs + frac * viewSpan);
    },
    [view, viewSpan],
  );

  const previousMsRef = useRef(clampedCurrent);
  useEffect(() => {
    const previousMs = previousMsRef.current;
    previousMsRef.current = clampedCurrent;
    if (isDraggingRef.current) return;
    setView((prev) => followTimelinePosition(prev, safeDuration, previousMs, clampedCurrent));
  }, [clampedCurrent, safeDuration]);

  const [trackWidth, setTrackWidth] = useState(0);
  useEffect(() => {
    const track = trackRef.current;
    if (!track) return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setTrackWidth(entry.contentRect.width);
    });
    observer.observe(track);
    return () => observer.disconnect();
  }, []);

  // React listens for the wheel passively, so it could not keep the page from scrolling.
  useEffect(() => {
    const track = trackRef.current;
    if (!track) return;
    const onWheel = (event: WheelEvent) => {
      const isZoom = event.ctrlKey || event.metaKey;
      const shift = event.shiftKey ? event.deltaY || event.deltaX : event.deltaX;
      if (!isZoom && shift === 0) return;
      event.preventDefault();
      if (isDraggingRef.current) return;
      if (isZoom) {
        const factor = TIMELINE_ZOOM_STEP ** (-event.deltaY / 100);
        const anchorMs = msFromClientX(event.clientX);
        setView((prev) => zoomTimeline(prev, safeDuration, anchorMs, factor));
      } else {
        setView((prev) =>
          panTimeline(prev, safeDuration, (shift / 1000) * (prev.endMs - prev.startMs)),
        );
      }
      setHoverMs(null);
    };
    track.addEventListener('wheel', onWheel, { passive: false });
    return () => track.removeEventListener('wheel', onWheel);
  }, [msFromClientX, safeDuration]);

  const zoomBy = (factor: number) => {
    const anchorMs = isInView(clampedCurrent) ? clampedCurrent : view.startMs + viewSpan / 2;
    setView(zoomTimeline(view, safeDuration, anchorMs, factor));
  };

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
      let hasMoved = false;
      isDraggingRef.current = true;

      const onMove = (ev: PointerEvent) => {
        const raw = msFromClientX(ev.clientX) - grabDelta;
        hasMoved = true;
        if (edge === 'in') {
          const minAllowed = Math.max(0, clampedOut - maxLen);
          const maxAllowed = Math.max(0, clampedOut - MIN_CLIP_MS);
          latestIn = Math.max(minAllowed, Math.min(maxAllowed, raw));
          latestOut = clampedOut;
          onRangeChange(latestIn, latestOut);
          seekersRef.current.onScrub(latestIn);
          setHoverMs(latestIn);
        } else {
          const minAllowed = Math.min(safeDuration, clampedIn + MIN_CLIP_MS);
          const maxAllowed = Math.min(safeDuration, clampedIn + maxLen);
          latestIn = clampedIn;
          latestOut = Math.max(minAllowed, Math.min(maxAllowed, raw));
          onRangeChange(latestIn, latestOut);
          seekersRef.current.onScrub(latestOut);
          setHoverMs(latestOut);
        }
      };

      const onUp = () => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        window.removeEventListener('pointercancel', onUp);
        isDraggingRef.current = false;
        setHoverMs(null);
        if (hasMoved) seekersRef.current.onSeek(edge === 'in' ? latestIn : latestOut);
        onRangeCommit?.(latestIn, latestOut);
      };

      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
      window.addEventListener('pointercancel', onUp);
    },
    [
      clampedIn,
      clampedOut,
      maxClipMs,
      msFromClientX,
      onActiveHandleChange,
      onRangeChange,
      onRangeCommit,
      safeDuration,
    ],
  );

  const beginSelectionDrag = useCallback(
    (event: React.PointerEvent<HTMLDivElement>) => {
      if (clampedOut - clampedIn >= safeDuration) return;
      event.preventDefault();
      event.stopPropagation();
      const startClientX = event.clientX;
      const anchorMs = msFromClientX(event.clientX);
      const origIn = clampedIn;
      const origOut = clampedOut;
      let latestIn = origIn;
      let latestOut = origOut;
      let hasMoved = false;
      isDraggingRef.current = true;
      setSlipping(true);

      const onMove = (ev: PointerEvent) => {
        if (!hasMoved && Math.abs(ev.clientX - startClientX) < 4) return;
        const delta = msFromClientX(ev.clientX) - anchorMs;
        hasMoved = true;
        const shifted = slipTimelineRange(origIn, origOut, delta, safeDuration);
        latestIn = shifted.inMs;
        latestOut = shifted.outMs;
        onRangeChange(latestIn, latestOut);
        seekersRef.current.onScrub(latestIn);
        setHoverMs(latestIn);
      };

      const onUp = () => {
        window.removeEventListener('pointermove', onMove);
        window.removeEventListener('pointerup', onUp);
        window.removeEventListener('pointercancel', onUp);
        isDraggingRef.current = false;
        setSlipping(false);
        setHoverMs(null);
        if (hasMoved) {
          seekersRef.current.onSeek(latestIn);
          onRangeCommit?.(latestIn, latestOut);
        } else {
          seekersRef.current.onSeek(anchorMs);
        }
      };

      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
      window.addEventListener('pointercancel', onUp);
    },
    [clampedIn, clampedOut, msFromClientX, onRangeChange, onRangeCommit, safeDuration],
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
      if (!isDraggingRef.current) setHoverMs(msFromClientX(event.clientX));
    },
    [msFromClientX],
  );

  const hoverTile =
    hoverMs !== null && storyboards && storyboards.length > 0
      ? storyboardTileAt(storyboards, hoverMs)
      : null;

  return (
    <div className="timeline-wrap">
      <div className="header-row wrap timeline-meta">
        <div className="row wrap row-tight">
          <span className="mono" title={t.timelineLabel}>
            {formatTime(clampedCurrent)}
          </span>
          <span className="badge badge-accent mono" title={t.clipDuration}>
            {formatTime(clipDurationMs)}
          </span>
          {onSetIn && (
            <button
              type="button"
              className={`pill-btn ${activeHandle === 'in' ? 'pill-active' : ''}`}
              title={`${t.markInBtn} (I) · ${t.nudgeHint}`}
              onClick={onSetIn}
            >
              {t.markInBtn}
            </button>
          )}
          {onSetOut && (
            <button
              type="button"
              className={`pill-btn ${activeHandle === 'out' ? 'pill-active' : ''}`}
              title={`${t.markOutBtn} (O) · ${t.nudgeHint}`}
              onClick={onSetOut}
            >
              {t.markOutBtn}
            </button>
          )}
          {!onSetIn && !onSetOut && (
            <>
              <button
                type="button"
                className={`pill-btn ${activeHandle === 'in' ? 'pill-active' : ''}`}
                title={t.nudgeHint}
                onClick={() => onActiveHandleChange('in')}
              >
                {t.activeHandleIn}
              </button>
              <button
                type="button"
                className={`pill-btn ${activeHandle === 'out' ? 'pill-active' : ''}`}
                title={t.nudgeHint}
                onClick={() => onActiveHandleChange('out')}
              >
                {t.activeHandleOut}
              </button>
            </>
          )}
          {onStepFrame && (
            <>
              <button
                type="button"
                className="pill-btn mono"
                aria-label={t.prevFrameBtn}
                title={`${t.prevFrameBtn} (,)`}
                onClick={() => onStepFrame(-1)}
              >
                ◀1f
              </button>
              <button
                type="button"
                className="pill-btn mono"
                aria-label={t.nextFrameBtn}
                title={`${t.nextFrameBtn} (.)`}
                onClick={() => onStepFrame(1)}
              >
                1f▶
              </button>
            </>
          )}
          {onPlaySelection && (
            <button
              type="button"
              className="pill-btn"
              title={`${t.playSelectionBtn} (P)`}
              onClick={onPlaySelection}
            >
              {t.playSelectionBtn}
            </button>
          )}
          {onSnapToPauses !== undefined && (
            <button
              type="button"
              className="pill-btn"
              title={onSnapToPauses ? `${t.snapToPausesBtn} (S)` : t.snapToPausesNone}
              disabled={!onSnapToPauses}
              onClick={onSnapToPauses ?? undefined}
            >
              {t.snapToPausesBtn}
            </button>
          )}
        </div>

        <div className="row row-tight" title={t.timelineZoomHint}>
          {isZoomed && (
            <span className="muted mono">
              {formatTime(Math.round(view.startMs))}–{formatTime(Math.round(view.endMs))}
            </span>
          )}
          <button
            type="button"
            className="pill-btn"
            aria-label={t.timelineZoomOut}
            disabled={!isZoomed}
            onClick={() => zoomBy(1 / TIMELINE_ZOOM_STEP)}
          >
            −
          </button>
          <button
            type="button"
            className="pill-btn"
            aria-label={t.timelineZoomIn}
            onClick={() => zoomBy(TIMELINE_ZOOM_STEP)}
          >
            +
          </button>
          <button
            type="button"
            className="pill-btn"
            onClick={() => setView(timelineViewOfRange(clampedIn, clampedOut, safeDuration))}
          >
            {t.timelineZoomSelection}
          </button>
          {isZoomed && (
            <button
              type="button"
              className="pill-btn"
              onClick={() => setView(fullTimelineView(safeDuration))}
            >
              {t.timelineZoomAll}
            </button>
          )}
        </div>
      </div>

      <section
        ref={trackRef}
        className="timeline-track"
        aria-label={t.timelineLabel}
        onPointerDown={onTrackPointerDown}
        onPointerMove={onTrackPointerMove}
        onPointerLeave={() => setHoverMs(null)}
      >
        {waveform?.silences
          .filter(
            (span) =>
              span.end_ms > view.startMs &&
              span.start_ms < view.endMs &&
              ((span.end_ms - span.start_ms) / viewSpan) * trackWidth >= 2,
          )
          .map((span) => (
            <div
              key={span.start_ms}
              className="timeline-silence"
              style={{ left: toPct(span.start_ms), width: toWidth(span.start_ms, span.end_ms) }}
            />
          ))}

        {waveform && waveform.peaks.length > 0 && waveform.end_ms > waveform.start_ms && (
          <svg
            viewBox="0 0 200 36"
            preserveAspectRatio="none"
            className="timeline-waveform"
            role="img"
            aria-label={t.waveformLabel}
          >
            {(() => {
              const wfSpan = waveform.end_ms - waveform.start_ms;
              const n = waveform.peaks.length;
              const barStep = (wfSpan / n / viewSpan) * 200;
              const barW = Math.max(0.5, barStep * 0.72);
              const rects = [];
              for (let i = 0; i < n; i += 1) {
                const peak = waveform.peaks[i] ?? 0;
                const midMs = waveform.start_ms + ((i + 0.5) / n) * wfSpan;
                if (midMs < view.startMs || midMs > view.endMs) continue;
                const x = ((midMs - view.startMs) / viewSpan) * 200 - barW / 2;
                const h = Math.max(1.5, (Math.min(1000, peak) / 1000) * 28);
                rects.push(
                  <rect
                    key={Math.round(midMs)}
                    x={x.toFixed(2)}
                    y={(18 - h / 2).toFixed(2)}
                    width={barW.toFixed(2)}
                    height={h.toFixed(2)}
                    rx="0.4"
                  />,
                );
              }
              return rects;
            })()}
          </svg>
        )}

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
                  const x = ((mid - view.startMs) / viewSpan) * 200;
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
              width: toWidth(previewWindow.in_ms, previewWindow.out_ms),
            }}
          />
        )}

        {chapters
          ?.filter((ch) => isInView(ch.start_ms))
          .map((ch) => (
            <div
              key={`ch-${ch.start_ms}`}
              className="timeline-chapter-tick"
              style={{ left: toPct(ch.start_ms) }}
              title={`${formatTime(ch.start_ms)} ${ch.title}`}
            />
          ))}

        {boardMarks
          ?.filter((m) => m.out_ms > view.startMs && m.in_ms < view.endMs)
          .map((m) => (
            <button
              key={m.id}
              type="button"
              className="timeline-board-mark"
              style={{ left: toPct(m.in_ms), width: toWidth(m.in_ms, m.out_ms) }}
              title={`${m.label} (${formatTime(m.in_ms)} - ${formatTime(m.out_ms)})`.trim()}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                onMarkerClick?.(m);
              }}
            />
          ))}

        {markers
          ?.filter((m) => m.out_ms > view.startMs && m.in_ms < view.endMs)
          .map((m) => (
            <button
              key={m.id}
              type="button"
              className="timeline-ai-marker"
              style={{
                left: toPct(m.in_ms),
                width: toWidth(m.in_ms, Math.max(m.in_ms + MIN_CLIP_MS, m.out_ms)),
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
          className={`timeline-selection ${slipping ? 'timeline-selection-dragging' : ''}`}
          style={{
            left: toPct(clampedIn),
            width: toWidth(clampedIn, clampedOut),
          }}
          title={t.dragRangeHint}
          onPointerDown={beginSelectionDrag}
        />

        {isInView(clampedCurrent) && (
          <div className="timeline-playhead" style={{ left: toPct(clampedCurrent) }} />
        )}

        <button
          type="button"
          className={`timeline-handle timeline-handle-in ${activeHandle === 'in' ? 'handle-active' : ''}`}
          style={{ left: toPct(clampedIn) }}
          hidden={!isInView(clampedIn)}
          aria-label={`${t.startTime} ${formatTime(clampedIn)}`}
          title={`${t.startTime}: ${formatTime(clampedIn)}`}
          onPointerDown={(e) => beginHandleDrag('in', e)}
        />
        <button
          type="button"
          className={`timeline-handle timeline-handle-out ${activeHandle === 'out' ? 'handle-active' : ''}`}
          style={{ left: toPct(clampedOut) }}
          hidden={!isInView(clampedOut)}
          aria-label={`${t.endTime} ${formatTime(clampedOut)}`}
          title={`${t.endTime}: ${formatTime(clampedOut)}`}
          onPointerDown={(e) => beginHandleDrag('out', e)}
        />

        {hoverMs !== null && (
          <div
            className="timeline-hover-tooltip"
            style={{ left: `clamp(85px, ${pctOf(hoverMs)}%, calc(100% - 85px))` }}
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
