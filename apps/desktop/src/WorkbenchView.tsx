import {
  type AdjustPlan,
  type AiPreview,
  type AiResult,
  type AppError,
  adjacentChapterStart,
  adjacentPin,
  adjustNotice,
  adjustRangeBoundary,
  type Bootstrap,
  boardBarJob,
  boardClipsInOrder,
  boardTranscriptText,
  buildAcceptProposalsOp,
  type Candidate,
  type ClipEdl,
  type ClipLabelContext,
  type ClipPick,
  type ClipSelection,
  type ClipStep,
  type Cue,
  canonicalVideoUrl,
  chapterClips,
  chaptersText,
  clampClipRange,
  clipAfterRemoval,
  clipListEntries,
  clipListText,
  duplicateClipOps,
  extractDroppedUrls,
  filterBoardClipIds,
  finishedJobIds,
  formatClock,
  formatDurationSeconds,
  formatTime,
  formatViewCount,
  type Hit,
  isJobFinished,
  isTargetInPreviewWindow,
  isYtDlpOutdated,
  type JobSummary,
  keepNewest,
  linkListEntries,
  loopPositionMs,
  MAX_BOARD_CLIP_MS,
  MAX_BOARD_CLIPS,
  markdownNotesText,
  messagesFor,
  moveBlockOps,
  NEXT_PREVIEW_LEAD_MS,
  NO_SELECTION,
  nextPlaybackJump,
  nudgeRangeEdge,
  PLAYBACK_RATES,
  type PlaybackRate,
  type PreviewWindow,
  parseTime,
  pinsToBoardClips,
  planRemoveSilences,
  planSplitClip,
  previewWindowForTarget,
  reorderBeforeClipId,
  resolveShortcut,
  resolveTimeInput,
  reverseOrderOps,
  type ShortcutTargetKind,
  type SourceInfo,
  type StoryboardSprite,
  selectedClipIds,
  selectionPlaySpan,
  selectionReducer,
  slipTimelineRange,
  snapRangeToCues,
  snapRangeToSilences,
  sortByDurationOps,
  sortBySourceAndTimeOps,
  sourceLink,
  speechPartsWithoutSilences,
  stepClipId,
  stepFrameMs,
  stepPlaybackRate,
  togglePin,
  upsertJob,
  visibleJobs,
  workbenchRoute,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AddClipsButton, type BoardAddHandlers } from './components/AddClipsButton';
import { type BoardFilter, NO_BOARD_FILTER } from './components/BoardClipsCard';
import { BoardRail } from './components/BoardRail';
import type { ClipRowActions } from './components/ClipRow';
import { ErrorAlert } from './components/ErrorAlert';
import { JobAnnouncer } from './components/JobAnnouncer';
import type { JobProgressView } from './components/JobStatusCard';
import { LinkListStatus, PendingLinkRow } from './components/LinkRows';
import { PastedRangesBar, pasteIntoTimeField, usePastedRanges } from './components/PastedRanges';
import { ScenePicture } from './components/ScenePicture';
import { ShortcutsModal } from './components/ShortcutsModal';
import { TimeInput } from './components/TimeInput';
import { TranscriptPanel } from './components/TranscriptPanel';
import {
  mediaUrlForToken,
  type TimelineWaveform,
  TrimTimeline,
  type TrimTimelineHandle,
  timeFieldProps,
} from './components/TrimTimeline';
import { AboutPage } from './pages/AboutPage';
import { GetStartedPage } from './pages/GetStartedPage';
import { parseErrorCode } from './pages/pageActions';
import { SettingsPage } from './pages/SettingsPage';
import { ToolsPage } from './pages/ToolsPage';
import { useBoardPlayback } from './useBoardPlayback';
import { useClipPictures } from './useClipPictures';
import { useLinkList } from './useLinkList';
import {
  type NextPreview,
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
import { useToolScan } from './useToolScan';
import { useTranscript } from './useTranscript';
import { useWorkbenchRoute } from './useWorkbenchRoute';

type WorkbenchTab = 'board' | 'onboarding' | 'settings' | 'doctor' | 'about';

interface BoardView {
  rev: number;
  edl: ClipEdl;
}

interface JobProgressEvent {
  job_id: string;
  item_index: number;
  stage: string;
  pct?: number | null;
  bytes?: number | null;
  eta_s?: number | null;
}

interface WorkbenchViewProps {
  bootstrap: Bootstrap;
}

const NO_IDS: readonly string[] = [];
/** How long a note about the board stays. */
const BOARD_NOTICE_MS = 6_000;
/** How long a note about a key stays, like that of a sentence jump. */
const KEY_NOTICE_MS = 3_500;
/** Finished videos whose clip list can still be copied. */
const KEPT_CLIP_LISTS = 50;

/** What the keys of the workbench do with the clip list. */
interface BoardActions {
  /** `false` leaves the key to the page. */
  takes(key: 'select_clip' | 'select_all_clips' | 'collapse_selection'): boolean;
  select(to: ClipStep, extend: boolean): void;
  selectAll(): void;
  collapse(): void;
  deleteKey(): void;
  move(direction: -1 | 1): void;
  history(command: 'edl_undo' | 'edl_redo'): void;
}

function classifyTarget(target: EventTarget | null): ShortcutTargetKind {
  if (!(target instanceof HTMLElement)) return 'none';
  const tag = target.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || target.isContentEditable) {
    if (!(target instanceof HTMLInputElement)) return 'text_input';
    // A checkbox needs Space and no other key of the clip list.
    if (target.type === 'checkbox') return 'button';
    return target.type === 'radio' || target.type === 'range' ? 'interactive' : 'text_input';
  }
  // The handles of the timeline are buttons that move with the arrow keys.
  if (tag === 'BUTTON') {
    return target.getAttribute('role') === 'slider' ? 'interactive' : 'button';
  }
  // The keys that open and close it are its own, as those of a button.
  if (tag === 'SUMMARY') return 'button';
  if (tag === 'SELECT' || tag === 'A') return 'interactive';
  return 'none';
}

