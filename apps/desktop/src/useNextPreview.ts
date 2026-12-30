import {
  isTargetInPreviewWindow,
  type JobSummary,
  type PreviewWindow,
  previewWindowForTarget,
  type SourceInfo,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useMemo, useRef } from 'react';

export interface PreviewReadyEvent {
  job_id?: string;
  source_key: string;
  media_token: string;
  /** `stream`: all of a long video, fetched as it plays. */
  path: 'native' | 'proxy' | 'stream';
  window?: PreviewWindow | null;
  media_origin_ms: number;
}

export interface PreviewWaveformEvent {
  job_id?: string;
  source_key: string;
  start_ms: number;
  end_ms: number;
  peaks: number[];
  silences: { start_ms: number; end_ms: number }[];
}

export interface NextPreview {
  sourceKey: string;
  /** `null` for all of a short video. */
  window: PreviewWindow | null;
  /** `null` until the command has answered. */
  jobId: string | null;
  ready: PreviewReadyEvent | null;
  waveform: PreviewWaveformEvent | null;
  hasFailed: boolean;
}

/** Holds what plays next, while something else still plays. */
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
    (sourceKey: string, window: PreviewWindow | null, forceProxy: boolean) => {
      const current = nextRef.current;
      if (
        current?.sourceKey === sourceKey &&
        current.window?.in_ms === window?.in_ms &&
        current.window?.out_ms === window?.out_ms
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
      if (window && !isTargetInPreviewWindow(targetMs, window, durationMs)) return null;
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
      const { window } = next;
      if (window && !isTargetInPreviewWindow(window.in_ms, payload.window ?? null)) return;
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

const WAVEFORM_DELAY_MS = 600;

/** A streamed video has no file to draw the sound from, so where the player rests, a part is
 * downloaded in the background. `waveformJobIdRef` then names the job whose waveform is shown. */
export function useStreamWaveform(
  source: SourceInfo | null | undefined,
  isResting: boolean,
  currentMs: number,
  waveformJobIdRef: { current: string | null },
) {
  const askedRef = useRef<{ key: string; window: PreviewWindow; jobId: string | null } | null>(
    null,
  );

  useEffect(() => {
    if (askedRef.current && askedRef.current.key !== source?.source_key) {
      const { jobId } = askedRef.current;
      askedRef.current = null;
      if (jobId) void invoke('job_cancel', { jobId });
    }
    if (!source || !isResting) return;
    const { source_key: key, duration_ms: durationMs } = source;
    const before = askedRef.current;
    if (
      before?.key === key &&
      before.jobId === waveformJobIdRef.current &&
      isTargetInPreviewWindow(currentMs, before.window, durationMs)
    ) {
      return;
    }
    const window = previewWindowForTarget(currentMs, durationMs);
    if (!window) return;
    const timer = setTimeout(() => {
      if (before?.jobId) void invoke('job_cancel', { jobId: before.jobId });
      const asked = { key, window, jobId: null as string | null };
      askedRef.current = asked;
      waveformJobIdRef.current = null;
      invoke<string>('prepare_preview', { sourceKey: key, windowRange: window, forceProxy: false })
        .then((jobId) => {
          if (askedRef.current === asked && waveformJobIdRef.current === null) {
            asked.jobId = jobId;
            waveformJobIdRef.current = jobId;
          } else {
            void invoke('job_cancel', { jobId });
          }
        })
        // Without a waveform everything else still works.
        .catch(() => {});
    }, WAVEFORM_DELAY_MS);
    return () => clearTimeout(timer);
  }, [source, isResting, currentMs, waveformJobIdRef]);
}

/** A pause or another video that comes before the first frame rejects `play()`: not an error. */
export function startPlaying(video: HTMLVideoElement): void {
  video.play().catch(() => {});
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
