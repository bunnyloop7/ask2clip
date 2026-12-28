const DAY_MS = 24 * 60 * 60 * 1000;

/** Platforms change often enough that older versions tend to fail. */
export const YT_DLP_MAX_AGE_DAYS = 90;

/** `yt-dlp` versions are release dates. `false` for anything else. */
export function isYtDlpOutdated(version: string | null | undefined, nowMs = Date.now()): boolean {
  const date = /^(\d{4})\.(\d{2})\.(\d{2})(?:\D|$)/.exec(version ?? '');
  if (!date) return false;
  const released = Date.UTC(Number(date[1]), Number(date[2]) - 1, Number(date[3]));
  return nowMs - released > YT_DLP_MAX_AGE_DAYS * DAY_MS;
}
