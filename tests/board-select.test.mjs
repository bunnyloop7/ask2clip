import { describe, expect, test } from 'vitest';
import {
  clipAfterRemoval,
  clipListEntries,
  clipListText,
  duplicateClipOps,
  formatClock,
  moveBlockOps,
  NO_SELECTION,
  resolveShortcut,
  reverseOrderOps,
  selectedClipIds,
  selectionReducer,
  sortBySourceAndTimeOps,
  stepClipId,
} from '../packages/core/src/index.ts';

const order = ['a', 'b', 'c', 'd', 'e'];

/** Runs the events and returns the chosen clips in the order of the board. */
function choose(events, currentId = 'b') {
  const context = { order, currentId };
  const selection = events.reduce(
    (state, event) => selectionReducer(state, event, context),
    NO_SELECTION,
  );
  return selectedClipIds(selection, order, currentId);
}

const toggle = (id) => ({ type: 'toggle', id });
const to = (id) => ({ type: 'extend_to', id });
const by = (delta) => ({ type: 'extend_by', delta });

describe('choosing several clips', () => {
  test('is the current clip until more are chosen', () => {
    expect(choose([])).toEqual(['b']);
    expect(choose([], null)).toEqual([]);
    expect(choose([], 'gone')).toEqual([]);
  });

  test('adds and removes single rows', () => {
    expect(choose([toggle('d')])).toEqual(['b', 'd']);
    expect(choose([toggle('d'), toggle('a')])).toEqual(['a', 'b', 'd']);
    expect(choose([toggle('d'), toggle('d')])).toEqual(['b']);
    expect(choose([toggle('d'), toggle('b')])).toEqual(['d']);
    expect(choose([toggle('d')], null)).toEqual(['d']);
  });

  test('extends from the anchor, in both directions', () => {
    expect(choose([to('d')])).toEqual(['b', 'c', 'd']);
    expect(choose([to('d'), to('a')])).toEqual(['a', 'b']);
    expect(choose([toggle('d'), to('e')])).toEqual(['d', 'e']);
    expect(choose([by(1), by(1)])).toEqual(['b', 'c', 'd']);
    expect(choose([by(1), by(1), by(-1)])).toEqual(['b', 'c']);
    expect(choose([by(-1), by(-1)])).toEqual(['a', 'b']);
    expect(choose([by(1)], null)).toEqual(['a']);
  });

  test('takes all, and goes back to one', () => {
    expect(choose([{ type: 'all' }])).toEqual(order);
    expect(choose([{ type: 'all' }, { type: 'none' }])).toEqual(['b']);
  });

  test('forgets clips that have left the board', () => {
    const selection = selectionReducer(NO_SELECTION, toggle('d'), { order, currentId: 'b' });
    expect(selectedClipIds(selection, ['a', 'b', 'c'], 'b')).toEqual(['b']);
    expect(selectedClipIds(selection, ['a', 'c'], null)).toEqual([]);
  });

  test('steps through the board and stops at its ends', () => {
    expect(stepClipId(order, 'b', 'next')).toBe('c');
    expect(stepClipId(order, 'b', 'previous')).toBe('a');
    expect(stepClipId(order, 'e', 'next')).toBe('e');
    expect(stepClipId(order, 'a', 'previous')).toBe('a');
    expect(stepClipId(order, null, 'next')).toBe('a');
    expect(stepClipId(order, null, 'previous')).toBe('e');
    expect(stepClipId(order, 'c', 'first')).toBe('a');
    expect(stepClipId(order, 'c', 'last')).toBe('e');
    expect(stepClipId([], null, 'next')).toBeNull();
  });
});

/** What the board looks like after the operations, as `edl_apply_ops` does them. */
function apply(sequence, ops) {
  return ops.reduce((result, { clip_id, before_clip_id }) => {
    const rest = result.filter((id) => id !== clip_id);
    const at = before_clip_id === null ? rest.length : rest.indexOf(before_clip_id);
    return [...rest.slice(0, at), clip_id, ...rest.slice(at)];
  }, sequence);
}

describe('moving the chosen clips as a block', () => {
  const move = (chosen, direction) => apply(order, moveBlockOps(order, chosen, direction)).join('');

  test('moves neighbours together', () => {
    expect(move(['b', 'c'], -1)).toBe('bcade');
    expect(move(['b', 'c'], 1)).toBe('adbce');
    expect(move(['c'], -1)).toBe('acbde');
    expect(move(['c'], 1)).toBe('abdce');
  });

  test('gathers rows that are apart and keeps their order', () => {
    expect(move(['b', 'd'], -1)).toBe('bdace');
    expect(move(['b', 'd'], 1)).toBe('acebd');
    expect(move(['a', 'c'], -1)).toBe('acbde');
  });

  test('does nothing at the end of the board', () => {
    expect(moveBlockOps(order, ['a', 'b'], -1)).toEqual([]);
    expect(moveBlockOps(order, ['d', 'e'], 1)).toEqual([]);
    expect(moveBlockOps(order, order, 1)).toEqual([]);
    expect(moveBlockOps(order, [], 1)).toEqual([]);
  });
});

