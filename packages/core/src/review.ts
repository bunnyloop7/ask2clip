import type {
  Aspect,
  Chapter,
  Composite,
  Crop,
  Cue,
  Cut,
  Fps,
  HeatmapPoint,
  Platform,
  Quality,
  SourceInfo,
  StoryboardSprite,
  TargetSize,
} from './generated/contracts';
import { outputSize } from './geometry';
import type { MessageCatalog } from './i18n';
import { formatClock, parseTime } from './time';

export const MIN_CLIP_MS = 500;
export const MAX_BOARD_CLIP_MS = 30 * 60 * 1000;
export const L_PREVIEW_WINDOW_MS = 60_000;
export const L_PREVIEW_LEAD_IN_MS = 15_000;
/** How long before the end of the loaded part the next one is requested, at normal speed. */
export const NEXT_PREVIEW_LEAD_MS = 20_000;
export const PLAYBACK_RATES = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;
export const SHORT_EDGE_PRESETS = [2160, 1440, 1080, 720, 480] as const;
export const ASPECT_RATIOS: Record<Aspect, readonly [number, number]> = {
  '16:9': [16, 9],
  '9:16': [9, 16],
  '1:1': [1, 1],
  '4:5': [4, 5],
};
export const FPS_PRESETS: readonly { label: string; num: number; den: number }[] = [
  { label: '23.976', num: 24000, den: 1001 },
  { label: '24', num: 24, den: 1 },
  { label: '25', num: 25, den: 1 },
  { label: '29.97', num: 30000, den: 1001 },
  { label: '30', num: 30, den: 1 },
  { label: '50', num: 50, den: 1 },
  { label: '59.94', num: 60000, den: 1001 },
  { label: '60', num: 60, den: 1 },
];

export const TARGET_SIZES: readonly { value: TargetSize; megabytes: number }[] = [
  { value: 'mb10', megabytes: 10 },
  { value: 'mb25', megabytes: 25 },
  { value: 'mb50', megabytes: 50 },
];

/** Longer clips would not get enough bits. `TargetSize::max_length_ms` has the same limit. */
export function targetSizeMaxMs(target: TargetSize): number {
  const megabytes = TARGET_SIZES.find((size) => size.value === target)?.megabytes ?? 0;
  return megabytes * 36_000;
}

/** `ExportFormat::max_length_ms` has the same limit. */
export const GIF_MAX_MS = 15_000;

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

/**
 * The lines of a transcript, with timestamps by default or joined into clean plain prose when
 * `includeTimestamps` is `false`.
 */
