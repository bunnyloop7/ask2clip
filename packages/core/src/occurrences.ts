import { boardClipParts, type NewBoardClip } from './board';
import type { Cue } from './generated/contracts';
import { isUnspacedScript, joinLines, MIN_CLIP_MS, sanitizeInlineText } from './review';

/** How much of the sound around the matched words a clip keeps. */
const WORD_PAD_MS = 1_000;
const CJK = /[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af]/u;

/** One place where a phrase is said. */
export interface Occurrence {
  /** The matched words, or the whole cues where there are no word times. */
  startMs: number;
  endMs: number;
  /** What a clip of this place covers, not yet limited to the video. */
  clipInMs: number;
  clipOutMs: number;
  firstCue: number;
  lastCue: number;
}

interface Folded {
  text: string;
  /** Per code unit of `text`: the cue, and which of its visible characters. */
  cueAt: number[];
  charAt: number[];
}

/**
 * Case, width and spaces as in `normalize_search_text`. Between two characters of a script that is
 * written without spaces, a space or the border of a cue is dropped.
 */
function fold(lines: readonly string[]): Folded {
  const folded: Folded = { text: '', cueAt: [], charAt: [] };
  let hasGap = false;
  let isAfterUnspaced = false;
  const push = (units: string, cue: number, char: number) => {
    folded.text += units;
    for (let i = 0; i < units.length; i += 1) {
      folded.cueAt.push(cue);
      folded.charAt.push(char);
    }
  };
  lines.forEach((line, cue) => {
    let char = 0;
    for (const raw of line) {
      if (/\s/u.test(raw)) {
        hasGap = true;
        continue;
      }
      const code = raw.codePointAt(0) ?? 0;
      const narrow = code >= 0xff01 && code <= 0xff5e ? String.fromCodePoint(code - 0xfee0) : raw;
      const isUnspaced = isUnspacedScript(narrow);
      if (hasGap && folded.text && !(isAfterUnspaced && isUnspaced)) push(' ', cue, -1);
      push(narrow.toLowerCase(), cue, char);
      char += 1;
      hasGap = false;
      isAfterUnspaced = isUnspaced;
    }
    hasGap = true;
  });
  return folded;
}

function isLongEnough(folded: string): boolean {
  const length = [...folded].length;
  return length >= 2 || (length === 1 && CJK.test(folded));
}

/** At least 2 characters, or 1 CJK character. */
export function isSearchablePhrase(query: string): boolean {
  return isLongEnough(fold([query]).text);
}

/** The word that holds the visible character `char` of its cue. */
function wordAt(cue: Cue, char: number) {
  let seen = 0;
  return cue.words?.find((word) => {
    seen += [...word.text.replace(/\s/gu, '')].length;
    return seen > char;
  });
}

/** Every place where `query` is said, in the running text of all cues. */
export function findOccurrences(cues: readonly Cue[], query: string): Occurrence[] {
  const needle = fold([query]).text;
  if (!isLongEnough(needle)) return [];
  const { text, cueAt, charAt } = fold(cues.map((cue) => cue.text));
  const found: Occurrence[] = [];
  for (let at = text.indexOf(needle); at >= 0; at = text.indexOf(needle, at + needle.length)) {
    const last = at + needle.length - 1;
    const firstCue = cueAt[at] ?? 0;
    const lastCue = cueAt[last] ?? 0;
    const head = cues[firstCue];
    const tail = cues[lastCue];
    if (!head || !tail) continue;
    const from = wordAt(head, charAt[at] ?? 0);
    const to = wordAt(tail, charAt[last] ?? 0);
    const startMs = (from ?? head).start_ms;
    const endMs = (to ?? tail).end_ms;
    found.push({
      startMs,
      endMs,
      clipInMs: from ? startMs - WORD_PAD_MS : startMs,
      clipOutMs: to ? endMs + WORD_PAD_MS : endMs,
      firstCue,
      lastCue,
    });
  }
  return found;
}

/** Ranges that overlap or touch are one clip, labelled with the text of its cues. */
export function occurrenceClips(
  cues: readonly Cue[],
  occurrences: readonly Occurrence[],
  durationMs: number,
): NewBoardClip[] {
  const total = Math.floor(durationMs);
  if (!(total >= MIN_CLIP_MS)) return [];
  const ranges = occurrences
    .map((place) => {
      let inMs = Math.max(0, Math.min(total, Math.floor(place.clipInMs)));
      const outMs = Math.min(total, Math.max(Math.ceil(place.clipOutMs), inMs + MIN_CLIP_MS));
      inMs = Math.min(inMs, outMs - MIN_CLIP_MS);
      const held = [];
      for (let cue = place.firstCue; cue <= place.lastCue; cue += 1) held.push(cue);
      return { inMs, outMs, held };
    })
    .sort((a, b) => a.inMs - b.inMs);
  const joined: typeof ranges = [];
  for (const range of ranges) {
    const last = joined[joined.length - 1];
    if (last && range.inMs <= last.outMs) {
      last.outMs = Math.max(last.outMs, range.outMs);
      last.held.push(...range.held);
    } else {
      joined.push(range);
    }
  }
  return joined.flatMap(({ inMs, outMs, held }) => {
    const lines = [...new Set(held)].flatMap((at) => cues[at]?.text.split(/[\r\n]+/) ?? []);
    return boardClipParts(inMs, outMs, sanitizeInlineText(joinLines(lines)));
  });
}
