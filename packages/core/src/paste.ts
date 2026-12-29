import { boardClipParts, MAX_BOARD_CLIPS, MAX_CLIP_LABEL_CHARS, type NewBoardClip } from './board';
import { extractDroppedUrls, MIN_CLIP_MS, sanitizeInlineText } from './review';
import { parseTime } from './time';

export interface TimeRange {
  inMs: number;
  outMs: number;
  label: string;
}

const TIME = String.raw`(\d+(?::\d+)+(?:\.\d+)?|\d+(?:\.\d+)?(?:s(?![A-Za-z]))?)`;
const OPEN = String.raw`[\[(【（［〔「『<{]?`;
const CLOSE = String.raw`[\])】）］〕」』>}]?`;
const SEPARATOR = String.raw`(?:\s*(?:-->|->|[-–—~〜～→/到至]|to|부터|から)\s*|\s*\t\s*)`;
const RANGE = new RegExp(`^${TIME}${CLOSE}${SEPARATOR}${OPEN}${TIME}${CLOSE}`);
/** A bullet, a number of a list or an opening bracket in front of the first time. */
const LEAD = /^(?:\s+|[-*•・‣◦▪●]|(?:\d+[.)]|#\d+[.):]?)(?=\s|$)|\d+、|[[(【（［〔「『<{])/;
const LABEL_START = /^[\s:：|｜=→\-–—,，、]+/;
const LABEL_END = /[\s:：|｜=→\-–—,，、]+$/;

function cleanLabel(text: string): string {
  const inner = sanitizeInlineText(text).replace(LABEL_START, '').replace(LABEL_END, '');
  return Array.from(inner).slice(0, MAX_CLIP_LABEL_CHARS).join('').replace(LABEL_END, '');
}

function readTime(token: string) {
  const hasUnit = token.endsWith('s');
  const text = hasUnit ? token.slice(0, -1) : token;
  return { ms: parseTime(text), hasColon: text.includes(':'), hasUnit };
}

/** The range at the start of a line, also a reversed one: it still ends a subtitle above it. */
function readLine(line: string) {
  // Every replacement keeps the length, so that positions also hold for `line`.
  const plain = line
    .replace(/[０-９：．]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
    .replace(/(\d:\d\d:\d\d),(?=\d{3})/g, '$1.');
  let at = 0;
  for (let lead = LEAD.exec(plain); lead; lead = LEAD.exec(plain.slice(at))) at += lead[0].length;
  const match = RANGE.exec(plain.slice(at));
  if (!match) return null;
  const from = readTime(match[1] ?? '');
  const to = readTime(match[2] ?? '');
  // Years and counts such as `2024-2025` are no times.
  if (!(from.hasColon && to.hasColon) && !(from.hasUnit && to.hasUnit)) return null;
  if (from.ms === null || to.ms === null) return null;
  return {
    inMs: from.ms,
    outMs: to.ms,
    rest: line.slice(at + match[0].length).replace(/^\s*(?:까지|まで)/, ''),
    isSubtitle: match[0].includes('-->'),
  };
}

/** One range per line, each with the rest of its line or its subtitle text as the label. */
export function parseTimeRanges(text: string): TimeRange[] {
  const lines = text.split(/\r\n|\r|\n/);
  const read = lines.map(readLine);
  const ranges: TimeRange[] = [];
  for (const [at, line] of read.entries()) {
    if (!line || line.outMs <= line.inMs) continue;
    let label = cleanLabel(line.rest);
    if (!label && line.isSubtitle) {
      let end = at + 1;
      while (lines[end]?.trim() && !read[end]) end += 1;
      const below = lines.slice(at + 1, end);
      // Without a blank line, the number of the next subtitle is the last line.
      if (read[end] && /^\s*\d+\s*$/.test(below.at(-1) ?? '')) below.pop();
      label = cleanLabel(below.join(' ').replace(/<[^>]*>/g, ''));
    }
    ranges.push({ inMs: line.inMs, outMs: line.outMs, label });
    if (ranges.length === MAX_BOARD_CLIPS) break;
  }
  return ranges;
}

/** The ranges of a pasted text. A pasted address wins over times in the same text. */
export function pastedTimeRanges(text: string): TimeRange[] {
  return extractDroppedUrls(text, 1).length > 0 ? [] : parseTimeRanges(text);
}

/** The clips to add for pasted ranges: cut at the end of the video, each range once. */
export function rangeClips(ranges: readonly TimeRange[], durationMs: number): NewBoardClip[] {
  const end = Math.floor(durationMs);
  const seen = new Set<string>();
  return ranges.flatMap(({ inMs, outMs, label }) => {
    const cut = Math.min(end, outMs);
    const key = `${inMs}-${cut}`;
    if (cut - inMs < MIN_CLIP_MS || seen.has(key)) return [];
    seen.add(key);
    return boardClipParts(inMs, cut, label);
  });
}
