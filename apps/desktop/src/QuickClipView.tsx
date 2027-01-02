import {
  type AiPreview,
  type AiResult,
  type AppError,
  type AppStatus,
  adjacentChapterStart,
  adjacentPin,
  adjustRangeBoundary,
  type Bootstrap,
  boardRangesOfSource,
  type ClipEdl,
  CROP_ASPECTS,
  type Crop,
  type Cut,
  canRedoRange,
  canUndoRange,
  chapterClips,
  chapterToRange,
  type ExportBlock,
  type ExportFormat,
  emptyRangeHistory,
  estimateExportBytes,
  exportBarState,
  extractDroppedUrls,
  finishedJobIds,
  formatApproxBytes,
  formatCitation,
  formatClock,
  formatTime,
  GIF_MAX_MS,
  type Hit,
  initRangeHistory,
  isTargetInPreviewWindow,
  isYtDlpOutdated,
  type JobSummary,
  keepNewest,
  loopPositionMs,
  MAX_BOARD_CLIP_MS,
  matchQuickExportPreset,
  messagesFor,
  NEXT_PREVIEW_LEAD_MS,
  nextHeatmapPeak,
  nextPlaybackJump,
  nextRangeAfterSend,
  nudgeRangeEdge,
  outputLengthMs,
  outsideRangeClips,
  PLAYBACK_RATES,
  type PlaybackRate,
  type PreviewWindow,
  parseTime,
  pinsToBoardClips,
  prevHeatmapPeak,
  previewWindowForTarget,
  pushRangeHistory,
  QUICK_EXPORT_PRESETS,
  type Quality,
  type QuickExportPreset,
  type QuickExportPresetId,
  type RangeEntry,
  type RangeHistory,
  rangeSummary,
  redoRangeHistory,
  rememberRange,
  rememberVideo,
  resolveShortcut,
  resolveTimeInput,
  SAVED_FADES_MS,
  SAVED_SPEEDS,
  type SavedFadeMs,
  type SavedSpeed,
  SHORT_EDGE_PRESETS,
  type ShortcutTargetKind,
  type SourceInfo,
  type StartedExport,
  type StoryboardSprite,
  savedFade,
  savedSpeed,
  savesAsMkv,
  selectionPlaySpan,
  slipTimelineRange,
  snapRangeToCues,
  snapRangeToSilences,
  sourceLink,
  speechPartsWithoutSilences,
  speedLabel,
  splitRangeIntoChunks,
  stepFrameMs,
  stepPlaybackRate,
  supportedLinks,
  TARGET_SIZES,
  type TargetSize,
  type ToolReport,
  targetSizeMaxMs,
  togglePin,
  undoRangeHistory,
  upsertJob,
  visibleJobs,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AddClipsButton, type BoardAddHandlers } from './components/AddClipsButton';
import { CropFrame } from './components/CropFrame';
import { ErrorAlert } from './components/ErrorAlert';
import { ExportBar } from './components/ExportBar';
import { JobAnnouncer } from './components/JobAnnouncer';
import { JobList } from './components/JobList';
import type { JobProgressView } from './components/JobStatusCard';
import { PastedRangesBar, pasteIntoTimeField, usePastedRanges } from './components/PastedRanges';
import { type RecentVideo, RecentVideoList } from './components/RecentVideoList';
import { ScenePicture } from './components/ScenePicture';
import { ShortcutsModal } from './components/ShortcutsModal';
import { TimeInput } from './components/TimeInput';
import { TranscriptPanel } from './components/TranscriptPanel';
import {
  mediaUrlForToken,
  type TimelineProposalMarker,
  type TimelineWaveform,
  TrimTimeline,
  type TrimTimelineHandle,
  timeFieldProps,
} from './components/TrimTimeline';
import {
  type PreviewReadyEvent,
  type PreviewWaveformEvent,
  startPlaying,
  useNextPreview,
  usePauseOnClose,
  useStreamWaveform,
} from './useNextPreview';
import { useRememberedVolume } from './useRememberedVolume';
import { useSelectionPlayback } from './useSelectionPlayback';
import { useSentenceJump } from './useSentenceJump';
import { useTranscript } from './useTranscript';

interface DetectResult {
  url?: string;
  via: 'clipboard' | 'accessibility' | 'none';
  skipped?: 'protected' | 'denied' | 'busy';
}

interface JobProgressEvent {
  job_id: string;
  item_index: number;
  stage: string;
  pct?: number | null;
  bytes?: number | null;
  eta_s?: number | null;
}

/** What was asked of `quick_export`, not the key frame that a fast cut moved to. */
interface SentRange {
  sourceKey: string;
  url: string;
  inMs: number;
  outMs: number;
  cut: Cut;
  quality: Quality;
  format: ExportFormat;
  targetSize: TargetSize | null;
  crop: Crop | null;
  normalizeLoudness: boolean;
  speedPct: SavedSpeed;
  fadeMs: SavedFadeMs;
}

