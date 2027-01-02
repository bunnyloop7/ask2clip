/** Moment pins on a video timeline: bookmark notable times without interrupting playback. */
import { boardClipParts, type NewBoardClip } from './board';
import { MIN_CLIP_MS } from './review';

export const MAX_PINS_PER_VIDEO = 100;
/** Pressing the pin key within this distance of an existing pin removes it instead of adding. */
export const PIN_TOGGLE_TOLERANCE_MS = 500;
const SAME_PIN_MS = 250;

export interface TogglePinResult {
  pins: number[];
  action: 'added' | 'removed' | 'full';
  atMs: number;
}

/**
 * Adds a pin at `atMs`, or removes the nearest existing pin within `PIN_TOGGLE_TOLERANCE_MS`.
 * Returned pins are always sorted ascending and clamped to `[0, durationMs]`.
 */
export function togglePin(
  pins: readonly number[],
  atMs: number,
  durationMs: number,
): TogglePinResult {
  const total = Math.max(0, Math.floor(durationMs));
  const clamped = Math.max(0, Math.min(total, Math.round(atMs)));
  const sorted = [...pins].filter((ms) => Number.isFinite(ms)).sort((a, b) => a - b);

  let nearestIdx = -1;
  let bestDist = PIN_TOGGLE_TOLERANCE_MS + 1;
  for (let i = 0; i < sorted.length; i += 1) {
    const pin = sorted[i];
    if (pin === undefined) continue;
    const dist = Math.abs(pin - clamped);
    if (dist <= PIN_TOGGLE_TOLERANCE_MS && dist < bestDist) {
      bestDist = dist;
      nearestIdx = i;
    }
  }

  if (nearestIdx >= 0) {
    const removedAt = sorted[nearestIdx] ?? clamped;
    sorted.splice(nearestIdx, 1);
    return { pins: sorted, action: 'removed', atMs: removedAt };
  }

  if (sorted.length >= MAX_PINS_PER_VIDEO) {
    return { pins: sorted, action: 'full', atMs: clamped };
  }

  sorted.push(clamped);
  sorted.sort((a, b) => a - b);
  return { pins: sorted, action: 'added', atMs: clamped };
}

/** Jumps to the next or previous pin, wrapping around at the ends. */
export function adjacentPin(
  pins: readonly number[],
  currentMs: number,
  direction: -1 | 1,
): number | null {
  if (pins.length === 0 || !Number.isFinite(currentMs)) return null;
  const sorted = [...pins].sort((a, b) => a - b);
  if (direction > 0) {
    return sorted.find((pin) => pin > currentMs + SAME_PIN_MS) ?? sorted[0] ?? null;
  }
  for (let i = sorted.length - 1; i >= 0; i -= 1) {
    const pin = sorted[i];
    if (pin !== undefined && pin < currentMs - SAME_PIN_MS) return pin;
  }
  return sorted.at(-1) ?? null;
}

/**
 * Turns pinned moments into contiguous board clips: each pin starts a clip that runs to the next
 * pin, and the last pin runs to the end of the video. Parts shorter than `MIN_CLIP_MS` are skipped.
 */
export function pinsToBoardClips(pins: readonly number[], durationMs: number): NewBoardClip[] {
  if (!Number.isFinite(durationMs) || durationMs < MIN_CLIP_MS || pins.length === 0) return [];
  const total = Math.floor(durationMs);
  const starts = [
    ...new Set(
      pins
        .filter((ms) => Number.isFinite(ms))
        .map((ms) => Math.max(0, Math.min(total, Math.round(ms))))
        .filter((ms) => ms < total),
    ),
  ].sort((a, b) => a - b);

  const clips: NewBoardClip[] = [];
  for (let i = 0; i < starts.length; i += 1) {
    const start = starts[i];
    if (start === undefined) continue;
    const end = starts[i + 1] ?? total;
    if (end - start < MIN_CLIP_MS) continue;
    clips.push(...boardClipParts(start, end, ''));
  }
  return clips;
}