export function formatTranscriptText(
  cues: readonly Cue[],
  options: { includeTimestamps?: boolean } = {},
): string {
  const { includeTimestamps = true } = options;
  if (!includeTimestamps) {
    const lines = cues.flatMap((cue) => cue.text.split(/[\r\n]+/).map(sanitizeInlineText));
    return sanitizeInlineText(joinLines(lines));
  }
  return cues
    .flatMap((cue) => {
      const text = sanitizeInlineText(cue.text);
      return text ? [`${formatClock(cue.start_ms)} ${text}`] : [];
    })
    .join('\n');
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

/** The address of the source, at `atMs` where the platform takes a time. */
export function sourceLink(
  source: Pick<SourceInfo, 'platform' | 'url'>,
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
  return link;
}

export function formatCitation(
  source: Pick<SourceInfo, 'platform' | 'url' | 'title' | 'channel'>,
  atMs?: number | null,
): string | null {
  const link = sourceLink(source, atMs);
  if (link === null) return null;
  const parts = [
    sanitizeInlineText(source.title),
    source.channel ? sanitizeInlineText(source.channel) : '',
    link,
  ].filter((part) => part.length > 0);
  return parts.join(' · ');
}

export type TimeSpan = Pick<Cue, 'start_ms' | 'end_ms'>;

const MAX_QUOTE_CHARS = 5_000;
/** Scripts that are written without spaces between words. Korean is not one of them. */
const UNSPACED_END = /[\p{sc=Han}\p{sc=Hira}\p{sc=Kana}\u3000-\u303f\u30fc\uff00-\uff65]$/u;
const UNSPACED_START = /^[\p{sc=Han}\p{sc=Hira}\p{sc=Kana}\u3000-\u303f\u30fc\uff00-\uff65]/u;

export function isUnspacedScript(char: string): boolean {
  return UNSPACED_START.test(char);
}

export function joinLines(lines: readonly string[]): string {
  let text = '';
  for (const line of lines.map((part) => part.trim()).filter(Boolean)) {
    const glued = text === '' || (UNSPACED_END.test(text) && UNSPACED_START.test(line));
    text += glued ? line : ` ${line}`;
  }
  return text;
}

export function truncateAtWord(text: string, maxChars = MAX_QUOTE_CHARS): string {
  if (text.length <= maxChars) return text;
  let kept = '';
  for (const { segment } of new Intl.Segmenter(undefined, { granularity: 'word' }).segment(text)) {
    if (kept.length + segment.length >= maxChars) break;
    kept += segment;
  }
  // A single word can be longer than all of the limit.
  // Without the first half of a pair that the cut has split.
  const start = () => text.slice(0, maxChars - 1).replace(/[\ud800-\udbff]$/, '');
  return `${kept.trimEnd() || start()}\u2026`;
}

export function overlapMs(span: TimeSpan, inMs: number, outMs: number): number {
  return Math.max(0, Math.min(span.end_ms, outMs) - Math.max(span.start_ms, inMs));
}

export function cueTextInRange(cue: Cue, inMs: number, outMs: number): string {
  if (cue.words) {
    return cue.words
      .filter((word) => overlapMs(word, inMs, outMs) * 2 > word.end_ms - word.start_ms)
      .map((word) => word.text)
      .join('');
  }
  const shared = overlapMs(cue, inMs, outMs) * 2;
  return shared > cue.end_ms - cue.start_ms || shared > outMs - inMs ? cue.text : '';
}

/** What is said in the range, followed by its source. `null` if there is nothing to quote. */
export function formatQuote(
  source: Pick<SourceInfo, 'platform' | 'url' | 'title' | 'channel'>,
  cues: readonly Cue[],
  inMs: number | null | undefined,
  outMs: number | null | undefined,
): string | null {
  if (inMs == null || outMs == null || !(outMs > inMs)) return null;
  const lines = cues.flatMap((cue) => cueTextInRange(cue, inMs, outMs).split(/[\r\n]+/));
  const text = sanitizeInlineText(joinLines(lines));
  const citation = formatCitation(source, inMs);
  if (!text || !citation) return null;
  return `\u201c${truncateAtWord(text)}\u201d\n${citation}`;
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

/** From the earlier start to the later end of two lines or words, but not below the minimum. */
export function spansToRange(
  anchor: TimeSpan,
  focus: TimeSpan,
  durationMs: number,
  maxClipMs?: number | null,
): ClampedRange | null {
  const from = Math.min(anchor.start_ms, focus.start_ms);
  const to = Math.max(anchor.end_ms, focus.end_ms, from + MIN_CLIP_MS);
  return clampClipRange(from, to, durationMs, maxClipMs);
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

const SAME_PEAK_MS = 500;

/** The peak before the position, also right after landing on one. Goes on at the last peak. */
export function prevHeatmapPeak(
  points: readonly HeatmapPoint[],
  currentMs: number,
  maxPeaks = 5,
): HeatmapPoint | null {
  return nextHeatmapPeak(points, currentMs - SAME_PEAK_MS, -1, maxPeaks);
}

export function previewWindowForTarget(
  targetMs: number,
  durationMs: number,
  windowMs: number = L_PREVIEW_WINDOW_MS,
  leadInMs: number = L_PREVIEW_LEAD_IN_MS,
): PreviewWindow | null {
  if (!Number.isFinite(targetMs) || !Number.isFinite(durationMs) || durationMs <= 0) {
    return null;
  }
  const total = Math.floor(durationMs);
  const clamped = Math.max(0, Math.min(total, Math.floor(targetMs)));
  const span = Math.max(1, Math.min(total, Math.floor(windowMs)));
  const lead = Math.max(0, Math.min(span, Math.floor(leadInMs)));
  const maxStart = Math.max(0, total - span);
  const inMs = Math.max(0, Math.min(clamped - lead, maxStart));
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

export interface PlaybackJump {
  /** Where playback cannot simply go on: the end of the loop or of the loaded part. */
  atMs: number;
  targetMs: number;
  /** What has to be loaded for `targetMs`. `null` if it is there already. */
  window: PreviewWindow | null;
}

/** `null` if the video just plays to its end. `loaded` is `null` if all of the video is there. */
export function nextPlaybackJump(
  currentMs: number,
  loaded: PreviewWindow | null,
  durationMs: number,
  loop: PreviewWindow | null,
): PlaybackJump | null {
  if (!Number.isFinite(currentMs) || !Number.isFinite(durationMs) || durationMs <= 0) return null;
  const total = Math.floor(durationMs);
  const loadedEndMs = loaded ? Math.min(loaded.out_ms, total) : total;
  if (loop && loop.in_ms < loop.out_ms && currentMs >= loop.in_ms && loop.out_ms <= loadedEndMs) {
    const isLoaded = loaded === null || isTargetInPreviewWindow(loop.in_ms, loaded, total);
    return {
      atMs: loop.out_ms,
      targetMs: loop.in_ms,
      window: isLoaded ? null : previewWindowForTarget(loop.in_ms, total),
    };
  }
  if (loadedEndMs >= total) return null;
  return {
    atMs: loadedEndMs,
    targetMs: loadedEndMs,
    window: previewWindowForTarget(loadedEndMs, total, L_PREVIEW_WINDOW_MS, 0),
  };
}

export function findActiveCueIndex(cues: readonly Cue[], currentMs: number): number {
  if (cues.length === 0 || !Number.isFinite(currentMs)) return -1;
  let lo = 0;
  let hi = cues.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const cue = cues[mid];
    if (!cue) break;
    if (currentMs < cue.start_ms) {
      hi = mid - 1;
    } else if (currentMs >= cue.end_ms) {
      lo = mid + 1;
    } else {
      return mid;
    }
  }
  return -1;
}

export function snapRangeToCues(
  cues: readonly Cue[],
  inMs: number,
  outMs: number,
  durationMs: number,
  maxClipMs?: number | null,
  maxSnapDistanceMs = 5_000,
): ClampedRange | null {
  if (cues.length === 0 || !Number.isFinite(inMs) || !Number.isFinite(outMs)) {
    return clampClipRange(inMs, outMs, durationMs, maxClipMs);
  }
  let snappedIn = inMs;
  let bestInDist = maxSnapDistanceMs + 1;
  for (const cue of cues) {
    if (cue.start_ms <= inMs && inMs < cue.end_ms) {
      snappedIn = cue.start_ms;
      bestInDist = 0;
      break;
    }
    const dist = Math.abs(cue.start_ms - inMs);
    if (dist < bestInDist) {
      bestInDist = dist;
      snappedIn = cue.start_ms;
    }
  }

  let snappedOut = outMs;
  let bestOutDist = maxSnapDistanceMs + 1;
  for (const cue of cues) {
    if (cue.start_ms < outMs && outMs <= cue.end_ms) {
      snappedOut = cue.end_ms;
      bestOutDist = 0;
      break;
    }
    const dist = Math.abs(cue.end_ms - outMs);
    if (dist < bestOutDist) {
      bestOutDist = dist;
      snappedOut = cue.end_ms;
    }
  }

  if (snappedOut <= snappedIn + MIN_CLIP_MS) {
    return clampClipRange(inMs, outMs, durationMs, maxClipMs);
  }
  return clampClipRange(snappedIn, snappedOut, durationMs, maxClipMs);
}

const PAUSE_PADDING_MS = 80;
const PAUSE_REACH_MS = 1_500;

/** The pause that `edgeMs` lies in wins over a nearer one. */
function pauseBoundary(
  silences: readonly TimeSpan[],
  edgeMs: number,
  boundary: (span: TimeSpan) => number | null,
): number | null {
  let best: number | null = null;
  for (const span of silences) {
    const at = boundary(span);
    if (at === null || Math.abs(at - edgeMs) > PAUSE_REACH_MS) continue;
    if (edgeMs >= span.start_ms && edgeMs <= span.end_ms) return at;
    if (best === null || Math.abs(at - edgeMs) < Math.abs(best - edgeMs)) best = at;
  }
  return best;
}

/** Just before speech begins again. Where the analysed part cuts a pause off, it does not. */
function speechStartAfter(span: TimeSpan, coverage: TimeSpan): number | null {
  if (span.end_ms >= coverage.end_ms) return null;
  const middle = Math.round((span.start_ms + span.end_ms) / 2);
  return Math.max(middle, span.end_ms - PAUSE_PADDING_MS);
}

/** The points after the pauses where snapping would put the start of a range. */
export function pauseSpeechStarts(silences: readonly TimeSpan[], coverage: TimeSpan): number[] {
  return silences.flatMap((span) => speechStartAfter(span, coverage) ?? []);
}

const SAME_START_MS = 50;
const RESTART_MS = 1_500;

/**
 * The next sentence start, or going back: the start of the current sentence, and within its first
 * 1.5 s the one before. `null` if there is none.
 */
export function sentenceStartFrom(
  starts: readonly number[],
  positionMs: number,
  direction: -1 | 1,
): number | null {
  const sorted = [...starts].sort((a, b) => a - b);
  // A player does not land exactly on the time it was sent to.
  const reached = positionMs + SAME_START_MS;
  if (direction === 1) return sorted.find((start) => start > reached) ?? null;
  const current = sorted.findLast((start) => start <= reached);
  if (current === undefined) return null;
  if (positionMs - current > RESTART_MS) return current;
  return sorted.findLast((start) => start < current - SAME_START_MS) ?? null;
}

const SAME_CHAPTER_MS = 250;

/**
 * The start of the next chapter, or going back: of the current chapter, and within its first 1.5 s
 * of the one before. `null` if there is none.
 */
export function adjacentChapterStart(
  chapters: readonly Chapter[],
  currentMs: number,
  direction: -1 | 1,
): number | null {
  const starts = chapters.map((chapter) => chapter.start_ms).sort((a, b) => a - b);
  // A player does not land exactly on the time it was sent to.
  const reached = currentMs + SAME_CHAPTER_MS;
  if (direction === 1) return starts.find((start) => start > reached) ?? null;
  const current = starts.findLast((start) => start <= reached);
  if (current === undefined) return null;
  if (currentMs - current > RESTART_MS) return current;
  return starts.findLast((start) => start < current) ?? null;
}

/**
 * Moves the start to just before speech begins and the end to just after it stops. `coverage` is
 * the analysed part. `null` if no edge has a pause nearby, or the clip would become too short.
 */
export function snapRangeToSilences(
  silences: readonly TimeSpan[],
  inMs: number,
  outMs: number,
  durationMs: number,
  coverage: TimeSpan,
): { inMs: number; outMs: number } | null {
  const isCovered = (ms: number) => ms >= coverage.start_ms && ms <= coverage.end_ms;
  const middle = (span: TimeSpan) => Math.round((span.start_ms + span.end_ms) / 2);
  // Where the analysed part cuts a pause off, speech does not begin or end.
  const start = isCovered(inMs)
    ? pauseBoundary(silences, inMs, (span) => speechStartAfter(span, coverage))
    : null;
  const end = isCovered(outMs)
    ? pauseBoundary(silences, outMs, (span) =>
        span.start_ms <= coverage.start_ms
          ? null
          : Math.min(middle(span), span.start_ms + PAUSE_PADDING_MS),
      )
    : null;
  if (start === null && end === null) return null;
  const total = Math.floor(durationMs);
  const nextIn = Math.max(0, Math.min(total, start ?? inMs));
  const nextOut = Math.max(0, Math.min(total, end ?? outMs));
  return nextOut - nextIn >= MIN_CLIP_MS ? { inMs: nextIn, outMs: nextOut } : null;
}

const EDGE_PLAY_MS = 1_500;
/** Less than a frame. */
const STOP_TOLERANCE_MS = 8;

/** What "play selection" plays: all of it, or only what leads up to the end or follows the start. */
export function selectionPlaySpan(
  inMs: number,
  outMs: number,
  edge: 'in' | 'out' | null,
): { fromMs: number; toMs: number } | null {
  if (!Number.isFinite(inMs) || !Number.isFinite(outMs) || inMs < 0 || outMs <= inMs) return null;
  return {
    fromMs: edge === 'out' ? Math.max(inMs, outMs - EDGE_PLAY_MS) : inMs,
    toMs: edge === 'in' ? Math.min(outMs, inMs + EDGE_PLAY_MS) : outMs,
  };
}

export function hasReachedStop(currentMs: number, stopMs: number): boolean {
  return currentMs >= stopMs - STOP_TOLERANCE_MS;
}

export function nudgeRangeEdge(
  inMs: number,
  outMs: number,
  edge: 'in' | 'out',
  deltaMs: number,
  durationMs: number,
  maxClipMs?: number | null,
): { inMs: number; outMs: number } {
  const total = Math.max(MIN_CLIP_MS, Math.floor(durationMs));
  const maxLen =
    maxClipMs !== undefined && maxClipMs !== null && Number.isFinite(maxClipMs)
      ? Math.max(MIN_CLIP_MS, Math.floor(maxClipMs))
      : total;
  if (edge === 'in') {
    const minIn = Math.max(0, outMs - maxLen);
    const maxIn = Math.max(0, outMs - MIN_CLIP_MS);
    const nextIn = Math.max(minIn, Math.min(maxIn, Math.round(inMs + deltaMs)));
    return { inMs: nextIn, outMs };
  }
  const minOut = Math.min(total, inMs + MIN_CLIP_MS);
  const maxOut = Math.min(total, inMs + maxLen);
  const nextOut = Math.max(minOut, Math.min(maxOut, Math.round(outMs + deltaMs)));
  return { inMs, outMs: nextOut };
}

function plainTimeText(text: string): string {
  return text
    .replace(/[\uff01-\uff5e]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
    .replace(/\u2212/g, '-')
    .trim();
}

/** `+`, `-` and `=` change the time that was there instead of naming a new one. */
export function isTimeEdit(text: string): boolean {
  return /^[+=-]/.test(plainTimeText(text));
}

/** `5`, `1:00`, `0.5s` or `500ms`. */
function timeAmountMs(amount: string): number | null {
  const millis = /^(\d+)\s*ms$/i.exec(amount)?.[1];
  const seconds = /^(\d+(?:\.\d{1,3})?)\s*s$/i.exec(amount)?.[1];
  const ms = millis ? Number(millis) : parseTime(seconds ?? amount);
  return ms !== null && Number.isSafeInteger(ms) ? ms : null;
}

/** `-0.5`, `+1` or `500ms` as a change of a time. Without a sign it is added. */
export function parseTimeShift(text: string): number | null {
  const [, sign, amount = ''] = /^([+-])?\s*(.+)$/.exec(plainTimeText(text)) ?? [];
  const ms = timeAmountMs(amount);
  return ms === null ? null : sign === '-' && ms > 0 ? -ms : ms;
}

/**
 * The range after `+5`, `-0.5` or `=30` (the length) typed into the field of `edge`, within the
 * limits of the handles. `null` for any other text.
 */
export function resolveTimeInput(
  text: string,
  {
    edge,
    inMs,
    outMs,
    durationMs,
    maxClipMs,
  }: {
    edge: 'in' | 'out';
    inMs: number | null;
    outMs: number | null;
    durationMs: number;
    maxClipMs?: number | null;
  },
): { inMs: number; outMs: number } | null {
  const [, sign, amount] = /^([+=-])\s*(.+)$/.exec(plainTimeText(text)) ?? [];
  if (!sign || !amount || inMs === null || outMs === null) return null;
  const ms = timeAmountMs(amount);
  if (ms === null) return null;
  const current = edge === 'in' ? inMs : outMs;
  const length = edge === 'in' ? outMs - ms : inMs + ms;
  const target = sign === '=' ? length : current + (sign === '+' ? ms : -ms);
  return nudgeRangeEdge(inMs, outMs, edge, target - current, durationMs, maxClipMs);
}

export interface StoryboardTileMatch {
  sprite: StoryboardSprite;
  col: number;
  row: number;
  tileIndex: number;
}

export function storyboardTileAt(
  sprites: readonly StoryboardSprite[],
  targetMs: number,
): StoryboardTileMatch | null {
  if (sprites.length === 0 || !Number.isFinite(targetMs) || targetMs < 0) return null;
  const clamped = Math.floor(targetMs);
  let chosen = sprites[0];
  for (const sprite of sprites) {
    const endMs = sprite.start_ms + sprite.interval_ms * sprite.count;
    if (clamped >= sprite.start_ms && clamped < endMs) {
      chosen = sprite;
      break;
    }
    if (clamped >= sprite.start_ms) {
      chosen = sprite;
    }
  }
  if (!chosen || chosen.cols <= 0 || chosen.rows <= 0 || chosen.interval_ms <= 0) return null;
  const maxIdx = Math.max(0, Math.min(chosen.count, chosen.cols * chosen.rows) - 1);
  const rawIdx = Math.floor(Math.max(0, clamped - chosen.start_ms) / chosen.interval_ms);
  const tileIndex = Math.max(0, Math.min(maxIdx, rawIdx));
  return {
    sprite: chosen,
    col: tileIndex % chosen.cols,
    row: Math.floor(tileIndex / chosen.cols),
    tileIndex,
  };
}

export function buildFixedFrame(
  aspect: Aspect,
  shortEdge: 2160 | 1440 | 1080 | 720 | 480,
): { kind: 'fixed'; aspect: Aspect; width: number; height: number } {
  const dims = outputSize(ASPECT_RATIOS[aspect], shortEdge) ?? [1080, 1920];
  return { kind: 'fixed', aspect, width: dims[0], height: dims[1] };
}

export function formatFpsLabel(fps: Fps): string {
  if (fps.kind === 'match_first_clip') return 'auto';
  const match = FPS_PRESETS.find((p) => p.num === fps.num && p.den === fps.den);
  return match ? `${match.label}fps` : `${(fps.num / Math.max(1, fps.den)).toFixed(2)}fps`;
}

export function describeCompositeOutput(
  composite: Composite,
  t: MessageCatalog,
  firstSourceShortEdge?: number | null,
): string {
  const source = firstSourceShortEdge ? `, ${t.outputSourceEdge} ${firstSourceShortEdge}p` : '';
  const frameText =
    composite.frame.kind === 'fixed'
      ? `${composite.frame.width}×${composite.frame.height} (${composite.frame.aspect})`
      : `${t.fpsMatchFirst} (${composite.frame.short_edge}p${source})`;
  const fpsText =
    composite.fps.kind === 'match_first_clip'
      ? `${t.frameRateLabel}: ${t.aspectMatchShort}`
      : formatFpsLabel(composite.fps);
  const fitText = {
    blur_pad: t.fitBlurPad,
    letterbox: t.fitLetterbox,
    crop_center: t.fitCropCenter,
  }[composite.fit];
  return `${frameText} · ${fpsText} · ${fitText}`;
}

export type QuickExportPresetId = 'fast_original' | 'precise_1080' | 'share_10mb' | 'share_25mb';

export interface QuickExportPreset {
  id: QuickExportPresetId;
  cut: Cut;
  quality: Quality;
  targetSize: TargetSize | null;
}

export const QUICK_EXPORT_PRESETS: readonly QuickExportPreset[] = [
  { id: 'fast_original', cut: 'fast', quality: 'original', targetSize: null },
  { id: 'precise_1080', cut: 'precise', quality: { max_short_edge: 1080 }, targetSize: null },
  { id: 'share_10mb', cut: 'precise', quality: { max_short_edge: 1080 }, targetSize: 'mb10' },
  { id: 'share_25mb', cut: 'precise', quality: { max_short_edge: 1080 }, targetSize: 'mb25' },
];

function qualityEquals(a: Quality, b: Quality): boolean {
  if (a === 'original' || b === 'original') return a === b;
  return a.max_short_edge === b.max_short_edge;
}

export const CROP_ASPECTS = ['9:16', '1:1', '4:5'] as const satisfies readonly Crop['aspect'][];

/** What a crop keeps of a picture of this size. Mirrors `crop_area`, but without whole pixels. */
export function cropArea(
  width: number,
  height: number,
  crop: Crop,
): { x: number; y: number; width: number; height: number } {
  const [across = 1, down = 1] = crop.aspect.split(':').map(Number);
  const keptWidth = Math.min(width, (height * across) / down);
  const keptHeight = Math.min(height, (width * down) / across);
  const share = Math.min(1000, Math.max(0, crop.position)) / 1000;
  return {
    x: (width - keptWidth) * share,
    y: (height - keptHeight) * share,
    width: keptWidth,
    height: keptHeight,
  };
}

export function matchQuickExportPreset(
  cut: Cut,
  quality: Quality,
  targetSize: TargetSize | null,
): QuickExportPresetId | null {
  const effectiveTarget = cut === 'precise' ? targetSize : null;
  const hit = QUICK_EXPORT_PRESETS.find(
    (preset) =>
      preset.cut === cut &&
      qualityEquals(preset.quality, quality) &&
      preset.targetSize === effectiveTarget,
  );
  return hit?.id ?? null;
}

/** Up to 1080p, formats that fit into MP4 are preferred. Mirrors `Quality::prefers_mp4`. */
export function savesAsMkv(
  originalContainer: SourceInfo['original_container'],
  cut: Cut,
  quality: Quality,
): boolean {
  if (originalContainer !== 'mkv' || cut === 'precise') return false;
  return quality === 'original' || quality.max_short_edge > 1080;
}

const MAX_DROPPED_TEXT_LEN = 8192;
const STANDALONE_HTTPS_URL = /^https:\/\/[^\s<>"{}|\\^`[\]]+$/i;

/** Extracts clean standalone https URLs from drag-and-drop or clipboard text (max 10). */
export function extractDroppedUrls(raw: string, maxUrls = 10): string[] {
  if (!raw || raw.length > MAX_DROPPED_TEXT_LEN || maxUrls <= 0) return [];
  const seen = new Set<string>();
  const urls: string[] = [];
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    if (!STANDALONE_HTTPS_URL.test(trimmed)) continue;
    if (!seen.has(trimmed)) {
      seen.add(trimmed);
      urls.push(trimmed);
      if (urls.length >= maxUrls) break;
    }
  }
  return urls;
}

/**
 * Computes `before_clip_id` for a board `move_clip` op after removing `draggedId`.
 * Returns `undefined` when dropping produces the exact same sequence order.
 */
export function reorderBeforeClipId(
  sequence: readonly string[],
  draggedId: string,
  targetId: string,
  placeAfter: boolean,
): string | null | undefined {
  if (!draggedId || !targetId || draggedId === targetId) return undefined;
  const origIdx = sequence.indexOf(draggedId);
  if (origIdx < 0) return undefined;
  const remaining = sequence.filter((id) => id !== draggedId);
  const targetIdx = remaining.indexOf(targetId);
  if (targetIdx < 0) return undefined;
  const insertIdx = placeAfter ? targetIdx + 1 : targetIdx;
  if (insertIdx === origIdx) return undefined;
  return remaining[insertIdx] ?? null;
}

export interface HighlightSegment {
  offset: number;
  text: string;
  matched: boolean;
}

/** Splits plain text into matched/unmatched spans for safe React highlighting (zero HTML). */
export function splitHighlightSegments(text: string, query: string): HighlightSegment[] {
  if (!text) return [];
  const terms = [...new Set(query.trim().toLowerCase().split(/\s+/).filter(Boolean))];
  if (terms.length === 0) return [{ offset: 0, text, matched: false }];

  const lower = text.toLowerCase();
  const spans: Array<[number, number]> = [];
  for (const term of terms) {
    let at = 0;
    while (at < lower.length) {
      const idx = lower.indexOf(term, at);
      if (idx < 0) break;
      spans.push([idx, idx + term.length]);
      at = idx + term.length;
    }
  }
  if (spans.length === 0) return [{ offset: 0, text, matched: false }];

  spans.sort((a, b) => a[0] - b[0] || b[1] - a[1]);
  const merged: Array<[number, number]> = [];
  for (const [start, end] of spans) {
    const prev = merged[merged.length - 1];
    if (prev && start <= prev[1]) {
      prev[1] = Math.max(prev[1], end);
    } else {
      merged.push([start, end]);
    }
  }

  const out: HighlightSegment[] = [];
  let cursor = 0;
  for (const [start, end] of merged) {
    if (start > cursor)
      out.push({ offset: cursor, text: text.slice(cursor, start), matched: false });
    out.push({ offset: start, text: text.slice(start, end), matched: true });
    cursor = end;
  }
  if (cursor < text.length) out.push({ offset: cursor, text: text.slice(cursor), matched: false });
  return out;
}

/**
 * Sets either the start (`in`) or end (`out`) boundary to `targetMs`, repairing missing or
 * inverted counterpart values while enforcing `[0, durationMs]`, `MIN_CLIP_MS`, and `maxClipMs`.
 */
export function adjustRangeBoundary(
  currentInMs: number | null,
  currentOutMs: number | null,
  edge: 'in' | 'out',
  targetMs: number,
  durationMs: number,
  maxClipMs?: number | null,
): { inMs: number; outMs: number } | null {
  if (!Number.isFinite(targetMs) || !Number.isFinite(durationMs) || durationMs < MIN_CLIP_MS) {
    return null;
  }
  const total = Math.floor(durationMs);
  const maxLen =
    maxClipMs !== undefined && maxClipMs !== null && Number.isFinite(maxClipMs)
      ? Math.max(MIN_CLIP_MS, Math.min(total, Math.floor(maxClipMs)))
      : total;
  const clampedTarget = Math.max(0, Math.min(total, Math.round(targetMs)));

  if (edge === 'in') {
    const inMs = Math.min(clampedTarget, Math.max(0, total - MIN_CLIP_MS));
    let outMs =
      currentOutMs !== null && Number.isFinite(currentOutMs)
        ? Math.min(total, Math.round(currentOutMs))
        : total;
    if (outMs - inMs < MIN_CLIP_MS) {
      outMs = Math.min(total, inMs + MIN_CLIP_MS);
    }
    if (outMs - inMs > maxLen) {
      outMs = inMs + maxLen;
    }
    return { inMs, outMs };
  }

  const outMs = Math.max(MIN_CLIP_MS, clampedTarget);
  let inMs =
    currentInMs !== null && Number.isFinite(currentInMs) ? Math.max(0, Math.round(currentInMs)) : 0;
  if (outMs - inMs < MIN_CLIP_MS) {
    inMs = Math.max(0, outMs - MIN_CLIP_MS);
  }
  if (outMs - inMs > maxLen) {
    inMs = outMs - maxLen;
  }
  return { inMs, outMs };
}

/**
 * The clip that follows a sent one, with the same length. `null` if the video has less than
 * `MIN_CLIP_MS` left.
 */
export function nextRangeAfterSend(
  inMs: number,
  outMs: number,
  durationMs: number,
): { inMs: number; outMs: number } | null {
  if (durationMs - outMs < MIN_CLIP_MS) return null;
  const length = Math.max(MIN_CLIP_MS, outMs - inMs);
  return { inMs: outMs, outMs: Math.min(durationMs, outMs + length) };
}