describe('sorting by source and time', () => {
  const clip = (clip_id, source_id, in_ms) => ({ clip_id, source_id, in_ms });

  test('keeps the sources in the order of their first clip', () => {
    const clips = [
      clip('a', 'late', 9_000),
      clip('b', 'early', 5_000),
      clip('c', 'late', 1_000),
      clip('d', 'early', 2_000),
      clip('e', 'late', 1_000),
    ];
    const ops = sortBySourceAndTimeOps(clips);
    expect(apply(order, ops)).toEqual(['c', 'e', 'a', 'd', 'b']);
    expect(ops.every((op) => op.op === 'move_clip')).toBe(true);
  });

  test('does nothing on a sorted board', () => {
    expect(sortBySourceAndTimeOps([clip('a', 's', 1), clip('b', 's', 2)])).toEqual([]);
    expect(sortBySourceAndTimeOps([])).toEqual([]);
  });
});

describe('removing and doubling the chosen clips', () => {
  test('goes on with the clip that follows', () => {
    expect(clipAfterRemoval(order, ['b'], 'b')).toBe('c');
    expect(clipAfterRemoval(order, ['b', 'c', 'd'], 'b')).toBe('e');
    expect(clipAfterRemoval(order, ['b', 'd'], 'b')).toBe('c');
    expect(clipAfterRemoval(order, ['d', 'e'], 'e')).toBe('c');
    expect(clipAfterRemoval(order, ['a', 'b'], null)).toBe('c');
    expect(clipAfterRemoval(order, order, 'b')).toBeNull();
  });

  test('keeps the current clip if it stays', () => {
    expect(clipAfterRemoval(order, ['a', 'e'], 'c')).toBe('c');
  });

  const clips = order.map((id, index) => ({
    clip_id: id,
    source_id: 's',
    in_ms: index * 1000,
    out_ms: index * 1000 + 500,
    label: index === 0 ? '' : id.toUpperCase(),
  }));

  test('puts every copy behind its original', () => {
    const { ops, leftOut } = duplicateClipOps({ clips, sequence: order }, ['a', 'e'], 198);
    expect(leftOut).toBe(0);
    expect(ops).toEqual([
      {
        op: 'add_clip',
        source: { source_id: 's' },
        in_ms: 0,
        out_ms: 500,
        label: null,
        before_clip_id: 'b',
      },
      {
        op: 'add_clip',
        source: { source_id: 's' },
        in_ms: 4000,
        out_ms: 4500,
        label: 'E',
        before_clip_id: null,
      },
    ]);
  });

  test('counts what does not fit on the board', () => {
    const plan = duplicateClipOps({ clips, sequence: order }, ['a', 'b', 'c'], 1);
    expect(plan.ops).toHaveLength(1);
    expect(plan.leftOut).toBe(2);
  });
});

describe('keys of the clip list', () => {
  const key = (code, extra = {}) => ({
    code,
    shiftKey: false,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    isComposing: false,
    targetKind: 'none',
    ...extra,
  });

  test.each(['windows', 'macos'])('selects, extends, takes all and goes back on %s', (os) => {
    const select = (to, extend = false) => ({ kind: 'select_clip', to, extend });
    const run = (input) => resolveShortcut(input, 'workbench', os);
    expect(run(key('ArrowDown'))).toEqual(select('next'));
    expect(run(key('ArrowUp'))).toEqual(select('previous'));
    expect(run(key('Home'))).toEqual(select('first'));
    expect(run(key('End'))).toEqual(select('last'));
    expect(run(key('ArrowDown', { shiftKey: true }))).toEqual(select('next', true));
    expect(run(key('ArrowUp', { shiftKey: true }))).toEqual(select('previous', true));
    expect(run(key('Escape'))).toEqual({ kind: 'collapse_selection' });
    const mod = os === 'macos' ? { metaKey: true } : { ctrlKey: true };
    expect(run(key('KeyA', mod))).toEqual({ kind: 'select_all_clips' });
    expect(run(key('KeyA', { ...mod, targetKind: 'text_input' }))).toBeNull();
    for (const code of ['ArrowDown', 'Home', 'Escape']) {
      expect(run(key(code, { targetKind: 'text_input' }))).toBeNull();
      expect(run(key(code, { isComposing: true }))).toBeNull();
      expect(resolveShortcut(key(code), 'quick', os)?.kind).not.toBe('select_clip');
    }
  });

  test('takes the arrows from a button, not from a control that needs them', () => {
    const run = (code, targetKind) =>
      resolveShortcut(key(code, { targetKind }), 'workbench', 'windows');
    for (const code of ['ArrowUp', 'ArrowDown', 'Home', 'End']) {
      expect(run(code, 'button')?.kind).toBe('select_clip');
      expect(run(code, 'interactive')).toBeNull();
    }
    for (const code of ['Space', 'Enter', 'ArrowLeft', 'ArrowRight']) {
      expect(run(code, 'button')).toBeNull();
    }
    expect(run('Delete', 'button')).toEqual({ kind: 'delete_clip' });
  });
});

