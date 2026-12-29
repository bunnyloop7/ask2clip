import {
  type Cue,
  type JobSummary,
  type SourceInfo,
  transcriptJobOutcome,
  watchJobEnd,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useRef, useState } from 'react';

export type TranscriptState =
  /** Nothing has been asked for. */
  | { status: 'idle' }
  | { status: 'loading' }
  | { status: 'ready' }
  | { status: 'none' }
  | { status: 'failed'; code: string };

function errorCodeOf(err: unknown): string {
  return typeof err === 'object' && err !== null && 'code' in err
    ? String(err.code)
    : 'INTERNAL_STATE_ERROR';
}

/** The captions of the video that was asked for last, fetched when they are not cached. */
export function useTranscript() {
  const [cues, setCues] = useState<Cue[]>([]);
  const [lang, setLang] = useState('');
  const [state, setState] = useState<TranscriptState>({ status: 'idle' });
  /** Counts the requests, so that the answer for an older video or track is ignored. */
  const turnRef = useRef(0);
  const watchRef = useRef<ReturnType<typeof watchJobEnd> | null>(null);

  useEffect(() => {
    const unlisten = listen<JobSummary>('job://state', (event) => {
      if (event.payload.kind === 'transcripts') watchRef.current?.seen(event.payload);
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  const reset = useCallback(() => {
    turnRef.current += 1;
    setCues([]);
    setState({ status: 'idle' });
  }, []);

  const load = useCallback(async (info: SourceInfo, langOverride?: string) => {
    turnRef.current += 1;
    const turn = turnRef.current;
    const target = langOverride ?? info.subtitles[0]?.lang ?? '';
    setLang(target);
    setCues([]);
    setState({ status: 'loading' });
    const read = () =>
      invoke<Cue[]>('transcript_get', {
        sourceKey: info.source_key,
        lang: target,
        range: null,
      });
    const show = (loaded: Cue[]) => {
      if (turnRef.current !== turn) return;
      setCues(loaded);
      setState({ status: 'ready' });
    };
    const fail = (err: unknown) => {
      if (turnRef.current === turn) setState({ status: 'failed', code: errorCodeOf(err) });
    };
    try {
      show(await read());
      return;
    } catch {
      // Not cached yet.
    }
    if (turnRef.current !== turn) return;
    if (info.subtitles.length === 0) {
      setState({ status: 'none' });
      return;
    }
    const watch = watchJobEnd((job) => {
      if (turnRef.current !== turn) return;
      const outcome = transcriptJobOutcome(job);
      if (outcome.status === 'ready') void read().then(show, fail);
      else setState(outcome);
    });
    watchRef.current = watch;
    try {
      watch.expect(
        await invoke<string>('fetch_transcripts', {
          items: [{ source_key: info.source_key, lang: target || null }],
        }),
      );
    } catch (err: unknown) {
      fail(err);
    }
  }, []);

  return { cues, lang, state, load, reset };
}
