import { describe, expect, test } from 'vitest';
import { boardRangesOfSource, resolveShortcut } from '../packages/core/src/index.ts';

const source = (source_id, platform, media_id) => ({ source_id, platform, media_id });
const clip = (clip_id, source_id, in_ms, out_ms) => ({
  clip_id,
  source_id,
  in_ms,
  out_ms,
  label: clip_id,
});

describe('ranges on the board', () => {
  const edl = {
    sources: [source('s1', 'youtube', 'abc'), source('s2', 'x', 'abc')],
    clips: [clip('a', 's1', 1000, 2000), clip('b', 's2', 0, 500), clip('c', 's1', 0, 900)],
  };

  test('only those of the shown source', () => {
    expect(boardRangesOfSource(edl, { platform: 'youtube', media_id: 'abc' })).toEqual([
      { id: 'a', in_ms: 1000, out_ms: 2000, label: 'a' },
      { id: 'c', in_ms: 0, out_ms: 900, label: 'c' },
    ]);
    expect(boardRangesOfSource(edl, { platform: 'tiktok', media_id: 'abc' })).toEqual([]);
  });
});

describe('save picture shortcut', () => {
  const key = {
    code: 'KeyF',
    shiftKey: false,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    isComposing: false,
    targetKind: 'none',
  };

  test('F in the quick view only, never while typing', () => {
    expect(resolveShortcut(key, 'quick', 'windows')).toEqual({ kind: 'save_picture' });
    expect(resolveShortcut(key, 'workbench', 'windows')).toBeNull();
    expect(resolveShortcut({ ...key, targetKind: 'text_input' }, 'quick', 'macos')).toBeNull();
    expect(resolveShortcut({ ...key, ctrlKey: true }, 'quick', 'windows')).toBeNull();
  });
});
