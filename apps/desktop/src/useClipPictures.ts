import type { ClipEdl, SourceInfo, StoryboardSprite } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useRef, useState } from 'react';

/**
 * The storyboards of the videos on the board, for the pictures in the clip list. Only videos that
 * were already looked up have them, so this never starts a lookup.
 */
export function useClipPictures(
  edl: ClipEdl | undefined,
  probedMap: Record<string, SourceInfo>,
): Record<string, StoryboardSprite[]> {
  const [pictures, setPictures] = useState<Record<string, StoryboardSprite[]>>({});
  const askedRef = useRef(new Set<string>());
  const queueRef = useRef<Promise<void>>(Promise.resolve());

  const ask = useCallback((sourceKey: string) => {
    if (askedRef.current.has(sourceKey)) return;
    askedRef.current.add(sourceKey);
    queueRef.current = queueRef.current.then(() =>
      invoke<StoryboardSprite[]>('fetch_storyboard', { sourceKey, knownOnly: true })
        .then((sprites) => setPictures((prev) => ({ ...prev, [sourceKey]: sprites })))
        .catch((err: unknown) => {
          // Not looked up yet: ask again when something has changed.
          if ((err as { code?: string }).code === 'SOURCE_NOT_PROBED') {
            askedRef.current.delete(sourceKey);
          }
        }),
    );
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: a new lookup can make a video known.
  useEffect(() => {
    if (!edl) return;
    const used = new Set(edl.clips.map((clip) => clip.source_id));
    for (const source of edl.sources) {
      if (used.has(source.source_id)) ask(`${source.platform}:${source.media_id}`);
    }
  }, [ask, edl, probedMap]);

  return pictures;
}
