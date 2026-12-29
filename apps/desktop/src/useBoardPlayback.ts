import {
  type BoardRun,
  type BoardRunClip,
  type BoardRunEvent,
  nextBoardStep,
} from '@ask2clip/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

/** A clip that shows no progress for this long is skipped. */
const STALL_TIMEOUT_MS = 30_000;
/** Preparing a preview cancels the waveform of the one before, so that one gets this long. */
const WAVEFORM_GRACE_MS = 2000;

export interface BoardPlaybackContext {
  /** The board as it is now, in its order. */
  clips: readonly BoardRunClip[];
  isVisible: boolean;
  selectedClipId: string | null;
  draftRange: { inMs: number; outMs: number } | null;
  isPlaying: boolean;
  hasWaveform: boolean;
  selectionPlayback: {
    start(fromMs: number, toMs: number): void;
    cancel(): void;
    isActive(): boolean;
  };
  /** `true` once the player holds the video of this clip. */
  isPlayerOf: (clipId: string) => boolean;
  /** Selects, loads and plays the clip. `false` if it cannot be loaded. */
  load: (clipId: string, isCurrent: () => boolean) => Promise<boolean>;
  /** Drops a load that did not lead to playing. */
  abandonLoad: () => void;
  prepare: (clipId: string, isCurrent: () => boolean) => void;
  /** Silences the clip that plays, before a jump within the board or after a removal. */
  interrupt: () => void;
  /** The last clip of the run was removed. `clipId` is the one before it. */
  onLastRemoved: (clipId: string | null) => void;
  onEnd: () => void;
  onTimeout: () => void;
}

/** Plays the clips of the board one after the other. `nextBoardStep` decides what comes next. */
export function useBoardPlayback(context: BoardPlaybackContext) {
  // Timers, the frame loop and event handlers outlive the render in which they began.
  const contextRef = useRef(context);
  contextRef.current = context;
  const [run, setRun] = useState<BoardRun | null>(null);
  const runRef = useRef<BoardRun | null>(null);
  const watchdogRef = useRef<number | undefined>(undefined);
  /** The step whose end point the player already watches. */
  const armedRef = useRef<BoardRun | null>(null);

  const controls = useMemo(() => {
    const dispatch = (event: BoardRunEvent) => {
      const before = runRef.current;
      const step = nextBoardStep(before, event);
      if (step.run === before) return;
      runRef.current = step.run;
      setRun(step.run);
      window.clearTimeout(watchdogRef.current);
      const current = step.run;
      if (event.type === 'next' || event.type === 'previous' || event.type === 'removed') {
        contextRef.current.interrupt();
      }
      if (!current || !step.playId) {
        // After the last clip the player stays where it stopped.
        if (event.type === 'stop' || event.type === 'board') {
          contextRef.current.selectionPlayback.cancel();
        }
        contextRef.current.onEnd();
        if (event.type === 'removed') contextRef.current.onLastRemoved(step.selectId ?? null);
        return;
      }
      watch();
      const isCurrent = () => runRef.current === current;
      void contextRef.current.load(step.playId, isCurrent).then((isLoaded) => {
        if (!isLoaded && isCurrent()) fail();
      });
    };
    const fail = () => {
      if (!runRef.current) return;
      contextRef.current.abandonLoad();
      dispatch({ type: 'failed' });
    };
    const watch = () => {
      window.clearTimeout(watchdogRef.current);
      watchdogRef.current = window.setTimeout(() => {
        contextRef.current.onTimeout();
        fail();
      }, STALL_TIMEOUT_MS);
    };
    return {
      dispatch,
      fail,
      stop: () => dispatch({ type: 'stop' }),
      isRunning: () => runRef.current !== null,
      /** The clip of the run, also before the workbench shows it. */
      playingId: () => runRef.current?.clips[runRef.current.index]?.id ?? null,
      /** Call when the player has moved on. */
      progress() {
        if (runRef.current && contextRef.current.selectionPlayback.isActive()) watch();
      },
    };
  }, []);

  const {
    clips,
    isVisible,
    selectedClipId,
    draftRange,
    isPlaying,
    hasWaveform,
    selectionPlayback,
  } = context;

  useEffect(() => controls.dispatch({ type: 'board', clips }), [clips, controls]);

  // What the user changes in the workbench ends the run.
  useEffect(() => {
    if (!run) return;
    const clip = run.clips[run.index];
    const isSameRange =
      !draftRange || (draftRange.inMs === clip?.in_ms && draftRange.outMs === clip.out_ms);
    if (!isVisible || selectedClipId !== clip?.id || !isSameRange) controls.stop();
  }, [controls, draftRange, isVisible, run, selectedClipId]);

  useEffect(() => {
    // The effect above may just have ended the run, which `run` of this render does not show yet.
    if (!run || run !== runRef.current || armedRef.current === run) return;
    const clip = run.clips[run.index];
    if (!clip || !contextRef.current.isPlayerOf(clip.id)) return;
    armedRef.current = run;
    selectionPlayback.start(clip.in_ms, clip.out_ms);
  });

  useEffect(() => {
    const next = run?.clips[run.index + 1];
    if (!next || !isPlaying) return;
    const timer = window.setTimeout(
      () => contextRef.current.prepare(next.id, () => runRef.current === run),
      hasWaveform ? 0 : WAVEFORM_GRACE_MS,
    );
    return () => window.clearTimeout(timer);
  }, [hasWaveform, isPlaying, run]);

  // A closed window is only hidden, and would go on to the next clip.
  useEffect(() => {
    const unlisten = listen('tauri://close-requested', () => controls.stop());
    return () => void unlisten.then((stop) => stop());
  }, [controls]);

  const clearWatchdog = useCallback(() => window.clearTimeout(watchdogRef.current), []);
  useEffect(() => clearWatchdog, [clearWatchdog]);

  return { run, ...controls };
}
