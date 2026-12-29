import type { Cut, ExportFormat } from './generated/contracts';

/** The speeds at which a clip can be saved, in percent of the speed of the source. */
export const SAVED_SPEEDS = [50, 75, 100, 125, 150, 200] as const;

export type SavedSpeed = (typeof SAVED_SPEEDS)[number];

export function speedLabel(speedPct: number): string {
  return `${speedPct / 100}x`;
}

/** How long a part of the source lasts in the saved file. Mirrors `Speed::output_length`. */
export function outputLengthMs(lengthMs: number, speedPct: number): number {
  return Math.floor((lengthMs * 200 + speedPct) / (2 * speedPct));
}

/** A fast cut copies the streams, so it cannot change their speed. */
export function savedSpeed(format: ExportFormat, cut: Cut, chosen: SavedSpeed): SavedSpeed {
  return format === 'video' && cut === 'fast' ? 100 : chosen;
}
