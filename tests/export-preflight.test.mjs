import { describe, expect, test } from 'vitest';
import { boardExportPreflight } from '../packages/core/src/index.ts';

const composite = (frame, fit = 'blur_pad') => ({
  mode: 'composite',
  cut: 'precise',
  quality: 'original',
  composite: { frame, fit },
});
const individual = (cut = 'fast', quality = 'original') => ({
  mode: 'individual',
  cut,
  quality,
  composite: null,
});
const matched = { kind: 'match_first_clip', short_edge: 1080 };

/** `rows` are the media ids of the clips; `logins` those of videos that need cookies. */
function edlOf(settings, rows, logins = []) {
  const ids = [...new Set(rows)];
  return {
    sources: ids.map((id) => ({
      source_id: id,
      platform: 'youtube',
      media_id: id,
      login_required: logins.includes(id),
    })),
    clips: rows.map((id, index) => ({ clip_id: `c${index}`, source_id: id })),
    sequence: rows.map((_, index) => `c${index}`),
    export: settings,
  };
}
const probed = (short_edges, original_container = 'mp4') => ({ short_edges, original_container });

describe('before the board is exported', () => {
  test('says that a small video will be scaled up', () => {
    const videos = {
      'youtube:a': probed([360, 720]),
      'youtube:b': probed([2160, 1080]),
      'youtube:c': probed([]),
    };
    expect(boardExportPreflight(edlOf(composite(matched), ['a', 'b', 'c']), videos)).toEqual([
      { kind: 'upscale', lowestEdge: 720, targetEdge: 1080 },
    ]);
    const fixed = { kind: 'fixed', aspect: '16:9', width: 1280, height: 720 };
    expect(boardExportPreflight(edlOf(composite(fixed), ['a', 'b']), videos)).toEqual([]);
    expect(boardExportPreflight(edlOf(individual('precise'), ['a']), videos)).toEqual([]);
  });

  test('counts each video that needs cookies once', () => {
    const edl = edlOf(individual('precise'), ['a', 'a', 'b', 'c'], ['a', 'b']);
    expect(boardExportPreflight(edl, {})).toEqual([{ kind: 'login_full_download', count: 2 }]);
  });

  test('says that a center crop cuts edges off', () => {
    const edl = edlOf(composite(matched, 'crop_center'), ['a']);
    expect(boardExportPreflight(edl, {})).toEqual([{ kind: 'crop_center_clipping' }]);
  });

  test('counts the clips that a fast cut saves as MKV', () => {
    const videos = { 'youtube:a': probed([2160], 'mkv'), 'youtube:b': probed([2160]) };
    const rows = ['a', 'a', 'b'];
    expect(boardExportPreflight(edlOf(individual(), rows), videos)).toEqual([
      { kind: 'fast_mkv', count: 2 },
    ]);
    const capped = individual('fast', { max_short_edge: 1080 });
    expect(boardExportPreflight(edlOf(capped, rows), videos)).toEqual([]);
    expect(boardExportPreflight(edlOf(individual('precise'), rows), videos)).toEqual([]);
  });

  test('has nothing to say about a clean or an empty board', () => {
    const videos = { 'youtube:a': probed([1080]) };
    expect(boardExportPreflight(edlOf(composite(matched), ['a']), videos)).toEqual([]);
    expect(boardExportPreflight(edlOf(composite(matched, 'crop_center'), []), videos)).toEqual([]);
  });
});
