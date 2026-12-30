import {
  type MessageCatalog,
  type NewBoardClip,
  pastedTimeRanges,
  rangeClips,
  type SourceInfo,
  type TimeRange,
} from '@ask2clip/core';
import { useCallback, useEffect, useRef, useState } from 'react';
import { addClipsToBoard, type BoardAddHandlers } from './AddClipsButton';

const RESULT_MS = 3_000;
const TEXT_FIELDS =
  'input:not([type="checkbox"]):not([type="radio"]):not([type="range"]), textarea, [contenteditable]';

export interface PastedRanges {
  id: number;
  source: SourceInfo;
  clips: readonly NewBoardClip[];
}

/**
 * The ranges pasted for the open video that wait for a yes. Pastes outside of text fields are taken
 * while there is a video.
 */
export function usePastedRanges(source: SourceInfo | null) {
  const [pasted, setPasted] = useState<PastedRanges | null>(null);
  const idRef = useRef(0);

  const offer = useCallback(
    (ranges: readonly TimeRange[]) => {
      if (!source) return;
      const clips = rangeClips(ranges, source.duration_ms);
      idRef.current += 1;
      setPasted(clips.length > 0 ? { id: idRef.current, source, clips } : null);
    },
    [source],
  );

  useEffect(() => {
    if (!source) return;
    const onPaste = (event: ClipboardEvent) => {
      if (event.target instanceof Element && event.target.closest(TEXT_FIELDS)) return;
      const text = event.clipboardData?.getData('text/plain') ?? '';
      const ranges = pastedTimeRanges(text, source.duration_ms);
      if (ranges.length === 0) return;
      event.preventDefault();
      offer(ranges);
    };
    window.addEventListener('paste', onPaste);
    return () => window.removeEventListener('paste', onPaste);
  }, [offer, source]);

  /** An older bar must not close a newer one. */
  const dismiss = useCallback((id: number) => {
    setPasted((current) => (current?.id === id ? null : current));
  }, []);

  return {
    pasted: pasted && pasted.source.source_key === source?.source_key ? pasted : null,
    offer,
    dismiss,
  };
}

/** A time field takes the only range of a pasted text. More of them go to `offerMany`. */
export function pasteIntoTimeField(
  event: React.ClipboardEvent,
  setRange: (inMs: number, outMs: number) => void,
  offerMany?: (ranges: readonly TimeRange[]) => void,
): void {
  const ranges = pastedTimeRanges(event.clipboardData.getData('text/plain'));
  const [first] = ranges;
  if (!first || (ranges.length > 1 && !offerMany)) return;
  event.preventDefault();
  if (ranges.length === 1) setRange(first.inMs, first.outMs);
  else offerMany?.(ranges);
}

interface PastedRangesBarProps extends BoardAddHandlers {
  pasted: PastedRanges;
  t: MessageCatalog;
  onDismiss: (id: number) => void;
}

/** Give it `key={pasted.id}`, so that a newer paste starts afresh. */
export function PastedRangesBar({
  pasted,
  t,
  onDismiss,
  onAdded,
  onError,
  enqueue,
}: PastedRangesBarProps) {
  const [result, setResult] = useState<string | null>(null);
  const busyRef = useRef(false);
  const { id, source, clips } = pasted;

  const add = async () => {
    try {
      const message = await addClipsToBoard(source, clips, t);
      if (message === null) return;
      if (onAdded) {
        onAdded(message);
        onDismiss(id);
      } else {
        setResult(message);
        window.setTimeout(() => onDismiss(id), RESULT_MS);
      }
    } catch (err: unknown) {
      onError(err);
      onDismiss(id);
    }
  };

  const question =
    clips.length === 1 ? t.addRangePrompt : t.addRangesPrompt.replace('{n}', String(clips.length));

  return (
    <div className="banner">
      <span role="status">{result ?? question}</span>
      {result === null && (
        <div className="row">
          <button
            type="button"
            className="btn-primary btn-sm"
            onClick={() => {
              // A double click must not add twice.
              if (busyRef.current) return;
              busyRef.current = true;
              if (enqueue) enqueue(add);
              else void add();
            }}
          >
            {t.addRangesBtn}
          </button>
          <button type="button" className="btn-sm" onClick={() => onDismiss(id)}>
            {t.cancel}
          </button>
        </div>
      )}
    </div>
  );
}
