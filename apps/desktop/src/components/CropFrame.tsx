import { type Crop, cropArea, type MessageCatalog } from '@ask2clip/core';
import { type RefObject, useEffect, useState } from 'react';

export interface CropFrameProps {
  videoRef: RefObject<HTMLVideoElement | null>;
  crop: Crop;
  t: MessageCatalog;
  /** Guides for what a player or a title may cover. */
  showSafeZone?: boolean;
  onMove: (position: number) => void;
}

/** Shows over the player what a crop keeps. Only the handle takes the pointer. */
export function CropFrame({ videoRef, crop, t, showSafeZone = false, onMove }: CropFrameProps) {
  const [picture, setPicture] = useState<DOMRect | null>(null);

  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    const measure = () => {
      const { videoWidth, videoHeight, clientWidth, clientHeight } = video;
      if (!videoWidth || !videoHeight) return setPicture(null);
      const scale = Math.min(clientWidth / videoWidth, clientHeight / videoHeight);
      const [width, height] = [videoWidth * scale, videoHeight * scale];
      setPicture(
        new DOMRect((clientWidth - width) / 2, (clientHeight - height) / 2, width, height),
      );
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(video);
    const events = ['loadedmetadata', 'emptied', 'resize'] as const;
    for (const name of events) video.addEventListener(name, measure);
    return () => {
      observer.disconnect();
      for (const name of events) video.removeEventListener(name, measure);
    };
  }, [videoRef]);

  if (!picture) return null;
  const area = cropArea(picture.width, picture.height, crop);
  const isSideways = area.width < picture.width - 0.5;
  const room = isSideways ? picture.width - area.width : picture.height - area.height;

  return (
    <div
      className="crop-picture"
      style={{
        left: picture.x,
        top: picture.y,
        width: picture.width,
        height: picture.height,
      }}
    >
      <div
        className="crop-kept"
        style={{ left: area.x, top: area.y, width: area.width, height: area.height }}
      >
        {showSafeZone &&
          (crop.aspect === '9:16' ? (
            <div className="crop-safe" aria-hidden="true">
              <div className="crop-safe-zone crop-safe-top" />
              <div className="crop-safe-zone crop-safe-bottom" />
              <div className="crop-safe-zone crop-safe-right" />
            </div>
          ) : (
            <div className="crop-safe" aria-hidden="true">
              <div className="crop-safe-title" />
            </div>
          ))}
        {room > 0.5 && (
          <button
            type="button"
            className={`crop-handle ${isSideways ? '' : 'crop-handle-vertical'}`}
            aria-label={t.cropPosition}
            title={t.cropPosition}
            onPointerDown={(event) => {
              event.preventDefault();
              const handle = event.currentTarget;
              const at = (moved: PointerEvent | React.PointerEvent) =>
                isSideways ? moved.clientX : moved.clientY;
              const from = at(event);
              const start = crop.position;
              handle.setPointerCapture(event.pointerId);
              const move = (moved: PointerEvent) => {
                const next = start + ((at(moved) - from) / room) * 1000;
                onMove(Math.round(Math.min(1000, Math.max(0, next))));
              };
              const stop = () => {
                handle.removeEventListener('pointermove', move);
                handle.removeEventListener('pointerup', stop);
                handle.removeEventListener('pointercancel', stop);
              };
              handle.addEventListener('pointermove', move);
              handle.addEventListener('pointerup', stop);
              handle.addEventListener('pointercancel', stop);
            }}
          >
            {isSideways ? '↔' : '↕'}
          </button>
        )}
      </div>
    </div>
  );
}
