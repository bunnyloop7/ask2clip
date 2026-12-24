import {
  type AppError,
  type AppStatus,
  type Bootstrap,
  type Cut,
  chapterToRange,
  errorGuidance,
  formatCitation,
  formatTime,
  loopPositionMs,
  messagesFor,
  nextHeatmapPeak,
  PLAYBACK_RATES,
  type PlaybackRate,
  parseTime,
  type Quality,
  resolveShortcut,
  type ShortcutTargetKind,
  type SourceInfo,
  stepPlaybackRate,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useRef, useState } from 'react';

interface DetectResult {
  url?: string;
  via: 'clipboard' | 'accessibility' | 'none';
  skipped?: 'protected' | 'denied' | 'busy';
}

interface QuickClipViewProps {
  bootstrap: Bootstrap;
  status: AppStatus | null;
}

function classifyTarget(target: EventTarget | null): ShortcutTargetKind {
  if (!(target instanceof HTMLElement)) return 'none';
  const tag = target.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || target.isContentEditable) {
    return target instanceof HTMLInputElement &&
      (target.type === 'checkbox' || target.type === 'radio' || target.type === 'range')
      ? 'interactive'
      : 'text_input';
  }
  if (tag === 'BUTTON' || tag === 'SELECT' || tag === 'A') return 'interactive';
  return 'none';
}

function parseAppError(err: unknown): string {
  if (typeof err === 'object' && err !== null && 'code' in err) {
    return String((err as AppError).code);
  }
  return 'INTERNAL_STATE_ERROR';
}

