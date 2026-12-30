import {
  addSceneSheet,
  isScenePictureShown,
  type MessageCatalog,
  type Os,
  type StoryboardSprite,
  type StoryboardTileMatch,
  sceneTileAt,
  sheetCovers,
  storyboardTileAt,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { type CSSProperties, type RefObject, useEffect, useRef, useState } from 'react';
import { mediaUrlForToken } from './TrimTimeline';

const REST_MS = 150;

export interface ScenePictureProps {
  os: Os;
  t: MessageCatalog;
  videoRef: RefObject<HTMLVideoElement | null>;
  /** The seek that the player still has to make in a new file. */
  pendingSeekMsRef: RefObject<number | null>;
  sourceKey: string;
  mediaToken: string | null;
  /** The small storyboard of the whole video. Without one, nothing is shown. */
  sprites: readonly StoryboardSprite[];
  atMs: number;
  isPreparing: boolean;
  isScrubbingOutside: boolean;
  isPlaying: boolean;
  /** The video fills its frame and is cut off at the sides. */
  isCover?: boolean;
}

/** The storyboard picture of the shown time, over the player until the video is there. */
export function ScenePicture({
  os,
  t,
  videoRef,
  pendingSeekMsRef,
  sourceKey,
  mediaToken,
  sprites,
  atMs,
  isPreparing,
  isScrubbingOutside,
  isPlaying,
  isCover = false,
}: ScenePictureProps) {
  const [shownToken, setShownToken] = useState<string | null>(null);
  const [sharp, setSharp] = useState<{ key: string; sheets: StoryboardSprite[] }>({
    key: '',
    sheets: [],
  });
  const sourceKeyRef = useRef(sourceKey);
  sourceKeyRef.current = sourceKey;

  useEffect(() => {
    const video = videoRef.current;
    if (!video || !mediaToken) return;
    let frame = 0;
    // Two frames, so that the picture is painted before the cover goes.
    const reveal = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        frame = requestAnimationFrame(() => setShownToken(mediaToken));
      });
    };
    const isThere = (readyState: number) =>
      video.readyState >= readyState && !video.seeking && pendingSeekMsRef.current === null;
    const check = () => {
      if (isThere(HTMLMediaElement.HAVE_CURRENT_DATA)) reveal();
    };
    // A player that stops loading before the first frame shows its poster.
    const rest = () => {
      if (isThere(HTMLMediaElement.HAVE_METADATA)) reveal();
    };
    const listeners = [
      ['loadeddata', check],
      ['seeked', check],
      ['canplay', check],
      ['suspend', rest],
      ['playing', reveal],
      ['error', reveal],
    ] as const;
    for (const [name, listener] of listeners) video.addEventListener(name, listener);
    check();
    return () => {
      cancelAnimationFrame(frame);
      for (const [name, listener] of listeners) video.removeEventListener(name, listener);
    };
  }, [mediaToken, pendingSeekMsRef, videoRef]);

  const sheets = sharp.key === sourceKey ? sharp.sheets : [];
  const isShown =
    sprites.length > 0 &&
    isScenePictureShown({
      isPreparing,
      isScrubbingOutside,
      isAwaitingFrame: mediaToken !== null && shownToken !== mediaToken,
      isPlaying,
    });
  const isSharpThere = sheets.some((sheet) => sheetCovers(sheet, atMs));

  useEffect(() => {
    if (!isShown || isSharpThere) return;
    const timer = window.setTimeout(() => {
      void invoke<StoryboardSprite[]>('fetch_storyboard', { sourceKey, atMs: Math.round(atMs) })
        .then(([sheet]) => {
          if (!sheet || sourceKeyRef.current !== sourceKey) return;
          setSharp((prev) => ({
            key: sourceKey,
            sheets: addSceneSheet(prev.key === sourceKey ? prev.sheets : [], sheet),
          }));
        })
        .catch(() => {});
    }, REST_MS);
    return () => window.clearTimeout(timer);
  }, [atMs, isShown, isSharpThere, sourceKey]);

  const small = storyboardTileAt(sprites, atMs);
  const best = sceneTileAt(sprites, sheets, atMs);
  if (!isShown || !small || !best) return null;

  const ratio = small.sprite.tile_w / small.sprite.tile_h;
  const layer = ({ sprite, col, row }: StoryboardTileMatch): CSSProperties => ({
    backgroundImage: `url(${mediaUrlForToken(os, sprite.media_token)})`,
    backgroundSize: `${sprite.cols * 100}% ${sprite.rows * 100}%`,
    backgroundPosition: `${(col / Math.max(1, sprite.cols - 1)) * 100}% ${(row / Math.max(1, sprite.rows - 1)) * 100}%`,
  });

  return (
    <div className="scene-picture">
      <div
        className="scene-tile"
        aria-hidden="true"
        style={{
          aspectRatio: ratio,
          width: `${isCover ? 'max' : 'min'}(100cqw, 100cqh * ${ratio})`,
        }}
      >
        <span style={layer(small)} />
        {/* On top, so that the small one shows until the sharp one has arrived. */}
        {best.sprite !== small.sprite && <span style={layer(best)} />}
      </div>
      <span className="badge scene-label">{t.sceneLoading}</span>
    </div>
  );
}
