/** A rough size of the file that is about to be saved. */
import type { ExportFormat, TargetSize } from './generated/contracts';
import { TARGET_SIZES } from './review';
import { outputLengthMs } from './speed';

/** About 192 kbit/s. */
const SOUND_BYTES_PER_MS = 24;

export interface SizeEstimate {
  bytes: number;
  /** The file is at most this large, rather than about this large. */
  isCap: boolean;
}

export function estimateExportBytes({
  durationMs,
  rangeMs,
  estSourceBytes,
  format,
  targetSize,
  speedPct,
}: {
  /** Of the video. */
  durationMs: number;
  rangeMs: number;
  /** Of the whole video, as far as the platform says. */
  estSourceBytes: number | null | undefined;
  format: ExportFormat;
  targetSize: TargetSize | null;
  speedPct: number;
}): SizeEstimate | null {
  if (format === 'video' && targetSize) {
    const megabytes = TARGET_SIZES.find((size) => size.value === targetSize)?.megabytes;
    return megabytes ? { bytes: megabytes * 1_000_000, isCap: true } : null;
  }
  if (!(rangeMs > 0)) return null;
  const outputMs = outputLengthMs(rangeMs, speedPct);
  if (format === 'm4a' || format === 'mp3') {
    return { bytes: Math.round(outputMs * SOUND_BYTES_PER_MS), isCap: false };
  }
  if (format !== 'video' || !estSourceBytes || !(estSourceBytes > 0) || !(durationMs > 0)) {
    return null;
  }
  return { bytes: Math.round(estSourceBytes * (outputMs / durationMs)), isCap: false };
}

/** `≤ 25 MB` or `~4.2 MB`, in units of a thousand. */
export function formatApproxBytes({ bytes, isCap }: SizeEstimate): string {
  const units = ['KB', 'MB', 'GB'];
  let value = bytes / 1_000;
  let unit = 0;
  // 999.95 would be written as 1000.
  while (value >= 999.5 && unit < units.length - 1) {
    value /= 1_000;
    unit += 1;
  }
  const rounded = unit === 0 ? Math.max(1, Math.round(value)) : Math.round(value * 10) / 10;
  return `${isCap ? '\u2264 ' : '~'}${rounded} ${units[unit]}`;
}
