import { extractDroppedUrls } from './review';

const YOUTUBE_ID = /^[\w-]{11}$/;
const SHORT_CODE = /^[\w-]{1,64}$/;
const X_USER = /^\w{1,32}$/;
const NUMBER = /^[1-9][0-9]*$/;
/** Authority, path and query. The package has no `URL` of a browser. */
const ADDRESS = /^https:\/\/([^/?#\s]+)([^?#\s]*)(?:\?([^#\s]*))?(?:#\S*)?$/i;

/**
 * The address under which a video is known, or `null` for a link that is not supported.
 * Mirrors `normalize_url`; `tests/fixtures/vectors/url.json` holds the two together.
 */
export function canonicalVideoUrl(raw: string): string | null {
  const match = ADDRESS.exec(raw.trim());
  if (!match) return null;
  const [, authority = '', path = '', query = ''] = match;
  // A user name or another port stays in the name and matches no host below.
  const host = authority.toLowerCase().replace(/:443$/, '');
  const parts = path.split('/').filter(Boolean);
  const [first = '', second = '', third = '', fourth = '', fifth = ''] = parts;
  const youtube = (id: string | undefined) =>
    id && YOUTUBE_ID.test(id) ? `https://www.youtube.com/watch?v=${id}` : null;

  switch (host) {
    case 'youtu.be':
      return parts.length === 1 ? youtube(first) : null;
    case 'youtube.com':
    case 'www.youtube.com':
    case 'm.youtube.com':
    case 'music.youtube.com':
      if (parts.length === 1 && first === 'watch') {
        return youtube(
          query
            .split('&')
            .find((pair) => pair.startsWith('v='))
            ?.slice(2),
        );
      }
      return parts.length === 2 && ['shorts', 'live', 'embed'].includes(first)
        ? youtube(second)
        : null;
    case 'tiktok.com':
    case 'www.tiktok.com':
    case 'm.tiktok.com':
      if (parts.length === 3 && second === 'video') {
        return /^@[\w.-]+$/.test(first) && NUMBER.test(third)
          ? `https://www.tiktok.com/${first}/video/${third}`
          : null;
      }
      return parts.length === 2 &&
        first === 't' &&
        host !== 'm.tiktok.com' &&
        SHORT_CODE.test(second)
        ? `https://www.tiktok.com/t/${second}`
        : null;
    case 'vm.tiktok.com':
    case 'vt.tiktok.com':
      return parts.length === 1 && SHORT_CODE.test(first) ? `https://${host}/${first}` : null;
    case 'x.com':
    case 'www.x.com':
    case 'mobile.x.com':
    case 'twitter.com':
    case 'www.twitter.com':
    case 'mobile.twitter.com': {
      if (!X_USER.test(first) || !['status', 'statuses'].includes(second) || !NUMBER.test(third)) {
        return null;
      }
      const post = `https://x.com/i/status/${third}`;
      if (parts.length === 3) return post;
      if (parts.length !== 5 || fourth !== 'video' || !NUMBER.test(fifth)) return null;
      return fifth === '1' ? post : `${post}/video/${fifth}`;
    }
    default:
      return null;
  }
}

/** The supported links of a pasted or dropped text, one per video, as they were written. */
export function supportedLinks(raw: string): string[] {
  const byVideo = new Map<string, string>();
  for (const link of extractDroppedUrls(raw, Number.MAX_SAFE_INTEGER)) {
    const video = canonicalVideoUrl(link);
    if (video && !byVideo.has(video)) byVideo.set(video, link);
  }
  return [...byVideo.values()];
}
