import {
  type Cue,
  cuesToRange,
  findActiveCueIndex,
  formatTime,
  type Hit,
  MAX_BOARD_CLIP_MS,
  type MessageCatalog,
  type SubtitleTrack,
  splitHighlightSegments,
} from '@ask2clip/core';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

export interface TranscriptPanelProps {
  cues: readonly Cue[];
  subtitles: readonly SubtitleTrack[];
  selectedLang: string;
  currentMs: number;
  playing: boolean;
  durationMs: number;
  inMs?: number | null;
  outMs?: number | null;
  searchQuery: string;
  hits?: readonly Hit[];
  rangeActionLabel?: string;
  t: MessageCatalog;
  onSearchQueryChange: (q: string) => void;
  onRunLocalSearch: () => void;
  onSelectTrack: (lang: string) => void;
  onSeek: (targetMs: number) => void;
  onSelectRange: (inMs: number, outMs: number) => void;
  onSetRangeStart?: (startMs: number) => void;
  onSetRangeEnd?: (endMs: number) => void;
  onSnapCurrentRange?: () => void;
  onExportSrt?: () => void;
}

const EDGE_PAD_PX = 48;

export function TranscriptPanel({
  cues,
  subtitles,
  selectedLang,
  currentMs,
  playing,
  durationMs,
  inMs,
  outMs,
  searchQuery,
  hits,
  rangeActionLabel,
  t,
  onSearchQueryChange,
  onRunLocalSearch,
  onSelectTrack,
  onSeek,
  onSelectRange,
  onSetRangeStart,
  onSetRangeEnd,
  onSnapCurrentRange,
  onExportSrt,
}: TranscriptPanelProps) {
  const [anchorIdx, setAnchorIdx] = useState<number | null>(null);
  const [followPlayhead, setFollowPlayhead] = useState(true);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const userGestureRef = useRef(false);
  const gestureTimerRef = useRef<number | null>(null);

  const activeIdx = useMemo(() => findActiveCueIndex(cues, currentMs), [cues, currentMs]);

  const markUserScroll = useCallback(() => {
    const scroller = scrollRef.current;
    if (!scroller || scroller.scrollHeight <= scroller.clientHeight + 2) return;
    userGestureRef.current = true;
    if (gestureTimerRef.current !== null) {
      window.clearTimeout(gestureTimerRef.current);
    }
    gestureTimerRef.current = window.setTimeout(() => {
      userGestureRef.current = false;
    }, 180);
  }, []);

  useEffect(() => {
    const scroller = scrollRef.current;
    if (!scroller) return;
    const onGesture = () => markUserScroll();
    const onScroll = () => {
      if (userGestureRef.current && followPlayhead) {
        setFollowPlayhead(false);
      }
    };
    scroller.addEventListener('wheel', onGesture, { passive: true });
    scroller.addEventListener('touchmove', onGesture, { passive: true });
    scroller.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      scroller.removeEventListener('wheel', onGesture);
      scroller.removeEventListener('touchmove', onGesture);
      scroller.removeEventListener('scroll', onScroll);
    };
  }, [followPlayhead, markUserScroll]);

  useEffect(() => {
    if (!followPlayhead || activeIdx < 0) return;
    const scroller = scrollRef.current;
    if (!scroller) return;
    const el = scroller.querySelector<HTMLElement>(`[data-cue-idx="${activeIdx}"]`);
    if (!el) return;
    const elTop = el.offsetTop;
    const elBottom = elTop + el.offsetHeight;
    const viewTop = scroller.scrollTop + EDGE_PAD_PX;
    const viewBottom = scroller.scrollTop + scroller.clientHeight - EDGE_PAD_PX;
    if (elTop < viewTop || elBottom > viewBottom) {
      scroller.scrollTo({
        top: Math.max(0, elTop - scroller.clientHeight / 3),
        behavior: playing ? 'smooth' : 'auto',
      });
    }
  }, [activeIdx, followPlayhead, playing]);

  const filterTerms = useMemo(
    () => searchQuery.trim().toLowerCase().split(/\s+/).filter(Boolean),
    [searchQuery],
  );
  const visibleEntries = useMemo(() => {
    const indexed = cues.map((cue, idx) => ({ cue, idx }));
    if (filterTerms.length === 0) return indexed;
    return indexed.filter(({ cue }) => {
      const lower = cue.text.toLowerCase();
      return filterTerms.some((term) => lower.includes(term));
    });
  }, [cues, filterTerms]);

  const hasRange = inMs != null && outMs != null && outMs > inMs;
  const hitActionText = rangeActionLabel ?? t.transcriptSelectRange;

  return (
    <div className="transcript-panel">
      <div className="header-row wrap">
        <div className="row row-tight">
          <strong>
            {t.transcriptSection} ({cues.length})
          </strong>
          {filterTerms.length > 0 && (
            <span className="badge badge-accent mono">
              {visibleEntries.length} {t.transcriptMatchesCount}
            </span>
          )}
        </div>
        <div className="row wrap row-tight">
          {subtitles.length > 0 && (
            <label className="row row-tight">
              <span className="field-label">{t.transcriptTrackLabel}</span>
              <select
                className="select-sm"
                value={selectedLang}
                onChange={(e) => onSelectTrack(e.target.value)}
              >
                {subtitles.map((track) => (
                  <option key={`${track.lang}-${track.kind}`} value={track.lang}>
                    {track.lang} ({track.kind})
                  </option>
                ))}
              </select>
            </label>
          )}
          <button
            type="button"
            className={`pill-btn ${followPlayhead ? 'pill-active' : ''}`}
            onClick={() => setFollowPlayhead(true)}
          >
            {followPlayhead ? t.transcriptFollowing : t.transcriptFollow}
          </button>
          {onSnapCurrentRange && cues.length > 0 && (
            <button type="button" className="pill-btn" onClick={onSnapCurrentRange}>
              {t.snapToTranscript}
            </button>
          )}
          {onExportSrt && cues.length > 0 && (
            <button type="button" className="pill-btn" onClick={onExportSrt}>
              {t.transcriptExportSrt}
            </button>
          )}
        </div>
      </div>

      <form
        className="row"
        onSubmit={(event) => {
          event.preventDefault();
          onRunLocalSearch();
        }}
      >
        <input
          className="grow"
          value={searchQuery}
          onChange={(e) => onSearchQueryChange(e.target.value)}
          placeholder={t.transcriptSearch}
          aria-label={t.transcriptSearch}
        />
        {searchQuery && (
          <button
            type="button"
            className="btn-ghost btn-sm"
            aria-label={t.clearSearch}
            onClick={() => onSearchQueryChange('')}
          >
            ×
          </button>
        )}
        <button type="submit" className="btn-sm">
          {t.transcriptSearch}
        </button>
      </form>

      {hits && hits.length > 0 && (
        <div className="hit-list">
          {hits.slice(0, 8).map((hit) => (
            <div key={`${hit.kind}-${hit.start_ms}-${hit.end_ms}`} className="hit-row">
              <button type="button" className="mono pill-btn" onClick={() => onSeek(hit.start_ms)}>
                {formatTime(hit.start_ms)}
              </button>
              <span className="ellipsis grow">
                {splitHighlightSegments(hit.text, searchQuery).map((seg) =>
                  seg.matched ? (
                    <mark key={seg.offset} className="cue-mark">
                      {seg.text}
                    </mark>
                  ) : (
                    seg.text
                  ),
                )}
              </span>
              <button
                type="button"
                className="btn-sm"
                onClick={() =>
                  onSelectRange(
                    hit.start_ms,
                    Math.min(durationMs, Math.max(hit.end_ms, hit.start_ms + 500)),
                  )
                }
              >
                {hitActionText}
              </button>
            </div>
          ))}
        </div>
      )}

      {cues.length === 0 ? (
        <p className="muted">{t.transcriptEmpty}</p>
      ) : (
        <>
          <p className="muted">{t.transcriptRangeHint}</p>
          <div ref={scrollRef} className="transcript-scroll">
            {visibleEntries.map(({ cue, idx }) => {
              const isActive = idx === activeIdx;
              const isAnchor = idx === anchorIdx;
              const inSelection =
                hasRange &&
                inMs != null &&
                outMs != null &&
                cue.end_ms > inMs &&
                cue.start_ms < outMs;
              const segments = splitHighlightSegments(cue.text, searchQuery);
              return (
                <div
                  key={`${idx}-${cue.start_ms}`}
                  data-cue-idx={idx}
                  className={`cue-item ${isActive ? 'cue-active' : ''} ${isAnchor ? 'cue-anchor' : ''} ${inSelection ? 'cue-in-range' : ''}`}
                >
                  <button
                    type="button"
                    className="cue-row"
                    onClick={(event) => {
                      if (event.shiftKey && anchorIdx !== null) {
                        const selected = cuesToRange(
                          cues,
                          anchorIdx,
                          idx,
                          durationMs,
                          MAX_BOARD_CLIP_MS,
                        );
                        if (selected) {
                          onSelectRange(selected.inMs, selected.outMs);
                        }
                      } else {
                        setAnchorIdx(idx);
                        onSeek(cue.start_ms);
                      }
                    }}
                  >
                    <span className="mono muted">{formatTime(cue.start_ms)}</span>
                    <span className="cue-text">
                      {segments.map((seg) =>
                        seg.matched ? (
                          <mark key={seg.offset} className="cue-mark">
                            {seg.text}
                          </mark>
                        ) : (
                          seg.text
                        ),
                      )}
                    </span>
                  </button>
                  {(onSetRangeStart || onSetRangeEnd) && (
                    <div className="cue-actions">
                      {onSetRangeStart && (
                        <button
                          type="button"
                          className="btn-ghost btn-sm"
                          title={t.markInBtn}
                          onClick={() => onSetRangeStart(cue.start_ms)}
                        >
                          {t.startTime}
                        </button>
                      )}
                      {onSetRangeEnd && (
                        <button
                          type="button"
                          className="btn-ghost btn-sm"
                          title={t.markOutBtn}
                          onClick={() => onSetRangeEnd(cue.end_ms)}
                        >
                          {t.endTime}
                        </button>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}
