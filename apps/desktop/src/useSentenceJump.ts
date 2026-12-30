import { type Cue, pauseSpeechStarts, sentenceStartFrom, type TimeSpan } from '@ask2clip/core';
import { useCallback, useEffect, useState } from 'react';

const NOTICE_MS = 3_500;

/** `cues` are the loaded captions; without any, the pauses of the loaded sound stand in. */
export function useSentenceJump(
  cues: readonly Cue[],
  waveform: (TimeSpan & { silences: readonly TimeSpan[] }) | null,
  seekTo: (ms: number) => void,
  sourceKey: string | null | undefined,
) {
  /** A new object for every miss, so that the notice stays for its full time again. */
  const [miss, setMiss] = useState<{ sourceKey: typeof sourceKey } | null>(null);

  useEffect(() => {
    if (!miss) return;
    const timer = window.setTimeout(() => setMiss(null), NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [miss]);

  const jump = useCallback(
    (fromMs: number, direction: -1 | 1) => {
      if (!sourceKey) return;
      const starts =
        cues.length > 0
          ? cues.map((cue) => cue.start_ms)
          : waveform
            ? pauseSpeechStarts(waveform.silences, waveform)
            : [];
      const target = sentenceStartFrom(starts, fromMs, direction);
      setMiss(target === null ? { sourceKey } : null);
      if (target !== null) seekTo(target);
    },
    [cues, seekTo, sourceKey, waveform],
  );

  return { jump, isMissed: miss !== null && miss.sourceKey === sourceKey };
}
