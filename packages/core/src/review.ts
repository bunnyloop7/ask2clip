import type { Chapter, Cue, HeatmapPoint, Platform, SourceInfo } from './generated/contracts';

export const MIN_CLIP_MS = 500;
export const MAX_BOARD_CLIP_MS = 30 * 60 * 1000;
export const L_PREVIEW_WINDOW_MS = 60_000;
export const PLAYBACK_RATES = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;

export interface PreviewWindow {
  in_ms: number;
  out_ms: number;
}

export type PlaybackRate = (typeof PLAYBACK_RATES)[number];

export type ClampReason = 'source_duration' | 'max_clip_duration';

export interface ClampedRange {
  inMs: number;
  outMs: number;
  clamped: boolean;
  reasons: ClampReason[];
}

const UNSAFE_TEXT = /[\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu;
const CANONICAL_YOUTUBE = /^https:\/\/www\.youtube\.com\/watch\?v=[A-Za-z0-9_-]{11}$/;
const CANONICAL_TIKTOK = /^https:\/\/www\.tiktok\.com\/@[A-Za-z0-9_.-]+\/video\/[1-9][0-9]*$/;
const CANONICAL_X = /^https:\/\/x\.com\/i\/status\/[1-9][0-9]*(?:\/video\/(?:[2-9]|[1-9][0-9]+))?$/;

export function stepPlaybackRate(current: number, delta: -1 | 1): PlaybackRate {
  let nearest = 0;
  let bestDiff = Number.POSITIVE_INFINITY;
  for (let i = 0; i < PLAYBACK_RATES.length; i += 1) {
    const rate = PLAYBACK_RATES[i];
    if (rate === undefined) continue;
    const diff = Math.abs(rate - current);
    if (diff < bestDiff) {
      bestDiff = diff;
      nearest = i;
    }
  }
  const next = Math.min(PLAYBACK_RATES.length - 1, Math.max(0, nearest + delta));
  return PLAYBACK_RATES[next] ?? 1;
}

export function loopPositionMs(currentMs: number, inMs: number, outMs: number): number | null {
  if (!Number.isFinite(currentMs) || !Number.isFinite(inMs) || !Number.isFinite(outMs)) {
    return null;
  }
  if (inMs < 0 || outMs <= inMs) return null;
  if (currentMs < inMs || currentMs >= outMs) return inMs;
  return null;
}

export function sanitizeInlineText(text: string): string {
  return text
    .replace(/[\t\r\n]+/g, ' ')
    .replace(UNSAFE_TEXT, '')
    .replace(/\s+/g, ' ')
    .trim();
}

export function isCanonicalSourceUrl(platform: Platform, url: string): boolean {
  switch (platform) {
    case 'youtube':
      return CANONICAL_YOUTUBE.test(url);
    case 'tiktok':
      return CANONICAL_TIKTOK.test(url);
    case 'x':
      return CANONICAL_X.test(url);
    case 'threads':
      return false;
  }
}

export function formatCitation(
  source: Pick<SourceInfo, 'platform' | 'url' | 'title' | 'channel'>,
  atMs?: number | null,
): string | null {
  if (!isCanonicalSourceUrl(source.platform, source.url)) return null;
  let link = source.url;
  if (
    source.platform === 'youtube' &&
    atMs !== undefined &&
    atMs !== null &&
    Number.isFinite(atMs) &&
    atMs >= 1000
  ) {
    link = `${source.url}&t=${Math.floor(atMs / 1000)}`;
  }
  const parts = [
    sanitizeInlineText(source.title),
    source.channel ? sanitizeInlineText(source.channel) : '',
    link,
  ].filter((part) => part.length > 0);
  return parts.join(' · ');
}

export function clampClipRange(
  rawInMs: number,
  rawOutMs: number,
  durationMs: number,
  maxClipMs?: number | null,
): ClampedRange | null {
  if (
    !Number.isFinite(rawInMs) ||
    !Number.isFinite(rawOutMs) ||
    !Number.isFinite(durationMs) ||
    durationMs < MIN_CLIP_MS
  ) {
    return null;
  }
  const reasons: ClampReason[] = [];
  const total = Math.floor(durationMs);
  let inMs = Math.floor(rawInMs);
  let outMs = Math.floor(rawOutMs);

  if (inMs < 0) {
    inMs = 0;
    reasons.push('source_duration');
  }
  if (outMs > total) {
    outMs = total;
    if (!reasons.includes('source_duration')) reasons.push('source_duration');
  }
  if (inMs >= outMs) return null;

  if (
    maxClipMs !== undefined &&
    maxClipMs !== null &&
    Number.isFinite(maxClipMs) &&
    maxClipMs >= MIN_CLIP_MS
  ) {
    const limit = Math.floor(maxClipMs);
    if (outMs - inMs > limit) {
      outMs = inMs + limit;
      reasons.push('max_clip_duration');
    }
  }

  if (outMs - inMs < MIN_CLIP_MS) return null;
  return { inMs, outMs, clamped: reasons.length > 0, reasons };
}

export function chapterToRange(
  chapter: Chapter,
  durationMs: number,
  maxClipMs?: number | null,
): ClampedRange | null {
  return clampClipRange(chapter.start_ms, chapter.end_ms, durationMs, maxClipMs);
}

export function cuesToRange(
  cues: readonly Cue[],
  anchorIndex: number,
  focusIndex: number,
  durationMs: number,
  maxClipMs?: number | null,
): ClampedRange | null {
  if (
    !Number.isInteger(anchorIndex) ||
    !Number.isInteger(focusIndex) ||
    anchorIndex < 0 ||
    focusIndex < 0 ||
    anchorIndex >= cues.length ||
    focusIndex >= cues.length
  ) {
    return null;
  }
  const from = Math.min(anchorIndex, focusIndex);
  const to = Math.max(anchorIndex, focusIndex);
  let minStart = Number.POSITIVE_INFINITY;
  let maxEnd = Number.NEGATIVE_INFINITY;
  for (let i = from; i <= to; i += 1) {
    const cue = cues[i];
    if (!cue || cue.end_ms <= cue.start_ms) continue;
    if (cue.start_ms < minStart) minStart = cue.start_ms;
    if (cue.end_ms > maxEnd) maxEnd = cue.end_ms;
  }
  if (!Number.isFinite(minStart) || !Number.isFinite(maxEnd)) return null;
  return clampClipRange(minStart, maxEnd, durationMs, maxClipMs);
}

export function findHeatmapPeaks(points: readonly HeatmapPoint[], maxPeaks = 5): HeatmapPoint[] {
  if (points.length === 0 || maxPeaks <= 0) return [];
  const peaks: HeatmapPoint[] = [];
  let i = 0;
  while (i < points.length) {
    const current = points[i];
    if (!current) break;
    let j = i;
    while (j + 1 < points.length && points[j + 1]?.value_milli === current.value_milli) {
      j += 1;
    }
    const left = i > 0 ? points[i - 1] : undefined;
    const right = j + 1 < points.length ? points[j + 1] : undefined;
    const higherLeft = !left || current.value_milli > left.value_milli;
    const higherRight = !right || current.value_milli > right.value_milli;
    if (current.value_milli > 0 && higherLeft && higherRight) {
      peaks.push(current);
    }
    i = j + 1;
  }
  peaks.sort((a, b) => b.value_milli - a.value_milli || a.start_ms - b.start_ms);
  return peaks.slice(0, maxPeaks);
}

export function nextHeatmapPeak(
  points: readonly HeatmapPoint[],
  currentMs: number,
  direction: -1 | 1,
  maxPeaks = 5,
): HeatmapPoint | null {
  const peaks = findHeatmapPeaks(points, maxPeaks).sort((a, b) => a.start_ms - b.start_ms);
  if (peaks.length === 0 || !Number.isFinite(currentMs)) return null;
  if (direction > 0) {
    return peaks.find((peak) => peak.start_ms > currentMs) ?? peaks[0] ?? null;
  }
  for (let i = peaks.length - 1; i >= 0; i -= 1) {
    const peak = peaks[i];
    if (peak && peak.start_ms < currentMs) return peak;
  }
  return peaks[peaks.length - 1] ?? null;
}

export function previewWindowForTarget(
  targetMs: number,
  durationMs: number,
  windowMs: number = L_PREVIEW_WINDOW_MS,
): PreviewWindow | null {
  if (!Number.isFinite(targetMs) || !Number.isFinite(durationMs) || durationMs <= 0) {
    return null;
  }
  const total = Math.floor(durationMs);
  const clamped = Math.max(0, Math.min(total, Math.floor(targetMs)));
  const span = Math.max(1, Math.min(total, Math.floor(windowMs)));
  const maxStart = Math.max(0, total - span);
  const inMs = Math.min(clamped, maxStart);
  const outMs = Math.min(total, inMs + span);
  if (outMs <= inMs) return null;
  return { in_ms: inMs, out_ms: outMs };
}

export function isTargetInPreviewWindow(
  targetMs: number,
  window: PreviewWindow | null,
  durationMs?: number,
): boolean {
  if (!window || !Number.isFinite(targetMs)) return false;
  if (targetMs < window.in_ms) return false;
  if (durationMs !== undefined && window.out_ms >= Math.floor(durationMs)) {
    return targetMs <= window.out_ms;
  }
  return targetMs < window.out_ms;
}