const MAX_SENT_RANGES = 50;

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
  const [pendingSwitchUrl, setPendingSwitchUrl] = useState<string | null>(null);
  const [source, setSource] = useState<SourceInfo | null>(null);
  const [startText, setStartText] = useState('0:00.000');
  const [endText, setEndText] = useState('');
  const [activeHandle, setActiveHandle] = useState<'in' | 'out'>('in');
  const [rangeHistory, setRangeHistory] = useState(emptyRangeHistory);
  /** The same, for callbacks that run before the next render. */
  const rangeHistoryRef = useRef(rangeHistory);
  /** A drag of the timeline has moved the range and not committed it yet. */
  const rangeDraggedRef = useRef(false);
  /** In memory only. */
  const [showSafeZone, setShowSafeZone] = useState(false);
  const [cut, setCut] = useState<Cut>(bootstrap.quick_prefs.cut);
  const [quality, setQuality] = useState<Quality>(bootstrap.quick_prefs.quality);
  const [normalizeLoudness, setNormalizeLoudness] = useState(false);
  const [targetSize, setTargetSize] = useState<TargetSize | null>(null);
  const [crop, setCrop] = useState<Crop | null>(null);
  const [format, setFormat] = useState<ExportFormat>('video');
  /** Of the saved clip, not of the preview. Not kept with the preferences. */
  const [speed, setSpeed] = useState<SavedSpeed>(100);
  const [fade, setFade] = useState<SavedFadeMs>(0);
  /** The supported links that were pasted or dropped together. */
  const [links, setLinks] = useState<string[]>([]);
  const [playbackRate, setPlaybackRate] = useState<PlaybackRate>(1);
  const [abLoop, setAbLoop] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [currentMs, setCurrentMs] = useState(0);
  const [probingId, setProbingId] = useState<string | null>(null);
  /** The picture of the video of the lookup `id`. An answer for an older one is not shown. */
  const [lookupPicture, setLookupPicture] = useState<{ id: string; src: string } | null>(null);
  const [previewToken, setPreviewToken] = useState<string | null>(null);
  const [previewPath, setPreviewPath] = useState<PreviewReadyEvent['path'] | null>(null);
  const [previewWindow, setPreviewWindow] = useState<PreviewWindow | null>(null);
  const [mediaOriginMs, setMediaOriginMs] = useState(0);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [waveform, setWaveform] = useState<TimelineWaveform | null>(null);
  const [storyboards, setStoryboards] = useState<StoryboardSprite[]>([]);
  /** The newest lookup. An older one must not change anything when it ends. */
  const lookupRef = useRef('');
  const [jobs, setJobs] = useState<JobSummary[]>([]);
  /** Cleared from the job list only. The export bar and the announcer still know them. */
  const [dismissedJobIds, setDismissedJobIds] = useState<ReadonlySet<string>>(new Set<string>());
  const [jobProgressById, setJobProgressById] = useState<Record<string, JobProgressView>>({});
  const [jobLabels, setJobLabels] = useState<Record<string, string>>({});
  const [sentRanges, setSentRanges] = useState<Record<string, SentRange>>({});
  const [isYtDlpOld, setIsYtDlpOld] = useState(false);
  const [showTranscript, setShowTranscript] = useState(false);
  const transcript = useTranscript();
  const { cues, lang: transcriptLang, load: loadTranscriptForSource } = transcript;
  const resetTranscript = transcript.reset;
  const [transcriptQuery, setTranscriptQuery] = useState('');
  const [transcriptHits, setTranscriptHits] = useState<Hit[]>([]);
  const [aiIntent, setAiIntent] = useState('');
  const [aiPreview, setAiPreview] = useState<AiPreview | null>(null);
  const [aiRequestId, setAiRequestId] = useState<string | null>(null);
  const [aiResult, setAiResult] = useState<AiResult | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ text: string; opensBoard?: boolean } | null>(null);
  const [copyWhenDone, setCopyWhenDone] = useState(bootstrap.quick_prefs.copy_when_done);
  const [autoCopiedJobId, setAutoCopiedJobId] = useState<string | null>(null);
  /** The export whose result the bar at the bottom shows. */
  const [lastExport, setLastExport] = useState<StartedExport | null>(null);
  const [boardEdl, setBoardEdl] = useState<ClipEdl | null>(null);
  /** A ref, so that the callbacks that save the preferences stay the same. */
  const copyWhenDoneRef = useRef(bootstrap.quick_prefs.copy_when_done);
  const lastAddedRef = useRef('');
  /** One addition after the other, each on the board that the one before has left. */
  const addQueueRef = useRef<Promise<void>>(Promise.resolve());
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [showChapters, setShowChapters] = useState(false);
  const [pinsBySource, setPinsBySource] = useState<Record<string, number[]>>({});
  /** In memory only. */
  const [recent, setRecent] = useState<readonly RecentVideo[]>([]);
  const [showRecent, setShowRecent] = useState(false);
  const [isDragOver, setIsDragOver] = useState(false);
  const [showShortcuts, setShowShortcuts] = useState(false);

  const pastedRanges = usePastedRanges(source);
  const urlInputRef = useRef<HTMLInputElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const sourceRef = useRef<SourceInfo | null>(null);
  const pendingSeekMsRef = useRef<number | null>(null);
  const isScrubbingRef = useRef(false);
  const requestedWindowRef = useRef<PreviewWindow | null>(null);
  const activePreviewJobIdRef = useRef<string | null>(null);
  const activeWaveformJobIdRef = useRef<string | null>(null);
  const previewPendingRef = useRef(false);
  /** Play as soon as the requested part is there. */
  const playWhenLoadedRef = useRef(false);
  /** Unlike `paused`, still true when playback has just reached the end of the file. */
  const wasPlayingRef = useRef(false);
  /** The long video that has to be downloaded in parts, because streaming it failed. */
  const notStreamableRef = useRef<string | null>(null);
  const nextPreview = useNextPreview();
  usePauseOnClose(videoRef, playWhenLoadedRef);
  const playerVolume = useRememberedVolume(videoRef);
  const timelineRef = useRef<TrimTimelineHandle | null>(null);
  useStreamWaveform(
    source,
    previewPath === 'stream' && !playing,
    currentMs,
    activeWaveformJobIdRef,
  );

  useEffect(() => {
    sourceRef.current = source;
  }, [source]);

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
  const isVideo = format === 'video';
  const isSound = format === 'm4a' || format === 'mp3';
  const activeTargetSize = isVideo && cut === 'precise' ? targetSize : null;
  const activeCrop = isVideo && cut === 'precise' ? crop : null;
  const activeSpeed = savedSpeed(format, cut, speed);
  const activeFade = savedFade(format, cut, fade);
  const canNormalize = isSound || (isVideo && cut === 'precise');
  // The limits are those of the saved file.
  const clipLengthMs = rangeValid ? outputLengthMs(outMs - inMs, activeSpeed) : 0;
  const isTooLongForTarget =
    activeTargetSize !== null && clipLengthMs > targetSizeMaxMs(activeTargetSize);
  const isTooLongForGif = format === 'gif' && clipLengthMs > GIF_MAX_MS;
  const canExportClip = rangeValid && !isTooLongForTarget && !isTooLongForGif;
  const isTooLongForWorkbench = rangeValid && outMs - inMs > MAX_BOARD_CLIP_MS;
  const canSendToWorkbench = rangeValid && !isTooLongForWorkbench;

  const updateRangeHistory = useCallback((next: RangeHistory) => {
    rangeHistoryRef.current = next;
    setRangeHistory(next);
  }, []);

  const recordRange = useCallback(
    (entry: RangeEntry) => updateRangeHistory(pushRangeHistory(rangeHistoryRef.current, entry)),
    [updateRangeHistory],
  );

  /** Shows a chosen range and keeps it for undo. An edge that is `null` stays as it is. */
  const commitRange = useCallback(
    (nextIn: number | null, nextOut: number | null) => {
      if (nextIn !== null) setStartText(formatTime(nextIn));
      if (nextOut !== null) setEndText(formatTime(nextOut));
      if (nextIn !== null && nextOut !== null) recordRange({ inMs: nextIn, outMs: nextOut });
    },
    [recordRange],
  );

  const stepRangeHistory = useCallback(
    (step: typeof undoRangeHistory) => {
      const { history, entry } = step(rangeHistoryRef.current);
      if (!entry) return;
      updateRangeHistory(history);
      setStartText(formatTime(entry.inMs));
      setEndText(formatTime(entry.outMs));
    },
    [updateRangeHistory],
  );

  /** For a time field that is left, or confirmed with Enter. */
  const recordShownRange = () => {
    if (inMs !== null && outMs !== null) recordRange({ inMs, outMs });
  };

  const selectionPlayback = useSelectionPlayback({
    videoRef,
    pendingSeekMsRef,
    mediaOriginMs,
    resetKey: `${source?.source_key} ${inMs} ${outMs} ${abLoop}`,
    onStopped: setCurrentMs,
  });

  const persistPrefs = useCallback((nextCut: Cut, nextQuality: Quality) => {
    setCut(nextCut);
    setQuality(nextQuality);
    void invoke('quick_prefs_update', {
      prefs: { cut: nextCut, quality: nextQuality, copy_when_done: copyWhenDoneRef.current },
    });
  }, []);

  const resetSpeed = useCallback(() => {
    if (speed === 100) return;
    setSpeed(100);
    setPlaybackRate(1);
  }, [speed]);
  const chooseCut = useCallback(
    (next: Cut) => {
      persistPrefs(next, quality);
      if (next === 'fast') {
        resetSpeed();
        setFade(0);
      }
    },
    [persistPrefs, quality, resetSpeed],
  );

  const chooseSpeed = (next: SavedSpeed) => {
    setSpeed(next);
    // Only an encoded picture can change its speed.
    if (next !== 100 && isVideo && cut === 'fast') persistPrefs('precise', quality);
    // Once, so that another playback speed can be chosen afterwards.
    setPlaybackRate((next / 100) as PlaybackRate);
  };

  const chooseFade = (next: SavedFadeMs) => {
    setFade(next);
    // Only an encoded picture can fade.
    if (next !== 0 && isVideo && cut === 'fast') persistPrefs('precise', quality);
  };

  const cancelPendingPreview = useCallback(() => {
    const prevJobId = activePreviewJobIdRef.current;
    activePreviewJobIdRef.current = null;
    previewPendingRef.current = false;
    requestedWindowRef.current = null;
    if (prevJobId) {
      void invoke('job_cancel', { jobId: prevJobId });
    }
    nextPreview.drop();
  }, [nextPreview]);

  const showPreview = useCallback(
    (ready: PreviewReadyEvent, nextWaveform: PreviewWaveformEvent | null) => {
      activePreviewJobIdRef.current = null;
      activeWaveformJobIdRef.current = ready.job_id ?? null;
      previewPendingRef.current = false;
      requestedWindowRef.current = null;
      setPreviewToken(ready.media_token);
      setPreviewPath(ready.path);
      if (ready.window && ready.path !== 'stream') notStreamableRef.current = ready.source_key;
      setPreviewWindow(ready.window ?? null);
      setMediaOriginMs(ready.media_origin_ms);
      setWaveform(nextWaveform);
      setPreviewLoading(false);
    },
    [],
  );

  const requestPreview = useCallback(
    async (info: SourceInfo, windowRange: PreviewWindow | null, forceProxy: boolean) => {
      cancelPendingPreview();
      activeWaveformJobIdRef.current = null;
      previewPendingRef.current = true;
      requestedWindowRef.current = windowRange;
      setPreviewLoading(true);
      try {
        const jobId = await invoke<string>('prepare_preview', {
          sourceKey: info.source_key,
          windowRange,
          forceProxy,
          stream: notStreamableRef.current !== info.source_key,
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
    (targetMs: number, shouldPlay?: boolean, keepSelectionStop = false) => {
      if (!source) return;
      const video = videoRef.current;
      const isPlaying = shouldPlay ?? (video !== null && !video.paused);
      const clamped = Math.max(0, Math.min(source.duration_ms, Math.round(targetMs)));
      isScrubbingRef.current = false;
      if (!keepSelectionStop) selectionPlayback.cancel();
      setCurrentMs(clamped);
      if (
        source.preview_tier === 'L' &&
        !isTargetInPreviewWindow(clamped, previewWindow, source.duration_ms)
      ) {
        // A second jump, before the first one has arrived, must not end the playback.
        playWhenLoadedRef.current =
          isPlaying ||
          (shouldPlay === undefined && previewPendingRef.current && playWhenLoadedRef.current);
        video?.pause();
        pendingSeekMsRef.current = clamped;
        const next = nextPreview.take(source.source_key, clamped, source.duration_ms);
        if (next) {
          cancelPendingPreview();
          if (next.ready) {
            showPreview(next.ready, next.waveform);
          } else {
            activePreviewJobIdRef.current = next.jobId;
            previewPendingRef.current = true;
            requestedWindowRef.current = next.window;
            setPreviewLoading(true);
          }
          return;
        }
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
      playWhenLoadedRef.current = false;
      if (video) {
        video.currentTime = Math.max(0, (clamped - mediaOriginMs) / 1000);
        if (isPlaying && video.paused) startPlaying(video);
      }
    },
    [
      cancelPendingPreview,
      mediaOriginMs,
      nextPreview,
      previewPath,
      previewWindow,
      requestPreview,
      selectionPlayback,
      showPreview,
      source,
    ],
  );

  const seekToRef = useRef(seekTo);
  const shownRangeRef = useRef({ sourceKey: source?.source_key, inMs, outMs });
  useEffect(() => {
    seekToRef.current = seekTo;
    shownRangeRef.current = { sourceKey: source?.source_key, inMs, outMs };
  }, [seekTo, source, inMs, outMs]);

  /** For a handle that is still moving: outside the loaded part, only the time follows. */
  const scrubTo = useCallback(
    (targetMs: number) => {
      const info = source;
      if (!info) return;
      const clamped = Math.max(0, Math.min(info.duration_ms, Math.round(targetMs)));
      if (
        info.preview_tier === 'L' &&
        !isTargetInPreviewWindow(clamped, previewWindow, info.duration_ms)
      ) {
        isScrubbingRef.current = true;
        selectionPlayback.cancel();
        videoRef.current?.pause();
        setCurrentMs(clamped);
        return;
      }
      seekTo(clamped);
    },
    [previewWindow, seekTo, selectionPlayback, source],
  );

  const endSkim = useCallback(() => {
    if (!isScrubbingRef.current) return;
    isScrubbingRef.current = false;
    const video = videoRef.current;
    if (video && Number.isFinite(video.currentTime)) {
      setCurrentMs(mediaOriginMs + Math.round(video.currentTime * 1000));
    }
  }, [mediaOriginMs]);

  /** The time of the picture on screen. `currentMs` lags behind a video that plays. */
  const shownMs = useCallback(() => {
    const video = videoRef.current;
    const isPlaying = video !== null && !video.paused;
    return isPlaying ? mediaOriginMs + video.currentTime * 1000 : currentMs;
  }, [currentMs, mediaOriginMs]);

  const stepFrame = useCallback(
    (delta: -1 | 1) => {
      const info = source;
      if (!info) return;
      const fromMs = shownMs();
      videoRef.current?.pause();
      seekTo(stepFrameMs(fromMs, info.fps_milli, delta, info.duration_ms), false);
    },
    [seekTo, shownMs, source],
  );

  const playSelection = useCallback(
    (edge: 'in' | 'out' | null) => {
      if (!source || inMs === null || outMs === null) return;
      const span = selectionPlaySpan(inMs, Math.min(outMs, source.duration_ms), edge);
      if (!span) return;
      selectionPlayback.cancel();
      seekTo(span.fromMs, true, true);
      // With the A-B loop on, the whole selection repeats instead.
      if (!abLoop || edge !== null) selectionPlayback.start(span.fromMs, span.toMs);
    },
    [abLoop, inMs, outMs, seekTo, selectionPlayback, source],
  );

  const snapToPauses = useMemo(() => {
    if (!source || !waveform || inMs === null || outMs === null) return null;
    const snapped = snapRangeToSilences(
      waveform.silences,
      inMs,
      outMs,
      source.duration_ms,
      waveform,
    );
    if (!snapped) return null;
    return () => {
      commitRange(snapped.inMs, snapped.outMs);
      seekTo(activeHandle === 'in' ? snapped.inMs : snapped.outMs);
    };
  }, [activeHandle, commitRange, inMs, outMs, seekTo, source, waveform]);

  const sentences = useSentenceJump(cues, waveform, seekTo, source?.source_key);

  const applySentOptions = useCallback(
    (sent: SentRange) => {
      persistPrefs(sent.cut, sent.quality);
      setFormat(sent.format);
      setTargetSize(sent.targetSize);
      setCrop(sent.crop);
      setNormalizeLoudness(sent.normalizeLoudness);
      setSpeed(sent.speedPct);
      setFade(sent.fadeMs);
      setStartText(formatTime(sent.inMs));
      setEndText(formatTime(sent.outMs));
    },
    [persistPrefs],
  );

  const loadSource = useCallback(
    async (rawUrl: string, restore?: SentRange | RecentVideo) => {
      const trimmed = rawUrl.trim();
      if (!trimmed) return;
      const requestId = `req_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
      if (lookupRef.current) {
        void invoke('request_cancel', { requestId: lookupRef.current });
      }
      lookupRef.current = requestId;
      const isNewest = () => lookupRef.current === requestId;
      setProbingId(requestId);
      setErrorCode(null);
      setNotice(null);
      setPendingSwitchUrl(null);
      // The banner about several links belongs to the first of them.
      setLinks((prev) => (prev[0] === trimmed ? prev : []));
      setPreviewToken(null);
      notStreamableRef.current = null;
      setPreviewPath(null);
      setPreviewWindow(null);
      setMediaOriginMs(0);
      activeWaveformJobIdRef.current = null;
      setWaveform(null);
      setStoryboards([]);
      resetTranscript();
      setTranscriptHits([]);
      setAiPreview(null);
      setAiResult(null);
      pendingSeekMsRef.current = null;
      playWhenLoadedRef.current = false;
      cancelPendingPreview();
      // Not awaited: the lookup must not wait for the picture.
      void invoke<string | null>('lookup_picture', { url: trimmed })
        .then((token) => {
          if (token && isNewest()) {
            setLookupPicture({ id: requestId, src: mediaUrlForToken(bootstrap.os, token) });
          }
        })
        .catch(() => {});
      try {
        const info = await invoke<SourceInfo>('probe_source', {
          requestId,
          url: restore ? null : trimmed,
          sourceKey: restore?.sourceKey ?? null,
        });
        if (!isNewest()) return;
        const draft = restore
          ? null
          : await invoke<{ in_ms?: number; out_ms?: number } | null>('quick_draft_get', {
              sourceKey: info.source_key,
            });
        if (!isNewest()) return;
        if (sourceRef.current?.source_key !== info.source_key) {
          setSpeed(100);
          setFade(0);
        }
        setSource(info);
        setLastExport((prev) => (prev?.sourceKey === info.source_key ? prev : null));
        // A jump in the old video during the lookup may have shown a part of it again.
        setPreviewToken(null);
        setPreviewPath(null);
        setPreviewWindow(null);
        setMediaOriginMs(0);
        setWaveform(null);
        setCrop((prev) => prev && { ...prev, position: 500 });
        const initialStart = restore?.inMs ?? draft?.in_ms ?? info.start_hint_ms ?? 0;
        const initialEnd = restore?.outMs ?? draft?.out_ms ?? info.duration_ms;
        // A recent video brings back its range only, not the options.
        if (restore && 'cut' in restore) applySentOptions(restore);
        setStartText(formatTime(initialStart));
        setEndText(formatTime(initialEnd));
        updateRangeHistory(initRangeHistory({ inMs: initialStart, outMs: initialEnd }));
        setCurrentMs(initialStart);
        setRecent((prev) =>
          rememberVideo(prev, {
            sourceKey: info.source_key,
            url: info.url,
            title: info.title,
            channel: info.channel,
            durationMs: info.duration_ms,
            thumbToken: info.thumb_token,
            inMs: initialStart,
            outMs: initialEnd,
          }),
        );
        pendingSeekMsRef.current = initialStart > 0 ? initialStart : null;
        const lWindow =
          info.preview_tier === 'L' ? previewWindowForTarget(initialStart, info.duration_ms) : null;
        void requestPreview(info, lWindow, false);
        if (info.preview_tier === 'L' && info.has_storyboard) {
          void invoke<StoryboardSprite[]>('fetch_storyboard', { sourceKey: info.source_key })
            .then((sprites) => {
              if (isNewest()) setStoryboards(sprites);
            })
            .catch(() => {});
        }
      } catch (err: unknown) {
        if (isNewest()) setErrorCode(parseAppError(err));
      } finally {
        if (isNewest()) setProbingId(null);
      }
    },
    [
      applySentOptions,
      bootstrap.os,
      cancelPendingPreview,
      requestPreview,
      resetTranscript,
      updateRangeHistory,
    ],
  );

  // An open panel follows the video. A running lookup still shows the video before it.
  useEffect(() => {
    if (showTranscript && source && !probingId && transcript.state.status === 'idle') {
      void loadTranscriptForSource(source);
    }
  }, [loadTranscriptForSource, probingId, showTranscript, source, transcript.state.status]);

  const restoreQuickJobs = useCallback(async () => {
    try {
      const list = await invoke<JobSummary[]>('job_list');
      setJobs(list.filter((job) => job.kind === 'quick_export'));
    } catch {
      // Non-fatal on startup.
    }
  }, []);

  const sendToWorkbench = useCallback(
    (advance = false) => {
      if (!source || !rangeValid || inMs === null || outMs === null) return;
      setErrorCode(null);
      const key = `${source.source_key} ${inMs} ${outMs}`;
      const add = async () => {
        const board = await invoke<{ rev: number; edl: ClipEdl }>('edl_get_board');
        // The same range again is a slip, unless it has left the board in the meantime.
        const isRepeat =
          lastAddedRef.current === key &&
          boardRangesOfSource(board.edl, source).some(
            (range) => range.in_ms === inMs && range.out_ms === outMs,
          );
        if (!isRepeat) {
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
          lastAddedRef.current = key;
        }
        const count = board.edl.clips.length + (isRepeat ? 0 : 1);
        setNotice({ text: `${t.boardAdded} ${count}`, opensBoard: true });
        if (!advance) return;
        // Another video, or a range that was changed meanwhile, stays.
        const shown = shownRangeRef.current;
        if (shown.sourceKey !== source.source_key || shown.inMs !== inMs || shown.outMs !== outMs) {
          return;
        }
        const next = nextRangeAfterSend(inMs, outMs, source.duration_ms);
        if (!next) return;
        commitRange(next.inMs, next.outMs);
        seekToRef.current(next.inMs);
      };
      addQueueRef.current = addQueueRef.current
        .then(add)
        .catch((err: unknown) => setErrorCode(parseAppError(err)));
    },
    [commitRange, inMs, outMs, rangeValid, source, t.boardAdded],
  );

  const boardAdd: BoardAddHandlers = {
    onAdded: (message) => setNotice({ text: message, opensBoard: true }),
    onError: (err) => setErrorCode(parseAppError(err)),
    enqueue: (add) => {
      addQueueRef.current = addQueueRef.current.then(add);
    },
  };

  const chapterBoardClips = useMemo(
    () => (source ? chapterClips(source.chapters, source.duration_ms) : []),
    [source],
  );
  const sourcePins = useMemo(
    () => (source ? (pinsBySource[source.source_key] ?? []) : []),
    [pinsBySource, source],
  );
  const pinBoardClips = useMemo(
    () => (source ? pinsToBoardClips(sourcePins, source.duration_ms) : []),
    [source, sourcePins],
  );

  const speechPlan =
    source && waveform && rangeValid && inMs !== null && outMs !== null
      ? speechPartsWithoutSilences(inMs, outMs, waveform.silences, source.duration_ms)
      : null;
  const outsideParts =
    source && rangeValid && inMs !== null && outMs !== null
      ? outsideRangeClips(inMs, outMs, source.duration_ms)
      : [];
  const quickChunkStepMs =
    rangeValid && inMs !== null && outMs !== null && outMs - inMs > 60_000 ? 60_000 : 30_000;
  const quickChunkClips =
    source && rangeValid && inMs !== null && outMs !== null && outMs - inMs > 30_000
      ? splitRangeIntoChunks(inMs, outMs, { kind: 'duration', chunkMs: quickChunkStepMs })
      : [];
  const asBoardClips = (parts: readonly { inMs: number; outMs: number }[]) =>
    parts.map((part) => ({ in_ms: part.inMs, out_ms: part.outMs, label: '' }));

  const savePicture = useCallback(async () => {
    if (!source) return;
    // Rounded down, apart from the error of the player's seconds.
    const atMs = Math.max(0, Math.min(source.duration_ms, Math.floor(shownMs() + 0.01)));
    setErrorCode(null);
    setNotice(null);
    try {
      const jobId = await invoke<string>('quick_export', {
        idempotencyKey: `qe_${source.source_key}_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`,
        sourceKey: source.source_key,
        range: null,
        quality,
        cut,
        normalizeLoudness: false,
        targetSize: null,
        crop: activeCrop,
        format: 'png' satisfies ExportFormat,
        atMs,
      });
      setJobLabels((prev) => ({ ...prev, [jobId]: `${source.title} · ${formatTime(atMs)}` }));
      setLastExport({ jobId, sourceKey: source.source_key });
    } catch (err: unknown) {
      setErrorCode(parseAppError(err));
    }
  }, [activeCrop, cut, quality, shownMs, source]);

  const startExport = useCallback(
    async (fullVideo: boolean) => {
      if (!source) return;
      if (!fullVideo && (!rangeValid || inMs === null || outMs === null)) return;
      setErrorCode(null);
      setNotice(null);
      const idempotencyKey = `qe_${source.source_key}_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
      try {
        const jobId = await invoke<string>('quick_export', {
          idempotencyKey,
          sourceKey: source.source_key,
          range: fullVideo ? null : { in_ms: inMs, out_ms: outMs },
          quality,
          cut,
          normalizeLoudness: !fullVideo && canNormalize && normalizeLoudness,
          targetSize: fullVideo ? null : activeTargetSize,
          crop: fullVideo ? null : activeCrop,
          format: fullVideo ? 'video' : format,
          speedPct: fullVideo || activeSpeed === 100 ? null : activeSpeed,
          fadeMs: fullVideo || activeFade === 0 ? null : activeFade,
        });
        if (!fullVideo && inMs !== null && outMs !== null) {
          const sent: SentRange = {
            sourceKey: source.source_key,
            url: source.url,
            inMs,
            outMs,
            cut,
            quality,
            format,
            targetSize: activeTargetSize,
            crop: activeCrop,
            normalizeLoudness: canNormalize && normalizeLoudness,
            speedPct: activeSpeed,
            fadeMs: activeFade,
          };
          setSentRanges((prev) => keepNewest(prev, jobId, sent, MAX_SENT_RANGES));
        }
        const speedPart = activeSpeed === 100 ? '' : ` · ${speedLabel(activeSpeed)}`;
        const range = fullVideo
          ? t.exportFull
          : `${formatTime(inMs ?? 0)}–${formatTime(outMs ?? 0)}${speedPart}`;
        setJobLabels((prev) => ({ ...prev, [jobId]: `${source.title} · ${range}` }));
        setLastExport({ jobId, sourceKey: source.source_key });
      } catch (err: unknown) {
        setErrorCode(parseAppError(err));
      }
    },
    [
      activeCrop,
      activeFade,
      activeSpeed,
      activeTargetSize,
      canNormalize,
      cut,
      format,
      inMs,
      normalizeLoudness,
      outMs,
      quality,
      rangeValid,
      source,
      t.exportFull,
    ],
  );

  const openDoctor = () => void invoke('window_open_workbench', { route: 'doctor' });

  const runDetect = useCallback(
    async (preserveActiveWork: boolean) => {
      setErrorCode(null);
      try {
        const result = await invoke<DetectResult>('detect_source_url');
        setDetectVia(result.via);
        if (result.url) {
          const current = sourceRef.current;
          const cleanDetected = result.url.replace(/[?&]t=\d+$/i, '');
          if (preserveActiveWork && current && current.url !== cleanDetected) {
            setPendingSwitchUrl(result.url);
            return;
          }
          if (preserveActiveWork && current && current.url === cleanDetected) {
            return;
          }
          setUrlInput(result.url);
          void loadSource(result.url);
        } else if (!preserveActiveWork) {
          setErrorCode('URL_NOT_DETECTED');
          urlInputRef.current?.focus();
        }
      } catch (err: unknown) {
        setErrorCode(parseAppError(err));
      }
    },
    [loadSource],
  );

  const saveDraft = useCallback(() => {
    if (source && inMs !== null && outMs !== null) {
      void invoke('quick_draft_save', {
        sourceKey: source.source_key,
        draft: { in_ms: inMs, out_ms: outMs },
      });
    }
  }, [source, inMs, outMs]);

  const hideQuick = useCallback(() => {
    saveDraft();
    playWhenLoadedRef.current = false;
    selectionPlayback.cancel();
    videoRef.current?.pause();
    void invoke('window_hide_quick');
  }, [saveDraft, selectionPlayback]);

  const adjustRange = (jobId: string) => {
    const sent = sentRanges[jobId];
    if (!sent) return;
    saveDraft();
    setUrlInput(sent.url);
    setPendingSwitchUrl(null);
    // A running lookup has already cleared the preview and would replace the range.
    if (!probingId && source?.source_key === sent.sourceKey) {
      applySentOptions(sent);
      updateRangeHistory(initRangeHistory({ inMs: sent.inMs, outMs: sent.outMs }));
      seekTo(sent.inMs);
    } else {
      void loadSource(sent.url, sent);
    }
  };

  useEffect(() => {
    if (!source || !rangeValid || inMs === null || outMs === null) return;
    setRecent((prev) => rememberRange(prev, source.source_key, inMs, outMs));
  }, [source, rangeValid, inMs, outMs]);

  const openRecent = (video: RecentVideo) => {
    saveDraft();
    setShowRecent(false);
    setUrlInput(video.url);
    setPendingSwitchUrl(null);
    void loadSource(video.url, video);
  };

  const clearRecent = () => {
    setRecent([]);
    setShowRecent(false);
  };

  // The video that is open is not offered, unless another one is being looked up.
  const offeredRecent = recent.filter(
    (video) => probingId !== null || video.sourceKey !== source?.source_key,
  );

  const retryJob = async (jobId: string) => {
    // Before the call, so that an error of the new job is not cleared.
    setErrorCode(null);
    try {
      const retried = await invoke<{ job_id: string }>('job_retry_failed', {
        idempotencyKey: `retry_${jobId}_${Date.now()}`,
        jobId,
      });
      setJobLabels((prev) => {
        const label = prev[jobId];
        return label ? { ...prev, [retried.job_id]: label } : prev;
      });
      setSentRanges((prev) => {
        const sent = prev[jobId];
        return sent ? keepNewest(prev, retried.job_id, sent, MAX_SENT_RANGES) : prev;
      });
      const sourceKey = sentRanges[jobId]?.sourceKey ?? source?.source_key;
      if (sourceKey) setLastExport({ jobId: retried.job_id, sourceKey });
    } catch (err: unknown) {
      setErrorCode(parseAppError(err));
    }
  };

  const requestQuickAiPreview = useCallback(
    async (excludeInspected: boolean) => {
      if (!source || !aiIntent.trim()) return;
      setErrorCode(null);
      try {
        const prev = await invoke<AiPreview>('ai_preview_request', {
          kind: 'segment_proposal',
          intent: aiIntent.trim(),
          scope: { source_keys: [source.source_key] },
          excludeInspected,
        });
        setAiPreview(prev);
      } catch (err: unknown) {
        const code = parseAppError(err);
        if (code === 'TRANSCRIPT_UNAVAILABLE' && source.subtitles.length > 0) {
          void loadTranscriptForSource(source);
        }
        setErrorCode(code);
      }
    },
    [aiIntent, loadTranscriptForSource, source],
  );

  useEffect(() => {
    void restoreQuickJobs();
    const unlistenShown = listen<{ show_id: string }>('window://shown', () => {
      void restoreQuickJobs();
      void runDetect(sourceRef.current !== null);
    });
    const unlistenPreview = listen<PreviewReadyEvent>('preview://ready', (event) => {
      const current = sourceRef.current;
      if (current && event.payload.source_key !== current.source_key) return;
      if (!previewPendingRef.current) return;
      const expectedJobId = activePreviewJobIdRef.current;
      if (expectedJobId && event.payload.job_id !== expectedJobId) return;
      const pending = pendingSeekMsRef.current;
      if (
        current?.preview_tier === 'L' &&
        pending !== null &&
        event.payload.window &&
        !isTargetInPreviewWindow(pending, event.payload.window, current.duration_ms)
      ) {
        return;
      }
      showPreview(event.payload, null);
    });
    const unlistenWaveform = listen<PreviewWaveformEvent>('preview://waveform', (event) => {
      const current = sourceRef.current;
      if (!current || event.payload.source_key !== current.source_key) return;
      if (event.payload.job_id && event.payload.job_id !== activeWaveformJobIdRef.current) {
        return;
      }
      setWaveform({
        start_ms: event.payload.start_ms,
        end_ms: event.payload.end_ms,
        peaks: event.payload.peaks,
        silences: event.payload.silences,
      });
    });
    const unlistenJob = listen<JobSummary>('job://state', (event) => {
      if (event.payload.kind === 'quick_export') {
        setJobs((prev) => upsertJob(prev, event.payload));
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
        selectionPlayback.cancel();
        setPreviewLoading(false);
        if (event.payload.state !== 'CANCELLED' && event.payload.error) {
          setErrorCode(event.payload.error.code);
        }
      }
    });
    const unlistenCopied = listen<{ job_id: string }>('job://copied', (event) => {
      setAutoCopiedJobId(event.payload.job_id);
    });
    const unlistenProg = listen<JobProgressEvent>('job://progress', (event) => {
      setJobProgressById((prev) => ({
        ...prev,
        [event.payload.job_id]: {
          stage: event.payload.stage,
          pct: event.payload.pct ?? null,
          bytes: event.payload.bytes ?? null,
          eta_s: event.payload.eta_s ?? null,
        },
      }));
    });
    const unlistenDoctor = listen<ToolReport[]>('doctor://changed', (event) => {
      const ytDlp = event.payload.find((report) => report.tool === 'yt_dlp');
      setIsYtDlpOld(isYtDlpOutdated(ytDlp?.version));
    });
    const unlistenAi = listen<{ request_id: string; state: string }>('ai://state', (event) => {
      if (event.payload.state === 'completed') {
        setAiRequestId(null);
        void invoke<AiResult>('ai_get_result', { requestId: event.payload.request_id })
          .then((res) => setAiResult(res))
          .catch(() => {});
      } else if (event.payload.state === 'failed' || event.payload.state === 'cancelled') {
        setAiRequestId(null);
      }
    });
    return () => {
      void unlistenShown.then((fn) => fn());
      void unlistenPreview.then((fn) => fn());
      void unlistenWaveform.then((fn) => fn());
      void unlistenJob.then((fn) => fn());
      void unlistenProg.then((fn) => fn());
      void unlistenCopied.then((fn) => fn());
      void unlistenDoctor.then((fn) => fn());
      void unlistenAi.then((fn) => fn());
    };
  }, [restoreQuickJobs, runDetect, selectionPlayback, showPreview]);

  useEffect(() => {
    if (videoRef.current) {
      videoRef.current.playbackRate = playbackRate;
    }
  }, [playbackRate]);

  const nudge = useCallback(
    (edge: 'in' | 'out', deltaMs: number) => {
      if (!source || inMs === null || outMs === null) return;
      const next = nudgeRangeEdge(inMs, outMs, edge, deltaMs, source.duration_ms);
      commitRange(next.inMs, next.outMs);
      seekTo(edge === 'in' ? next.inMs : next.outMs);
    },
    [commitRange, inMs, outMs, seekTo, source],
  );

  const slipRange = useCallback(
    (deltaMs: number) => {
      if (!source || inMs === null || outMs === null) return;
      const next = slipTimelineRange(inMs, outMs, deltaMs, source.duration_ms);
      if (next.inMs === inMs && next.outMs === outMs) return;
      commitRange(next.inMs, next.outMs);
      seekTo(deltaMs < 0 ? next.inMs : next.outMs);
    },
    [commitRange, inMs, outMs, seekTo, source],
  );

  const applyTimeEdit = (edge: 'in' | 'out', text: string) => {
    if (!source) return;
    const durationMs = source.duration_ms;
    const next = resolveTimeInput(text, { edge, inMs, outMs, durationMs });
    if (!next) return;
    commitRange(next.inMs, next.outMs);
    seekTo(edge === 'in' ? next.inMs : next.outMs);
  };

  const jumpPeak = useCallback(
    (direction: -1 | 1) => {
      if (!source?.heatmap) return;
      const peak =
        direction === 1
          ? nextHeatmapPeak(source.heatmap, currentMs, direction)
          : prevHeatmapPeak(source.heatmap, shownMs());
      if (!peak) return;
      seekTo(peak.start_ms);
    },
    [currentMs, seekTo, shownMs, source],
  );

  const toggleCurrentPin = useCallback(() => {
    if (!source) return;
    const result = togglePin(sourcePins, shownMs(), source.duration_ms);
    setPinsBySource((prev) => ({ ...prev, [source.source_key]: result.pins }));
    if (result.action === 'full') {
      setNotice({ text: t.pinLimitReached });
    } else {
      const msg = result.action === 'added' ? t.pinAdded : t.pinRemoved;
      setNotice({ text: msg.replace('{time}', formatClock(result.atMs)) });
    }
  }, [shownMs, source, sourcePins, t]);

  const jumpToPin = useCallback(
    (direction: -1 | 1) => {
      const target = adjacentPin(sourcePins, shownMs(), direction);
      if (target !== null) seekTo(target);
    },
    [seekTo, shownMs, sourcePins],
  );

  const copyTimeLink = useCallback(async () => {
    if (!source) return;
    const at = Math.round(shownMs());
    const link = sourceLink(source, at);
    if (!link) return;
    await navigator.clipboard.writeText(link);
    setNotice({ text: t.timeLinkCopied.replace('{time}', formatClock(at)) });
  }, [shownMs, source, t]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (showShortcuts) return;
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
      // Without chapters the page keys still scroll.
      if (action.kind === 'jump_chapter' && !source?.chapters.length) return;
      event.preventDefault();
      // A held key must not export, add or save over and over.
      if (
        event.repeat &&
        (action.kind === 'export_now' ||
          action.kind === 'send_to_workbench' ||
          action.kind === 'save_picture' ||
          action.kind === 'toggle_mute' ||
          action.kind === 'toggle_pin' ||
          action.kind === 'copy_time_link')
      ) {
        return;
      }
      switch (action.kind) {
        case 'close_quick':
          if (showShortcuts) {
            setShowShortcuts(false);
          } else {
            hideQuick();
          }
          break;
        case 'toggle_shortcuts_help':
          setShowShortcuts((prev) => !prev);
          break;
        case 'toggle_ab_loop':
          setAbLoop((prev) => !prev);
          break;
        case 'step_playback_rate':
          setPlaybackRate((prev) => stepPlaybackRate(prev, action.delta));
          break;
        case 'toggle_cut_mode':
          if (isVideo) chooseCut(cut === 'fast' ? 'precise' : 'fast');
          break;
        case 'set_in':
          setActiveHandle('in');
          commitRange(Math.round(currentMs), outMs);
          break;
        case 'set_out':
          setActiveHandle('out');
          commitRange(inMs, Math.round(currentMs));
          break;
        case 'nudge_handle':
          nudge(activeHandle, action.deltaMs);
          break;
        case 'slip_range':
          slipRange(action.deltaMs);
          break;
        case 'toggle_play': {
          const el = videoRef.current;
          if (!el) break;
          selectionPlayback.cancel();
          if (previewPendingRef.current && pendingSeekMsRef.current !== null) {
            playWhenLoadedRef.current = !playWhenLoadedRef.current;
          } else if (el.paused) startPlaying(el);
          else el.pause();
          break;
        }
        case 'play_selection':
          playSelection(action.edgeOnly ? activeHandle : null);
          break;
        case 'snap_to_pauses':
          snapToPauses?.();
          break;
        case 'jump_sentence':
          sentences.jump(shownMs(), action.direction);
          break;
        case 'seek':
          seekTo(currentMs + action.deltaMs);
          break;
        case 'step_frame':
          stepFrame(action.delta);
          break;
        case 'jump_to_edge':
          if (!source) break;
          setActiveHandle(action.edge);
          seekTo(action.edge === 'in' ? (inMs ?? 0) : (outMs ?? source.duration_ms));
          break;
        case 'seek_bound':
          if (source) seekTo(action.to === 'start' ? 0 : source.duration_ms);
          break;
        case 'toggle_mute':
          playerVolume.toggleMute();
          break;
        case 'zoom_timeline':
          timelineRef.current?.zoom(action.mode);
          break;
        case 'jump_heatmap_peak':
          jumpPeak(action.direction);
          break;
        case 'jump_chapter': {
          const target = adjacentChapterStart(source?.chapters ?? [], shownMs(), action.direction);
          if (target !== null) seekTo(target);
          break;
        }
        case 'toggle_pin':
          toggleCurrentPin();
          break;
        case 'jump_pin':
          jumpToPin(action.direction);
          break;
        case 'copy_time_link':
          void copyTimeLink();
          break;
        case 'export_now':
          if (canExportClip) void startExport(false);
          break;
        case 'send_to_workbench':
          if (canSendToWorkbench) sendToWorkbench(action.advance);
          break;
        case 'undo':
          stepRangeHistory(undoRangeHistory);
          break;
        case 'redo':
          stepRangeHistory(redoRangeHistory);
          break;
        case 'save_picture':
          void savePicture();
          break;
        default:
          break;
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    activeHandle,
    bootstrap.os,
    canExportClip,
    canSendToWorkbench,
    commitRange,
    copyTimeLink,
    currentMs,
    cut,
    hideQuick,
    inMs,
    isVideo,
    jumpPeak,
    jumpToPin,
    nudge,
    outMs,
    playerVolume.toggleMute,
    source,
    chooseCut,
    playSelection,
    seekTo,
    selectionPlayback,
    sendToWorkbench,
    sentences.jump,
    shownMs,
    savePicture,
    slipRange,
    snapToPauses,
    showShortcuts,
    startExport,
    stepFrame,
    stepRangeHistory,
    toggleCurrentPin,
  ]);

  const copyCitation = async () => {
    if (!source) return;
    const text = formatCitation(source, inMs ?? currentMs);
    if (!text) return;
    await navigator.clipboard.writeText(text);
    setNotice({ text: t.citationCopied });
  };

  const timelineMarkers: TimelineProposalMarker[] = useMemo(
    () =>
      (aiResult?.proposals ?? [])
        .filter((p) => !source || p.source_key === source.source_key)
        .map((p) => ({
          id: p.proposal_id,
          in_ms: p.in_ms,
          out_ms: p.out_ms,
          label: p.label,
        })),
    [aiResult, source],
  );

  const sourceKey = source?.source_key;
  useEffect(() => {
    if (!sourceKey) return;
    const loadBoard = () =>
      void invoke<{ edl: ClipEdl }>('edl_get_board')
        .then((view) => setBoardEdl(view.edl))
        // Without the board, there are just no marks.
        .catch(() => setBoardEdl(null));
    loadBoard();
    const unlistenBoard = listen('edl://changed', loadBoard);
    return () => {
      void unlistenBoard.then((fn) => fn());
    };
  }, [sourceKey]);

  const boardMarks = useMemo(
    () => (source && boardEdl ? boardRangesOfSource(boardEdl, source) : []),
    [boardEdl, source],
  );

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), notice.opensBoard ? 6000 : 3500);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const isMkv = source !== null && savesAsMkv(source.original_container, cut, quality);
  const showMkvWarning = isVideo && isMkv;
  const qualityValue = quality === 'original' ? 'original' : String(quality.max_short_edge);
  const quickCoverage = aiResult?.coverage?.[0];
  const hasAdvancedActive =
    activeTargetSize !== null ||
    activeSpeed !== 100 ||
    activeFade !== 0 ||
    (canNormalize && normalizeLoudness);
  const sizeEstimate =
    source && rangeValid
      ? estimateExportBytes({
          durationMs: source.duration_ms,
          rangeMs: outMs - inMs,
          estSourceBytes: source.est_bytes,
          format,
          targetSize: activeTargetSize,
          speedPct: activeSpeed,
        })
      : null;
  const activePresetId = isVideo ? matchQuickExportPreset(cut, quality, targetSize) : null;
  const presetLabel = (id: QuickExportPresetId): string => {
    switch (id) {
      case 'fast_original':
        return t.presetFastOriginal;
      case 'precise_1080':
        return t.presetPrecise1080;
      case 'share_10mb':
        return t.presetShare10Mb;
      case 'share_25mb':
        return t.presetShare25Mb;
    }
  };
  const applyPreset = (preset: QuickExportPreset) => {
    persistPrefs(preset.cut, preset.quality);
    if (preset.cut === 'fast') {
      resetSpeed();
      setFade(0);
    }
    setTargetSize(preset.targetSize);
    setFormat('video');
  };
  const detectLabel =
    detectVia === 'clipboard'
      ? t.detectViaClipboard
      : detectVia === 'accessibility'
        ? t.detectViaAddressBar
        : detectVia === 'none'
          ? t.detectViaManual
          : null;

  const pasteTimes = (event: React.ClipboardEvent) =>
    pasteIntoTimeField(
      event,
      (nextIn, nextOut) => {
        if (!source) return;
        commitRange(nextIn, Math.min(nextOut, source.duration_ms));
      },
      pastedRanges.offer,
    );

  const handleDropUrl = (event: React.DragEvent<HTMLElement>) => {
    event.preventDefault();
    setIsDragOver(false);
    const raw =
      event.dataTransfer.getData('text/uri-list') || event.dataTransfer.getData('text/plain');
    const found = supportedLinks(raw);
    // Without a supported link the first one is opened, which then says why it cannot be.
    const dropped = found[0] ?? extractDroppedUrls(raw, 1)[0];
    if (!dropped) return;
    setLinks(found);
    if (sourceRef.current && sourceRef.current.url !== dropped.replace(/[?&]t=\d+$/i, '')) {
      setPendingSwitchUrl(dropped);
      return;
    }
    setUrlInput(dropped);
    void loadSource(dropped);
  };

  /** Keeps the shown time, the loop and the parts of a long video in step with the player. */
  const followPlayback = (video: HTMLVideoElement, hasEnded = false) => {
    if (!source || pendingSeekMsRef.current !== null || isScrubbingRef.current) return;
    if (selectionPlayback.stopIfReached(video)) return;
    const ms = mediaOriginMs + Math.round(video.currentTime * 1000);
    setCurrentMs(ms);
    const loop =
      abLoop && !selectionPlayback.isActive() && inMs !== null && outMs !== null
        ? { in_ms: inMs, out_ms: outMs }
        : null;
    // `onEnded` follows and knows whether the video was playing.
    if (video.ended && !hasEnded) return;
    if (!hasEnded && loop) {
      const target = loopPositionMs(ms, loop.in_ms, loop.out_ms);
      if (target !== null) {
        seekTo(target);
        return;
      }
    }
    const jump = nextPlaybackJump(ms, previewWindow, source.duration_ms, loop);
    if (!jump) return;
    if (hasEnded || (ms >= jump.atMs && !video.paused)) {
      seekTo(jump.targetMs, true, true);
    } else if (
      !video.paused &&
      jump.window &&
      jump.atMs - ms <= NEXT_PREVIEW_LEAD_MS * playbackRate
    ) {
      nextPreview.prepare(source.source_key, jump.window, previewPath === 'proxy');
    }
  };

  const cancelJob = (jobId: string) => void invoke('job_cancel', { jobId });
  const revealJob = (jobId: string) => void invoke('job_reveal_output', { jobId });
  const copyJob = (jobId: string) =>
    invoke('job_copy_output', { jobId }).then(
      () => true,
      (err: unknown) => {
        setErrorCode(parseAppError(err));
        return false;
      },
    );
  const bar =
    source &&
    exportBarState({
      rangeValid,
      isTooLongForTarget,
      isTooLongForGif,
      jobs,
      last: lastExport,
      sourceKey: source.source_key,
    });
  const blockReasons: Record<ExportBlock, string> = {
    invalid_range: t.barInvalidRange,
    too_long_for_size: activeTargetSize
      ? `${t.barTooLongForSize} ${formatTime(targetSizeMaxMs(activeTargetSize))}`
      : '',
    too_long_for_gif: t.barTooLongForGif,
  };
  const toast = notice && (
    <div className="toast-bar" role="status">
      <span>{notice.text}</span>
      <div className="row row-tight">
        {notice.opensBoard && (
          <button
            type="button"
            className="btn-sm"
            onClick={() => void invoke('window_open_workbench', { route: 'board' })}
          >
            {t.quickOpenWorkbench}
          </button>
        )}
        <button
          type="button"
          className="btn-ghost btn-sm"
          aria-label={t.dismissNotice}
          onClick={() => setNotice(null)}
        >
          ×
        </button>
      </div>
    </div>
  );

  return (
    <main
      className="shell drop-shell"
      data-window="quick"
      onDragOver={(event) => {
        if (
          event.dataTransfer.types.includes('text/uri-list') ||
          event.dataTransfer.types.includes('text/plain')
        ) {
          event.preventDefault();
          if (!isDragOver) setIsDragOver(true);
        }
      }}
      onDragLeave={(event) => {
        if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
        setIsDragOver(false);
      }}
      onDrop={handleDropUrl}
    >
      {isDragOver && <div className="drop-overlay">{t.dropUrlOverlay}</div>}
      <header className="header-row">
        <div className="row">
          <h1>{t.quickTitle}</h1>
          {detectLabel && <span className="badge">{detectLabel}</span>}
        </div>
        <div className="row row-tight">
          {isYtDlpOld && (
            <button
              type="button"
              className="badge badge-btn badge-warn"
              title={t.ytDlpOutdated}
              onClick={openDoctor}
            >
              {t.ytDlpOutdatedBadge}
            </button>
          )}
          <button
            type="button"
            className={`badge badge-btn ${bootstrap.ai_destination ? 'badge-accent' : ''}`}
            onClick={() => void invoke('window_open_workbench', { route: 'settings' })}
            title={t.aiOpenSettings}
          >
            {bootstrap.ai_destination ?? t.aiOff}
          </button>
          <button
            type="button"
            className="btn-ghost btn-sm"
            title={`${t.shortcutsTitle} (?)`}
            aria-label={t.shortcutsTitle}
            onClick={() => setShowShortcuts(true)}
          >
            ?
          </button>
          <button
            type="button"
            className="btn-ghost btn-sm"
            onClick={() => void invoke('window_open_workbench', { route: 'settings' })}
          >
            {t.openSettings}
          </button>
          <button
            type="button"
            className="btn-ghost btn-sm"
            title={`${t.close} (Esc)`}
            onClick={hideQuick}
          >
            {t.close}
          </button>
        </div>
      </header>

      {pendingSwitchUrl && (
        <div className="banner">
          <span className="ellipsis">
            {t.replaceSourcePrompt} {pendingSwitchUrl}
          </span>
          <div className="row">
            <button
              type="button"
              className="btn-primary btn-sm"
              onClick={() => {
                const nextUrl = pendingSwitchUrl;
                setPendingSwitchUrl(null);
                setUrlInput(nextUrl);
                void loadSource(nextUrl);
              }}
            >
              {t.replaceSourceAction}
            </button>
            <button type="button" className="btn-sm" onClick={() => setPendingSwitchUrl(null)}>
              {t.dismissBanner}
            </button>
          </div>
        </div>
      )}

      {links.length > 1 && (
        <div className="banner">
          <span role="status">{t.severalLinks.replace('{n}', String(links.length))}</span>
          <div className="row">
            <button
              type="button"
              className="btn-primary btn-sm"
              onClick={() => {
                setLinks([]);
                void invoke('window_open_workbench', { route: 'board', urls: links }).catch(
                  (err: unknown) => setErrorCode(parseAppError(err)),
                );
              }}
            >
              {t.openAllInWorkbench}
            </button>
            <button type="button" className="btn-sm" onClick={() => setLinks([])}>
              {t.close}
            </button>
          </div>
        </div>
      )}

      {pastedRanges.pasted && (
        <PastedRangesBar
          key={pastedRanges.pasted.id}
          pasted={pastedRanges.pasted}
          t={t}
          onDismiss={pastedRanges.dismiss}
          {...boardAdd}
        />
      )}

      <form
        className="row"
        onSubmit={(event) => {
          event.preventDefault();
          void loadSource(urlInput);
        }}
      >
        <input
          ref={urlInputRef}
          className="grow"
          type="url"
          value={urlInput}
          onChange={(event) => setUrlInput(event.target.value)}
          onPaste={(event) => {
            const input = event.currentTarget;
            const replacesAll =
              input.value.trim() === '' ||
              (input.selectionStart === 0 && input.selectionEnd === input.value.length);
            if (!replacesAll) return;
            const pasted = event.clipboardData.getData('text/plain');
            const found = supportedLinks(pasted);
            const single = found[0] ?? extractDroppedUrls(pasted, 1)[0];
            if (!single) return;
            event.preventDefault();
            setLinks(found);
            setUrlInput(single);
            if (probingId) return;
            const cleanSingle = single.replace(/[?&]t=\d+$/i, '');
            if (sourceRef.current) {
              if (sourceRef.current.url !== cleanSingle) setPendingSwitchUrl(single);
            } else {
              void loadSource(single);
            }
          }}
          placeholder={t.urlPlaceholder}
          aria-label={t.urlPlaceholder}
        />
        {source && offeredRecent.length > 0 && (
          <button
            type="button"
            className={`pill-btn ${showRecent ? 'pill-active' : ''}`}
            tabIndex={0}
            aria-expanded={showRecent}
            aria-label={t.recentVideos}
            title={t.recentVideos}
            onClick={() => setShowRecent((prev) => !prev)}
          >
            &#9662;
          </button>
        )}
        <button type="button" onClick={() => void runDetect(false)}>
          {t.detectUrl}
        </button>
        {probingId ? (
          <button
            type="button"
            className="btn-danger"
            onClick={() => void invoke('request_cancel', { requestId: probingId })}
          >
            {t.cancel}
          </button>
        ) : (
          <button type="submit" className="btn-primary" disabled={!urlInput.trim()}>
            {t.probeSource}
          </button>
        )}
      </form>

      {source && showRecent && offeredRecent.length > 0 && (
        <section className="card">
          <RecentVideoList
            os={bootstrap.os}
            videos={offeredRecent}
            t={t}
            onOpen={openRecent}
            onClear={clearRecent}
          />
        </section>
      )}

      {errorCode && (
        <ErrorAlert
          code={errorCode}
          locale={bootstrap.locale}
          isYtDlpOld={isYtDlpOld}
          t={t}
          onOpenDoctor={openDoctor}
          onOpenGetStarted={() => void invoke('window_open_workbench', { route: 'onboarding' })}
        />
      )}
      {!source && toast}

      {probingId && (
        <section className="loading-card" aria-busy="true">
          <div className="header-row">
            <div className="row">
              <span className="muted">{t.probingSource}</span>
              {/* Keeps its size without a picture, so that nothing moves when one arrives. */}
              <div className="loading-picture">
                {lookupPicture?.id === probingId && (
                  <img
                    src={lookupPicture.src}
                    alt=""
                    hidden
                    // An unknown id has a grey placeholder that is 120 pixels wide.
                    onLoad={(event) => {
                      event.currentTarget.hidden = event.currentTarget.naturalWidth <= 120;
                    }}
                  />
                )}
              </div>
            </div>
            <button
              type="button"
              className="btn-sm btn-danger"
              onClick={() => void invoke('request_cancel', { requestId: probingId })}
            >
              {t.cancel}
            </button>
          </div>
          <div className="progress-bar-track">
            <div className="progress-bar-fill progress-indeterminate" />
          </div>
        </section>
      )}

      {!source && !probingId && (
        <section className="empty-state">
          <h2>{t.quickEmptyTitle}</h2>
          <p className="muted">{t.quickEmptyHint}</p>
          <div className="row wrap">
            <kbd>{bootstrap.shortcut_global}</kbd>
            <button
              type="button"
              className="btn-sm"
              onClick={() => void invoke('window_open_workbench', { route: 'board' })}
            >
              {t.quickOpenWorkbench}
            </button>
          </div>
          {recent.length > 0 && (
            <RecentVideoList
              os={bootstrap.os}
              videos={recent}
              t={t}
              onOpen={openRecent}
              onClear={clearRecent}
            />
          )}
        </section>
      )}

      {source && (
        <section className="card">
          <div className="header-row">
            <div className="grow" style={{ minWidth: 0 }}>
              <div className="ellipsis" style={{ fontWeight: 600 }} title={source.title}>
                {source.title}
              </div>
              {source.channel && <p className="muted ellipsis">{source.channel}</p>}
            </div>
            <div className="row row-tight">
              {previewPath === 'proxy' && <span className="badge">{t.previewProxyActive}</span>}
              <span className="badge mono">{formatTime(source.duration_ms)}</span>
            </div>
          </div>

          {previewLoading && <p className="muted">{t.previewLoading}</p>}

          <div className="crop-stage">
            <video
              ref={playerVolume.playerRef}
              onVolumeChange={playerVolume.onVolumeChange}
              className="player"
              controls
              src={previewToken ? mediaUrlForToken(bootstrap.os, previewToken) : undefined}
              poster={
                source.thumb_token ? mediaUrlForToken(bootstrap.os, source.thumb_token) : undefined
              }
              onPlay={() => {
                wasPlayingRef.current = true;
                setPlaying(true);
              }}
              onSeeking={(event) => selectionPlayback.handleSeeking(event.currentTarget)}
              onPause={(event) => {
                selectionPlayback.handlePause(event.currentTarget);
                if (!event.currentTarget.ended) wasPlayingRef.current = false;
                setPlaying(false);
              }}
              onEnded={(event) => {
                if (!wasPlayingRef.current) return;
                wasPlayingRef.current = false;
                followPlayback(event.currentTarget, true);
              }}
              onLoadedMetadata={(event) => {
                // A new file starts at normal speed.
                event.currentTarget.playbackRate = playbackRate;
                const target = pendingSeekMsRef.current;
                if (target === null) return;
                if (
                  source.preview_tier !== 'L' ||
                  isTargetInPreviewWindow(target, previewWindow, source.duration_ms)
                ) {
                  selectionPlayback.expectSeek(target);
                  event.currentTarget.currentTime = Math.max(0, (target - mediaOriginMs) / 1000);
                  pendingSeekMsRef.current = null;
                  if (playWhenLoadedRef.current) {
                    playWhenLoadedRef.current = false;
                    startPlaying(event.currentTarget);
                  }
                }
              }}
              onError={() => {
                if (source && previewPath === 'stream') {
                  notStreamableRef.current = source.source_key;
                  pendingSeekMsRef.current ??= currentMs;
                  playWhenLoadedRef.current ||= wasPlayingRef.current;
                  const target = pendingSeekMsRef.current;
                  void requestPreview(
                    source,
                    previewWindowForTarget(target, source.duration_ms),
                    false,
                  );
                  return;
                }
                if (source && previewToken && previewPath !== 'proxy') {
                  pendingSeekMsRef.current ??= currentMs;
                  void requestPreview(
                    source,
                    source.preview_tier === 'L'
                      ? (previewWindow ?? previewWindowForTarget(mediaOriginMs, source.duration_ms))
                      : null,
                    true,
                  );
                }
              }}
              onTimeUpdate={(event) => followPlayback(event.currentTarget)}
            >
              <track kind="captions" />
            </video>
            <ScenePicture
              os={bootstrap.os}
              t={t}
              videoRef={videoRef}
              pendingSeekMsRef={pendingSeekMsRef}
              sourceKey={source.source_key}
              mediaToken={previewToken}
              sprites={storyboards}
              atMs={currentMs}
              isPreparing={previewLoading}
              isScrubbingOutside={isScrubbingRef.current}
              isPlaying={playing}
            />
            {activeCrop && (
              <CropFrame
                videoRef={videoRef}
                crop={activeCrop}
                t={t}
                showSafeZone={showSafeZone}
                onMove={(position) => setCrop({ ...activeCrop, position })}
              />
            )}
          </div>

          <TrimTimeline
            ref={timelineRef}
            key={source.source_key}
            os={bootstrap.os}
            durationMs={source.duration_ms}
            currentMs={currentMs}
            inMs={inMs ?? 0}
            outMs={outMs ?? source.duration_ms}
            activeHandle={activeHandle}
            locale={bootstrap.locale}
            onNudge={nudge}
            heatmap={source.heatmap}
            waveform={waveform}
            chapters={source.chapters}
            previewWindow={previewPath === 'stream' ? null : previewWindow}
            storyboards={storyboards}
            markers={timelineMarkers}
            boardMarks={boardMarks}
            pins={sourcePins}
            t={t}
            onActiveHandleChange={setActiveHandle}
            onSeek={seekTo}
            onScrub={scrubTo}
            onSkimEnd={endSkim}
            onRangeChange={(nextIn, nextOut) => {
              rangeDraggedRef.current = true;
              setStartText(formatTime(nextIn));
              setEndText(formatTime(nextOut));
            }}
            onRangeCommit={(nextIn, nextOut) => {
              // A click on a handle commits too, without having moved anything.
              if (rangeDraggedRef.current) recordRange({ inMs: nextIn, outMs: nextOut });
              rangeDraggedRef.current = false;
            }}
            onSetIn={() => {
              setActiveHandle('in');
              commitRange(Math.round(currentMs), outMs);
            }}
            onSetOut={() => {
              setActiveHandle('out');
              commitRange(inMs, Math.round(currentMs));
            }}
            onStepFrame={stepFrame}
            onPlaySelection={() => playSelection(null)}
            onSnapToPauses={snapToPauses}
            keyNotice={sentences.isMissed ? t.sentenceNone : null}
            onMarkerClick={(marker) => {
              commitRange(marker.in_ms, marker.out_ms);
              seekTo(marker.in_ms);
            }}
          />

          <div className="row wrap">
            <label className="row row-tight">
              <span className="field-label">{t.playbackRate}</span>
              <select
                className="select-sm"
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
            <button
              type="button"
              className="pill-btn"
              title={`${t.savePicture} (F)`}
              onClick={() => void savePicture()}
            >
              {t.savePicture}
            </button>
            <button
              type="button"
              className={`pill-btn ${abLoop ? 'pill-active' : ''}`}
              title={`${t.abLoop} (L)`}
              onClick={() => setAbLoop((prev) => !prev)}
            >
              {abLoop ? t.abLoopOn : t.abLoopOff}
            </button>
            {source.heatmap && source.heatmap.length > 0 && (
              <>
                <button type="button" className="pill-btn" onClick={() => jumpPeak(-1)}>
                  {t.prevPeak}
                </button>
                <button
                  type="button"
                  className="pill-btn"
                  title={`${t.nextPeak} (H)`}
                  onClick={() => jumpPeak(1)}
                >
                  {t.nextPeak}
                </button>
              </>
            )}
            {source.chapters.length > 0 && (
              <button
                type="button"
                className={`pill-btn ${showChapters ? 'pill-active' : ''}`}
                onClick={() => setShowChapters((prev) => !prev)}
              >
                {t.chapters} ({source.chapters.length})
              </button>
            )}
            {source.subtitles.length > 0 && (
              <button
                type="button"
                className={`pill-btn ${showTranscript ? 'pill-active' : ''}`}
                onClick={() => setShowTranscript((prev) => !prev)}
              >
                {t.transcriptSection}
              </button>
            )}
            <button type="button" className="pill-btn" onClick={() => void copyCitation()}>
              {t.copyCitation}
            </button>
            <button
              type="button"
              className="pill-btn"
              title={`${t.shortcutTogglePin} (K)`}
              onClick={toggleCurrentPin}
            >
              {t.pinAddBtn}
              {sourcePins.length > 0 ? ` (${sourcePins.length})` : ''}
            </button>
            {pinBoardClips.length > 0 && (
              <>
                <AddClipsButton
                  {...boardAdd}
                  source={source}
                  clips={pinBoardClips}
                  label={t.pinsAddToBoard.replace('{n}', String(pinBoardClips.length))}
                  t={t}
                />
                <button
                  type="button"
                  className="btn-ghost btn-sm"
                  onClick={() => setPinsBySource((prev) => ({ ...prev, [source.source_key]: [] }))}
                >
                  {t.pinsClear}
                </button>
              </>
            )}
            {speechPlan && speechPlan.parts.length >= 2 && speechPlan.savedMs > 0 && (
              <AddClipsButton
                {...boardAdd}
                source={source}
                clips={asBoardClips(speechPlan.parts)}
                label={t.addSpeakingParts
                  .replace('{n}', String(speechPlan.parts.length))
                  .replace('{s}', (speechPlan.savedMs / 1000).toFixed(1))}
                t={t}
              />
            )}
            {outsideParts.length > 0 && (
              <AddClipsButton
                {...boardAdd}
                source={source}
                clips={asBoardClips(outsideParts)}
                label={t.addOutsideToBoard.replace('{n}', String(outsideParts.length))}
                t={t}
              />
            )}
            {quickChunkClips.length >= 2 && (
              <AddClipsButton
                {...boardAdd}
                source={source}
                clips={quickChunkClips}
                label={t.addChunkedToBoard
                  .replace('{n}', String(quickChunkClips.length))
                  .replace('{len}', formatClock(quickChunkStepMs))}
                t={t}
              />
            )}
          </div>

          <div className="dock">
            <div className="row wrap row-tight">
              {QUICK_EXPORT_PRESETS.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  className={`pill-btn ${activePresetId === preset.id ? 'pill-active' : ''}`}
                  onClick={() => applyPreset(preset)}
                >
                  {presetLabel(preset.id)}
                </button>
              ))}
            </div>

            <div className="header-row wrap">
              <div className="row wrap">
                <label className="row row-tight">
                  <span className="field-label">{t.startTime}</span>
                  <TimeInput
                    {...timeFieldProps(
                      'in',
                      inMs,
                      source.duration_ms,
                      bootstrap.locale,
                      setActiveHandle,
                      nudge,
                    )}
                    title={t.timeInputHint}
                    value={startText}
                    onText={setStartText}
                    onEdit={(text) => applyTimeEdit('in', text)}
                    onBlur={recordShownRange}
                    onKeyUp={(event) => {
                      if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
                      if (event.keyCode !== 229) recordShownRange();
                    }}
                    onPaste={pasteTimes}
                  />
                </label>
                <span className="muted">–</span>
                <label className="row row-tight">
                  <span className="field-label">{t.endTime}</span>
                  <TimeInput
                    {...timeFieldProps(
                      'out',
                      outMs,
                      source.duration_ms,
                      bootstrap.locale,
                      setActiveHandle,
                      nudge,
                    )}
                    title={t.timeInputHint}
                    value={endText}
                    onText={setEndText}
                    onEdit={(text) => applyTimeEdit('out', text)}
                    onBlur={recordShownRange}
                    onKeyUp={(event) => {
                      if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
                      if (event.keyCode !== 229) recordShownRange();
                    }}
                    onPaste={pasteTimes}
                  />
                </label>
                <div className="row row-tight">
                  <button
                    type="button"
                    className="pill-btn"
                    aria-label={t.rangeUndo}
                    title={`${t.rangeUndo} (${bootstrap.os === 'macos' ? '⌘+Z' : 'Ctrl+Z'})`}
                    disabled={!canUndoRange(rangeHistory)}
                    onClick={() => stepRangeHistory(undoRangeHistory)}
                  >
                    ↶
                  </button>
                  <button
                    type="button"
                    className="pill-btn"
                    aria-label={t.rangeRedo}
                    title={`${t.rangeRedo} (${bootstrap.os === 'macos' ? '⌘+Shift+Z' : 'Ctrl+Y'})`}
                    disabled={!canRedoRange(rangeHistory)}
                    onClick={() => stepRangeHistory(redoRangeHistory)}
                  >
                    ↷
                  </button>
                </div>
              </div>
              <div className="row row-tight">
                <select
                  aria-label={t.exportFormat}
                  value={format}
                  onChange={(event) => setFormat(event.target.value as ExportFormat)}
                >
                  <option value="video">
                    {t.formatVideo} · {isMkv ? 'MKV' : 'MP4'}
                  </option>
                  <option value="m4a">{t.formatSound} · M4A</option>
                  <option value="mp3">{t.formatSound} · MP3</option>
                  <option value="gif">GIF</option>
                </select>
                <button
                  type="button"
                  className={`pill-btn ${showAdvanced ? 'pill-active' : ''}`}
                  onClick={() => setShowAdvanced((prev) => !prev)}
                >
                  {t.quickOptionsToggle}
                  {hasAdvancedActive && <span className="dot-indicator" />}
                </button>
              </div>
            </div>

            {!rangeValid && <p className="warn">{t.invalidRange}</p>}

            {isVideo ? (
              <div className="row wrap">
                <fieldset
                  className="segmented"
                  aria-label={t.cutMode}
                  title={`${t.shortcutToggleCut} (C)`}
                >
                  <button
                    type="button"
                    className={`segmented-btn ${cut === 'fast' ? 'segmented-active' : ''}`}
                    onClick={() => chooseCut('fast')}
                  >
                    {t.cutFast}
                  </button>
                  <button
                    type="button"
                    className={`segmented-btn ${cut === 'precise' ? 'segmented-active' : ''}`}
                    onClick={() => chooseCut('precise')}
                  >
                    {t.cutPrecise}
                  </button>
                </fieldset>
                <select
                  aria-label={t.quality}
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
                  {SHORT_EDGE_PRESETS.map((edge) => (
                    <option key={edge} value={String(edge)}>
                      {edge}p
                    </option>
                  ))}
                </select>
                <select
                  aria-label={t.crop}
                  title={cut === 'precise' ? t.crop : t.cropNeedsPrecise}
                  disabled={cut !== 'precise'}
                  value={activeCrop?.aspect ?? 'none'}
                  onChange={(event) => {
                    const aspect = CROP_ASPECTS.find((name) => name === event.target.value);
                    setCrop(aspect ? { aspect, position: crop?.position ?? 500 } : null);
                  }}
                >
                  <option value="none">{t.cropNone}</option>
                  {CROP_ASPECTS.map((aspect) => (
                    <option key={aspect} value={aspect}>
                      {aspect}
                    </option>
                  ))}
                </select>
                {activeCrop && (
                  <>
                    <input
                      type="range"
                      min={0}
                      max={1000}
                      step={10}
                      aria-label={t.cropPosition}
                      title={t.cropPosition}
                      value={activeCrop.position}
                      onChange={(event) =>
                        setCrop({ ...activeCrop, position: Number(event.target.value) })
                      }
                    />
                    <label className="row row-tight">
                      <input
                        type="checkbox"
                        checked={showSafeZone}
                        onChange={(event) => setShowSafeZone(event.target.checked)}
                      />
                      <span>{t.safeZoneToggle}</span>
                    </label>
                  </>
                )}
              </div>
            ) : (
              <p className="muted">{isSound ? t.formatSoundHint : t.formatGifHint}</p>
            )}

            {isTooLongForWorkbench && <p className="muted">{t.boardClipTooLong}</p>}

            {isTooLongForTarget && activeTargetSize && (
              <p className="warn">
                {t.targetSizeTooLong} {formatTime(targetSizeMaxMs(activeTargetSize))}
              </p>
            )}
            {isTooLongForGif && <p className="warn">{t.gifTooLong}</p>}
            {showMkvWarning && <p className="warn">{t.mkvWarning}</p>}

            {showAdvanced && (
              <div className="disclosure-body">
                <label className="row">
                  <input
                    type="checkbox"
                    checked={copyWhenDone}
                    onChange={(event) => {
                      copyWhenDoneRef.current = event.target.checked;
                      setCopyWhenDone(event.target.checked);
                      persistPrefs(cut, quality);
                    }}
                  />
                  <span>{t.copyWhenDone}</span>
                </label>
                {isVideo && cut === 'fast' && <p className="muted">{t.cutFastHint}</p>}
                <div className="row wrap row-tight">
                  <span className="field-label">{t.savedSpeed}</span>
                  {SAVED_SPEEDS.map((pct) => (
                    <button
                      key={pct}
                      type="button"
                      className={`pill-btn mono ${activeSpeed === pct ? 'pill-active' : ''}`}
                      onClick={() => chooseSpeed(pct)}
                    >
                      {speedLabel(pct)}
                    </button>
                  ))}
                </div>
                {(isVideo || isSound) && (
                  <div className="row wrap row-tight">
                    <span className="field-label">{t.fadeInOut}</span>
                    {SAVED_FADES_MS.map((ms) => (
                      <button
                        key={ms}
                        type="button"
                        className={`pill-btn mono ${activeFade === ms ? 'pill-active' : ''}`}
                        onClick={() => chooseFade(ms)}
                      >
                        {ms === 0 ? t.fadeOff : t.fadeSeconds.replace('{n}', String(ms / 1000))}
                      </button>
                    ))}
                  </div>
                )}
                {canNormalize && (
                  <div className="row wrap">
                    {isVideo && (
                      <div className="row row-tight" title={t.targetSizeHint}>
                        <span className="field-label">{t.targetSize}</span>
                        <button
                          type="button"
                          className={`pill-btn ${targetSize === null ? 'pill-active' : ''}`}
                          onClick={() => setTargetSize(null)}
                        >
                          {t.targetSizeNone}
                        </button>
                        {TARGET_SIZES.map((size) => (
                          <button
                            key={size.value}
                            type="button"
                            className={`pill-btn mono ${targetSize === size.value ? 'pill-active' : ''}`}
                            onClick={() => setTargetSize(size.value)}
                          >
                            {size.megabytes} MB
                          </button>
                        ))}
                      </div>
                    )}
                    <label className="row" title={t.normalizeLoudnessHint}>
                      <input
                        type="checkbox"
                        checked={normalizeLoudness}
                        onChange={(e) => setNormalizeLoudness(e.target.checked)}
                      />
                      <span>{t.normalizeLoudnessLabel}</span>
                    </label>
                  </div>
                )}
              </div>
            )}
          </div>

          {showChapters && source.chapters.length > 0 && (
            <div className="chapters disclosure-body">
              {chapterBoardClips.length > 0 && (
                <div className="row">
                  <AddClipsButton
                    {...boardAdd}
                    source={source}
                    clips={chapterBoardClips}
                    label={t.addChaptersToBoard.replace('{n}', String(chapterBoardClips.length))}
                    t={t}
                  />
                </div>
              )}
              <div className="row wrap">
                {source.chapters.map((chapter) => (
                  <button
                    key={`${chapter.start_ms}-${chapter.end_ms}`}
                    type="button"
                    className="pill-btn chip"
                    title={chapter.title || formatTime(chapter.start_ms)}
                    onClick={() => {
                      const clamped = chapterToRange(chapter, source.duration_ms);
                      if (!clamped) return;
                      commitRange(clamped.inMs, clamped.outMs);
                      seekTo(clamped.inMs);
                    }}
                  >
                    {chapter.title || formatTime(chapter.start_ms)}
                  </button>
                ))}
              </div>
            </div>
          )}

          {showTranscript && (
            <TranscriptPanel
              cues={cues}
              state={transcript.state}
              locale={bootstrap.locale}
              onRetry={() => void loadTranscriptForSource(source, transcriptLang)}
              subtitles={source.subtitles}
              selectedLang={transcriptLang}
              currentMs={currentMs}
              playing={playing}
              durationMs={source.duration_ms}
              inMs={inMs}
              outMs={outMs}
              source={source}
              onQuoteCopied={() => setNotice({ text: t.quoteCopied })}
              boardAdd={boardAdd}
              searchQuery={transcriptQuery}
              hits={transcriptHits}
              rangeActionLabel={t.transcriptSelectRange}
              t={t}
              onSearchQueryChange={setTranscriptQuery}
              onRunLocalSearch={() => {
                const terms = transcriptQuery
                  .split(/\s+/)
                  .map((s) => s.trim())
                  .filter(Boolean);
                void invoke<Hit[]>('transcript_search_local', {
                  sourceKey: source.source_key,
                  terms,
                })
                  .then((h) => setTranscriptHits(h))
                  .catch(() => {});
              }}
              onSelectTrack={(lang) => {
                setTranscriptHits([]);
                void loadTranscriptForSource(source, lang);
              }}
              onSeek={seekTo}
              onSelectRange={(nextIn, nextOut) => {
                commitRange(nextIn, nextOut);
                seekTo(nextIn);
              }}
              onSetRangeStart={(nextIn) => {
                const adjusted = adjustRangeBoundary(inMs, outMs, 'in', nextIn, source.duration_ms);
                if (!adjusted) return;
                setActiveHandle('in');
                commitRange(adjusted.inMs, adjusted.outMs);
                seekTo(adjusted.inMs);
              }}
              onSetRangeEnd={(nextOut) => {
                const adjusted = adjustRangeBoundary(
                  inMs,
                  outMs,
                  'out',
                  nextOut,
                  source.duration_ms,
                );
                if (!adjusted) return;
                setActiveHandle('out');
                commitRange(adjusted.inMs, adjusted.outMs);
                seekTo(adjusted.outMs);
              }}
              onSnapCurrentRange={() => {
                if (inMs === null || outMs === null) return;
                const snapped = snapRangeToCues(cues, inMs, outMs, source.duration_ms);
                if (!snapped) return;
                commitRange(snapped.inMs, snapped.outMs);
                seekTo(snapped.inMs);
              }}
              onExportSrt={() =>
                void invoke('transcript_export_srt', {
                  sourceKey: source.source_key,
                  lang: transcriptLang || null,
                  range:
                    rangeValid && inMs !== null && outMs !== null
                      ? { in_ms: inMs, out_ms: outMs }
                      : null,
                }).catch((err: unknown) => setErrorCode(parseAppError(err)))
              }
            />
          )}

          {bootstrap.ai_destination !== null && (
            <div className="transcript-panel">
              <form
                className="row"
                onSubmit={(e) => {
                  e.preventDefault();
                  void requestQuickAiPreview(false);
                }}
              >
                <input
                  className="grow"
                  value={aiIntent}
                  onChange={(e) => setAiIntent(e.target.value)}
                  placeholder={t.aiQuickPlaceholder}
                  aria-label={t.aiQuickPlaceholder}
                />
                {aiRequestId ? (
                  <button
                    type="button"
                    className="btn-danger"
                    onClick={() => void invoke('ai_cancel', { requestId: aiRequestId })}
                  >
                    {t.aiCancelBtn}
                  </button>
                ) : (
                  <button type="submit" disabled={!aiIntent.trim()}>
                    {t.aiPreviewBtn}
                  </button>
                )}
              </form>

              {aiPreview && (
                <div className="job-card">
                  <div className="row wrap">
                    <span className="badge badge-accent">
                      {aiPreview.destination.provider}/{aiPreview.destination.model}
                    </span>
                    <span className="muted mono">~{aiPreview.est_tokens} tok</span>
                    {aiPreview.redaction_count > 0 && (
                      <span className="badge">redacted: {aiPreview.redaction_count}</span>
                    )}
                    {aiPreview.coverage[0] && (
                      <span className="muted mono">
                        {t.aiCoverageLabel}: {Math.round(aiPreview.coverage[0].cumulative_pct)}%
                      </span>
                    )}
                  </div>
                  <pre className="preview-payload mono">
                    {aiPreview.payload_preview.slice(0, 500)}
                  </pre>
                  <div className="row">
                    <button
                      type="button"
                      className="btn-primary btn-sm"
                      onClick={async () => {
                        try {
                          const reqId = await invoke<string>('ai_submit', {
                            previewId: aiPreview.preview_id,
                          });
                          setAiRequestId(reqId);
                          setAiPreview(null);
                          setErrorCode(null);
                        } catch (err: unknown) {
                          setErrorCode(parseAppError(err));
                        }
                      }}
                    >
                      {t.aiSubmitBtn}
                    </button>
                    <button type="button" className="btn-sm" onClick={() => setAiPreview(null)}>
                      {t.cancel}
                    </button>
                  </div>
                </div>
              )}

              {aiResult && (
                <div className="tool-list">
                  <div className="row wrap muted mono">
                    {quickCoverage && (
                      <span>
                        {t.aiCoverageLabel}: {Math.round(quickCoverage.cumulative_pct)}%
                      </span>
                    )}
                    {aiResult.actual_usage && (
                      <span>
                        {t.aiActualUsage}: {aiResult.actual_usage.input}/
                        {aiResult.actual_usage.output}
                      </span>
                    )}
                    {quickCoverage && quickCoverage.cumulative_pct < 99 && (
                      <button
                        type="button"
                        className="btn-sm"
                        onClick={() => void requestQuickAiPreview(true)}
                      >
                        {t.aiCheckMoreTranscript}
                      </button>
                    )}
                  </div>
                  {!aiResult.proposals || aiResult.proposals.length === 0 ? (
                    <p className="muted">{t.aiNoProposals}</p>
                  ) : (
                    aiResult.proposals.map((prop) => (
                      <div key={prop.proposal_id} className="hit-row wrap">
                        <button
                          type="button"
                          className="pill-btn mono"
                          onClick={() => {
                            commitRange(prop.in_ms, prop.out_ms);
                            seekTo(prop.in_ms);
                          }}
                        >
                          {formatTime(prop.in_ms)} – {formatTime(prop.out_ms)}
                        </button>
                        <strong className="ellipsis">{prop.label}</strong>
                        <span className="muted">
                          {t.aiConfidenceLabel}: {Math.round(prop.confidence * 100)}%
                        </span>
                        {prop.weak_evidence && <span className="warn">{t.aiWeakEvidence}</span>}
                      </div>
                    ))
                  )}
                </div>
              )}
            </div>
          )}
        </section>
      )}

      <JobAnnouncer jobs={jobs} labels={jobLabels} locale={bootstrap.locale} t={t} />
      <JobList
        jobs={visibleJobs(jobs, dismissedJobIds)}
        onClearFinished={() =>
          setDismissedJobIds((prev) => new Set([...prev, ...finishedJobIds(jobs)]))
        }
        progressById={jobProgressById}
        labels={jobLabels}
        ranges={sentRanges}
        autoCopiedJobId={autoCopiedJobId}
        onRetryFailed={retryJob}
        onAdjustRange={adjustRange}
        locale={bootstrap.locale}
        t={t}
        onCancel={cancelJob}
        onReveal={revealJob}
        onCopy={copyJob}
      />

      {(status?.active_jobs ?? 0) > 0 && (
        <footer className="header-row">
          <span className="muted mono">
            {t.activeJobs}: {status?.active_jobs ?? 0}
          </span>
        </footer>
      )}

      {bar && (
        <ExportBar
          os={bootstrap.os}
          locale={bootstrap.locale}
          t={t}
          range={rangeSummary(inMs, outMs, activeSpeed, t.lengthAtSpeed)}
          size={sizeEstimate && formatApproxBytes(sizeEstimate)}
          reason={bar.block && blockReasons[bar.block]}
          job={bar.job}
          jobLabel={bar.job ? jobLabels[bar.job.job.job_id] : undefined}
          progress={bar.job ? (jobProgressById[bar.job.job.job_id] ?? null) : null}
          isAutoCopied={bar.job?.job.job_id === autoCopiedJobId}
          isVideo={isVideo}
          canExport={canExportClip}
          canSendToWorkbench={canSendToWorkbench}
          isTooLongForWorkbench={isTooLongForWorkbench}
          onExport={() => void startExport(false)}
          onSendToWorkbench={() => sendToWorkbench()}
          onExportFull={() => void startExport(true)}
          onCancel={cancelJob}
          onReveal={revealJob}
          onCopy={copyJob}
          onRetry={retryJob}
          onDismiss={() => setLastExport(null)}
          notice={toast}
        />
      )}

      <ShortcutsModal
        open={showShortcuts}
        scope="quick"
        os={bootstrap.os}
        globalShortcut={bootstrap.shortcut_global}
        t={t}
        onClose={() => setShowShortcuts(false)}
      />
    </main>
  );
}