export function QuickClipView({ bootstrap, status }: QuickClipViewProps) {
  const t = messagesFor(bootstrap.locale);
  const [urlInput, setUrlInput] = useState('');
  const [detectVia, setDetectVia] = useState<DetectResult['via'] | null>(null);
  const [source, setSource] = useState<SourceInfo | null>(null);
  const [startText, setStartText] = useState('0:00.000');
  const [endText, setEndText] = useState('');
  const [cut, setCut] = useState<Cut>(bootstrap.quick_prefs.cut);
  const [quality, setQuality] = useState<Quality>(bootstrap.quick_prefs.quality);
  const [playbackRate, setPlaybackRate] = useState<PlaybackRate>(1);
  const [abLoop, setAbLoop] = useState(false);
  const [currentMs, setCurrentMs] = useState(0);
  const [probingId, setProbingId] = useState<string | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);

  const inMs = parseTime(startText);
  const outMs = parseTime(endText);
  const rangeValid =
    source !== null &&
    inMs !== null &&
    outMs !== null &&
    inMs >= 0 &&
    outMs > inMs &&
    outMs <= source.duration_ms &&
    outMs - inMs >= 500;

  const persistPrefs = useCallback((nextCut: Cut, nextQuality: Quality) => {
    setCut(nextCut);
    setQuality(nextQuality);
    void invoke('quick_prefs_update', {
      prefs: { cut: nextCut, quality: nextQuality },
    });
  }, []);

  const loadSource = useCallback(async (rawUrl: string) => {
    const trimmed = rawUrl.trim();
    if (!trimmed) return;
    const requestId = `req_${Date.now()}`;
    setProbingId(requestId);
    setErrorCode(null);
    setNotice(null);
    try {
      const info = await invoke<SourceInfo>('probe_source', {
        requestId,
        url: trimmed,
        sourceKey: null,
      });
      setSource(info);
      const draft = await invoke<{ in_ms?: number; out_ms?: number } | null>('quick_draft_get', {
        sourceKey: info.source_key,
      });
      const initialStart = draft?.in_ms ?? info.start_hint_ms ?? 0;
      const initialEnd = draft?.out_ms ?? info.duration_ms;
      setStartText(formatTime(initialStart));
      setEndText(formatTime(initialEnd));
      setCurrentMs(initialStart);
    } catch (err: unknown) {
      setErrorCode(parseAppError(err));
    } finally {
      setProbingId(null);
    }
  }, []);

  const runDetect = useCallback(async () => {
    setErrorCode(null);
    try {
      const result = await invoke<DetectResult>('detect_source_url');
      setDetectVia(result.via);
      if (result.url) {
        setUrlInput(result.url);
        void loadSource(result.url);
      } else {
        setErrorCode('URL_NOT_DETECTED');
      }
    } catch (err: unknown) {
      setErrorCode(parseAppError(err));
    }
  }, [loadSource]);

  const hideQuick = useCallback(() => {
    if (source && inMs !== null && outMs !== null) {
      void invoke('quick_draft_save', {
        sourceKey: source.source_key,
        draft: { in_ms: inMs, out_ms: outMs },
      });
    }
    void invoke('window_hide_quick');
  }, [source, inMs, outMs]);

  useEffect(() => {
    const unlisten = listen<{ show_id: string }>('window://shown', () => {
      void runDetect();
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [runDetect]);

  useEffect(() => {
    if (videoRef.current) {
      videoRef.current.playbackRate = playbackRate;
    }
  }, [playbackRate]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const action = resolveShortcut(
        {
          code: event.code,
          shiftKey: event.shiftKey,
          ctrlKey: event.ctrlKey,
          metaKey: event.metaKey,
          altKey: event.altKey,
          isComposing: event.isComposing,
          keyCode: event.keyCode,
          targetKind: classifyTarget(event.target),
        },
        'quick',
        bootstrap.os,
      );
      if (!action) return;
      event.preventDefault();
      switch (action.kind) {
        case 'close_quick':
          hideQuick();
          break;
        case 'toggle_ab_loop':
          setAbLoop((prev) => !prev);
          break;
        case 'step_playback_rate':
          setPlaybackRate((prev) => stepPlaybackRate(prev, action.delta));
          break;
        case 'toggle_cut_mode':
          persistPrefs(cut === 'fast' ? 'precise' : 'fast', quality);
          break;
        case 'set_in':
          setStartText(formatTime(Math.round(currentMs)));
          break;
        case 'set_out':
          setEndText(formatTime(Math.round(currentMs)));
          break;
        case 'toggle_play': {
          const el = videoRef.current;
          if (!el) break;
          if (el.paused) void el.play();
          else el.pause();
          break;
        }
        case 'seek': {
          const next = Math.max(0, Math.min(source?.duration_ms ?? 0, currentMs + action.deltaMs));
          setCurrentMs(next);
          if (videoRef.current) videoRef.current.currentTime = next / 1000;
          break;
        }
        default:
          break;
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [bootstrap.os, currentMs, cut, hideQuick, persistPrefs, quality, source]);

  const copyCitation = async () => {
    if (!source) return;
    const text = formatCitation(source, inMs ?? currentMs);
    if (!text) return;
    await navigator.clipboard.writeText(text);
    setNotice(t.citationCopied);
  };

  const jumpPeak = (direction: -1 | 1) => {
    if (!source?.heatmap) return;
    const peak = nextHeatmapPeak(source.heatmap, currentMs, direction);
    if (!peak) return;
    setCurrentMs(peak.start_ms);
    if (videoRef.current) videoRef.current.currentTime = peak.start_ms / 1000;
  };

  const guidance = errorCode ? errorGuidance(errorCode, bootstrap.locale) : null;
  const showMkvWarning = cut === 'fast' && source?.original_container === 'mkv';
  const qualityValue = quality === 'original' ? 'original' : String(quality.max_short_edge);

  return (
    <main className="shell" data-window="quick">
      <header className="header-row">
        <h1>{t.quickTitle}</h1>
        <span className="badge">{bootstrap.ai_destination ?? t.aiOff}</span>
        {detectVia && <span className="badge">{detectVia}</span>}
      </header>

      <form
        className="row"
        onSubmit={(event) => {
          event.preventDefault();
          void loadSource(urlInput);
        }}
      >
        <input
          className="grow"
          type="url"
          value={urlInput}
          onChange={(event) => setUrlInput(event.target.value)}
          placeholder={t.urlPlaceholder}
          aria-label={t.urlPlaceholder}
        />
        <button type="button" onClick={() => void runDetect()}>
          {t.detectUrl}
        </button>
        {probingId ? (
          <button
            type="button"
            onClick={() => void invoke('request_cancel', { requestId: probingId })}
          >
            {t.cancel}
          </button>
        ) : (
          <button type="submit">{t.probeSource}</button>
        )}
      </form>

      {guidance && (
        <section className="alert" role="alert">
          <strong>{guidance.cause}</strong>
          <span>{guidance.nextAction}</span>
        </section>
      )}
      {notice && <p className="notice">{notice}</p>}

      {source && (
        <section className="card">
          <div className="header-row">
            <strong className="ellipsis" title={source.title}>
              {source.title}
            </strong>
            <span>{formatTime(source.duration_ms)}</span>
          </div>
          {source.channel && <p className="muted ellipsis">{source.channel}</p>}

          <video
            ref={videoRef}
            className="player"
            controls
            onTimeUpdate={(event) => {
              const ms = Math.round(event.currentTarget.currentTime * 1000);
              setCurrentMs(ms);
              if (abLoop && inMs !== null && outMs !== null) {
                const target = loopPositionMs(ms, inMs, outMs);
                if (target !== null) {
                  event.currentTarget.currentTime = target / 1000;
                }
              }
            }}
          >
            <track kind="captions" />
          </video>

          {source.heatmap && source.heatmap.length > 0 && (
            <div className="heatmap-box">
              <svg
                viewBox="0 0 200 32"
                className="heatmap-svg"
                role="img"
                aria-label={t.heatmapAvailable}
              >
                <polyline
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  points={source.heatmap
                    .map((pt, idx, arr) => {
                      const x = (idx / Math.max(1, arr.length - 1)) * 200;
                      const y = 30 - (pt.value_milli / 1000) * 28;
                      return `${x.toFixed(1)},${y.toFixed(1)}`;
                    })
                    .join(' ')}
                />
              </svg>
              <div className="row">
                <button type="button" onClick={() => jumpPeak(-1)}>
                  {t.prevPeak}
                </button>
                <button type="button" onClick={() => jumpPeak(1)}>
                  {t.nextPeak}
                </button>
              </div>
            </div>
          )}

          <div className="row wrap">
            <label className="row">
              <span>{t.playbackRate}</span>
              <select
                value={playbackRate}
                onChange={(event) => setPlaybackRate(Number(event.target.value) as PlaybackRate)}
              >
                {PLAYBACK_RATES.map((rate) => (
                  <option key={rate} value={rate}>
                    {rate}x
                  </option>
                ))}
              </select>
            </label>
            <button type="button" onClick={() => setAbLoop((prev) => !prev)}>
              {abLoop ? t.abLoopOn : t.abLoopOff}
            </button>
            <button type="button" onClick={() => void copyCitation()}>
              {t.copyCitation}
            </button>
          </div>

          {source.chapters.length > 0 && (
            <div className="chapters">
              <span className="muted">{t.chapters}</span>
              <div className="row wrap">
                {source.chapters.map((chapter) => (
                  <button
                    key={`${chapter.start_ms}-${chapter.end_ms}`}
                    type="button"
                    className="chip"
                    onClick={() => {
                      const clamped = chapterToRange(chapter, source.duration_ms);
                      if (!clamped) return;
                      setStartText(formatTime(clamped.inMs));
                      setEndText(formatTime(clamped.outMs));
                      setCurrentMs(clamped.inMs);
                    }}
                  >
                    {chapter.title || formatTime(chapter.start_ms)}
                  </button>
                ))}
              </div>
            </div>
          )}

          <div className="row wrap">
            <label className="row">
              <span>{t.startTime}</span>
              <input value={startText} onChange={(e) => setStartText(e.target.value)} />
            </label>
            <label className="row">
              <span>{t.endTime}</span>
              <input value={endText} onChange={(e) => setEndText(e.target.value)} />
            </label>
          </div>
          {!rangeValid && <p className="muted">{t.invalidRange}</p>}

          <div className="row wrap">
            <label className="row">
              <span>{t.cutMode}</span>
              <select
                value={cut}
                onChange={(event) => persistPrefs(event.target.value as Cut, quality)}
              >
                <option value="fast">{t.cutFast}</option>
                <option value="precise">{t.cutPrecise}</option>
              </select>
            </label>
            <label className="row">
              <span>{t.quality}</span>
              <select
                value={qualityValue}
                onChange={(event) => {
                  const raw = event.target.value;
                  const next: Quality =
                    raw === 'original'
                      ? 'original'
                      : { max_short_edge: Number(raw) as 2160 | 1440 | 1080 | 720 | 480 };
                  persistPrefs(cut, next);
                }}
              >
                <option value="original">{t.qualityOriginal}</option>
                <option value="1080">1080p</option>
                <option value="720">720p</option>
                <option value="480">480p</option>
              </select>
            </label>
          </div>
          {cut === 'fast' && <p className="muted">{t.cutFastHint}</p>}
          {showMkvWarning && <p className="warn">{t.mkvWarning}</p>}
        </section>
      )}

      <footer className="header-row">
        <span className="muted">
          {t.activeJobs}: {status?.active_jobs ?? 0}
        </span>
        <div className="row">
          <button
            type="button"
            onClick={() => void invoke('window_open_workbench', { route: 'settings' })}
          >
            {t.openSettings}
          </button>
          <button type="button" onClick={hideQuick}>
            {t.close}
          </button>
        </div>
      </footer>
    </main>
  );
}
