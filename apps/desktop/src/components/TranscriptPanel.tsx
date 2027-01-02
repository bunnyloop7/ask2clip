import {
  type Cue,
  errorGuidance,
  findActiveCueIndex,
  findOccurrences,
  formatQuote,
  formatTime,
  formatTranscriptText,
  type Hit,
  isSearchablePhrase,
  type Locale,
  MAX_BOARD_CLIP_MS,
  type MessageCatalog,
  occurrenceClips,
  type SourceInfo,
  type SubtitleTrack,
  spansToRange,
  splitHighlightSegments,
  type TimeSpan,
} from '@ask2clip/core';
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { TranscriptState } from '../useTranscript';
import { AddClipsButton, type BoardAddHandlers } from './AddClipsButton';

export interface TranscriptPanelProps {
  cues: readonly Cue[];
  state: TranscriptState;
  locale: Locale;
  onRetry: () => void;
  subtitles: readonly SubtitleTrack[];
  selectedLang: string;
  currentMs: number;
  playing: boolean;
  durationMs: number;
  inMs?: number | null;
  outMs?: number | null;
  /** What a copied quote names as its source. */
  source: SourceInfo;
  /** Without it, the button itself says that the quote was copied. */
  onQuoteCopied?: () => void;
  /** For adding every place where the searched phrase is said. */
  boardAdd: BoardAddHandlers;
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

/** The word that was clicked, `null` for the rest of the line. */
function clickedWord(cue: Cue, target: EventTarget): number | null {
  const word = (target as Element).closest<HTMLElement>('[data-word]')?.dataset.word;
  return word !== undefined && cue.words?.[Number(word)] ? Number(word) : null;
}

function isInside(span: TimeSpan, inMs?: number | null, outMs?: number | null): boolean {
  return inMs != null && outMs != null && span.end_ms > inMs && span.start_ms < outMs;
}

function Highlighted({ text, query }: { text: string; query: string }) {
  return splitHighlightSegments(text, query).map((seg) =>
    seg.matched ? (
      <mark key={seg.offset} className="cue-mark">
        {seg.text}
      </mark>
    ) : (
      seg.text
    ),
  );
}

interface CueTextProps {
  cue: Cue;
  query: string;
  anchorWord: number | null;
  inMs?: number | null;
  outMs?: number | null;
}

/** Kept between renders: an hour of speech has over ten thousand words. */
const CueText = memo(function CueText({ cue, query, anchorWord, inMs, outMs }: CueTextProps) {
  if (!cue.words) return <Highlighted text={cue.text} query={query} />;
  return cue.words.map((word, at) => (
    <span
      key={word.start_ms}
      data-word={at}
      className={`cue-word ${at === anchorWord ? 'cue-word-anchor' : ''} ${isInside(word, inMs, outMs) ? 'cue-word-in-range' : ''}`}
    >
      <Highlighted text={word.text} query={query} />
    </span>
  ));
});

export function TranscriptPanel({
  cues,
  state,
  locale,
  onRetry,
  subtitles,
  selectedLang,
  currentMs,
  playing,
  durationMs,
  inMs,
  outMs,
  source,
  onQuoteCopied,
  boardAdd,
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
  const [anchor, setAnchor] = useState<{ cue: number; word: number | null } | null>(null);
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
        behavior:
          playing && !window.matchMedia('(prefers-reduced-motion: reduce)').matches
            ? 'smooth'
            : 'auto',
      });
    }
  }, [activeIdx, followPlayhead, playing]);

  const filterTerms = useMemo(
    () => searchQuery.trim().toLowerCase().split(/\s+/).filter(Boolean),
    [searchQuery],
  );
  const places = useMemo(() => findOccurrences(cues, searchQuery), [cues, searchQuery]);
  const placeClips = useMemo(
    () => occurrenceClips(cues, places, durationMs),
    [cues, places, durationMs],
  );
  const visibleEntries = useMemo(() => {
    const indexed = cues.map((cue, idx) => ({ cue, idx }));
    if (filterTerms.length === 0) return indexed;
    // A phrase that runs over two lines, or is written in another width, keeps its lines.
    const held = new Set<number>();
    for (const place of places) {
      for (let idx = place.firstCue; idx <= place.lastCue; idx += 1) held.add(idx);
    }
    return indexed.filter(({ cue, idx }) => {
      const lower = cue.text.toLowerCase();
      return held.has(idx) || filterTerms.some((term) => lower.includes(term));
    });
  }, [cues, filterTerms, places]);

  const [cursor, setCursor] = useState<{ of: typeof places; at: number } | null>(null);
  /** The first step of a search starts at the playhead, the following ones go on from there. */
  const stepPlace = (direction: -1 | 1) => {
    const count = places.length;
    if (count === 0) return;
    let at: number;
    if (cursor?.of === places) {
      at = (cursor.at + direction + count) % count;
    } else {
      const ahead = places.findIndex((place) => place.startMs >= currentMs);
      if (direction > 0) at = Math.max(0, ahead);
      else at = ((ahead < 0 ? count : ahead) - 1 + count) % count;
    }
    const place = places[at];
    if (!place) return;
    setCursor({ of: places, at });
    setFollowPlayhead(true);
    onSeek(place.startMs);
  };

  const hasWords = useMemo(() => cues.some((cue) => cue.words), [cues]);
  const spanAt = (cueIdx: number, word: number | null): TimeSpan | undefined =>
    word === null ? cues[cueIdx] : cues[cueIdx]?.words?.[word];
  const quote = useMemo(() => formatQuote(source, cues, inMs, outMs), [source, cues, inMs, outMs]);
  const [copiedQuote, setCopiedQuote] = useState<string | null>(null);
  const copyQuote = async (text: string) => {
    await navigator.clipboard.writeText(text);
    if (onQuoteCopied) onQuoteCopied();
    else setCopiedQuote(text);
  };
  const transcriptText = useMemo(
    () => formatTranscriptText(visibleEntries.map((entry) => entry.cue)),
    [visibleEntries],
  );
  const plainTranscriptText = useMemo(
    () =>
      formatTranscriptText(
        visibleEntries.map((entry) => entry.cue),
        { includeTimestamps: false },
      ),
    [visibleEntries],
  );
  const [copiedTranscript, setCopiedTranscript] = useState<'timed' | 'plain' | null>(null);
  useEffect(() => {
    if (copiedTranscript === null) return;
    const timer = window.setTimeout(() => setCopiedTranscript(null), 2000);
    return () => window.clearTimeout(timer);
  }, [copiedTranscript]);
  const copyTranscript = async (kind: 'timed' | 'plain') => {
    const text = kind === 'timed' ? transcriptText : plainTranscriptText;
    if (!text) return;
    await navigator.clipboard.writeText(text);
    setCopiedTranscript(kind);
  };
  const hitActionText = rangeActionLabel ?? t.transcriptSelectRange;
  const isLoading = state.status === 'idle' || state.status === 'loading';

  return (
    <div className="transcript-panel" aria-busy={isLoading}>
      <div className="header-row wrap">
        <div className="row row-tight">
          <strong>
            {t.transcriptSection}
            {cues.length > 0 && ` (${cues.length})`}
          </strong>
          {filterTerms.length > 0 && cues.length > 0 && (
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
          {cues.length > 0 && (
            <button
              type="button"
              className="pill-btn"
              disabled={quote === null}
              title={quote === null ? t.copyQuoteUnavailable : undefined}
              onClick={() => quote !== null && void copyQuote(quote)}
            >
              {quote !== null && quote === copiedQuote ? t.quoteCopied : t.copyQuote}
            </button>
          )}
          {visibleEntries.length > 0 && (
            <>
              <button
                type="button"
                className="pill-btn"
                disabled={!transcriptText}
                onClick={() => void copyTranscript('timed')}
              >
                {copiedTranscript === 'timed' ? t.transcriptCopied : t.transcriptCopyAll}
              </button>
              <button
                type="button"
                className="pill-btn"
                disabled={!plainTranscriptText}
                onClick={() => void copyTranscript('plain')}
              >
                {copiedTranscript === 'plain' ? t.transcriptCopied : t.transcriptCopyPlain}
              </button>
            </>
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
          onKeyDown={(e) => {
            const { isComposing, keyCode } = e.nativeEvent;
            if (e.key !== 'Enter' || isComposing || keyCode === 229) return;
            if (e.ctrlKey || e.metaKey || e.altKey) return;
            // The form is still submitted, so the list of hits follows as before.
            stepPlace(e.shiftKey ? -1 : 1);
          }}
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

      {cues.length > 0 && isSearchablePhrase(searchQuery) && (
        <div className="row wrap row-tight">
          <span className="badge mono">
            {places.length === 1
              ? t.transcriptPlaceOne
              : t.transcriptPlaces.replace('{n}', String(places.length))}
          </span>
          <button
            type="button"
            className="pill-btn"
            disabled={places.length === 0}
            title={`${t.transcriptPrevPlace} (Shift+Enter)`}
            aria-label={t.transcriptPrevPlace}
            onClick={() => stepPlace(-1)}
          >
            &lsaquo;
          </button>
          <button
            type="button"
            className="pill-btn"
            disabled={places.length === 0}
            title={`${t.transcriptNextPlace} (Enter)`}
            aria-label={t.transcriptNextPlace}
            onClick={() => stepPlace(1)}
          >
            &rsaquo;
          </button>
          <AddClipsButton
            {...boardAdd}
            source={source}
            clips={placeClips}
            label={t.addAllToBoard}
            t={t}
          />
        </div>
      )}

      {hits && hits.length > 0 && (
        <div className="hit-list">
          {hits.slice(0, 8).map((hit) => (
            <div key={`${hit.kind}-${hit.start_ms}-${hit.end_ms}`} className="hit-row">
              <button type="button" className="mono pill-btn" onClick={() => onSeek(hit.start_ms)}>
                {formatTime(hit.start_ms)}
              </button>
              <span className="ellipsis grow">
                <Highlighted text={hit.text} query={searchQuery} />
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

      {state.status === 'failed' ? (
        <div className="row wrap">
          <p className="warn" role="alert">
            {errorGuidance(state.code, locale).cause}
          </p>
          <button type="button" className="btn-sm" onClick={onRetry}>
            {t.jobRetry}
          </button>
        </div>
      ) : cues.length === 0 ? (
        <p className="muted" role="status">
          {isLoading ? t.transcriptLoading : t.transcriptEmpty}
        </p>
      ) : (
        <>
          <p className="muted">{hasWords ? t.transcriptWordHint : t.transcriptRangeHint}</p>
          <div ref={scrollRef} className="transcript-scroll">
            {visibleEntries.map(({ cue, idx }) => {
              const isActive = idx === activeIdx;
              const anchorWord = anchor?.cue === idx ? anchor.word : null;
              const isAnchor = anchor?.cue === idx && anchorWord === null;
              const picked = spanAt(idx, anchorWord) ?? cue;
              const inSelection = !cue.words && isInside(cue, inMs, outMs);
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
                      const word = clickedWord(cue, event.target);
                      const span = spanAt(idx, word) ?? cue;
                      const from = anchor && spanAt(anchor.cue, anchor.word);
                      if (event.shiftKey && from) {
                        const range = spansToRange(from, span, durationMs, MAX_BOARD_CLIP_MS);
                        if (range) onSelectRange(range.inMs, range.outMs);
                      } else {
                        setAnchor({ cue: idx, word });
                        onSeek(span.start_ms);
                      }
                    }}
                    onDoubleClick={(event) => {
                      // Shift+click sets a range over two lines, which stays as it is.
                      if (event.shiftKey) return;
                      const range = spansToRange(cue, cue, durationMs, MAX_BOARD_CLIP_MS);
                      if (range) onSelectRange(range.inMs, range.outMs);
                    }}
                  >
                    <span className="mono muted">{formatTime(cue.start_ms)}</span>
                    <span className="cue-text">
                      <CueText
                        cue={cue}
                        query={searchQuery}
                        anchorWord={anchorWord}
                        inMs={isInside(cue, inMs, outMs) ? inMs : null}
                        outMs={isInside(cue, inMs, outMs) ? outMs : null}
                      />
                    </span>
                  </button>
                  {(onSetRangeStart || onSetRangeEnd) && (
                    <div className="cue-actions">
                      {onSetRangeStart && (
                        <button
                          type="button"
                          className="btn-ghost btn-sm"
                          title={t.markInBtn}
                          onClick={() => onSetRangeStart(picked.start_ms)}
                        >
                          {t.startTime}
                        </button>
                      )}
                      {onSetRangeEnd && (
                        <button
                          type="button"
                          className="btn-ghost btn-sm"
                          title={t.markOutBtn}
                          onClick={() => onSetRangeEnd(picked.end_ms)}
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
