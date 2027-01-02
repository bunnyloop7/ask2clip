/** The part of a video that the timeline shows. */
export interface TimelineView {
  startMs: number;
  endMs: number;
}

export const MIN_TIMELINE_SPAN_MS = 2_000;
export const TIMELINE_ZOOM_STEP = 1.6;
const DEFAULT_FPS = 30;

export function fullTimelineView(durationMs: number): TimelineView {
  return { startMs: 0, endMs: Math.max(1, durationMs) };
}

function fitView(startMs: number, spanMs: number, durationMs: number): TimelineView {
  const total = Math.max(1, durationMs);
  const span = Math.min(total, Math.max(Math.min(total, MIN_TIMELINE_SPAN_MS), spanMs));
  const start = Math.max(0, Math.min(total - span, startMs));
  return { startMs: start, endMs: start + span };
}

/** Shows less for a `factor` above 1. `anchorMs` stays where it is on the screen. */
export function zoomTimeline(
  view: TimelineView,
  durationMs: number,
  anchorMs: number,
  factor: number,
): TimelineView {
  const span = view.endMs - view.startMs;
  const anchor = Math.max(view.startMs, Math.min(view.endMs, anchorMs));
  const next = fitView(0, span / factor, durationMs);
  const nextSpan = next.endMs - next.startMs;
  const share = (anchor - view.startMs) / span;
  return fitView(anchor - share * nextSpan, nextSpan, durationMs);
}

export function panTimeline(view: TimelineView, durationMs: number, deltaMs: number): TimelineView {
  return fitView(view.startMs + deltaMs, view.endMs - view.startMs, durationMs);
}

/** Shows a range with some room on both sides. */
export function timelineViewOfRange(inMs: number, outMs: number, durationMs: number): TimelineView {
  const length = Math.max(0, outMs - inMs);
  const span = Math.max(MIN_TIMELINE_SPAN_MS, length * 1.25);
  return fitView((inMs + outMs - span) / 2, span, durationMs);
}

/** Turns the page when the position leaves the view, but leaves a view alone that looks elsewhere. */
export function followTimelinePosition(
  view: TimelineView,
  durationMs: number,
  previousMs: number,
  currentMs: number,
): TimelineView {
  const isVisible = (ms: number) => ms >= view.startMs && ms <= view.endMs;
  const isJump = Math.abs(currentMs - previousMs) > 2_000;
  if (isVisible(currentMs) || (!isVisible(previousMs) && !isJump)) return view;
  const span = view.endMs - view.startMs;
  return fitView(currentMs - span * 0.1, span, durationMs);
}

/** Moves a selected range while keeping its exact duration inside the video. */
export function slipTimelineRange(
  inMs: number,
  outMs: number,
  deltaMs: number,
  durationMs: number,
): { inMs: number; outMs: number } {
  const total = Math.max(1, Math.floor(durationMs));
  const clampedIn = Math.max(0, Math.min(total, Math.round(inMs)));
  const clampedOut = Math.max(clampedIn, Math.min(total, Math.round(outMs)));
  const span = clampedOut - clampedIn;
  const maxStart = Math.max(0, total - span);
  const nextIn = Math.max(0, Math.min(maxStart, Math.round(clampedIn + deltaMs)));
  return { inMs: nextIn, outMs: nextIn + span };
}

export interface SkimPointerInput {
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  buttons: number;
  isDragging: boolean;
}

/** Hovering with only Shift held skims the timeline without clicking or dragging. */
export function isSkimPointer(input: SkimPointerInput): boolean {
  return (
    input.shiftKey &&
    !input.ctrlKey &&
    !input.metaKey &&
    !input.altKey &&
    input.buttons === 0 &&
    !input.isDragging
  );
}

/** The time of the next or previous frame, in whole milliseconds that lie inside this frame. */
export function stepFrameMs(
  currentMs: number,
  fpsMilli: number | null | undefined,
  delta: -1 | 1,
  durationMs: number,
): number {
  const fps = fpsMilli && fpsMilli > 0 ? fpsMilli / 1000 : DEFAULT_FPS;
  const frame = Math.floor((currentMs * fps) / 1000 + 1e-6);
  const next = Math.ceil((Math.max(0, frame + delta) * 1000) / fps - 1e-6);
  return Math.max(0, Math.min(Math.floor(durationMs), next));
}
