import { readFileSync } from 'node:fs';
import { describe, expect, test } from 'vitest';
import { jobAnnouncement, messagesFor, spokenTime } from '../packages/core/src/index.ts';

describe('a time as it is read out', () => {
  test('in the language of the app', () => {
    expect(spokenTime(243_000, 'ko')).toBe('4분 3초');
    expect(spokenTime(243_000, 'en')).toBe('4 minutes 3 seconds');
    expect(spokenTime(243_000, 'ja')).toBe('4分3秒');
    expect(spokenTime(243_000, 'zh')).toBe('4分钟3秒钟');
  });

  test('tenths only when they are not zero, no empty parts', () => {
    expect(spokenTime(3_723_450, 'en')).toBe('1 hour 2 minutes 3.4 seconds');
    expect(spokenTime(1099, 'en')).toBe('1 second');
    expect(spokenTime(240_000, 'en')).toBe('4 minutes');
    expect(spokenTime(3_600_500, 'en')).toBe('1 hour 0.5 seconds');
    expect(spokenTime(0, 'en')).toBe('0 seconds');
  });
});

describe('the announcement of a finished job', () => {
  const t = messagesFor('en');
  const job = (state, extra = {}) => ({
    job_id: 'j',
    kind: 'quick_export',
    state,
    created_at: '',
    items: [{ index: 0, state: 'pending' }],
    ...extra,
  });

  test('nothing while it runs', () => {
    expect(jobAnnouncement(job('PROCESSING'), 'Lecture 1', 'en', t)).toBeNull();
  });

  test('done, cancelled and failed', () => {
    expect(jobAnnouncement(job('COMPLETED'), 'Lecture 1', 'en', t)).toBe('Lecture 1: done');
    expect(jobAnnouncement(job('CANCELLED'), 'Lecture 1', 'en', t)).toBe('Lecture 1: Cancelled');
    const failed = job('FAILED', { error: { code: 'DISK_SPACE_LOW' } });
    expect(jobAnnouncement(failed, 'Lecture 1', 'en', t)).toMatch(/^Lecture 1: .*disk/i);
  });

  test('named by the file, else the label, else the kind', () => {
    const named = job('COMPLETED', { items: [{ index: 0, output_name: 'a$&.mp4' }] });
    expect(jobAnnouncement(named, 'Lecture 1', 'en', t)).toBe('a$&.mp4: done');
    expect(jobAnnouncement(job('COMPLETED'), undefined, 'en', t)).toBe('Quick Clip: done');
  });
});

const css = readFileSync(new URL('../apps/desktop/src/styles.css', import.meta.url), 'utf8');

const variables = (block) =>
  Object.fromEntries(
    [...block.matchAll(/(--[a-z-]+):\s*([^;]+);/g)].map((match) => [match[1], match[2].trim()]),
  );
const light = variables(/^:root\s*\{([^}]*)\}/m.exec(css)[1]);
const dark = {
  ...light,
  ...variables(/prefers-color-scheme: dark\)\s*\{\s*:root\s*\{([^}]*)\}/.exec(css)[1]),
};

function colour(text) {
  const hex = /^#([0-9a-f]{6})$/i.exec(text);
  if (hex) return [0, 2, 4].map((at) => Number.parseInt(hex[1].slice(at, at + 2), 16)).concat(1);
  return /^rgba\((.*)\)$/.exec(text)[1].split(',').map(Number);
}

/** A background is a list from the top layer down to an opaque one. */
function flatten(theme, layers) {
  return layers
    .map((name) => colour(theme[name]))
    .reduceRight((below, [r, g, b, a]) =>
      [r, g, b].map((value, i) => value * a + below[i] * (1 - a)),
    );
}

function luminance(rgb) {
  const [r, g, b] = rgb.slice(0, 3).map((value) => {
    const v = value / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a, b) {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (high + 0.05) / (low + 0.05);
}

const BASES = ['--bg', '--surface', '--surface-subtle'];
const PAIRS = [
  ['--accent-text', ['--accent-fill']],
  ['--accent-text', ['--accent-fill-hover']],
  ['--text-muted', ['--accent-soft', '--surface']],
  // Where the accent itself is used as text.
  ['--accent', ['--bg']],
  ['--accent', ['--surface']],
  ...BASES.flatMap((base) => [
    ['--text-muted', [base]],
    ['--accent-on-soft', ['--accent-soft', base]],
    ['--success', [base]],
    ['--success', ['--success-soft', base]],
    ['--warn', [base]],
    ['--warn', ['--warn-soft', base]],
    ['--danger', [base]],
    ['--danger', ['--danger-soft', base]],
  ]),
];

describe('contrast of text on its background', () => {
  for (const [name, theme] of Object.entries({ light, dark })) {
    test(`${name} theme: at least 4.5:1`, () => {
      const low = PAIRS.map(([text, layers]) => [
        text,
        layers.join(' on '),
        contrast(colour(theme[text]), flatten(theme, layers)).toFixed(2),
      ]).filter(([, , ratio]) => Number(ratio) < 4.5);
      expect(low).toEqual([]);
    });
  }

  test('filled and selected controls use the variables made for them', () => {
    expect(css).toMatch(/\.btn-primary \{\s*background: var\(--accent-fill\);/);
    for (const selector of ['.pill-active', '.badge-accent', 'button[aria-current="page"]']) {
      const start = css.indexOf(`\n${selector} {`);
      expect(start, selector).toBeGreaterThan(-1);
      expect(css.slice(start, css.indexOf('}', start)), selector).toContain(
        'color: var(--accent-on-soft);',
      );
    }
  });
});