describe('the list of clips as text', () => {
  const entry = (extra = {}) => ({
    label: 'Intro',
    title: 'A talk',
    channel: 'Someone',
    platform: 'youtube',
    url: 'https://www.youtube.com/watch?v=aaaaaaaaaaa',
    in_ms: 90_500,
    out_ms: 3_690_500,
    ...extra,
  });
  const link = 'https://www.youtube.com/watch?v=aaaaaaaaaaa';

  test('counts the times from the lengths, with hours', () => {
    const lines = clipListText([entry(), entry({ in_ms: 0, out_ms: 1_999 }), entry()]).split('\n');
    expect(lines).toEqual([
      `0:00 Intro – A talk (Someone) ${link}&t=90`,
      `1:00:00 Intro – A talk (Someone) ${link}`,
      `1:00:01 Intro – A talk (Someone) ${link}&t=90`,
    ]);
  });

  test('takes the starts of the finished video', () => {
    const text = clipListText([entry(), entry()], [0, 61_001]);
    expect(text.split('\n')[1].startsWith('1:01 ')).toBe(true);
  });

  test('leaves out what is not known, and never breaks a line', () => {
    expect(clipListText([entry({ label: '', channel: null })])).toBe(`0:00 A talk ${link}&t=90`);
    expect(clipListText([entry({ label: 'A talk' })])).toBe(`0:00 A talk (Someone) ${link}&t=90`);
    const long = 'x'.repeat(120);
    expect(clipListText([entry({ label: `${long}\r\nnext`, title: 'two\nlines' })])).toBe(
      `0:00 ${long} next – two lines (Someone) ${link}&t=90`,
    );
    const elsewhere = entry({ platform: 'x', url: 'https://x.com/a/status/1' });
    expect(clipListText([elsewhere])).not.toContain('t=');
    expect(clipListText([entry({ url: 'https://example.com/' })])).toBe(
      '0:00 Intro – A talk (Someone)',
    );
    expect(clipListText([])).toBe('');
  });

  test('takes the chosen clips of a board', () => {
    const edl = {
      sources: [
        { source_id: 's', platform: 'youtube', media_id: 'aaaaaaaaaaa', title: 'T', url: link },
      ],
      clips: [
        { clip_id: 'a', source_id: 's', in_ms: 0, out_ms: 1000, label: 'one' },
        { clip_id: 'b', source_id: 's', in_ms: 2000, out_ms: 3000, label: 'two' },
      ],
    };
    const channelOf = (key) => (key === 'youtube:aaaaaaaaaaa' ? 'C' : null);
    expect(clipListEntries(edl, ['b', 'gone'], channelOf)).toEqual([
      {
        label: 'two',
        title: 'T',
        channel: 'C',
        platform: 'youtube',
        url: link,
        in_ms: 2000,
        out_ms: 3000,
      },
    ]);
  });

  test('writes times without fractions', () => {
    expect([0, 999, 42_000, 3_600_000, 36_610_999].map(formatClock)).toEqual([
      '0:00',
      '0:00',
      '0:42',
      '1:00:00',
      '10:10:10',
    ]);
  });
});

describe('reversing the board', () => {
  test('nothing to do for fewer than two clips', () => {
    expect(reverseOrderOps([])).toEqual([]);
    expect(reverseOrderOps(['a'])).toEqual([]);
  });

  test('one move less than there are clips gives the exact reverse', () => {
    for (const sequence of [['a', 'b'], ['a', 'b', 'c'], order]) {
      const ops = reverseOrderOps(sequence);
      expect(ops).toHaveLength(sequence.length - 1);
      expect(ops.every((op) => op.op === 'move_clip')).toBe(true);
      expect(apply(sequence, ops)).toEqual([...sequence].reverse());
    }
  });
});
