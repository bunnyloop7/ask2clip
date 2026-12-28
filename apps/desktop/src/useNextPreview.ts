import { isTargetInPreviewWindow, type JobSummary, type PreviewWindow } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useMemo, useRef } from 'react';

export interface PreviewReadyEvent {
  job_id?: string;
  source_key: string;
  media_token: string;
  path: 'native' | 'proxy';
  window?: PreviewWindow | null;
  media_origin_ms: number;
}

export interface PreviewWaveformEvent {
  job_id?: string;
  source_key: string;
  start_ms: number;
  end_ms: number;
  peaks: number[];
}

export interface NextPreview {
  sourceKey: string;
  window: PreviewWindow;
  /** `null` until the command has answered. */
  jobId: string | null;
  ready: PreviewReadyEvent | null;
  waveform: PreviewWaveformEvent | null;
  hasFailed: boolean;
}

/** Holds the part of a long video that plays next, while the current part still plays. */
export function useNextPreview() {
  const nextRef = useRef<NextPreview | null>(null);

  const drop = useCallback(() => {
    const next = nextRef.current;
    nextRef.current = null;
    if (next?.jobId && !next.ready && !next.hasFailed) {
      void invoke('job_cancel', { jobId: next.jobId });
    }
  }, []);

  /** Does nothing if the same part is there or on its way, or if it failed before. */
  const prepare = useCallback(
    (sourceKey: string, window: PreviewWindow, forceProxy: boolean) => {
      const current = nextRef.current;
      if (
        current?.sourceKey === sourceKey &&
        current.window.in_ms === window.in_ms &&
        current.window.out_ms === window.out_ms
      ) {
        return;
      }
      drop();
      const next: NextPreview = {
        sourceKey,
        window,
        jobId: null,
        ready: null,
        waveform: null,
        hasFailed: false,
      };
      nextRef.current = next;
      invoke<string>('prepare_preview', { sourceKey, windowRange: window, forceProxy })
        .then((jobId) => {
          next.jobId = jobId;
          if (nextRef.current !== next && !next.ready) void invoke('job_cancel', { jobId });
        })
        .catch(() => {
          next.hasFailed = true;
        });
    },
    [drop],
  );

  /** Hands over the part with `targetMs`, ready or still on its way. The caller owns it then. */
  const take = useCallback(
    (sourceKey: string, targetMs: number, durationMs: number): NextPreview | null => {
      const next = nextRef.current;
      if (!next || next.sourceKey !== sourceKey || next.hasFailed) return null;
      if (!next.ready && !next.jobId) return null;
      const window = next.ready?.window ?? next.window;
      if (!isTargetInPreviewWindow(targetMs, window, durationMs)) return null;
      nextRef.current = null;
      return next;
    },
    [],
  );

  useEffect(() => {
    const isFor = (next: NextPreview, event: PreviewReadyEvent | PreviewWaveformEvent) =>
      event.source_key === next.sourceKey && (!next.jobId || event.job_id === next.jobId);
    const unlistenReady = listen<PreviewReadyEvent>('preview://ready', ({ payload }) => {
      const next = nextRef.current;
      if (!next || next.ready || !isFor(next, payload)) return;
      if (!payload.window || !isTargetInPreviewWindow(next.window.in_ms, payload.window)) return;
      next.ready = payload;
    });
    const unlistenWaveform = listen<PreviewWaveformEvent>('preview://waveform', ({ payload }) => {
      const next = nextRef.current;
      if (next?.ready && payload.job_id === next.ready.job_id) next.waveform = payload;
    });
    const unlistenJob = listen<JobSummary>('job://state', ({ payload }) => {
      const next = nextRef.current;
      if (
        next?.jobId === payload.job_id &&
        ['FAILED', 'CANCELLED', 'ROLLBACK_INCOMPLETE'].includes(payload.state)
      ) {
        next.hasFailed = true;
      }
    });
    return () => {
      for (const unlisten of [unlistenReady, unlistenWaveform, unlistenJob]) {
        void unlisten.then((stop) => stop());
      }
      drop();
    };
  }, [drop]);

  return useMemo(() => ({ drop, prepare, take }), [drop, prepare, take]);
}

/** A closed window is only hidden, and would play on where nobody can stop it. */
export function usePauseOnClose(
  videoRef: { readonly current: HTMLVideoElement | null },
  playWhenLoadedRef: { current: boolean },
) {
  useEffect(() => {
    const unlisten = listen('tauri://close-requested', () => {
      playWhenLoadedRef.current = false;
      videoRef.current?.pause();
    });
    return () => void unlisten.then((stop) => stop());
  }, [videoRef, playWhenLoadedRef]);
}