export function WorkbenchView({ bootstrap }: WorkbenchViewProps) {
  const t = messagesFor(bootstrap.locale);
  const [tab, setTab] = useState<WorkbenchTab>(bootstrap.onboarding_done ? 'board' : 'onboarding');
  const [board, setBoard] = useState<BoardView | null>(null);
  const [boardCorrupted, setBoardCorrupted] = useState(false);

  const [searchQuery, setSearchQuery] = useState('');
  const [pasteUrlsText, setPasteUrlsText] = useState('');
  const [candidates, setCandidates] = useState<Candidate[]>([]);
  /** Apart from the list, because a picture may arrive before the list does. */
  const [searchThumbs, setSearchThumbs] = useState<Record<string, string>>({});
  const [probingKeys, setProbingKeys] = useState<Record<string, boolean>>({});
  const [probedMap, setProbedMap] = useState<Record<string, SourceInfo>>({});
  const [aiSelectedKeys, setAiSelectedKeys] = useState<string[]>([]);

  const [selectedSourceKey, setSelectedSourceKey] = useState<string | null>(null);
  const [selectedClipId, setSelectedClipId] = useState<string | null>(null);
  const [clipDraftRange, setClipDraftRange] = useState<{ inMs: number; outMs: number } | null>(
    null,
  );
  const [clipLabelDraft, setClipLabelDraft] = useState('');
  const [activeHandle, setActiveHandle] = useState<'in' | 'out'>('in');

  const [previewToken, setPreviewToken] = useState<string | null>(null);
  const [previewPath, setPreviewPath] = useState<PreviewReadyEvent['path'] | null>(null);
  const [previewWindow, setPreviewWindow] = useState<PreviewWindow | null>(null);
  const [mediaOriginMs, setMediaOriginMs] = useState(0);
  const [previewLoading, setPreviewLoading] = useState(false);
  /** The clip that was clicked, as long as its video is looked up. */
  const [openingClip, setOpeningClip] = useState<{ turn: number; title: string } | null>(null);
  const [waveform, setWaveform] = useState<TimelineWaveform | null>(null);
  const [storyboards, setStoryboards] = useState<StoryboardSprite[]>([]);
  const [playbackRate, setPlaybackRate] = useState<PlaybackRate>(1);
  const [abLoop, setAbLoop] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [currentMs, setCurrentMs] = useState(0);

  const transcript = useTranscript();
  const { cues, lang: transcriptLang, load: loadTranscript } = transcript;
  const [localTerm, setLocalTerm] = useState('');
  const [hits, setHits] = useState<Hit[]>([]);

  const [aiIntent, setAiIntent] = useState('');
  const [aiPreview, setAiPreview] = useState<AiPreview | null>(null);
  const [aiRequestId, setAiRequestId] = useState<string | null>(null);
  const [aiResult, setAiResult] = useState<AiResult | null>(null);
  const [proposalEdits, setProposalEdits] = useState<
    Record<string, { start: string; end: string }>
  >({});

  const [boardJobs, setBoardJobs] = useState<JobSummary[]>([]);
  /** Cleared from the job list only. The export bar and the announcer still know them. */
  const [dismissedJobIds, setDismissedJobIds] = useState<ReadonlySet<string>>(new Set<string>());
  const [jobProgressById, setJobProgressById] = useState<Record<string, JobProgressView>>({});

  const [errorCode, setErrorCode] = useState<string | null>(null);
  const { tools, features, isScanning, scan, scanIfUnknown, rescan } = useToolScan(setErrorCode);
  const [isDragOver, setIsDragOver] = useState(false);
  const [sourceInputMode, setSourceInputMode] = useState<'search' | 'urls'>('search');
  const [stageSubTab, setStageSubTab] = useState<'transcript' | 'ai'>('transcript');
  const [clipStartText, setClipStartText] = useState('');
  const [clipEndText, setClipEndText] = useState('');
  const [draggedClipId, setDraggedClipId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{ clipId: string; after: boolean } | null>(null);
  const [selection, setSelection] = useState<ClipSelection>(NO_SELECTION);
  const [clipFilter, setClipFilter] = useState<BoardFilter>(NO_BOARD_FILTER);
  const [boardNotice, setBoardNotice] = useState<string | null>(null);
  /** A new object for every miss, so that the notice stays for its full time again. */
  const [splitMiss, setSplitMiss] = useState<{ text: string } | null>(null);
  const isSplittingRef = useRef(false);
  /** The clip list of each joined video that was exported since the app started. */
  const [jobClipLists, setJobClipLists] = useState<Record<string, string>>({});
  /** The export bar of the board: the job that ended last and the one whose line was closed. */
  const [lastEndedJobId, setLastEndedJobId] = useState<string | null>(null);
  const [dismissedJobId, setDismissedJobId] = useState<string | null>(null);
  /** Here and not in the column, which is gone while another tab is shown. */
  const [isExportOpen, setIsExportOpen] = useState(false);
  const boardRevRef = useRef(0);
  /** Removals run one after the other, each on the board that the one before has left. */
  const removalQueueRef = useRef<Promise<void>>(Promise.resolve());
  const boardActionsRef = useRef<BoardActions | null>(null);
  const [compositeFramePreview, setCompositeFramePreview] = useState(true);
  const [showSafeZone, setShowSafeZone] = useState(false);
  const [showShortcuts, setShowShortcuts] = useState(false);

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const selectedSourceRef = useRef<SourceInfo | null>(null);
  const selectedClipIdRef = useRef<string | null>(null);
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
  /** The next clip of the board, while the board plays. */
  const boardNext = useNextPreview();
  const boardPlaybackRef = useRef<ReturnType<typeof useBoardPlayback> | null>(null);
  const clipProbesRef = useRef(new Map<string, Promise<SourceInfo>>());
  usePauseOnClose(videoRef, playWhenLoadedRef);
  const playerVolume = useRememberedVolume(videoRef);
  const timelineRef = useRef<TrimTimelineHandle | null>(null);
  const nudgeCommitTimerRef = useRef<number | null>(null);
  /** Counts the choices of what to open, so that a late lookup does not replace a newer one. */
  const openTurnRef = useRef(0);

  const [pinsBySource, setPinsBySource] = useState<Record<string, number[]>>({});
  const selectedSource = selectedSourceKey ? (probedMap[selectedSourceKey] ?? null) : null;
  const sourcePins = useMemo(
    () => (selectedSource ? (pinsBySource[selectedSource.source_key] ?? []) : []),
    [pinsBySource, selectedSource],
  );
  const pinBoardClips = useMemo(
    () => (selectedSource ? pinsToBoardClips(sourcePins, selectedSource.duration_ms) : []),
    [selectedSource, sourcePins],
  );
  const pastedRanges = usePastedRanges(tab === 'board' ? selectedSource : null);
  useStreamWaveform(
    selectedSource,
    previewPath === 'stream' && !playing,
    currentMs,
    activeWaveformJobIdRef,
  );
  useEffect(() => {
    selectedSourceRef.current = selectedSource;
  }, [selectedSource]);
  // A selection belongs to the clip that was open when it was made.
  useEffect(() => {
    selectedClipIdRef.current = selectedClipId;
    setSelection(NO_SELECTION);
  }, [selectedClipId]);

  useEffect(() => {
    if (!boardNotice) return;
    const timer = window.setTimeout(() => setBoardNotice(null), BOARD_NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [boardNotice]);

  useEffect(() => {
    if (!splitMiss) return;
    const timer = window.setTimeout(() => setSplitMiss(null), KEY_NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [splitMiss]);

  const cancelPendingNudge = useCallback(() => {
    if (nudgeCommitTimerRef.current !== null) {
      window.clearTimeout(nudgeCommitTimerRef.current);
      nudgeCommitTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => cancelPendingNudge(), [cancelPendingNudge]);

  const selectedClip = useMemo(() => {
    if (!board || !selectedClipId) return null;
    return board.edl.clips.find((c) => c.clip_id === selectedClipId) ?? null;
  }, [board, selectedClipId]);

  const activeClipRange =
    clipDraftRange ??
    (selectedClip ? { inMs: selectedClip.in_ms, outMs: selectedClip.out_ms } : null);
  const effectiveInMs = activeClipRange?.inMs ?? 0;
  const effectiveOutMs =
    activeClipRange?.outMs ?? (selectedSource ? Math.min(selectedSource.duration_ms, 30_000) : 0);

  const selectionPlayback = useSelectionPlayback({
    videoRef,
    pendingSeekMsRef,
    mediaOriginMs,
    resetKey: `${selectedSourceKey} ${effectiveInMs} ${effectiveOutMs}`,
    onStopped: (atMs) => {
      setCurrentMs(atMs);
      boardPlaybackRef.current?.dispatch({ type: 'ended' });
    },
    onInterrupted: () => boardPlaybackRef.current?.stop(),
  });

  const toggleAbLoop = useCallback(() => {
    // The board ignores the loop, so its end point stays.
    if (!boardPlaybackRef.current?.isRunning()) selectionPlayback.cancel();
    setAbLoop((prev) => !prev);
  }, [selectionPlayback]);

  const loadBoard = useCallback(async () => {
    try {
      const view = await invoke<BoardView>('edl_get_board');
      boardRevRef.current = view.rev;
      setBoard(view);
      setBoardCorrupted(false);
      setClipDraftRange(null);
      const curId = selectedClipIdRef.current;
      if (curId) {
        const updatedClip = view.edl.clips.find((c) => c.clip_id === curId);
        if (updatedClip) {
          setClipLabelDraft(updatedClip.label);
        } else {
          setSelectedClipId(null);
        }
      }
      return view;
    } catch (err: unknown) {
      const code = parseErrorCode(err);
      if (code === 'EDL_CORRUPTED') {
        setBoardCorrupted(true);
      }
      setErrorCode(code);
      return null;
    }
  }, []);

  const loadJobs = useCallback(async () => {
    try {
      const list = await invoke<JobSummary[]>('job_list');
      setBoardJobs(
        list.filter((j) => j.kind === 'board_individual' || j.kind === 'board_composite'),
      );
    } catch {
      // ignore
    }
  }, []);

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
        setErrorCode(parseErrorCode(err));
        boardPlaybackRef.current?.fail();
      }
    },
    [cancelPendingPreview],
  );

  /** Shows a part that was prepared in advance, or waits for it. */
  const adoptPreview = useCallback(
    (next: NextPreview) => {
      if (next.ready) {
        showPreview(next.ready, next.waveform);
      } else {
        activePreviewJobIdRef.current = next.jobId;
        previewPendingRef.current = true;
        requestedWindowRef.current = next.window;
        setPreviewLoading(true);
      }
    },
    [showPreview],
  );

  const seekTo = useCallback(
    (targetMs: number, shouldPlay?: boolean, keepSelectionStop = false) => {
      const info = selectedSourceRef.current;
      if (!info) return;
      const video = videoRef.current;
      const isPlaying = shouldPlay ?? (video !== null && !video.paused);
      const clamped = Math.max(0, Math.min(info.duration_ms, Math.round(targetMs)));
      isScrubbingRef.current = false;
      if (!keepSelectionStop) {
        selectionPlayback.cancel();
        boardPlaybackRef.current?.stop();
      }
      setCurrentMs(clamped);
      if (
        info.preview_tier === 'L' &&
        !isTargetInPreviewWindow(clamped, previewWindow, info.duration_ms)
      ) {
        // A second jump, before the first one has arrived, must not end the playback.
        playWhenLoadedRef.current =
          isPlaying ||
          (shouldPlay === undefined && previewPendingRef.current && playWhenLoadedRef.current);
        video?.pause();
        pendingSeekMsRef.current = clamped;
        const next = nextPreview.take(info.source_key, clamped, info.duration_ms);
        if (next) {
          cancelPendingPreview();
          adoptPreview(next);
          return;
        }
        if (
          !previewPendingRef.current ||
          !isTargetInPreviewWindow(clamped, requestedWindowRef.current, info.duration_ms)
        ) {
          const nextWindow = previewWindowForTarget(clamped, info.duration_ms);
          if (nextWindow) {
            void requestPreview(info, nextWindow, previewPath === 'proxy');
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
      adoptPreview,
      cancelPendingPreview,
      mediaOriginMs,
      nextPreview,
      previewPath,
      previewWindow,
      requestPreview,
      selectionPlayback,
    ],
  );

  /** For a handle that is still moving: outside the loaded part, only the time follows. */
  const scrubTo = useCallback(
    (targetMs: number) => {
      const info = selectedSourceRef.current;
      if (!info) return;
      const clamped = Math.max(0, Math.min(info.duration_ms, Math.round(targetMs)));
      if (
        info.preview_tier === 'L' &&
        !isTargetInPreviewWindow(clamped, previewWindow, info.duration_ms)
      ) {
        isScrubbingRef.current = true;
        selectionPlayback.cancel();
        boardPlaybackRef.current?.stop();
        videoRef.current?.pause();
        setCurrentMs(clamped);
        return;
      }
      seekTo(clamped);
    },
    [previewWindow, seekTo, selectionPlayback],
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
      const info = selectedSourceRef.current;
      if (!info) return;
      const fromMs = shownMs();
      videoRef.current?.pause();
      seekTo(stepFrameMs(fromMs, info.fps_milli, delta, info.duration_ms), false);
    },
    [seekTo, shownMs],
  );

  const activateSource = useCallback(
    async (info: SourceInfo, startAtMs = 0, prepared: NextPreview | null = null) => {
      openTurnRef.current += 1;
      setSelectedSourceKey(info.source_key);
      setPreviewToken(null);
      notStreamableRef.current = null;
      setPreviewPath(null);
      setPreviewWindow(null);
      setMediaOriginMs(0);
      activeWaveformJobIdRef.current = null;
      setWaveform(null);
      setStoryboards([]);
      setHits([]);
      setCurrentMs(startAtMs);
      pendingSeekMsRef.current = startAtMs > 0 ? startAtMs : null;
      playWhenLoadedRef.current = false;

      const lWindow =
        info.preview_tier === 'L' ? previewWindowForTarget(startAtMs, info.duration_ms) : null;
      if (prepared) {
        cancelPendingPreview();
        adoptPreview(prepared);
      } else {
        void requestPreview(info, lWindow, false);
      }
      void loadTranscript(info);
      if (info.preview_tier === 'L' && info.has_storyboard) {
        void invoke<StoryboardSprite[]>('fetch_storyboard', { sourceKey: info.source_key })
          .then((sprites) => {
            if (selectedSourceRef.current?.source_key === info.source_key) setStoryboards(sprites);
          })
          .catch(() => {});
      }
    },
    [adoptPreview, cancelPendingPreview, loadTranscript, requestPreview],
  );

  const probeCandidate = useCallback(
    async (
      cand: Candidate,
      openAfter: boolean,
    ): Promise<{ info: SourceInfo | null; errorCode: string | null }> => {
      if (openAfter) {
        openTurnRef.current += 1;
        boardPlaybackRef.current?.stop();
      }
      const turn = openTurnRef.current;
      setProbingKeys((prev) => ({ ...prev, [cand.source_key]: true }));
      try {
        const info = await invoke<SourceInfo>('probe_source', {
          requestId: `cand_${cand.source_key}_${Date.now()}`,
          url: null,
          sourceKey: cand.source_key,
        });
        setProbedMap((prev) => ({ ...prev, [info.source_key]: info }));
        setCandidates((prev) =>
          prev.map((c) =>
            c.source_key === cand.source_key
              ? {
                  ...c,
                  title: info.title,
                  channel: info.channel,
                  duration_ms: info.duration_ms,
                  thumb_token: info.thumb_token ?? c.thumb_token,
                  detail: 'ready',
                  error: undefined,
                }
              : c,
          ),
        );
        setAiSelectedKeys((prev) =>
          prev.includes(info.source_key) ? prev : [...prev, info.source_key].slice(0, 10),
        );
        if (info.subtitles.length > 0) {
          void invoke('fetch_transcripts', {
            items: [{ source_key: info.source_key, lang: null }],
          }).catch(() => {});
        }
        if (openAfter && turn === openTurnRef.current) {
          cancelPendingNudge();
          setSelectedClipId(null);
          setClipDraftRange(null);
          void activateSource(info, 0);
        }
        return { info, errorCode: null };
      } catch (err: unknown) {
        const code = parseErrorCode(err);
        setCandidates((prev) =>
          prev.map((c) =>
            c.source_key === cand.source_key
              ? {
                  ...c,
                  detail: 'failed',
                  error: { code: code as AppError['code'], retryable: true, detail_redacted: '' },
                }
              : c,
          ),
        );
        if (!openAfter || turn === openTurnRef.current) setErrorCode(code);
        return { info: null, errorCode: code };
      } finally {
        setProbingKeys((prev) => ({ ...prev, [cand.source_key]: false }));
      }
    },
    [activateSource, cancelPendingNudge],
  );

  const applyBoardOps = useCallback(
    async (ops: Record<string, unknown>[]) => {
      if (!board) return null;
      cancelPendingNudge();
      try {
        await invoke('edl_apply_ops', { baseRev: board.rev, ops });
        const view = await loadBoard();
        setErrorCode(null);
        return view;
      } catch (err: unknown) {
        setErrorCode(parseErrorCode(err));
        return null;
      }
    },
    [board, cancelPendingNudge, loadBoard],
  );

  // The board reloads itself on `edl://changed`.
  const boardAdd: BoardAddHandlers = {
    onError: (err) => setErrorCode(parseErrorCode(err)),
  };

  const chapterBoardClips = useMemo(
    () => (selectedSource ? chapterClips(selectedSource.chapters, selectedSource.duration_ms) : []),
    [selectedSource],
  );

  /** One lookup per video, also when playing the board asks for it twice. */
  const probeClipSource = useCallback((url: string) => {
    const probes = clipProbesRef.current;
    let probe = probes.get(url);
    if (!probe) {
      probe = invoke<SourceInfo>('probe_source', {
        requestId: `clip_${Date.now()}`,
        url,
        sourceKey: null,
      })
        .then((probed) => {
          setProbedMap((prev) => ({ ...prev, [probed.source_key]: probed }));
          return probed;
        })
        .finally(() => probes.delete(url));
      probes.set(url, probe);
    }
    return probe;
  }, []);

  /** Plays a clip of the board from its start, loading no more than it has to. */
  const playLoadedClip = (info: SourceInfo, inMs: number) => {
    selectionPlayback.cancel();
    const isSameSource = info.source_key === selectedSourceKey;
    const isLong = info.preview_tier === 'L';
    const isHere =
      isSameSource && (!isLong || isTargetInPreviewWindow(inMs, previewWindow, info.duration_ms));
    const prepared = isHere ? null : boardNext.take(info.source_key, inMs, info.duration_ms);
    boardNext.drop();
    if (isSameSource && !prepared) {
      if (previewToken) {
        seekTo(inMs, true, true);
        return;
      }
      const isOnItsWay =
        previewPendingRef.current &&
        (!isLong || isTargetInPreviewWindow(inMs, requestedWindowRef.current, info.duration_ms));
      if (isOnItsWay) {
        pendingSeekMsRef.current = inMs;
        playWhenLoadedRef.current = true;
        return;
      }
    }
    // Removing the address of a video does not stop it.
    videoRef.current?.pause();
    if (isSameSource && prepared) {
      cancelPendingPreview();
      adoptPreview(prepared);
    } else {
      void activateSource(info, inMs, prepared);
    }
    // Also at 0, so that it starts once it is there.
    pendingSeekMsRef.current = inMs;
    playWhenLoadedRef.current = true;
  };

  /** `run` is set when playing the board loads the clip, and says whether it still wants it. */
  const selectClipForEdit = async (
    clipId: string,
    run?: { isCurrent: () => boolean },
    edl: ClipEdl | undefined = board?.edl,
  ): Promise<boolean> => {
    const clip = edl?.clips.find((c) => c.clip_id === clipId);
    const src = edl?.sources.find((s) => s.source_id === clip?.source_id);
    if (!clip || !src) return false;
    if (!run) boardPlaybackRef.current?.stop();
    cancelPendingNudge();
    openTurnRef.current += 1;
    const turn = openTurnRef.current;
    const sourceKey = `${src.platform}:${src.media_id}`;
    setSelectedClipId(clip.clip_id);
    // At once, so that a board that reloads meanwhile does not drop the selection.
    selectedClipIdRef.current = clip.clip_id;
    setClipDraftRange({ inMs: clip.in_ms, outMs: clip.out_ms });
    setClipLabelDraft(clip.label);

    let info: SourceInfo | undefined = probedMap[sourceKey];
    if (!info) {
      if (!run) setOpeningClip({ turn, title: src.title || src.url });
      try {
        info = await probeClipSource(src.url);
      } catch (err: unknown) {
        if (turn === openTurnRef.current) setErrorCode(parseErrorCode(err));
        return false;
      } finally {
        setOpeningClip((prev) => (prev?.turn === turn ? null : prev));
      }
    }
    if (turn !== openTurnRef.current) return true;
    if (run?.isCurrent()) {
      playLoadedClip(info, clip.in_ms);
      return true;
    }
    // A run that was stopped meanwhile leaves the clip selected, so the player has to show it.
    if (run && selectedClipIdRef.current !== clip.clip_id) return true;
    if (selectedSourceKey !== info.source_key) {
      void activateSource(info, clip.in_ms);
    } else {
      seekTo(clip.in_ms);
    }
    return true;
  };

  const selectClipRef = useRef(selectClipForEdit);
  selectClipRef.current = selectClipForEdit;

  const shownSource = board?.edl.sources.find((s) => s.source_id === selectedClip?.source_id);
  /** Not while the player still shows another video than that of the selected clip. */
  const isClipShown =
    shownSource !== undefined &&
    `${shownSource.platform}:${shownSource.media_id}` === selectedSourceKey;

  /** The clips with the open one as it is shown: a range that is not saved yet counts. */
  const draftedClips = () =>
    board?.edl.clips.map((clip) =>
      clip === selectedClip && clipDraftRange
        ? { ...clip, in_ms: clipDraftRange.inMs, out_ms: clipDraftRange.outMs }
        : clip,
    ) ?? [];

  const planSplitAt = (atMs: number) => {
    if (!board || !selectedClip || !isClipShown) return { ok: false, reason: 'no_clip' } as const;
    // A range that is not saved yet is split, and saved with it.
    const clips = draftedClips();
    return planSplitClip({ clips, sequence: board.edl.sequence }, selectedClip.clip_id, atMs);
  };
  const splitBlockedText = {
    no_clip: t.splitNeedsClip,
    too_close_to_edge: t.splitTooClose,
    board_full: t.splitBoardFull,
  };

  const splitAtPlayhead = async () => {
    if (isSplittingRef.current) return;
    const plan = planSplitAt(shownMs());
    if (!plan.ok) {
      setSplitMiss({ text: splitBlockedText[plan.reason] });
      return;
    }
    const clipId = selectedClipIdRef.current;
    if (!clipId) return;
    setSplitMiss(null);
    isSplittingRef.current = true;
    boardPlaybackRef.current?.stop();
    try {
      const view = await applyBoardOps(plan.ops);
      if (!view || selectedClipIdRef.current !== clipId) return;
      // The second part, so that the key splits again further on.
      const restId = view.edl.sequence[view.edl.sequence.indexOf(clipId) + 1];
      if (restId) await selectClipRef.current(restId, undefined, view.edl);
    } finally {
      isSplittingRef.current = false;
    }
  };
  const splitCheck = planSplitAt(currentMs);

  const pausePlan =
    board && selectedClip && selectedSource && isClipShown && waveform
      ? planRemoveSilences(
          { clips: draftedClips(), sequence: board.edl.sequence },
          selectedClip.clip_id,
          waveform.silences,
          selectedSource.duration_ms,
        )
      : null;
  /** Also known while the board is too full to apply it: the button still says what it would do. */
  const pauseParts =
    pausePlan && activeClipRange && selectedSource && waveform
      ? speechPartsWithoutSilences(
          activeClipRange.inMs,
          activeClipRange.outMs,
          waveform.silences,
          selectedSource.duration_ms,
        )
      : null;
  const removePauses = async () => {
    if (!pausePlan?.ok || isSplittingRef.current) return;
    isSplittingRef.current = true;
    boardPlaybackRef.current?.stop();
    try {
      await applyBoardOps(pausePlan.ops);
    } finally {
      isSplittingRef.current = false;
    }
  };
  const splitRef = useRef(splitAtPlayhead);
  splitRef.current = splitAtPlayhead;

  /** Loads what the next clip of the board will need. A failure shows when its turn comes. */
  const prepareClip = async (clipId: string, isCurrent: () => boolean) => {
    const clip = board?.edl.clips.find((c) => c.clip_id === clipId);
    const src = board?.edl.sources.find((s) => s.source_id === clip?.source_id);
    if (!clip || !src) return;
    let info: SourceInfo | undefined = probedMap[`${src.platform}:${src.media_id}`];
    if (!info) {
      try {
        info = await probeClipSource(src.url);
      } catch {
        return;
      }
    }
    if (!isCurrent()) return;
    const isLong = info.preview_tier === 'L';
    if (info.source_key === selectedSourceKey) {
      if (!isLong || isTargetInPreviewWindow(clip.in_ms, previewWindow, info.duration_ms)) return;
    } else if (isLong && info.platform === 'youtube' && !info.login_required) {
      // Such a video is streamed, and a stream opened now would push out the one that plays.
      // The lookup above is the slow part of it.
      return;
    }
    boardNext.prepare(
      info.source_key,
      isLong ? previewWindowForTarget(clip.in_ms, info.duration_ms) : null,
      false,
    );
  };

  const boardClips = useMemo(() => (board ? boardClipsInOrder(board.edl) : []), [board]);
  const boardPlayback = useBoardPlayback({
    clips: boardClips,
    isVisible: tab === 'board',
    selectedClipId,
    draftRange: clipDraftRange,
    isPlaying: playing,
    hasWaveform: waveform !== null,
    selectionPlayback,
    isPlayerOf: (clipId) => {
      const clip = board?.edl.clips.find((c) => c.clip_id === clipId);
      const src = board?.edl.sources.find((s) => s.source_id === clip?.source_id);
      return (
        src !== undefined &&
        selectedClipId === clipId &&
        selectedSourceKey === `${src.platform}:${src.media_id}` &&
        previewToken !== null
      );
    },
    load: (clipId, isCurrent) => selectClipForEdit(clipId, { isCurrent }),
    abandonLoad: () => {
      selectionPlayback.cancel();
      cancelPendingPreview();
      setPreviewLoading(false);
      pendingSeekMsRef.current = null;
      playWhenLoadedRef.current = false;
      videoRef.current?.pause();
    },
    prepare: (clipId, isCurrent) => void prepareClip(clipId, isCurrent),
    interrupt: () => {
      selectionPlayback.cancel();
      playWhenLoadedRef.current = false;
      videoRef.current?.pause();
    },
    onLastRemoved: (clipId) => {
      if (clipId) {
        void selectClipRef.current(clipId);
      } else {
        setSelectedClipId(null);
        setClipDraftRange(null);
      }
    },
    onEnd: () => {
      playWhenLoadedRef.current = false;
      boardNext.drop();
    },
    onTimeout: () => setErrorCode('REQUEST_TIMED_OUT'),
  });
  boardPlaybackRef.current = boardPlayback;
  const boardRun = boardPlayback.run;

  const toggleBoardPlayback = useCallback(() => {
    const playback = boardPlaybackRef.current;
    if (!playback) return;
    if (playback.isRunning()) {
      playback.stop();
      videoRef.current?.pause();
      return;
    }
    if (boardClips.length === 0) return;
    setErrorCode(null);
    setSelection(NO_SELECTION);
    playback.dispatch({ type: 'start', clips: boardClips, fromId: selectedClipId });
  }, [boardClips, selectedClipId]);

  const thumbTokenForSourceKey = (sourceKey: string): string | null =>
    probedMap[sourceKey]?.thumb_token ??
    candidates.find((c) => c.source_key === sourceKey)?.thumb_token ??
    null;
  const clipPictures = useClipPictures(
    board?.edl,
    probedMap,
    (sourceKey) => thumbTokenForSourceKey(sourceKey) !== null,
  );

  const jumpToSourceAt = useCallback(
    async (sourceKey: string, atMs: number) => {
      boardPlaybackRef.current?.stop();
      openTurnRef.current += 1;
      const turn = openTurnRef.current;
      if (selectedSourceRef.current?.source_key === sourceKey) {
        seekTo(atMs);
        return;
      }
      cancelPendingNudge();
      setSelectedClipId(null);
      setClipDraftRange(null);
      let info: SourceInfo | undefined = probedMap[sourceKey];
      if (!info) {
        try {
          const probed = await invoke<SourceInfo>('probe_source', {
            requestId: `ev_${Date.now()}`,
            url: null,
            sourceKey,
          });
          info = probed;
          setProbedMap((prev) => ({ ...prev, [probed.source_key]: probed }));
        } catch (err: unknown) {
          if (turn === openTurnRef.current) setErrorCode(parseErrorCode(err));
          return;
        }
      }
      if (turn !== openTurnRef.current) return;
      void activateSource(info, atMs);
    },
    [activateSource, cancelPendingNudge, probedMap, seekTo],
  );

  const commitClipRange = useCallback(
    (clipId: string, inMs: number, outMs: number) => {
      void applyBoardOps([
        { op: 'update_clip_range', clip_id: clipId, in_ms: inMs, out_ms: outMs },
      ]);
    },
    [applyBoardOps],
  );

  useEffect(() => {
    void loadBoard();
    void scan();
    void loadJobs();
    const unlistenThumb = listen<{ source_key: string; thumb_token: string }>(
      'search://thumb',
      ({ payload }) =>
        setSearchThumbs((prev) => ({ ...prev, [payload.source_key]: payload.thumb_token })),
    );
    const unlistenEdl = listen<{ rev: number }>('edl://changed', () => {
      void loadBoard();
    });
    const unlistenPreview = listen<PreviewReadyEvent>('preview://ready', (event) => {
      const current = selectedSourceRef.current;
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
      const current = selectedSourceRef.current;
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
      const summary = event.payload;
      if (summary.kind === 'board_individual' || summary.kind === 'board_composite') {
        setBoardJobs((prev) => upsertJob(prev, summary));
        if (isJobFinished(summary.state)) setLastEndedJobId(summary.job_id);
        if (summary.error) {
          setErrorCode(summary.error.code);
        }
      } else if (
        summary.kind === 'preview' &&
        summary.job_id === activePreviewJobIdRef.current &&
        ['FAILED', 'CANCELLED', 'ROLLBACK_INCOMPLETE'].includes(summary.state)
      ) {
        activePreviewJobIdRef.current = null;
        previewPendingRef.current = false;
        requestedWindowRef.current = null;
        pendingSeekMsRef.current = null;
        selectionPlayback.cancel();
        setPreviewLoading(false);
        if (boardPlaybackRef.current?.isRunning()) {
          if (summary.error) setErrorCode(summary.error.code);
          boardPlaybackRef.current.fail();
        }
      }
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
    const unlistenAi = listen<{ request_id: string; state: string }>('ai://state', (event) => {
      if (event.payload.state === 'completed') {
        setAiRequestId(null);
        void invoke<AiResult>('ai_get_result', { requestId: event.payload.request_id })
          .then((res) => {
            setAiResult(res);
            if (res.proposals) {
              const init: Record<string, { start: string; end: string }> = {};
              for (const p of res.proposals) {
                init[p.proposal_id] = {
                  start: formatTime(p.in_ms),
                  end: formatTime(p.out_ms),
                };
              }
              setProposalEdits(init);
            }
          })
          .catch(() => {});
      } else if (event.payload.state === 'failed' || event.payload.state === 'cancelled') {
        setAiRequestId(null);
      }
    });
    return () => {
      void unlistenThumb.then((fn) => fn());
      void unlistenEdl.then((fn) => fn());
      void unlistenPreview.then((fn) => fn());
      void unlistenWaveform.then((fn) => fn());
      void unlistenJob.then((fn) => fn());
      void unlistenProg.then((fn) => fn());
      void unlistenAi.then((fn) => fn());
    };
  }, [loadBoard, loadJobs, scan, selectionPlayback, showPreview]);

  useEffect(() => {
    if (videoRef.current) {
      videoRef.current.playbackRate = playbackRate;
    }
  }, [playbackRate]);

  const hasClipRange = activeClipRange !== null;
  const playSelection = useCallback(
    (edge: 'in' | 'out' | null) => {
      if (!selectedSource) return;
      const endMs = Math.min(effectiveOutMs, selectedSource.duration_ms);
      const span = selectionPlaySpan(effectiveInMs, endMs, edge);
      if (!span) return;
      boardPlaybackRef.current?.stop();
      selectionPlayback.cancel();
      seekTo(span.fromMs, true, true);
      // With the A-B loop on, a selected clip repeats instead.
      if (!abLoop || !hasClipRange || edge !== null) {
        selectionPlayback.start(span.fromMs, span.toMs);
      }
    },
    [
      abLoop,
      effectiveInMs,
      effectiveOutMs,
      hasClipRange,
      seekTo,
      selectedSource,
      selectionPlayback,
    ],
  );

  const snapToPauses = useMemo(() => {
    if (!selectedSource || !waveform) return null;
    const durationMs = selectedSource.duration_ms;
    const snapped = snapRangeToSilences(
      waveform.silences,
      effectiveInMs,
      effectiveOutMs,
      durationMs,
      waveform,
    );
    const next =
      snapped && clampClipRange(snapped.inMs, snapped.outMs, durationMs, MAX_BOARD_CLIP_MS);
    if (!next) return null;
    return () => {
      const range = { inMs: next.inMs, outMs: next.outMs };
      setClipDraftRange(range);
      // An unchanged range would only add an empty undo step.
      const isSame = range.inMs === effectiveInMs && range.outMs === effectiveOutMs;
      if (selectedClip && !isSame) commitClipRange(selectedClip.clip_id, range.inMs, range.outMs);
      seekTo(activeHandle === 'in' ? range.inMs : range.outMs);
    };
  }, [
    activeHandle,
    commitClipRange,
    effectiveInMs,
    effectiveOutMs,
    seekTo,
    selectedClip,
    selectedSource,
    waveform,
  ]);

  const sentences = useSentenceJump(cues, waveform, seekTo, selectedSourceKey);

  const toggleCurrentPin = useCallback(() => {
    if (!selectedSource) return;
    const result = togglePin(sourcePins, shownMs(), selectedSource.duration_ms);
    setPinsBySource((prev) => ({ ...prev, [selectedSource.source_key]: result.pins }));
    if (result.action === 'full') {
      setBoardNotice(t.pinLimitReached);
    } else {
      const msg = result.action === 'added' ? t.pinAdded : t.pinRemoved;
      setBoardNotice(msg.replace('{time}', formatClock(result.atMs)));
    }
  }, [selectedSource, shownMs, sourcePins, t]);

  const jumpToPin = useCallback(
    (direction: -1 | 1) => {
      const target = adjacentPin(sourcePins, shownMs(), direction);
      if (target !== null) seekTo(target);
    },
    [seekTo, shownMs, sourcePins],
  );

  const copyTimeLink = useCallback(async () => {
    if (!selectedSource) return;
    const at = Math.round(shownMs());
    const link = sourceLink(selectedSource, at);
    if (!link) return;
    await navigator.clipboard.writeText(link);
    setBoardNotice(t.timeLinkCopied.replace('{time}', formatClock(at)));
  }, [selectedSource, shownMs, t]);

  const nudge = useCallback(
    (edge: 'in' | 'out', deltaMs: number) => {
      if (!selectedSource) return;
      const next = nudgeRangeEdge(
        effectiveInMs,
        effectiveOutMs,
        edge,
        deltaMs,
        selectedSource.duration_ms,
        MAX_BOARD_CLIP_MS,
      );
      setClipDraftRange(next);
      seekTo(edge === 'in' ? next.inMs : next.outMs);
      cancelPendingNudge();
      if (!selectedClip) return;
      const clipId = selectedClip.clip_id;
      nudgeCommitTimerRef.current = window.setTimeout(() => {
        nudgeCommitTimerRef.current = null;
        if (selectedClipIdRef.current !== clipId) return;
        commitClipRange(clipId, next.inMs, next.outMs);
      }, 300);
    },
    [
      cancelPendingNudge,
      commitClipRange,
      effectiveInMs,
      effectiveOutMs,
      seekTo,
      selectedClip,
      selectedSource,
    ],
  );

  const slipRange = useCallback(
    (deltaMs: number) => {
      if (!selectedSource || !selectedClip) return;
      const next = slipTimelineRange(
        effectiveInMs,
        effectiveOutMs,
        deltaMs,
        selectedSource.duration_ms,
      );
      if (next.inMs === effectiveInMs && next.outMs === effectiveOutMs) return;
      setClipDraftRange(next);
      seekTo(deltaMs < 0 ? next.inMs : next.outMs);
      cancelPendingNudge();
      const clipId = selectedClip.clip_id;
      nudgeCommitTimerRef.current = window.setTimeout(() => {
        nudgeCommitTimerRef.current = null;
        if (selectedClipIdRef.current !== clipId) return;
        commitClipRange(clipId, next.inMs, next.outMs);
      }, 300);
    },
    [
      cancelPendingNudge,
      commitClipRange,
      effectiveInMs,
      effectiveOutMs,
      seekTo,
      selectedClip,
      selectedSource,
    ],
  );

  useEffect(() => {
    if (tab !== 'board') return;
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
        'workbench',
        bootstrap.os,
      );
      if (!action) return;
      // Without chapters the page keys still scroll.
      if (action.kind === 'jump_chapter' && !selectedSource?.chapters.length) return;
      const board = boardActionsRef.current;
      if (
        action.kind === 'select_clip' ||
        action.kind === 'select_all_clips' ||
        action.kind === 'collapse_selection'
      ) {
        // A control that has used the key keeps it.
        if (event.defaultPrevented || !board?.takes(action.kind)) return;
      }
      event.preventDefault();
      // A held key must not split or mute over and over.
      if (
        event.repeat &&
        (action.kind === 'split_clip' ||
          action.kind === 'toggle_mute' ||
          action.kind === 'toggle_pin' ||
          action.kind === 'copy_time_link')
      ) {
        return;
      }
      switch (action.kind) {
        case 'split_clip':
          void splitRef.current();
          break;
        case 'jump_to_edge':
          if (!selectedSource) break;
          setActiveHandle(action.edge);
          seekTo(action.edge === 'in' ? effectiveInMs : effectiveOutMs);
          break;
        case 'toggle_mute':
          playerVolume.toggleMute();
          break;
        case 'zoom_timeline':
          timelineRef.current?.zoom(action.mode);
          break;
        case 'undo':
          board?.history('edl_undo');
          break;
        case 'redo':
          board?.history('edl_redo');
          break;
        case 'select_clip':
          board?.select(action.to, action.extend);
          break;
        case 'select_all_clips':
          board?.selectAll();
          break;
        case 'collapse_selection':
          board?.collapse();
          break;
        case 'toggle_shortcuts_help':
          setShowShortcuts((prev) => !prev);
          break;
        case 'toggle_ab_loop':
          toggleAbLoop();
          break;
        case 'play_board':
          toggleBoardPlayback();
          break;
        case 'step_playback_rate':
          setPlaybackRate((prev) => stepPlaybackRate(prev, action.delta));
          break;
        case 'toggle_play': {
          const el = videoRef.current;
          if (!el) break;
          // While the board plays, this is a pause, also between two clips.
          if (boardPlaybackRef.current?.isRunning()) {
            toggleBoardPlayback();
            break;
          }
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
        case 'jump_chapter': {
          const chapters = selectedSource?.chapters ?? [];
          const target = adjacentChapterStart(chapters, shownMs(), action.direction);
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
        case 'seek':
          seekTo(currentMs + action.deltaMs);
          break;
        case 'step_frame':
          stepFrame(action.delta);
          break;
        case 'delete_clip':
          board?.deleteKey();
          break;
        case 'move_clip':
          board?.move(action.direction);
          break;
        case 'set_in':
        case 'set_out': {
          if (!selectedClip || !selectedSource) break;
          const cur = clipDraftRange ?? { inMs: selectedClip.in_ms, outMs: selectedClip.out_ms };
          const nextIn = action.kind === 'set_in' ? Math.round(currentMs) : cur.inMs;
          const nextOut = action.kind === 'set_out' ? Math.round(currentMs) : cur.outMs;
          if (nextOut - nextIn >= 500 && nextOut - nextIn <= MAX_BOARD_CLIP_MS) {
            setActiveHandle(action.kind === 'set_in' ? 'in' : 'out');
            setClipDraftRange({ inMs: nextIn, outMs: nextOut });
            commitClipRange(selectedClip.clip_id, nextIn, nextOut);
          }
          break;
        }
        case 'nudge_handle':
          if (selectedClip) nudge(activeHandle, action.deltaMs);
          break;
        case 'slip_range':
          if (selectedClip) slipRange(action.deltaMs);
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
    nudge,
    clipDraftRange,
    commitClipRange,
    copyTimeLink,
    currentMs,
    effectiveInMs,
    effectiveOutMs,
    jumpToPin,
    playerVolume.toggleMute,
    playSelection,
    seekTo,
    selectionPlayback,
    sentences.jump,
    shownMs,
    snapToPauses,
    selectedClip,
    selectedSource,
    showShortcuts,
    slipRange,
    stepFrame,
    tab,
    toggleAbLoop,
    toggleBoardPlayback,
    toggleCurrentPin,
  ]);

  const runSearchQueries = async (queries: string[]) => {
    const clean = queries.map((q) => q.trim()).filter(Boolean);
    if (clean.length === 0) return;
    try {
      const found = await invoke<Candidate[]>('search_sources', {
        requestId: `search_${Date.now()}`,
        queries: clean,
      });
      linkList.dispatch({ type: 'clear' });
      setCandidates(found);
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  };

  const probeTopCandidates = async () => {
    const targets = candidates.filter((c) => c.detail === 'none').slice(0, 5);
    let openedAny = Boolean(selectedSourceRef.current);
    for (const cand of targets) {
      const result = await probeCandidate(cand, !openedAny);
      if (result.info) {
        openedAny = true;
      } else if (
        result.errorCode === 'SOURCE_BOT_CHECK' ||
        result.errorCode === 'SOURCE_RATE_LIMITED'
      ) {
        break;
      }
    }
  };

  /** The turn at which the newest list was loaded: nothing opened since may be replaced. */
  const linkTurnRef = useRef(0);
  const linkList = useLinkList({
    // A start time in the link needs a lookup of its own to be read.
    known: (url) => {
      const video = /[?&#](t|start)=/.test(url) ? null : canonicalVideoUrl(url);
      return video
        ? Object.values(probedMap).find((info) => canonicalVideoUrl(info.url) === video)
        : undefined;
    },
    onReady: (info) => {
      setProbedMap((prev) => ({ ...prev, [info.source_key]: info }));
      setCandidates((prev) => {
        const ready: Candidate = {
          source_key: info.source_key,
          title: info.title,
          channel: info.channel,
          duration_ms: info.duration_ms,
          thumb_token: info.thumb_token,
          detail: 'ready',
        };
        const old = prev.find((c) => c.source_key === info.source_key);
        if (!old) return [...prev, ready];
        const thumb_token = info.thumb_token ?? old.thumb_token;
        return prev.map((c) =>
          c === old ? { ...old, ...ready, thumb_token, error: undefined } : c,
        );
      });
      setAiSelectedKeys((prev) =>
        prev.includes(info.source_key) ? prev : [...prev, info.source_key].slice(0, 10),
      );
      if (info.subtitles.length > 0) {
        void invoke('fetch_transcripts', {
          items: [{ source_key: info.source_key, lang: null }],
        }).catch(() => {});
      }
    },
    onOpen: (info) => {
      if (linkTurnRef.current === openTurnRef.current) {
        void activateSource(info, info.start_hint_ms ?? 0);
      }
    },
  });

  const loadUrlList = (urls: string[], leftOut = 0) => {
    if (urls.length === 0) return;
    boardPlayback.stop();
    openTurnRef.current += 1;
    linkTurnRef.current = openTurnRef.current;
    linkList.load(urls, leftOut);
  };

  const loadPastedUrls = () => {
    const lines = pasteUrlsText
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);
    if (lines.length === 0) return;
    loadUrlList(lines);
    setPasteUrlsText('');
  };

  useWorkbenchRoute(
    (route) => setTab(workbenchRoute(route, bootstrap.onboarding_done)),
    (urls, leftOut) => {
      setSourceInputMode('urls');
      loadUrlList(urls, leftOut);
    },
  );

  const requestSegmentAiPreview = async (excludeInspected: boolean) => {
    const scopeKeys =
      aiSelectedKeys.length > 0
        ? aiSelectedKeys
        : selectedSource
          ? [selectedSource.source_key]
          : [];
    if (!aiIntent.trim() || scopeKeys.length === 0) return;
    try {
      const prev = await invoke<AiPreview>('ai_preview_request', {
        kind: 'segment_proposal',
        intent: aiIntent.trim(),
        scope: { source_keys: scopeKeys },
        excludeInspected,
      });
      setAiPreview(prev);
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  };

  const totalBoardDurationMs = useMemo(() => {
    if (!board) return 0;
    return board.edl.sequence.reduce((sum, clipId) => {
      const clip = board.edl.clips.find((c) => c.clip_id === clipId);
      return clip ? sum + Math.max(0, clip.out_ms - clip.in_ms) : sum;
    }, 0);
  }, [board]);

  const firstClipSourceEdge = useMemo(() => {
    if (!board || board.edl.sequence.length === 0) return null;
    const firstClip = board.edl.clips.find((c) => c.clip_id === board.edl.sequence[0]);
    if (!firstClip) return null;
    const src = board.edl.sources.find((s) => s.source_id === firstClip.source_id);
    if (!src) return null;
    const probed = probedMap[`${src.platform}:${src.media_id}`];
    if (!probed || probed.short_edges.length === 0) return null;
    return probed.short_edges[probed.short_edges.length - 1] ?? null;
  }, [board, probedMap]);

  const ytDlpVersion = tools.find((report) => report.tool === 'yt_dlp')?.version;
  const isYtDlpOld = isYtDlpOutdated(ytDlpVersion);
  useEffect(() => {
    if (!selectedSource) {
      setClipStartText('');
      setClipEndText('');
      return;
    }
    setClipStartText(formatTime(effectiveInMs));
    setClipEndText(formatTime(effectiveOutMs));
  }, [effectiveInMs, effectiveOutMs, selectedSource]);

  const applyTypedClipRange = () => {
    if (!selectedSource) return;
    const parsedIn = parseTime(clipStartText);
    const parsedOut = parseTime(clipEndText);
    if (
      parsedIn === null ||
      parsedOut === null ||
      parsedIn < 0 ||
      parsedOut > selectedSource.duration_ms ||
      parsedOut - parsedIn < 500 ||
      parsedOut - parsedIn > MAX_BOARD_CLIP_MS
    ) {
      setClipStartText(formatTime(effectiveInMs));
      setClipEndText(formatTime(effectiveOutMs));
      return;
    }
    setTypedClipRange(parsedIn, parsedOut);
  };

  const setTypedClipRange = (inMs: number, outMs: number) => {
    setClipDraftRange({ inMs, outMs });
    if (selectedClip) {
      commitClipRange(selectedClip.clip_id, inMs, outMs);
    }
    seekTo(activeHandle === 'in' ? inMs : outMs);
  };

  const applyClipTimeEdit = (edge: 'in' | 'out', text: string) => {
    if (!selectedSource) return;
    const next = resolveTimeInput(text, {
      edge,
      inMs: parseTime(clipStartText) ?? effectiveInMs,
      outMs: parseTime(clipEndText) ?? effectiveOutMs,
      durationMs: selectedSource.duration_ms,
      maxClipMs: MAX_BOARD_CLIP_MS,
    });
    // An unchanged range would only add an empty undo step.
    if (!next || (next.inMs === effectiveInMs && next.outMs === effectiveOutMs)) return;
    cancelPendingNudge();
    setTypedClipRange(next.inMs, next.outMs);
  };

  /** Only what is already here: looked up chapters and the captions of the open video. */
  const labelContext = useMemo(() => {
    const context: Record<string, ClipLabelContext> = {};
    for (const source of board?.edl.sources ?? []) {
      const sourceKey = `${source.platform}:${source.media_id}`;
      context[source.source_id] = {
        chapters: probedMap[sourceKey]?.chapters,
        cues: sourceKey === selectedSourceKey ? cues : undefined,
      };
    }
    return context;
  }, [board, probedMap, selectedSourceKey, cues]);

  const clipOrder = board?.edl.sequence ?? NO_IDS;
  const clipById = useMemo(
    () => new Map((board?.edl.clips ?? []).map((clip) => [clip.clip_id, clip])),
    [board],
  );
  // A video that has left the board no longer filters.
  const filterSourceId = board?.edl.sources.some((s) => s.source_id === clipFilter.sourceId)
    ? clipFilter.sourceId
    : '';
  const isFiltered = clipFilter.query.trim() !== '' || filterSourceId !== '';
  const shownIds = useMemo(
    () =>
      board && isFiltered
        ? filterBoardClipIds(board.edl, clipFilter.query, filterSourceId)
        : (board?.edl.sequence ?? NO_IDS),
    [board, isFiltered, clipFilter.query, filterSourceId],
  );
  // Only clips that are shown are chosen, so that nothing hidden gets deleted or changed.
  const chosenClipIds = selectedClipIds(selection, shownIds, selectedClipId);
  const chosenDurationMs = chosenClipIds.reduce((sum, id) => {
    const clip = clipById.get(id);
    return clip ? sum + Math.max(0, clip.out_ms - clip.in_ms) : sum;
  }, 0);
  const selectionContext = { order: shownIds, currentId: selectedClipId };
  const selectShown = () =>
    setSelection((prev) => selectionReducer(prev, { type: 'all' }, selectionContext));

  const showRow = (clipId: string) => {
    const row = document.querySelector<HTMLElement>(`[data-clip-id="${CSS.escape(clipId)}"]`);
    row?.scrollIntoView({ block: 'nearest' });
    // The focus follows, so that a screen reader names the clip and Enter opens the right one.
    if (row && document.activeElement?.closest('[role="grid"]')) {
      row.querySelector<HTMLElement>('.clip-title-btn')?.focus({ preventScroll: true });
    }
  };

  const pickClip = (clipId: string, how: ClipPick) => {
    if (how === 'open') {
      setSelection(NO_SELECTION);
      void selectClipForEdit(clipId);
      return;
    }
    setSelection((prev) =>
      selectionReducer(
        prev,
        { type: how === 'toggle' ? 'toggle' : 'extend_to', id: clipId },
        selectionContext,
      ),
    );
  };

  const selectByKey = (to: ClipStep, extend: boolean) => {
    if (extend) {
      const delta = to === 'next' ? 1 : -1;
      const next = selectionReducer(selection, { type: 'extend_by', delta }, selectionContext);
      setSelection(next);
      if (next.lead) showRow(next.lead);
      return;
    }
    setSelection(NO_SELECTION);
    const playback = boardPlaybackRef.current;
    if (playback?.isRunning() && (to === 'previous' || to === 'next')) {
      playback.dispatch({ type: to });
      const playing = playback.playingId();
      if (playing) showRow(playing);
      return;
    }
    const lead =
      selection.lead && shownIds.includes(selection.lead) ? selection.lead : selectedClipId;
    const id = stepClipId(shownIds, lead, to);
    if (!id) return;
    if (id !== selectedClipId) void selectClipForEdit(id);
    showRow(id);
  };

  /** `false` if the board has not changed. */
  const queueRemoval = (clipIds: readonly string[]): Promise<boolean> => {
    cancelPendingNudge();
    const removal = removalQueueRef.current.then(async () => {
      let isRemoved = false;
      try {
        await invoke('edl_apply_ops', {
          baseRev: boardRevRef.current,
          ops: clipIds.map((id) => ({ op: 'remove_clip', clip_id: id })),
        });
        isRemoved = true;
        setErrorCode(null);
      } catch (err: unknown) {
        setErrorCode(parseErrorCode(err));
      }
      await loadBoard();
      return isRemoved;
    });
    removalQueueRef.current = removal.then(() => {});
    return removal;
  };

  const removeClips = (clipIds: readonly string[]): Promise<boolean> => {
    if (clipIds.length === 0) return Promise.resolve(false);
    setSelection(NO_SELECTION);
    if (selectedClipId && clipIds.includes(selectedClipId)) {
      // The next one that is shown, if there is one.
      const next =
        clipAfterRemoval(shownIds, clipIds, selectedClipId) ??
        clipAfterRemoval(clipOrder, clipIds, selectedClipId);
      if (next) {
        void selectClipForEdit(next);
      } else {
        setSelectedClipId(null);
        setClipDraftRange(null);
      }
    }
    return queueRemoval(clipIds);
  };

  const deleteByKey = () => {
    const playback = boardPlaybackRef.current;
    const playing = playback?.playingId();
    if (playback && playing) {
      setSelection(NO_SELECTION);
      playback.dispatch({ type: 'removed' });
      void queueRemoval([playing]);
      return;
    }
    void removeClips(chosenClipIds);
  };

  const moveClips = (clipIds: readonly string[], direction: -1 | 1) => {
    const ops = moveBlockOps(clipOrder, clipIds, direction);
    if (ops.length > 0) void applyBoardOps(ops);
  };

  const duplicateClips = (clipIds: readonly string[]) => {
    if (!board) return;
    const room = MAX_BOARD_CLIPS - board.edl.clips.length;
    const { ops, leftOut } = duplicateClipOps(board.edl, clipIds, room);
    if (leftOut > 0) setBoardNotice(t.clipsLeftOut.replace('{n}', String(leftOut)));
    if (ops.length > 0) void applyBoardOps(ops);
  };

  const sortClips = () => {
    const clips = clipOrder.flatMap((id) => clipById.get(id) ?? []);
    const ops = sortBySourceAndTimeOps(clips);
    if (ops.length === 0) return;
    void applyBoardOps(ops).then((isSorted) => isSorted && setBoardNotice(t.boardSorted));
  };

  const sortClipsByDuration = () => {
    const clips = clipOrder.flatMap((id) => clipById.get(id) ?? []);
    const { ops, direction } = sortByDurationOps(clips);
    if (ops.length === 0) return;
    void applyBoardOps(ops).then(
      (isSorted) =>
        isSorted &&
        setBoardNotice(direction === 'asc' ? t.boardSortedShortest : t.boardSortedLongest),
    );
  };

  const reverseClips = () => {
    const ops = reverseOrderOps(clipOrder);
    if (ops.length === 0) return;
    if (boardPlaybackRef.current?.isRunning()) {
      boardPlaybackRef.current.stop();
      videoRef.current?.pause();
    }
    void applyBoardOps(ops).then((isReversed) => isReversed && setBoardNotice(t.boardReversed));
  };

  const adjustClips = async (plan: AdjustPlan) => {
    const openId = selectedClipIdRef.current;
    if (!(await applyBoardOps(plan.ops))) return false;
    setBoardNotice(adjustNotice(plan, t));
    // The open clip went into another one, which takes its place in the player.
    const keptId = openId && plan.joinedTo.get(openId);
    if (keptId) {
      const view = await loadBoard();
      if (view) void selectClipRef.current(keptId, undefined, view.edl);
    }
    return true;
  };

  const clearBoard = () => {
    setClipFilter(NO_BOARD_FILTER);
    void removeClips(clipOrder).then((isCleared) => isCleared && setBoardNotice(t.boardCleared));
  };

  /** Undo while the board plays ends playing and selects the clip that comes back. */
  const stepHistory = async (command: 'edl_undo' | 'edl_redo') => {
    cancelPendingNudge();
    setClipDraftRange(null);
    setBoardNotice(null);
    const playback = boardPlaybackRef.current;
    const isEndingRun = command === 'edl_undo' && Boolean(playback?.isRunning());
    if (isEndingRun) {
      playback?.stop();
      videoRef.current?.pause();
    }
    await removalQueueRef.current;
    const before = isEndingRun ? await loadBoard() : null;
    await invoke(command).catch(() => {});
    if (!before) return;
    const after = await loadBoard();
    const restored = after?.edl.sequence.find((id) => !before.edl.sequence.includes(id));
    if (after && restored) void selectClipRef.current(restored, undefined, after.edl);
  };

  boardActionsRef.current = {
    takes: (key) => (key === 'collapse_selection' ? selection.ids.length > 0 : shownIds.length > 0),
    select: selectByKey,
    selectAll: selectShown,
    collapse: () => setSelection(NO_SELECTION),
    deleteKey: deleteByKey,
    move: (direction) => {
      if (!isFiltered) moveClips(chosenClipIds, direction);
    },
    history: (command) => void stepHistory(command),
  };

  const dragClip = (draggedId: string) => {
    const seqSnapshot = clipOrder;
    let latestTarget: { clipId: string; after: boolean } | null = null;
    setDraggedClipId(draggedId);

    const onMove = (ev: PointerEvent) => {
      const rows = document.querySelectorAll<HTMLElement>('[data-clip-id]');
      let found: { clipId: string; after: boolean } | null = null;
      for (const row of rows) {
        const cid = row.dataset.clipId;
        if (!cid || cid === draggedId) continue;
        const rect = row.getBoundingClientRect();
        if (ev.clientY >= rect.top && ev.clientY <= rect.bottom) {
          found = { clipId: cid, after: ev.clientY > rect.top + rect.height / 2 };
          break;
        }
      }
      latestTarget = found;
      setDropTarget(found);
    };

    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      setDraggedClipId(null);
      setDropTarget(null);
      if (!latestTarget) return;
      const beforeId = reorderBeforeClipId(
        seqSnapshot,
        draggedId,
        latestTarget.clipId,
        latestTarget.after,
      );
      if (beforeId !== undefined) {
        void applyBoardOps([{ op: 'move_clip', clip_id: draggedId, before_clip_id: beforeId }]);
      }
    };

    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
  };

  const rowActionsRef = useRef<ClipRowActions | null>(null);
  rowActionsRef.current = {
    pick: pickClip,
    drag: dragClip,
    move: (clipId, direction) => moveClips([clipId], direction),
    duplicate: (clipId) => duplicateClips([clipId]),
    remove: (clipId) => void removeClips([clipId]),
  };
  const rowActions = useMemo<ClipRowActions>(
    () => ({
      pick: (clipId, how) => rowActionsRef.current?.pick(clipId, how),
      drag: (clipId) => rowActionsRef.current?.drag(clipId),
      move: (clipId, direction) => rowActionsRef.current?.move(clipId, direction),
      duplicate: (clipId) => rowActionsRef.current?.duplicate(clipId),
      remove: (clipId) => rowActionsRef.current?.remove(clipId),
    }),
    [],
  );

  const listEntriesFor = (clipIds: readonly string[]) => {
    if (!board) return [];
    const channelOf = (sourceKey: string) =>
      probedMap[sourceKey]?.channel ?? candidates.find((c) => c.source_key === sourceKey)?.channel;
    return clipListEntries(board.edl, clipIds, channelOf);
  };
  const clipListFor = (clipIds: readonly string[]) => clipListText(listEntriesFor(clipIds));

  const copyBoardText = (text: string, done: string) =>
    void navigator.clipboard.writeText(text).then(
      () => setBoardNotice(done),
      () => setErrorCode('INTERNAL_STATE_ERROR'),
    );

  const copyBoardTranscript = async () => {
    if (!board || clipOrder.length === 0) return;
    const cuesByKey: Record<string, readonly Cue[]> = {};
    if (selectedSourceKey && cues.length > 0) cuesByKey[selectedSourceKey] = cues;
    const uniqueKeys = [
      ...new Set(board.edl.sources.map((source) => `${source.platform}:${source.media_id}`)),
    ];
    await Promise.all(
      uniqueKeys.map(async (sourceKey) => {
        if (cuesByKey[sourceKey]) return;
        try {
          cuesByKey[sourceKey] = await invoke<Cue[]>('transcript_get', {
            sourceKey,
            lang: '',
            range: null,
          });
        } catch {
          // Source has no loaded transcript cached yet.
        }
      }),
    );
    const text = boardTranscriptText(board.edl, clipOrder, cuesByKey);
    if (!text) {
      setBoardNotice(t.boardTranscriptEmpty);
      return;
    }
    copyBoardText(text, t.boardTranscriptCopied);
  };

  const startExport = async (onlyClipIds?: readonly string[]) => {
    if (!board) return;
    // Taken now: the finished video belongs to the board as it was exported.
    const isJoined = board.edl.export.mode === 'composite';
    const list = isJoined ? clipListFor(onlyClipIds ?? clipOrder) : null;
    try {
      const { job_id } = await invoke<{ job_id: string }>('export_board', {
        idempotencyKey: `bd_${board.rev}_${Date.now()}`,
        baseRev: board.rev,
        ...(onlyClipIds && { onlyClipIds }),
      });
      if (list) setJobClipLists((prev) => keepNewest(prev, job_id, list, KEPT_CLIP_LISTS));
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  };

  const exportJob = boardBarJob(boardJobs, lastEndedJobId, dismissedJobId);
  const cancelJob = (jobId: string) => void invoke('job_cancel', { jobId });
  const revealOutput = (jobId: string) => void invoke('job_reveal_output', { jobId });
  const copyOutput = (jobId: string) =>
    invoke('job_copy_output', { jobId }).then(
      () => true,
      (err: unknown) => {
        setErrorCode(parseErrorCode(err));
        return false;
      },
    );
  const retryJob = async (jobId: string) => {
    // Before the call, so that an error of the new job is not cleared.
    setErrorCode(null);
    try {
      const retried = await invoke<{ job_id: string }>('job_retry_failed', {
        idempotencyKey: `retry_${jobId}_${Date.now()}`,
        jobId,
      });
      setJobClipLists((prev) => {
        const list = prev[jobId];
        return list ? keepNewest(prev, retried.job_id, list, KEPT_CLIP_LISTS) : prev;
      });
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  };
  const runFileCommand = (command: string, args?: Record<string, unknown>) =>
    void invoke(command, args).catch((err: unknown) => setErrorCode(parseErrorCode(err)));

  const compositeSettings =
    board?.edl.export.mode === 'composite' ? (board.edl.export.composite ?? null) : null;
  const isCompositePreviewActive = compositeSettings !== null && compositeFramePreview;
  const compositeAspectCss = useMemo(() => {
    if (!compositeSettings) return '16 / 9';
    if (compositeSettings.frame.kind === 'fixed') {
      return `${compositeSettings.frame.width} / ${compositeSettings.frame.height}`;
    }
    return '16 / 9';
  }, [compositeSettings]);
  const isPortraitComposite =
    compositeSettings?.frame.kind === 'fixed' &&
    (compositeSettings.frame.aspect === '9:16' || compositeSettings.frame.aspect === '4:5');

  const hasRemainingCoverage = Boolean(aiResult?.coverage?.some((cov) => cov.cumulative_pct < 99));
  const acceptAll =
    aiResult?.kind === 'segment_proposal' && (aiResult.proposals?.length ?? 0) >= 2
      ? buildAcceptProposalsOp(
          aiResult.request_id,
          aiResult.proposals ?? [],
          proposalEdits,
          board?.edl.clips.length ?? 0,
        )
      : null;

  /** Keeps the shown time, the loop and the parts of a long video in step with the player. */
  const followPlayback = (video: HTMLVideoElement, hasEnded = false) => {
    if (!selectedSource || pendingSeekMsRef.current !== null || isScrubbingRef.current) return;
    if (selectionPlayback.stopIfReached(video)) return;
    const ms = mediaOriginMs + Math.round(video.currentTime * 1000);
    setCurrentMs(ms);
    const loop =
      abLoop && !selectionPlayback.isActive() && !boardPlayback.isRunning() && activeClipRange
        ? { in_ms: activeClipRange.inMs, out_ms: activeClipRange.outMs }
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
    const jump = nextPlaybackJump(ms, previewWindow, selectedSource.duration_ms, loop);
    if (!jump) {
      // A file can end a little before the end point of the clip.
      if (hasEnded && video.ended && boardPlayback.isRunning() && selectionPlayback.isActive()) {
        selectionPlayback.cancel();
        boardPlayback.dispatch({ type: 'ended' });
      }
      return;
    }
    if (hasEnded || (ms >= jump.atMs && !video.paused)) {
      seekTo(jump.targetMs, true, true);
    } else if (
      !video.paused &&
      jump.window &&
      jump.atMs - ms <= NEXT_PREVIEW_LEAD_MS * playbackRate
    ) {
      nextPreview.prepare(selectedSource.source_key, jump.window, previewPath === 'proxy');
    }
  };

  const pasteTimes = (event: React.ClipboardEvent) =>
    pasteIntoTimeField(event, (nextIn, nextOut) => {
      setClipStartText(formatTime(nextIn));
      setClipEndText(formatTime(nextOut));
    });

  const timeField = (edge: 'in' | 'out', textValue: string) =>
    timeFieldProps(
      edge,
      parseTime(textValue),
      selectedSource?.duration_ms ?? 0,
      bootstrap.locale,
      setActiveHandle,
      nudge,
    );
  const startField = timeField('in', clipStartText);
  const endField = timeField('out', clipEndText);

  return (
    <main
      className={`shell drop-shell ${tab === 'board' ? 'shell-board' : ''}`}
      data-window="workbench"
      onDragOver={(event) => {
        if (
          tab === 'board' &&
          (event.dataTransfer.types.includes('text/uri-list') ||
            event.dataTransfer.types.includes('text/plain'))
        ) {
          event.preventDefault();
          if (!isDragOver) setIsDragOver(true);
        }
      }}
      onDragLeave={(event) => {
        if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
        setIsDragOver(false);
      }}
      onDrop={(event) => {
        if (tab !== 'board') return;
        event.preventDefault();
        setIsDragOver(false);
        const raw =
          event.dataTransfer.getData('text/uri-list') || event.dataTransfer.getData('text/plain');
        // All of them: the list says how many it leaves out.
        loadUrlList(extractDroppedUrls(raw, Number.MAX_SAFE_INTEGER));
      }}
    >
      {isDragOver && <div className="drop-overlay">{t.dropUrlOverlay}</div>}
      <header className="header-row wrap">
        <h1>{t.workbenchTitle}</h1>
        <div className="row wrap row-tight">
          <nav className="segmented" aria-label="Workbench navigation">
            {(
              [
                ['board', t.navBoard],
                ['onboarding', t.navOnboarding],
                ['settings', t.navSettings],
                ['doctor', t.navDoctor],
                ['about', t.navAbout],
              ] as const
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                className={`segmented-btn ${tab === id ? 'segmented-active' : ''}`}
                aria-current={tab === id ? 'page' : undefined}
                onClick={() => setTab(id)}
              >
                {label}
              </button>
            ))}
          </nav>
          <button
            type="button"
            className="btn-ghost btn-sm"
            title={`${t.shortcutsTitle} (?)`}
            aria-label={t.shortcutsTitle}
            onClick={() => setShowShortcuts(true)}
          >
            ?
          </button>
        </div>
      </header>

      {errorCode && (
        <ErrorAlert
          code={errorCode}
          locale={bootstrap.locale}
          isYtDlpOld={isYtDlpOld}
          t={t}
          onOpenDoctor={() => setTab('doctor')}
          onOpenGetStarted={() => setTab('onboarding')}
        />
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

      {tab === 'board' && (
        <div className="wb-grid">
          <div className="wb-stage">
            {boardCorrupted && (
              <section className="card">
                <div className="row wrap">
                  <button
                    type="button"
                    className="btn-primary"
                    onClick={async () => {
                      await invoke('edl_recover_board', { action: 'restore_backup' });
                      await loadBoard();
                    }}
                  >
                    {t.boardRestoreBackup}
                  </button>
                  <button
                    type="button"
                    className="btn-danger"
                    onClick={async () => {
                      await invoke('edl_recover_board', { action: 'start_fresh' });
                      await loadBoard();
                    }}
                  >
                    {t.boardStartFresh}
                  </button>
                </div>
              </section>
            )}

            <section className="card">
              <div className="header-row wrap">
                <fieldset className="segmented" aria-label={t.searchBtn}>
                  <button
                    type="button"
                    className={`segmented-btn ${sourceInputMode === 'search' ? 'segmented-active' : ''}`}
                    onClick={() => setSourceInputMode('search')}
                  >
                    {t.sourceModeSearch}
                  </button>
                  <button
                    type="button"
                    className={`segmented-btn ${sourceInputMode === 'urls' ? 'segmented-active' : ''}`}
                    onClick={() => setSourceInputMode('urls')}
                  >
                    {t.sourceModeUrls}
                  </button>
                </fieldset>
                {candidates.length > 0 && (
                  <div className="row row-tight">
                    <span className="muted mono">
                      {t.aiSelectedSources}: {aiSelectedKeys.length}
                    </span>
                    <button
                      type="button"
                      className="btn-sm"
                      onClick={() => void probeTopCandidates()}
                    >
                      {t.boardProbeAll}
                    </button>
                  </div>
                )}
              </div>

              {sourceInputMode === 'search' ? (
                <form
                  className="row wrap"
                  onSubmit={(event) => {
                    event.preventDefault();
                    void runSearchQueries([searchQuery]);
                  }}
                >
                  <input
                    className="grow"
                    value={searchQuery}
                    onChange={(event) => setSearchQuery(event.target.value)}
                    placeholder={t.searchPlaceholder}
                    aria-label={t.searchPlaceholder}
                  />
                  <button type="submit" className="btn-primary" disabled={!searchQuery.trim()}>
                    {t.searchBtn}
                  </button>
                  {bootstrap.ai_destination !== null && (
                    <button
                      type="button"
                      disabled={!searchQuery.trim()}
                      onClick={async () => {
                        try {
                          const prev = await invoke<AiPreview>('ai_preview_request', {
                            kind: 'search_plan',
                            intent: searchQuery.trim(),
                            scope: null,
                            excludeInspected: false,
                          });
                          setAiPreview(prev);
                          setErrorCode(null);
                        } catch (err: unknown) {
                          setErrorCode(parseErrorCode(err));
                        }
                      }}
                    >
                      {t.aiSearchPlanBtn}
                    </button>
                  )}
                </form>
              ) : (
                <div className="row wrap">
                  <textarea
                    className="url-textarea grow"
                    value={pasteUrlsText}
                    onChange={(e) => setPasteUrlsText(e.target.value)}
                    placeholder={t.boardPasteUrlsPlaceholder}
                    aria-label={t.boardPasteUrlsPlaceholder}
                  />
                  <button
                    type="button"
                    className="btn-primary"
                    disabled={!pasteUrlsText.trim()}
                    onClick={loadPastedUrls}
                  >
                    {t.boardAddUrls}
                  </button>
                </div>
              )}

              <LinkListStatus
                list={linkList.list}
                t={t}
                onStop={() => linkList.dispatch({ type: 'stop' })}
                onDismiss={() => linkList.dispatch({ type: 'dismiss_left_out' })}
                onRetryAllFailed={linkList.retryAllFailed}
              />

              {(candidates.length > 0 || linkList.list.rows.length > 0) && (
                <div className="wb-scroll-list">
                  {linkListEntries(linkList.list, candidates).map(({ link, video: cand }) => {
                    if (link) {
                      const token = linkList.pictures[link.url];
                      return (
                        <PendingLinkRow
                          key={`link_${link.id}`}
                          row={link}
                          picture={token && mediaUrlForToken(bootstrap.os, token)}
                          locale={bootstrap.locale}
                          t={t}
                          onRetry={() => linkList.dispatch({ type: 'retry', id: link.id })}
                          onRemove={() => linkList.dispatch({ type: 'remove', id: link.id })}
                        />
                      );
                    }
                    const isProbing = Boolean(probingKeys[cand.source_key]);
                    const statusLabel = isProbing
                      ? t.candidateStatusProbing
                      : cand.detail === 'ready'
                        ? t.candidateStatusReady
                        : cand.detail === 'failed'
                          ? t.candidateStatusFailed
                          : t.candidateStatusNone;
                    const statusTone =
                      cand.detail === 'ready'
                        ? 'badge-success'
                        : cand.detail === 'failed'
                          ? 'badge-danger'
                          : isProbing
                            ? 'badge-accent'
                            : '';
                    const thumbToken = cand.thumb_token ?? searchThumbs[cand.source_key];
                    const open = () => {
                      const existing = probedMap[cand.source_key];
                      if (existing) {
                        boardPlayback.stop();
                        setSelectedClipId(null);
                        setClipDraftRange(null);
                        void activateSource(existing, 0);
                      } else {
                        void probeCandidate(cand, true);
                      }
                    };
                    const byline = [
                      cand.channel,
                      cand.view_count === undefined
                        ? null
                        : t.viewCount.replace(
                            '{n}',
                            formatViewCount(cand.view_count, bootstrap.locale),
                          ),
                    ]
                      .filter(Boolean)
                      .join(' · ');
                    return (
                      <div key={cand.source_key} className="clip-row">
                        {cand.detail === 'ready' && (
                          <input
                            type="checkbox"
                            checked={aiSelectedKeys.includes(cand.source_key)}
                            aria-label={cand.title}
                            onChange={(e) => {
                              setAiSelectedKeys((prev) =>
                                e.target.checked
                                  ? [...prev, cand.source_key].slice(0, 10)
                                  : prev.filter((k) => k !== cand.source_key),
                              );
                            }}
                          />
                        )}
                        <button
                          type="button"
                          className="candidate-open"
                          disabled={isProbing}
                          onClick={open}
                        >
                          <span className="candidate-picture">
                            {thumbToken && (
                              <img
                                className="thumb-sm"
                                src={mediaUrlForToken(bootstrap.os, thumbToken)}
                                alt=""
                              />
                            )}
                          </span>
                          <span className="candidate-text">
                            <strong className="ellipsis" title={cand.title}>
                              {cand.title}
                            </strong>
                            {byline && <span className="muted ellipsis">{byline}</span>}
                          </span>
                        </button>
                        <span className="muted mono">
                          {cand.duration_ms ? formatDurationSeconds(cand.duration_ms) : '-'}
                        </span>
                        <span className={`badge ${statusTone}`}>{statusLabel}</span>
                        <button
                          type="button"
                          className="btn-sm"
                          disabled={isProbing}
                          onClick={open}
                        >
                          {t.probeSource}
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}
            </section>

            {aiPreview && (
              <section className="job-card">
                <div className="row wrap">
                  <span className="badge badge-accent">
                    {aiPreview.destination.provider}/{aiPreview.destination.model}
                  </span>
                  <span className="muted mono">~{aiPreview.est_tokens} tok</span>
                  {aiPreview.redaction_count > 0 && (
                    <span className="badge">redacted: {aiPreview.redaction_count}</span>
                  )}
                  {aiPreview.coverage.map((cov) => (
                    <span key={cov.source_key} className="muted mono">
                      {cov.source_key}: {Math.round(cov.cumulative_pct)}%
                    </span>
                  ))}
                </div>
                <pre className="preview-payload mono">
                  {aiPreview.payload_preview.slice(0, 600)}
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
                        setErrorCode(parseErrorCode(err));
                      }
                    }}
                  >
                    {t.aiSubmitBtn}
                  </button>
                  <button type="button" className="btn-sm" onClick={() => setAiPreview(null)}>
                    {t.cancel}
                  </button>
                </div>
              </section>
            )}

            {aiResult?.plan && (
              <section className="job-card">
                <div className="header-row wrap">
                  <strong>{aiResult.plan.queries.map((q) => q.q).join(' · ')}</strong>
                  <button
                    type="button"
                    className="btn-primary btn-sm"
                    onClick={() => {
                      const queries = aiResult.plan?.queries.map((q) => q.q) ?? [];
                      const terms = aiResult.plan?.terms.map((item) => item.t).join(' ') ?? '';
                      if (terms) setLocalTerm(terms);
                      void runSearchQueries(queries);
                    }}
                  >
                    {t.aiSearchPlanRun}
                  </button>
                </div>
              </section>
            )}

            {openingClip?.turn === openTurnRef.current && (
              <section className="loading-card" aria-busy="true">
                <strong className="ellipsis" title={openingClip.title}>
                  {openingClip.title}
                </strong>
                <span className="muted" role="status">
                  {t.probingSource}
                </span>
              </section>
            )}

            {selectedSource ? (
              <section className="card">
                <div className="header-row wrap">
                  <strong className="ellipsis grow" title={selectedSource.title}>
                    {selectedClip
                      ? `${t.boardPreviewTitle}: ${selectedSource.title}`
                      : selectedSource.title}
                  </strong>
                  <div className="row row-tight">
                    {previewPath === 'proxy' && (
                      <span className="badge">{t.previewProxyActive}</span>
                    )}
                    <span className="badge mono">{formatTime(selectedSource.duration_ms)}</span>
                  </div>
                </div>

                {previewLoading && <p className="muted">{t.previewLoading}</p>}

                {compositeSettings && (
                  <div className="header-row wrap">
                    <fieldset className="segmented" aria-label={t.previewCompositeFrame}>
                      <button
                        type="button"
                        className={`segmented-btn ${!compositeFramePreview ? 'segmented-active' : ''}`}
                        onClick={() => setCompositeFramePreview(false)}
                      >
                        {t.previewOriginalFrame}
                      </button>
                      <button
                        type="button"
                        className={`segmented-btn ${compositeFramePreview ? 'segmented-active' : ''}`}
                        onClick={() => setCompositeFramePreview(true)}
                      >
                        {t.previewCompositeFrame}
                      </button>
                    </fieldset>
                    {isCompositePreviewActive && isPortraitComposite && (
                      <button
                        type="button"
                        className={`pill-btn ${showSafeZone ? 'pill-active' : ''}`}
                        onClick={() => setShowSafeZone((prev) => !prev)}
                      >
                        {t.safeZoneToggle}
                      </button>
                    )}
                  </div>
                )}

                <div className={isCompositePreviewActive ? 'composite-stage' : undefined}>
                  <div
                    className={isCompositePreviewActive ? 'composite-frame' : 'crop-stage'}
                    style={
                      isCompositePreviewActive ? { aspectRatio: compositeAspectCss } : undefined
                    }
                  >
                    {isCompositePreviewActive &&
                      compositeSettings?.fit === 'blur_pad' &&
                      selectedSource.thumb_token && (
                        <div
                          className="composite-blur-bg"
                          aria-hidden="true"
                          style={{
                            backgroundImage: `url(${mediaUrlForToken(bootstrap.os, selectedSource.thumb_token)})`,
                          }}
                        />
                      )}
                    <video
                      ref={playerVolume.playerRef}
                      onVolumeChange={playerVolume.onVolumeChange}
                      className={
                        isCompositePreviewActive
                          ? `player-framed ${compositeSettings?.fit === 'crop_center' ? 'player-fit-cover' : 'player-fit-contain'}`
                          : 'player'
                      }
                      controls
                      src={previewToken ? mediaUrlForToken(bootstrap.os, previewToken) : undefined}
                      poster={
                        selectedSource.thumb_token
                          ? mediaUrlForToken(bootstrap.os, selectedSource.thumb_token)
                          : undefined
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
                          selectedSource.preview_tier !== 'L' ||
                          isTargetInPreviewWindow(target, previewWindow, selectedSource.duration_ms)
                        ) {
                          selectionPlayback.expectSeek(target);
                          event.currentTarget.currentTime = Math.max(
                            0,
                            (target - mediaOriginMs) / 1000,
                          );
                          pendingSeekMsRef.current = null;
                          if (playWhenLoadedRef.current) {
                            playWhenLoadedRef.current = false;
                            startPlaying(event.currentTarget);
                          }
                        }
                      }}
                      onError={() => {
                        if (selectedSource && previewPath === 'stream') {
                          notStreamableRef.current = selectedSource.source_key;
                          pendingSeekMsRef.current ??= currentMs;
                          playWhenLoadedRef.current ||= wasPlayingRef.current;
                          const target = pendingSeekMsRef.current;
                          void requestPreview(
                            selectedSource,
                            previewWindowForTarget(target, selectedSource.duration_ms),
                            false,
                          );
                          return;
                        }
                        if (selectedSource && previewToken && previewPath !== 'proxy') {
                          pendingSeekMsRef.current ??= currentMs;
                          void requestPreview(
                            selectedSource,
                            selectedSource.preview_tier === 'L'
                              ? (previewWindow ??
                                  previewWindowForTarget(mediaOriginMs, selectedSource.duration_ms))
                              : null,
                            true,
                          );
                        }
                      }}
                      onTimeUpdate={(event) => {
                        const video = event.currentTarget;
                        if (!video.paused && pendingSeekMsRef.current === null) {
                          boardPlayback.progress();
                        }
                        followPlayback(video);
                      }}
                    >
                      <track kind="captions" />
                    </video>
                    <ScenePicture
                      os={bootstrap.os}
                      t={t}
                      videoRef={videoRef}
                      pendingSeekMsRef={pendingSeekMsRef}
                      sourceKey={selectedSource.source_key}
                      mediaToken={previewToken}
                      sprites={storyboards}
                      atMs={currentMs}
                      isPreparing={previewLoading}
                      isScrubbingOutside={isScrubbingRef.current}
                      isPlaying={playing}
                      isCover={isCompositePreviewActive && compositeSettings?.fit === 'crop_center'}
                    />
                    {isCompositePreviewActive && isPortraitComposite && showSafeZone && (
                      <div className="safe-zone-overlay" aria-hidden="true">
                        <div className="safe-zone-top" />
                        <div className="safe-zone-bottom" />
                        <div className="safe-zone-right" />
                      </div>
                    )}
                  </div>
                </div>

                <TrimTimeline
                  ref={timelineRef}
                  key={selectedSource.source_key}
                  os={bootstrap.os}
                  durationMs={selectedSource.duration_ms}
                  currentMs={currentMs}
                  inMs={activeClipRange?.inMs ?? 0}
                  outMs={activeClipRange?.outMs ?? Math.min(selectedSource.duration_ms, 30_000)}
                  activeHandle={activeHandle}
                  maxClipMs={MAX_BOARD_CLIP_MS}
                  locale={bootstrap.locale}
                  onNudge={nudge}
                  heatmap={selectedSource.heatmap}
                  waveform={waveform}
                  chapters={selectedSource.chapters}
                  pins={sourcePins}
                  previewWindow={previewPath === 'stream' ? null : previewWindow}
                  storyboards={storyboards}
                  t={t}
                  onActiveHandleChange={setActiveHandle}
                  onSeek={seekTo}
                  onScrub={scrubTo}
                  onSkimEnd={endSkim}
                  onRangeChange={(nextIn, nextOut) =>
                    setClipDraftRange({ inMs: nextIn, outMs: nextOut })
                  }
                  onRangeCommit={(nextIn, nextOut) => {
                    if (selectedClip) {
                      commitClipRange(selectedClip.clip_id, nextIn, nextOut);
                    }
                  }}
                  onSetIn={() => {
                    if (!selectedSource) return;
                    const base = activeClipRange ?? {
                      inMs: 0,
                      outMs: Math.min(selectedSource.duration_ms, 30_000),
                    };
                    const nextIn = Math.round(currentMs);
                    if (base.outMs - nextIn >= 500 && base.outMs - nextIn <= MAX_BOARD_CLIP_MS) {
                      setActiveHandle('in');
                      setClipDraftRange({ inMs: nextIn, outMs: base.outMs });
                      if (selectedClip) commitClipRange(selectedClip.clip_id, nextIn, base.outMs);
                    }
                  }}
                  onSetOut={() => {
                    if (!selectedSource) return;
                    const base = activeClipRange ?? {
                      inMs: 0,
                      outMs: Math.min(selectedSource.duration_ms, 30_000),
                    };
                    const nextOut = Math.round(currentMs);
                    if (nextOut - base.inMs >= 500 && nextOut - base.inMs <= MAX_BOARD_CLIP_MS) {
                      setActiveHandle('out');
                      setClipDraftRange({ inMs: base.inMs, outMs: nextOut });
                      if (selectedClip) commitClipRange(selectedClip.clip_id, base.inMs, nextOut);
                    }
                  }}
                  onStepFrame={stepFrame}
                  onPlaySelection={() => playSelection(null)}
                  onSnapToPauses={snapToPauses}
                  keyNotice={splitMiss?.text ?? (sentences.isMissed ? t.sentenceNone : null)}
                />

                {sourcePins.length > 0 && (
                  <div className="row wrap row-tight">
                    <button
                      type="button"
                      className="pill-btn"
                      title={`${t.shortcutTogglePin} (K)`}
                      onClick={toggleCurrentPin}
                    >
                      {t.pinAddBtn} ({sourcePins.length})
                    </button>
                    {pinBoardClips.length > 0 && (
                      <AddClipsButton
                        {...boardAdd}
                        source={selectedSource}
                        clips={pinBoardClips}
                        label={t.pinsAddToBoard.replace('{n}', String(pinBoardClips.length))}
                        t={t}
                      />
                    )}
                    <button
                      type="button"
                      className="btn-ghost btn-sm"
                      onClick={() =>
                        setPinsBySource((prev) => ({
                          ...prev,
                          [selectedSource.source_key]: [],
                        }))
                      }
                    >
                      {t.pinsClear}
                    </button>
                  </div>
                )}

                <div className="row wrap">
                  <div className="row row-tight">
                    <label className="row row-tight">
                      <span className="field-label">{t.startTime}</span>
                      <TimeInput
                        {...startField}
                        title={t.timeInputHint}
                        value={clipStartText}
                        onText={setClipStartText}
                        onEdit={(text) => applyClipTimeEdit('in', text)}
                        onPaste={pasteTimes}
                        onBlur={applyTypedClipRange}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                            e.preventDefault();
                            applyTypedClipRange();
                          } else {
                            startField.onKeyDown(e);
                          }
                        }}
                      />
                    </label>
                    <span className="muted">–</span>
                    <label className="row row-tight">
                      <span className="field-label">{t.endTime}</span>
                      <TimeInput
                        {...endField}
                        title={t.timeInputHint}
                        value={clipEndText}
                        onText={setClipEndText}
                        onEdit={(text) => applyClipTimeEdit('out', text)}
                        onPaste={pasteTimes}
                        onBlur={applyTypedClipRange}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                            e.preventDefault();
                            applyTypedClipRange();
                          } else {
                            endField.onKeyDown(e);
                          }
                        }}
                      />
                    </label>
                  </div>
                  <label className="row row-tight">
                    <span className="field-label">{t.playbackRate}</span>
                    <select
                      className="select-sm"
                      value={playbackRate}
                      onChange={(event) =>
                        setPlaybackRate(Number(event.target.value) as PlaybackRate)
                      }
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
                    className={`pill-btn ${abLoop ? 'pill-active' : ''}`}
                    title={`${t.abLoop} (L)`}
                    onClick={toggleAbLoop}
                  >
                    {abLoop ? t.abLoopOn : t.abLoopOff}
                  </button>
                  {selectedClip && (
                    <button
                      type="button"
                      className="pill-btn"
                      title={
                        splitCheck.ok
                          ? `${t.splitClipBtn} (B)`
                          : splitBlockedText[splitCheck.reason]
                      }
                      disabled={!splitCheck.ok}
                      onClick={() => void splitAtPlayhead()}
                    >
                      {t.splitClipBtn}
                    </button>
                  )}
                  {pauseParts && pauseParts.parts.length >= 2 && (
                    <button
                      type="button"
                      className="pill-btn"
                      title={pausePlan?.ok ? undefined : t.removePausesBoardFull}
                      disabled={!pausePlan?.ok}
                      onClick={() => void removePauses()}
                    >
                      {t.removePausesBtn
                        .replace('{n}', String(pauseParts.parts.length))
                        .replace('{s}', (pauseParts.savedMs / 1000).toFixed(1))}
                    </button>
                  )}
                  {selectedClip ? (
                    <label className="row grow">
                      <span className="field-label">{t.boardClipLabel}</span>
                      <input
                        className="grow"
                        value={clipLabelDraft}
                        onChange={(e) => setClipLabelDraft(e.target.value)}
                        onBlur={() => {
                          if (clipLabelDraft !== selectedClip.label) {
                            void applyBoardOps([
                              {
                                op: 'set_clip_label',
                                clip_id: selectedClip.clip_id,
                                label: clipLabelDraft,
                              },
                            ]);
                          }
                        }}
                      />
                    </label>
                  ) : (
                    <button
                      type="button"
                      className="btn-primary"
                      onClick={() => {
                        const range = activeClipRange ?? {
                          inMs: 0,
                          outMs: Math.min(selectedSource.duration_ms, 30_000),
                        };
                        void applyBoardOps([
                          {
                            op: 'add_clip',
                            source: { source_key: selectedSource.source_key },
                            in_ms: range.inMs,
                            out_ms: range.outMs,
                            label: null,
                            before_clip_id: null,
                          },
                        ]);
                      }}
                    >
                      {t.sendToWorkbench}
                    </button>
                  )}
                  {chapterBoardClips.length > 0 && (
                    <AddClipsButton
                      {...boardAdd}
                      source={selectedSource}
                      clips={chapterBoardClips}
                      label={t.addChaptersToBoard.replace('{n}', String(chapterBoardClips.length))}
                      t={t}
                    />
                  )}
                </div>

                {(bootstrap.ai_destination !== null || aiResult?.kind === 'segment_proposal') && (
                  <fieldset className="segmented" aria-label={t.transcriptSection}>
                    <button
                      type="button"
                      className={`segmented-btn ${stageSubTab === 'transcript' ? 'segmented-active' : ''}`}
                      onClick={() => setStageSubTab('transcript')}
                    >
                      {t.stageTabTranscript}
                      {cues.length > 0 && ` (${cues.length})`}
                    </button>
                    <button
                      type="button"
                      className={`segmented-btn ${stageSubTab === 'ai' ? 'segmented-active' : ''}`}
                      onClick={() => setStageSubTab('ai')}
                    >
                      {t.stageTabAi}
                    </button>
                  </fieldset>
                )}

                {stageSubTab === 'ai' &&
                  (bootstrap.ai_destination !== null || aiResult?.kind === 'segment_proposal') && (
                    <div className="tool-list">
                      <div className="row wrap">
                        <input
                          className="grow"
                          value={aiIntent}
                          onChange={(event) => setAiIntent(event.target.value)}
                          placeholder={t.aiQuickPlaceholder}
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
                          <button
                            type="button"
                            className="btn-primary"
                            disabled={!aiIntent.trim()}
                            onClick={() => void requestSegmentAiPreview(false)}
                          >
                            {t.aiPreviewBtn}
                          </button>
                        )}
                      </div>

                      {aiResult && aiResult.kind === 'segment_proposal' && (
                        <div className="tool-list">
                          <div className="row wrap muted mono">
                            {aiResult.actual_usage && (
                              <span>
                                {t.aiActualUsage}: {aiResult.actual_usage.input}/
                                {aiResult.actual_usage.output}
                              </span>
                            )}
                            {aiResult.dropped_count > 0 && (
                              <span>
                                {t.aiDroppedCount}: {aiResult.dropped_count}
                              </span>
                            )}
                            {hasRemainingCoverage && (
                              <button
                                type="button"
                                className="btn-sm"
                                onClick={() => void requestSegmentAiPreview(true)}
                              >
                                {t.aiCheckMoreTranscript}
                              </button>
                            )}
                            {acceptAll && (
                              <button
                                type="button"
                                className="btn-sm"
                                disabled={!acceptAll.ok}
                                onClick={() => {
                                  if (acceptAll.ok) void applyBoardOps([acceptAll.op]);
                                }}
                              >
                                {t.aiAcceptAll.replace(
                                  '{n}',
                                  String(aiResult.proposals?.length ?? 0),
                                )}
                              </button>
                            )}
                            {acceptAll && !acceptAll.ok && (
                              <span className="warn">{t.aiAcceptAllBoardFull}</span>
                            )}
                          </div>
                          {!aiResult.proposals || aiResult.proposals.length === 0 ? (
                            <p className="muted">{t.aiNoProposals}</p>
                          ) : (
                            aiResult.proposals.map((prop) => {
                              const edit = proposalEdits[prop.proposal_id] ?? {
                                start: formatTime(prop.in_ms),
                                end: formatTime(prop.out_ms),
                              };
                              const editTime = (edge: 'in' | 'out', text: string) => {
                                const next = resolveTimeInput(text, {
                                  edge,
                                  inMs: parseTime(edit.start) ?? prop.in_ms,
                                  outMs: parseTime(edit.end) ?? prop.out_ms,
                                  durationMs:
                                    probedMap[prop.source_key]?.duration_ms ??
                                    Number.MAX_SAFE_INTEGER,
                                  maxClipMs: MAX_BOARD_CLIP_MS,
                                });
                                if (!next) return;
                                setProposalEdits((prev) => ({
                                  ...prev,
                                  [prop.proposal_id]: {
                                    start: formatTime(next.inMs),
                                    end: formatTime(next.outMs),
                                  },
                                }));
                              };
                              return (
                                <div key={prop.proposal_id} className="job-card">
                                  <div className="header-row wrap">
                                    <strong>{prop.label}</strong>
                                    <div className="row wrap">
                                      <span className="badge mono">
                                        {t.aiConfidenceLabel}: {Math.round(prop.confidence * 100)}%
                                      </span>
                                      {prop.weak_evidence && (
                                        <span className="warn">{t.aiWeakEvidence}</span>
                                      )}
                                    </div>
                                  </div>
                                  <p className="muted">{prop.reason}</p>
                                  <div className="row wrap">
                                    {prop.evidence.map((ev) => (
                                      <button
                                        key={`${prop.proposal_id}-${ev.at_ms}`}
                                        type="button"
                                        className="pill-btn mono"
                                        title={ev.text}
                                        onClick={() =>
                                          void jumpToSourceAt(prop.source_key, ev.at_ms)
                                        }
                                      >
                                        {formatTime(ev.at_ms)}
                                      </button>
                                    ))}
                                  </div>
                                  <div className="row wrap">
                                    <TimeInput
                                      className="mono time-input"
                                      title={t.timeInputHint}
                                      value={edit.start}
                                      aria-label={t.startTime}
                                      onText={(text) =>
                                        setProposalEdits((prev) => ({
                                          ...prev,
                                          [prop.proposal_id]: { ...edit, start: text },
                                        }))
                                      }
                                      onEdit={(text) => editTime('in', text)}
                                    />
                                    <TimeInput
                                      className="mono time-input"
                                      title={t.timeInputHint}
                                      value={edit.end}
                                      aria-label={t.endTime}
                                      onText={(text) =>
                                        setProposalEdits((prev) => ({
                                          ...prev,
                                          [prop.proposal_id]: { ...edit, end: text },
                                        }))
                                      }
                                      onEdit={(text) => editTime('out', text)}
                                    />
                                    <button
                                      type="button"
                                      className="btn-primary btn-sm"
                                      onClick={() => {
                                        const parsedIn = parseTime(edit.start);
                                        const parsedOut = parseTime(edit.end);
                                        const changed =
                                          parsedIn !== null &&
                                          parsedOut !== null &&
                                          (parsedIn !== prop.in_ms || parsedOut !== prop.out_ms);
                                        void applyBoardOps([
                                          {
                                            op: 'accept_proposal',
                                            request_id: aiResult.request_id,
                                            items: [
                                              {
                                                proposal_id: prop.proposal_id,
                                                user_range: changed
                                                  ? { in_ms: parsedIn, out_ms: parsedOut }
                                                  : null,
                                              },
                                            ],
                                          },
                                        ]);
                                      }}
                                    >
                                      {t.aiAcceptProposal}
                                    </button>
                                  </div>
                                </div>
                              );
                            })
                          )}
                        </div>
                      )}
                    </div>
                  )}

                {(stageSubTab === 'transcript' ||
                  (bootstrap.ai_destination === null && aiResult?.kind !== 'segment_proposal')) && (
                  <TranscriptPanel
                    cues={cues}
                    state={transcript.state}
                    locale={bootstrap.locale}
                    onRetry={() => void loadTranscript(selectedSource, transcriptLang)}
                    subtitles={selectedSource.subtitles}
                    selectedLang={transcriptLang}
                    currentMs={currentMs}
                    playing={playing}
                    durationMs={selectedSource.duration_ms}
                    inMs={effectiveInMs}
                    outMs={effectiveOutMs}
                    source={selectedSource}
                    boardAdd={boardAdd}
                    searchQuery={localTerm}
                    hits={hits}
                    rangeActionLabel={selectedClip ? t.transcriptSelectRange : t.sendToWorkbench}
                    t={t}
                    onSearchQueryChange={setLocalTerm}
                    onRunLocalSearch={async () => {
                      const foundHits = await invoke<Hit[]>('transcript_search_local', {
                        sourceKey: selectedSource.source_key,
                        terms: localTerm
                          .split(/\s+/)
                          .map((s) => s.trim())
                          .filter(Boolean),
                      });
                      setHits(foundHits);
                    }}
                    onSelectTrack={(lang) => {
                      setHits([]);
                      void loadTranscript(selectedSource, lang);
                    }}
                    onSeek={seekTo}
                    onSelectRange={(nextIn, nextOut) => {
                      if (selectedClip) {
                        setClipDraftRange({ inMs: nextIn, outMs: nextOut });
                        commitClipRange(selectedClip.clip_id, nextIn, nextOut);
                      } else {
                        void applyBoardOps([
                          {
                            op: 'add_clip',
                            source: { source_key: selectedSource.source_key },
                            in_ms: nextIn,
                            out_ms: nextOut,
                            label: null,
                            before_clip_id: null,
                          },
                        ]);
                      }
                    }}
                    onSetRangeStart={(nextIn) => {
                      const adjusted = adjustRangeBoundary(
                        effectiveInMs,
                        effectiveOutMs,
                        'in',
                        nextIn,
                        selectedSource.duration_ms,
                        MAX_BOARD_CLIP_MS,
                      );
                      if (!adjusted) return;
                      setActiveHandle('in');
                      setClipDraftRange(adjusted);
                      if (selectedClip) {
                        commitClipRange(selectedClip.clip_id, adjusted.inMs, adjusted.outMs);
                      }
                      seekTo(adjusted.inMs);
                    }}
                    onSetRangeEnd={(nextOut) => {
                      const adjusted = adjustRangeBoundary(
                        effectiveInMs,
                        effectiveOutMs,
                        'out',
                        nextOut,
                        selectedSource.duration_ms,
                        MAX_BOARD_CLIP_MS,
                      );
                      if (!adjusted) return;
                      setActiveHandle('out');
                      setClipDraftRange(adjusted);
                      if (selectedClip) {
                        commitClipRange(selectedClip.clip_id, adjusted.inMs, adjusted.outMs);
                      }
                      seekTo(adjusted.outMs);
                    }}
                    onSnapCurrentRange={
                      selectedClip
                        ? () => {
                            const base = activeClipRange ?? {
                              inMs: selectedClip.in_ms,
                              outMs: selectedClip.out_ms,
                            };
                            const snapped = snapRangeToCues(
                              cues,
                              base.inMs,
                              base.outMs,
                              selectedSource.duration_ms,
                              MAX_BOARD_CLIP_MS,
                            );
                            if (!snapped) return;
                            setClipDraftRange({ inMs: snapped.inMs, outMs: snapped.outMs });
                            commitClipRange(selectedClip.clip_id, snapped.inMs, snapped.outMs);
                          }
                        : undefined
                    }
                    onExportSrt={() =>
                      void invoke('transcript_export_srt', {
                        sourceKey: selectedSource.source_key,
                        lang: transcriptLang || null,
                        range: activeClipRange
                          ? { in_ms: activeClipRange.inMs, out_ms: activeClipRange.outMs }
                          : null,
                      }).catch((err: unknown) => setErrorCode(parseErrorCode(err)))
                    }
                  />
                )}
              </section>
            ) : (
              <section className="empty-state">
                <h2>{t.boardPreviewTitle}</h2>
                <p className="muted">
                  {board && board.edl.sequence.length > 0
                    ? t.boardSelectClipHint
                    : t.boardClipsEmpty}
                </p>
              </section>
            )}
          </div>

          <BoardRail
            clips={{
              os: bootstrap.os,
              t,
              edl: board?.edl ?? null,
              labelContext,
              totalMs: totalBoardDurationMs,
              run: boardRun ? { index: boardRun.index, count: boardRun.clips.length } : null,
              chosenIds: chosenClipIds,
              chosenDurationMs,
              filter: { query: clipFilter.query, sourceId: filterSourceId },
              isFiltered,
              shownIds,
              onFilterChange: setClipFilter,
              onSelectShown: selectShown,
              currentClipId: selectedClipId,
              draggedClipId,
              dropTarget,
              rowActions,
              pictures: clipPictures,
              thumbTokenOf: thumbTokenForSourceKey,
              notice: boardNotice,
              onTogglePlay: toggleBoardPlayback,
              onUndo: () => void stepHistory('edl_undo'),
              onRedo: () => void stepHistory('edl_redo'),
              onSort: sortClips,
              onSortByDuration: sortClipsByDuration,
              onReverse: reverseClips,
              onAdjust: adjustClips,
              onClear: clearBoard,
              onDeleteChosen: () => void removeClips(chosenClipIds),
              onDuplicateChosen: () => duplicateClips(chosenClipIds),
              onSaveChosen: () => void startExport(chosenClipIds),
              onSelectNone: () => setSelection(NO_SELECTION),
              onSaveProject: () => runFileCommand('edl_export_file'),
              onLoadProject: () => runFileCommand('edl_import_file'),
              onExportFcpxml: () => runFileCommand('edl_export_nle', { format: 'fcpxml' }),
              onExportSrt: () => runFileCommand('edl_export_nle', { format: 'srt' }),
              onExportVtt: () => runFileCommand('edl_export_nle', { format: 'vtt' }),
              onExportCsv: () => runFileCommand('edl_export_nle', { format: 'csv' }),
              onExportEdl: () => runFileCommand('edl_export_nle', { format: 'edl' }),
              onExportOtio: () => runFileCommand('edl_export_nle', { format: 'otio' }),
              onCopyList: () => copyBoardText(clipListFor(clipOrder), t.clipListCopied),
              onCopyChapters: () =>
                copyBoardText(chaptersText(listEntriesFor(clipOrder)), t.chaptersCopied),
              onCopyNotes: () =>
                copyBoardText(markdownNotesText(listEntriesFor(clipOrder)), t.markdownNotesCopied),
              onCopyBoardTranscript: () => void copyBoardTranscript(),
            }}
            settings={
              board && {
                t,
                edl: board.edl,
                probedByKey: probedMap,
                value: board.edl.export,
                clipCount: board.edl.sequence.length,
                totalMs: totalBoardDurationMs,
                firstClipSourceEdge,
                isOpen: isExportOpen,
                onOpenChange: setIsExportOpen,
                onChange: (next) => void applyBoardOps([{ op: 'set_export', export: next }]),
              }
            }
            exportBar={
              board && {
                locale: bootstrap.locale,
                t,
                job: exportJob,
                progress: exportJob ? (jobProgressById[exportJob.job.job_id] ?? null) : null,
                canExport: board.edl.sequence.length > 0,
                onExport: () => void startExport(),
                onCancel: cancelJob,
                onReveal: revealOutput,
                onCopy: copyOutput,
                onRetry: retryJob,
                onDismiss: setDismissedJobId,
              }
            }
            jobs={{
              jobs: visibleJobs(boardJobs, dismissedJobIds),
              onClearFinished: () =>
                setDismissedJobIds((prev) => new Set([...prev, ...finishedJobIds(boardJobs)])),
              progressById: jobProgressById,
              clipLists: jobClipLists,
              locale: bootstrap.locale,
              t,
              onCancel: cancelJob,
              onReveal: revealOutput,
              onCopy: copyOutput,
              onRetryFailed: retryJob,
            }}
          />
        </div>
      )}

      {tab === 'onboarding' && (
        <GetStartedPage
          bootstrap={bootstrap}
          t={t}
          onError={setErrorCode}
          onCompleted={() => setTab('doctor')}
        />
      )}
      {tab === 'settings' && (
        <SettingsPage
          bootstrap={bootstrap}
          t={t}
          onError={setErrorCode}
          onToolSettingsChanged={rescan}
        />
      )}
      {tab === 'doctor' && (
        <ToolsPage
          bootstrap={bootstrap}
          t={t}
          onError={setErrorCode}
          tools={tools}
          features={features}
          isScanning={isScanning}
          onScan={() => void scan()}
          onScanIfUnknown={scanIfUnknown}
        />
      )}
      {tab === 'about' && <AboutPage bootstrap={bootstrap} t={t} onError={setErrorCode} />}

      <JobAnnouncer jobs={boardJobs} locale={bootstrap.locale} t={t} />

      <ShortcutsModal
        open={showShortcuts}
        scope="workbench"
        os={bootstrap.os}
        globalShortcut={bootstrap.shortcut_global}
        t={t}
        onClose={() => setShowShortcuts(false)}
      />
    </main>
  );
}
