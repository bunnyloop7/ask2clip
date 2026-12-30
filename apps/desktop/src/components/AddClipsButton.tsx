import {
  type ClipEdl,
  type MessageCatalog,
  type NewBoardClip,
  planBoardAdd,
  type SourceInfo,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useRef, useState } from 'react';

/** More clips than this take a second click. */
const CONFIRM_ABOVE = 50;
const RESULT_MS = 3_000;

export interface BoardAddHandlers {
  /** Without it, the button itself shows the result for a moment. */
  onAdded?: (message: string) => void;
  onError: (err: unknown) => void;
  /** Runs the addition after those that were asked for before. */
  enqueue?: (add: () => Promise<void>) => void;
}

/**
 * Adds the clips as one undo step and says what has happened. With `isHeld`, nothing is added and
 * the result is `null`.
 */
export async function addClipsToBoard(
  source: SourceInfo,
  clips: readonly NewBoardClip[],
  t: MessageCatalog,
  isHeld?: (count: number) => boolean,
): Promise<string | null> {
  const board = await invoke<{ rev: number; edl: ClipEdl }>('edl_get_board');
  const { ops, leftOut } = planBoardAdd(board.edl, source, clips);
  if (isHeld?.(ops.length)) return null;
  if (ops.length > 0) await invoke('edl_apply_ops', { baseRev: board.rev, ops });
  return (
    [
      ops.length > 0 ? t.clipsAdded.replace('{n}', String(ops.length)) : '',
      leftOut > 0 ? t.clipsLeftOut.replace('{n}', String(leftOut)) : '',
    ]
      .filter(Boolean)
      .join(' · ') || t.clipsAlreadyOnBoard
  );
}

interface AddClipsButtonProps extends BoardAddHandlers {
  source: SourceInfo;
  clips: readonly NewBoardClip[];
  label: string;
  t: MessageCatalog;
}

export function AddClipsButton({
  source,
  clips,
  label,
  t,
  onAdded,
  onError,
  enqueue,
}: AddClipsButtonProps) {
  /** A confirmation or a result belongs to the clips it was about. */
  const key = `${source.source_key} ${clips.map((clip) => `${clip.in_ms}-${clip.out_ms}`)}`;
  const [asked, setAsked] = useState<{ key: string; count: number } | null>(null);
  const [result, setResult] = useState<{ key: string; message: string } | null>(null);
  const busyRef = useRef(false);

  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(null), RESULT_MS);
    return () => window.clearTimeout(timer);
  }, [result]);

  const add = async () => {
    try {
      const message = await addClipsToBoard(source, clips, t, (count) => {
        const isHeld = count > CONFIRM_ABOVE && asked?.key !== key;
        setAsked(isHeld ? { key, count } : null);
        return isHeld;
      });
      if (message === null) return;
      if (onAdded) onAdded(message);
      else setResult({ key, message });
    } catch (err: unknown) {
      onError(err);
    } finally {
      busyRef.current = false;
    }
  };

  let text = label;
  if (asked?.key === key) text = t.confirmAddClips.replace('{n}', String(asked.count));
  else if (result?.key === key) text = result.message;

  return (
    <button
      type="button"
      className="pill-btn"
      disabled={clips.length === 0}
      onClick={() => {
        // A double click must not add twice.
        if (busyRef.current) return;
        busyRef.current = true;
        if (enqueue) enqueue(add);
        else void add();
      }}
    >
      {text}
    </button>
  );
}
