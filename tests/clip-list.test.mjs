import { describe, expect, test } from 'vitest';
import { chaptersText, markdownNotesText } from '../packages/core/src/index.ts';

const link = 'https://www.youtube.com/watch?v=aaaaaaaaaaa';
const entry = (extra = {}) => ({
  label: 'Intro',
  title: 'A talk',
  channel: 'Someone',
  platform: 'youtube',
  url: link,
  in_ms: 90_000,
  out_ms: 135_000,
  ...extra,
});

describe('chapters as text', () => {
  test('starts at 0:00, adds up the lengths and falls back to the video title', () => {
    const entries = [entry(), entry({ label: '', in_ms: 0, out_ms: 5_000 }), entry()];
    expect(chaptersText(entries)).toBe('0:00 Intro\n0:45 A talk\n0:50 Intro');
  });

  test('merges clips that continue each other under one title', () => {
    const next = entry({ in_ms: 135_000, out_ms: 140_000 });
    const last = entry({ in_ms: 140_000, out_ms: 150_000 });
    const other = entry({ label: 'End', in_ms: 150_000, out_ms: 160_000 });
    expect(chaptersText([entry(), next, last, other])).toBe('0:00 Intro\n1:00 End');
  });

  test('does not merge other videos, other labels or gaps', () => {
    const from = { in_ms: 135_000, out_ms: 140_000 };
    for (const extra of [{ url: `${link}x` }, { label: 'Other' }, { in_ms: 135_001 }]) {
      expect(chaptersText([entry(), entry({ ...from, ...extra })]).split('\n')).toHaveLength(2);
    }
  });

  test('takes the starts of the finished video and never breaks a line', () => {
    const entries = [entry({ label: 'a\nb' }), entry()];
    expect(chaptersText(entries, [0, 3_600_000])).toBe('0:00 a b\n1:00:00 Intro');
  });
});

describe('notes as Markdown', () => {
  test('links each time and names label, title and channel', () => {
    expect(markdownNotesText([entry(), entry({ in_ms: 0 })])).toBe(
      `- [0:00](${link}&t=90) **Intro** — A talk (Someone)\n- [0:45](${link}) **Intro** — A talk (Someone)`,
    );
  });

  test('leaves out an empty or repeated label and an unknown channel', () => {
    for (const label of ['', 'A talk']) {
      expect(markdownNotesText([entry({ label, channel: null })])).toBe(
        `- [0:00](${link}&t=90) A talk`,
      );
    }
  });

  test('escapes brackets and writes a plain time without a canonical link', () => {
    const odd = entry({
      label: '[x](y)',
      title: 'A **b**',
      channel: null,
      url: 'https://a.invalid',
    });
    expect(markdownNotesText([odd])).toBe('- 0:00 **\\[x\\](y)** — A \\*\\*b\\*\\*');
  });
});
