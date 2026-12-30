import { storedVolume, storeVolume, VOLUME_STORAGE_KEY, type VolumeSetting } from '@ask2clip/core';
import { type RefObject, useCallback, useEffect, useRef } from 'react';

const store = () => window.localStorage;

/**
 * One volume and "muted" for the players of both windows, also after a restart. Give the player
 * `playerRef` as its `ref` and `onVolumeChange` as its handler.
 */
export function useRememberedVolume(videoRef: RefObject<HTMLVideoElement | null>) {
  // What a player was set to here, which is not a change by the user and must not be stored.
  const appliedRef = useRef(new WeakMap<HTMLVideoElement, VolumeSetting>());

  const apply = useCallback((video: HTMLVideoElement) => {
    const setting = storedVolume(store);
    if (!setting) return;
    appliedRef.current.set(video, setting);
    video.volume = setting.volume;
    video.muted = setting.muted;
  }, []);

  const playerRef = useCallback(
    (video: HTMLVideoElement | null) => {
      videoRef.current = video;
      if (video) apply(video);
    },
    [apply, videoRef],
  );

  const onVolumeChange = useCallback((event: { currentTarget: HTMLVideoElement }) => {
    const video = event.currentTarget;
    const { volume, muted } = video;
    const applied = appliedRef.current.get(video);
    // Storing it again could undo a newer value of the other window.
    if (applied && applied.volume === volume && applied.muted === muted) return;
    appliedRef.current.set(video, { volume, muted });
    storeVolume(store, { volume, muted });
  }, []);

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key === VOLUME_STORAGE_KEY && videoRef.current) apply(videoRef.current);
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, [apply, videoRef]);

  return { playerRef, onVolumeChange };
}
