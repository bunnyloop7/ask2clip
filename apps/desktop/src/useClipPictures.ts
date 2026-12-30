import type { ClipEdl, Source, SourceInfo, StoryboardSprite } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useRef, useState } from 'react';

export interface ClipPictures {
  sprites: Record<string, StoryboardSprite[]>;
  /** The picture of a YouTube video that has neither a storyboard nor a thumbnail yet. */
  stills: Record<string, string>;
}

/**
 * The pictures for the clip list. Storyboards exist only for videos that were already looked up,
 * and neither command here starts a lookup.
 */
export function useClipPictures(
  edl: ClipEdl | undefined,
  probedMap: Record<string, SourceInfo>,
  hasThumbnail: (sourceKey: string) => boolean,
): ClipPictures {
  const [sprites, setSprites] = useState<Record<string, StoryboardSprite[]>>({});
  const [stills, setStills] = useState<Record<string, string>>({});
  const askedRef = useRef(new Set<string>());
  const queueRef = useRef<Promise<void>>(Promise.resolve());
  const askedStillRef = useRef(new Set<string>());
  const stillQueueRef = useRef<Promise<void>>(Promise.resolve());
  const hasThumbnailRef = useRef(hasThumbnail);
  hasThumbnailRef.current = hasThumbnail;

  // A queue of its own: a picture comes over the network and must not hold up the storyboards.
  const askStill = useCallback((sourceKey: string, source: Source) => {
    if (source.platform !== 'youtube' || askedStillRef.current.has(sourceKey)) return;
    if (hasThumbnailRef.current(sourceKey)) return;
    askedStillRef.current.add(sourceKey);
    stillQueueRef.current = stillQueueRef.current.then(() =>
      invoke<string | null>('lookup_picture', { url: source.url })
        .then((token) => {
          if (token) setStills((prev) => ({ ...prev, [sourceKey]: token }));
        })
        .catch(() => {}),
    );
  }, []);

  const ask = useCallback(
    (sourceKey: string, source: Source) => {
      if (askedRef.current.has(sourceKey)) return;
      askedRef.current.add(sourceKey);
      queueRef.current = queueRef.current.then(() =>
        invoke<StoryboardSprite[]>('fetch_storyboard', { sourceKey, knownOnly: true })
          .then((found) => {
            setSprites((prev) => ({ ...prev, [sourceKey]: found }));
            if (found.length === 0) askStill(sourceKey, source);
          })
          .catch((err: unknown) => {
            // Not looked up yet: ask again when something has changed.
            if ((err as { code?: string }).code === 'SOURCE_NOT_PROBED') {
              askedRef.current.delete(sourceKey);
              askStill(sourceKey, source);
            }
          }),
      );
    },
    [askStill],
  );

  // `probedMap` is a dependency because a new lookup can make a video known.
  useEffect(() => {
    if (!edl) return;
    const used = new Set(edl.clips.map((clip) => clip.source_id));
    for (const source of edl.sources) {
      if (used.has(source.source_id)) ask(`${source.platform}:${source.media_id}`, source);
    }
  }, [ask, edl, probedMap]);

  return { sprites, stills };
}
