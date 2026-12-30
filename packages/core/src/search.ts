import type { Locale } from './generated/contracts';
import { formatTime } from './time';

/** For a length that is only known to the second. */
export function formatDurationSeconds(ms: number): string {
  return formatTime(ms).replace(/\.\d+$/, '');
}

export function formatViewCount(count: number, locale: Locale): string {
  return new Intl.NumberFormat(locale, { notation: 'compact' }).format(count);
}
