import { type Os, type StoryboardSprite, storyboardTileAt } from '@ask2clip/core';
import { mediaUrlForToken } from './TrimTimeline';

export interface ClipPictureProps {
  os: Os;
  sprites: readonly StoryboardSprite[];
  /** The start of the clip. */
  atMs: number;
  thumbToken: string | null;
  /** The video's picture, shown while there is neither a scene nor a thumbnail. */
  stillToken: string | null;
}

/** The scene at the start of a clip. Without one, a box of the same size keeps the rows in line. */
export function ClipPicture({ os, sprites, atMs, thumbToken, stillToken }: ClipPictureProps) {
  const tile = storyboardTileAt(sprites, atMs);
  return (
    <span className="clip-picture" aria-hidden="true">
      {tile ? (
        <span
          className="storyboard-thumb"
          style={{
            width: `${tile.sprite.tile_w}px`,
            height: `${tile.sprite.tile_h}px`,
            zoom: Math.min(44 / tile.sprite.tile_w, 26 / tile.sprite.tile_h),
            backgroundImage: `url(${mediaUrlForToken(os, tile.sprite.media_token)})`,
            backgroundPosition: `-${tile.col * tile.sprite.tile_w}px -${tile.row * tile.sprite.tile_h}px`,
            backgroundSize: `${tile.sprite.cols * tile.sprite.tile_w}px ${tile.sprite.rows * tile.sprite.tile_h}px`,
          }}
        />
      ) : (
        (thumbToken || stillToken) && (
          <img
            // A new element per picture, so that `hidden` does not stick to the next one.
            key={thumbToken ?? stillToken}
            className="thumb-xs"
            src={mediaUrlForToken(os, (thumbToken ?? stillToken) as string)}
            alt=""
            draggable={false}
            // An unknown id has a grey placeholder that is 120 pixels wide.
            onLoad={(event) => {
              if (!thumbToken) event.currentTarget.hidden = event.currentTarget.naturalWidth <= 120;
            }}
          />
        )
      )}
    </span>
  );
}
