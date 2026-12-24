import {
  type AppError,
  type AppStatus,
  type Bootstrap,
  type Cut,
  chapterToRange,
  errorGuidance,
  formatCitation,
  formatTime,
  isTargetInPreviewWindow,
  type JobSummary,
  loopPositionMs,
  messagesFor,
  nextHeatmapPeak,
  PLAYBACK_RATES,
  type PlaybackRate,
  type PreviewWindow,
  parseTime,
  previewWindowForTarget,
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

interface PreviewReadyEvent {
  source_key: string;
  media_token: string;
  path: 'native' | 'proxy';
  window?: { in_ms: number; out_ms: number } | null;
  media_origin_ms: number;
}

interface JobProgressEvent {
  job_id: string;
  item_index: number;
  stage: string;
  pct?: number | null;
  bytes?: number | null;
  eta_s?: number | null;
}

function mediaUrlForToken(os: Bootstrap['os'], token: string): string {
  return os === 'macos' ? `a2cmedia://localhost/${token}` : `http://a2cmedia.localhost/${token}`;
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
  const [previewToken, setPreviewToken] = useState<string | null>(null);
  const [previewPath, setPreviewPath] = useState<'native' | 'proxy' | null>(null);
  const [previewWindow, setPreviewWindow] = useState<PreviewWindow | null>(null);
  const [mediaOriginMs, setMediaOriginMs] = useState(0);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [activeJob, setActiveJob] = useState<JobSummary | null>(null);
  const [jobPct, setJobPct] = useState<number | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const pendingSeekMsRef = useRef<number | null>(null);
  const requestedWindowRef = useRef<PreviewWindow | null>(null);
  const activePreviewJobIdRef = useRef<string | null>(null);
  const previewPendingRef = useRef(false);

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

  const cancelPendingPreview = useCallback(() => {
    const prevJobId = activePreviewJobIdRef.current;
    activePreviewJobIdRef.current = null;
    previewPendingRef.current = false;
    requestedWindowRef.current = null;
    if (prevJobId) {
      void invoke('job_cancel', { jobId: prevJobId });
    }
  }, []);

  const requestPreview = useCallback(
    async (info: SourceInfo, windowRange: PreviewWindow | null, forceProxy: boolean) => {
      cancelPendingPreview();
      previewPendingRef.current = true;
      requestedWindowRef.current = windowRange;
      setPreviewLoading(true);
      try {
        const jobId = await invoke<string>('prepare_preview', {
          sourceKey: info.source_key,
          windowRange,
          forceProxy,
        });
        if (previewPendingRef.current) {
          activePreviewJobIdRef.current = jobId;
        } else {
          void invoke('job_cancel', { jobId });
        }
      } catch (err: unknown) {
        activePreviewJobIdRef.current = null;
        previewPendingRef.current = false;
        requestedWindowRef.current = null;
        pendingSeekMsRef.current = null;
        setPreviewLoading(false);
        setErrorCode(parseAppError(err));
      }
    },
    [cancelPendingPreview],
  );

  const seekTo = useCallback(
    (targetMs: number) => {
      if (!source) return;
      const clamped = Math.max(0, Math.min(source.duration_ms, Math.round(targetMs)));
      setCurrentMs(clamped);
      if (
        source.preview_tier === 'L' &&
        !isTargetInPreviewWindow(clamped, previewWindow, source.duration_ms)
      ) {
        pendingSeekMsRef.current = clamped;
        if (
          !previewPendingRef.current ||
          !isTargetInPreviewWindow(clamped, requestedWindowRef.current, source.duration_ms)
        ) {
          const nextWindow = previewWindowForTarget(clamped, source.duration_ms);
          if (nextWindow) {
            void requestPreview(source, nextWindow, previewPath === 'proxy');
          }
        }
        return;
      }
      if (previewPendingRef.current) {
        cancelPendingPreview();
        setPreviewLoading(false);
      }
      pendingSeekMsRef.current = null;
      if (videoRef.current) {
        videoRef.current.currentTime = Math.max(0, (clamped - mediaOriginMs) / 1000);
      }
    },
    [cancelPendingPreview, mediaOriginMs, previewPath, previewWindow, requestPreview, source],
  );

  const loadSource = useCallback(
    async (rawUrl: string) => {
      const trimmed = rawUrl.trim();
      if (!trimmed) return;
      const requestId = `req_${Date.now()}`;
      setProbingId(requestId);
      setErrorCode(null);
      setNotice(null);
      setPreviewToken(null);
      setPreviewPath(null);
      setPreviewWindow(null);
      setMediaOriginMs(0);
      pendingSeekMsRef.current = null;
      cancelPendingPreview();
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
        pendingSeekMsRef.current = initialStart > 0 ? initialStart : null;
        const lWindow =
          info.preview_tier === 'L' ? previewWindowForTarget(initialStart, info.duration_ms) : null;
        void requestPreview(info, lWindow, false);
      } catch (err: unknown) {
        setErrorCode(parseAppError(err));
      } finally {
        setProbingId(null);
      }
    },
    [cancelPendingPreview, requestPreview],
  );

  const sendToWorkbench = useCallback(async () => {
    if (!source || !rangeValid || inMs === null || outMs === null) return;
    setErrorCode(null);
    try {
      const board = await invoke<{ rev: number }>('edl_get_board');
      await invoke('edl_apply_ops', {
        baseRev: board.rev,
        ops: [
          {
            op: 'add_clip',
            source: { source_key: source.source_key },
            in_ms: inMs,
            out_ms: outMs,
            label: null,
            before_clip_id: null,
          },
        ],
      });
      await invoke('window_open_workbench', { route: 'board' });
    } catch (err: unknown) {
      setErrorCode(parseAppError(err));
    }
  }, [inMs, outMs, rangeValid, source]);

  const startExport = useCallback(
    async (fullVideo: boolean) => {
      if (!source) return;
      if (!fullVideo && (!rangeValid || inMs === null || outMs === null)) return;
      setErrorCode(null);
      setNotice(null);
      setJobPct(null);
      const idempotencyKey = `qe_${source.source_key}_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
      try {
        const jobId = await invoke<string>('quick_export', {
          idempotencyKey,
          sourceKey: source.source_key,
          range: fullVideo ? null : { in_ms: inMs, out_ms: outMs },
          quality,
          cut,
        });
        setNotice(jobId);
      } catch (err: unknown) {
        setErrorCode(parseAppError(err));
      }
    },
    [cut, inMs, outMs, quality, rangeValid, source],
  );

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
    const unlistenShown = listen<{ show_id: string }>('window://shown', () => {
      void runDetect();
    });
    const unlistenPreview = listen<PreviewReadyEvent>('preview://ready', (event) => {
      if (source && event.payload.source_key !== source.source_key) return;
      if (!previewPendingRef.current) return;
      const pending = pendingSeekMsRef.current;
      if (
        source?.preview_tier === 'L' &&
        pending !== null &&
        event.payload.window &&
        !isTargetInPreviewWindow(pending, event.payload.window, source.duration_ms)
      ) {
        return;
      }
      activePreviewJobIdRef.current = null;
      previewPendingRef.current = false;
      requestedWindowRef.current = null;
      setPreviewToken(event.payload.media_token);
      setPreviewPath(event.payload.path);
      setPreviewWindow(event.payload.window ?? null);
      setMediaOriginMs(event.payload.media_origin_ms);
      setPreviewLoading(false);
    });
    const unlistenJob = listen<JobSummary>('job://state', (event) => {
      if (event.payload.kind === 'quick_export') {
        setActiveJob(event.payload);
        if (event.payload.error) {
          setErrorCode(event.payload.error.code);
        }
      } else if (
        event.payload.kind === 'preview' &&
        event.payload.job_id === activePreviewJobIdRef.current &&
        ['FAILED', 'CANCELLED', 'ROLLBACK_INCOMPLETE'].includes(event.payload.state)
      ) {
        activePreviewJobIdRef.current = null;
        previewPendingRef.current = false;
        requestedWindowRef.current = null;
        pendingSeekMsRef.current = null;
        setPreviewLoading(false);
        if (event.payload.state !== 'CANCELLED' && event.payload.error) {
          setErrorCode(event.payload.error.code);
        }
      }
    });
    const unlistenProg = listen<JobProgressEvent>('job://progress', (event) => {
      if (activeJob && event.payload.job_id === activeJob.job_id) {
        setJobPct(event.payload.pct ?? null);
      }
    });
    return () => {
      void unlistenShown.then((fn) => fn());
      void unlistenPreview.then((fn) => fn());
      void unlistenJob.then((fn) => fn());
      void unlistenProg.then((fn) => fn());
    };
  }, [activeJob, runDetect, source]);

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
          seekTo(currentMs + action.deltaMs);
          break;
        }
        case 'export_now':
          if (rangeValid) void startExport(false);
          break;
        case 'send_to_workbench':
          if (rangeValid) void sendToWorkbench();
          break;
        default:
          break;
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    bootstrap.os,
    currentMs,
    cut,
    hideQuick,
    persistPrefs,
    quality,
    rangeValid,
    seekTo,
    sendToWorkbench,
    startExport,
  ]);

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
    seekTo(peak.start_ms);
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

          {previewLoading && <p className="muted">{t.previewLoading}</p>}
          {previewPath === 'proxy' && <span className="badge">{t.previewProxyActive}</span>}

          <video
            ref={videoRef}
            className="player"
            controls
            src={previewToken ? mediaUrlForToken(bootstrap.os, previewToken) : undefined}
            poster={
              source.thumb_token ? mediaUrlForToken(bootstrap.os, source.thumb_token) : undefined
            }
            onLoadedMetadata={(event) => {
              const target = pendingSeekMsRef.current;
              if (target === null) return;
              if (
                source.preview_tier !== 'L' ||
                isTargetInPreviewWindow(target, previewWindow, source.duration_ms)
              ) {
                event.currentTarget.currentTime = Math.max(0, (target - mediaOriginMs) / 1000);
                pendingSeekMsRef.current = null;
              }
            }}
            onError={() => {
              if (source && previewToken && previewPath !== 'proxy') {
                void requestPreview(
                  source,
                  source.preview_tier === 'L'
                    ? (previewWindow ?? previewWindowForTarget(mediaOriginMs, source.duration_ms))
                    : null,
                  true,
                );
              }
            }}
            onTimeUpdate={(event) => {
              if (pendingSeekMsRef.current !== null) return;
              const ms = mediaOriginMs + Math.round(event.currentTarget.currentTime * 1000);
              setCurrentMs(ms);
              if (abLoop && inMs !== null && outMs !== null) {
                const target = loopPositionMs(ms, inMs, outMs);
                if (target !== null) {
                  seekTo(target);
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
                      seekTo(clamped.inMs);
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

          <div className="row wrap">
            <button type="button" disabled={!rangeValid} onClick={() => void startExport(false)}>
              {t.exportClip}
            </button>
            <button type="button" onClick={() => void startExport(true)}>
              {t.exportFull}
            </button>
            <button type="button" disabled={!rangeValid} onClick={() => void sendToWorkbench()}>
              {t.sendToWorkbench}
            </button>
            {activeJob &&
              !['COMPLETED', 'FAILED', 'CANCELLED', 'ROLLBACK_INCOMPLETE'].includes(
                activeJob.state,
              ) && (
                <button
                  type="button"
                  onClick={() => void invoke('job_cancel', { jobId: activeJob.job_id })}
                >
                  {t.jobCancel}
                </button>
              )}
            {activeJob?.state === 'COMPLETED' && (
              <button
                type="button"
                onClick={() => void invoke('job_reveal_output', { jobId: activeJob.job_id })}
              >
                {t.revealOutput}
              </button>
            )}
          </div>
          {activeJob && (
            <p className="muted">
              {activeJob.state}
              {jobPct !== null ? ` (${Math.round(jobPct * 100)}%)` : ''}
            </p>
          )}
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
