import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { messagesFor, resolveShortcut } from '../packages/core/src/index.ts';

const DESKTOP_SRC = join(import.meta.dirname, '..', 'apps', 'desktop', 'src');

function listTsxFiles(dir) {
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...listTsxFiles(full));
    else if (entry.name.endsWith('.ts') || entry.name.endsWith('.tsx')) out.push(full);
  }
  return out;
}

describe('Slice 1 UI security (S12), keyboard accessibility, and i18n checks', () => {
  it('enforces S12 plain-text rendering with zero raw HTML sinks in desktop UI', () => {
    const files = listTsxFiles(DESKTOP_SRC);
    expect(files.length).toBeGreaterThanOrEqual(4);
    const forbidden = [
      'dangerouslySetInnerHTML',
      '.innerHTML',
      '.outerHTML',
      'document.write(',
      'eval(',
      'new Function(',
    ];
    for (const file of files) {
      const content = readFileSync(file, 'utf8');
      for (const sink of forbidden) {
        expect(content.includes(sink), `${file} must not contain ${sink}`).toBe(false);
      }
    }
  });

  it('guards Korean/Japanese/Chinese IME composition and text inputs across Quick Clip shortcuts', () => {
    const blockedKeys = ['KeyI', 'KeyO', 'KeyL', 'KeyM', 'Space', 'ArrowLeft', 'ArrowRight'];
    for (const code of blockedKeys) {
      expect(
        resolveShortcut(
          {
            code,
            shiftKey: false,
            ctrlKey: false,
            metaKey: false,
            altKey: false,
            isComposing: true,
            keyCode: 229,
            targetKind: 'none',
          },
          'quick',
          'macos',
        ),
      ).toBeNull();
      expect(
        resolveShortcut(
          {
            code,
            shiftKey: false,
            ctrlKey: false,
            metaKey: false,
            altKey: false,
            isComposing: false,
            keyCode: 0,
            targetKind: 'text_input',
          },
          'quick',
          'windows',
        ),
      ).toBeNull();
    }
    expect(
      resolveShortcut(
        {
          code: 'Escape',
          shiftKey: false,
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          keyCode: 27,
          targetKind: 'text_input',
        },
        'quick',
        'macos',
      ),
    ).toEqual({ kind: 'close_quick' });
  });

  it('keeps UI labels compact across all 4 locales for popup width bounds', () => {
    for (const locale of ['en', 'zh', 'ja', 'ko']) {
      const catalog = messagesFor(locale);
      expect(catalog.exportClip.length).toBeLessThanOrEqual(24);
      expect(catalog.exportFull.length).toBeLessThanOrEqual(32);
      expect(catalog.doctorRunPlan.length).toBeLessThanOrEqual(32);
    }
  });
});
