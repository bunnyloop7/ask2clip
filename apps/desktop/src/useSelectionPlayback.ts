import { hasReachedStop } from '@ask2clip/core';
import { useEffect, useMemo, useRef } from 'react';

/** How far a seek may miss its target and still count as ours. */
const SEEK_SLACK_MS = 250;

export interface SelectionPlaybackContext {
  videoRef: { readonly current: HTMLVideoElement | null };
  /** Not `null` while the player does not show the wanted part yet. */
  pendingSeekMsRef: { readonly current: number | null };
  mediaOriginMs: number;
  /** Names the range, the loop and the video. Playing ends when one of them changes. */
  resetKey: string;
  onStopped: (atMs: number) => void;
  /** The user paused or sought before the end point was reached. */
  onInterrupted?: () => void;
}

/**
 * Plays up to an end point and pauses there. Whatever the user does to the player ends this, so
 * that normal playback never stops by surprise.
 */
export function useSelectionPlayback(context: SelectionPlaybackContext) {
  // The frame loop and the event handlers outlive the render in which they began.
  const contextRef = useRef(context);
  contextRef.current = context;
  const stopRef = useRef<number | null>(null);
  /** Where the player was left, so that the A-B loop does not move it away from there. */
  const stoppedAtRef = useRef<number | null>(null);
  const expectedMsRef = useRef(0);
  const frameRef = useRef(0);

  const playback = useMemo(() => {
    const positionMs = (video: HTMLVideoElement) =>
      contextRef.current.mediaOriginMs + Math.round(video.currentTime * 1000);
    const cancel = () => {
      stopRef.current = null;
      stoppedAtRef.current = null;
      cancelAnimationFrame(frameRef.current);
    };
    /** `true` if the player is at the end point now and must be left alone. */
    const stopIfReached = (video: HTMLVideoElement): boolean => {
      const { pendingSeekMsRef, mediaOriginMs, onStopped } = contextRef.current;
      if (pendingSeekMsRef.current !== null) return false;
      const stopMs = stopRef.current;
      if (stopMs === null) {
        const stoppedAt = stoppedAtRef.current;
        return (
          video.paused &&
          stoppedAt !== null &&
          Math.abs(positionMs(video) - stoppedAt) < SEEK_SLACK_MS
        );
      }
      if ((video.paused && !video.ended) || video.seeking) return false;
      if (!hasReachedStop(positionMs(video), stopMs)) return false;
      cancel();
      stoppedAtRef.current = stopMs;
      video.pause();
      video.currentTime = Math.max(0, (stopMs - mediaOriginMs) / 1000);
      onStopped(stopMs);
      return true;
    };
    // `timeupdate` comes only every 250 ms or so.
    const watch = () => {
      const video = contextRef.current.videoRef.current;
      if (video) stopIfReached(video);
      if (stopRef.current !== null) frameRef.current = requestAnimationFrame(watch);
    };
    return {
      /** Call after the seek to `fromMs`. */
      start(fromMs: number, toMs: number) {
        cancel();
        stopRef.current = toMs;
        expectedMsRef.current = fromMs;
        frameRef.current = requestAnimationFrame(watch);
      },
      cancel,
      stopIfReached,
      isActive: () => stopRef.current !== null,
      /** For a seek that the app itself makes on the way. */
      expectSeek(ms: number) {
        expectedMsRef.current = ms;
      },
      handleSeeking(video: HTMLVideoElement) {
        const { pendingSeekMsRef } = contextRef.current;
        // Without a stop, our own seek to the end point must not forget where it left the player.
        if (stopRef.current === null || pendingSeekMsRef.current !== null) return;
        if (Math.abs(positionMs(video) - expectedMsRef.current) <= SEEK_SLACK_MS) return;
        cancel();
        contextRef.current.onInterrupted?.();
      },
      handlePause(video: HTMLVideoElement) {
        // The end of a loaded part also pauses, and so does the change to the next part.
        if (video.ended || contextRef.current.pendingSeekMsRef.current !== null) return;
        // The event of an earlier pause can arrive after playing has started again.
        if (!video.paused || stopRef.current === null) return;
        cancel();
        contextRef.current.onInterrupted?.();
      },
    };
  }, []);

  const resetKeyRef = useRef(context.resetKey);
  useEffect(() => {
    if (resetKeyRef.current === context.resetKey) return;
    resetKeyRef.current = context.resetKey;
    playback.cancel();
  }, [context.resetKey, playback]);
  useEffect(() => playback.cancel, [playback]);
  return playback;
}
