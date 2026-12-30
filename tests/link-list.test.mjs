import { describe, expect, test } from 'vitest';
import {
  EMPTY_LINK_LIST,
  failedLinkCount,
  linkListEntries,
  linkListReducer,
  linkProgress,
  linksToStart,
  linkToOpen,
  retryAllFailedLinks,
} from '../packages/core/src';

const video = (n) => `https://x.com/user/status/${n}`;
const links = (...numbers) => numbers.map((n) => ({ url: video(n) }));
const run = (list, ...actions) => actions.reduce(linkListReducer, list);
const load = (...numbers) => run(EMPTY_LINK_LIST, { type: 'load', links: links(...numbers) });
const idOf = (list, n) => list.rows.find((row) => row.url === video(n)).id;
const start = (list) =>
  run(list, ...linksToStart(list).map((row) => ({ type: 'start', id: row.id })));
const ready = (list, n) => run(list, { type: 'ready', id: idOf(list, n), sourceKey: `x:${n}` });
const failed = (list, n, errorCode = 'SOURCE_UNAVAILABLE') =>
  run(list, { type: 'failed', id: idOf(list, n), errorCode });
const states = (list) => list.rows.map((row) => row.state);

describe('a list of links', () => {
  test('shows one row per video at once, in list order', () => {
    const list = run(EMPTY_LINK_LIST, {
      type: 'load',
      links: [{ url: video(2) }, { url: video(1) }, { url: `${video(2)}/` }],
    });
    expect(list.rows.map((row) => row.url)).toEqual([video(2), video(1)]);
    expect(states(list)).toEqual(['waiting', 'waiting']);
    expect(linkProgress(list)).toEqual({ running: true, loaded: 0, total: 2 });
  });

  test('loads ten and says how many were left out', () => {
    const numbers = Array.from({ length: 13 }, (_, i) => i + 1);
    const list = load(...numbers);
    expect(list.rows).toHaveLength(10);
    expect(list.leftOut).toBe(3);
    // The popup may have left some out before it handed the list over.
    const handed = run(EMPTY_LINK_LIST, { type: 'load', links: links(1), leftOut: 2 });
    expect(handed.leftOut).toBe(2);
    expect(run(handed, { type: 'dismiss_left_out' }).leftOut).toBe(0);
  });

  test('looks up two at a time, in list order', () => {
    let list = load(1, 2, 3, 4);
    expect(linksToStart(list).map((row) => row.url)).toEqual([video(1), video(2)]);
    list = start(list);
    expect(linksToStart(list)).toEqual([]);
    list = ready(list, 2);
    expect(linksToStart(list).map((row) => row.url)).toEqual([video(3)]);
  });

  test('has a video that is already known ready at once', () => {
    const list = run(EMPTY_LINK_LIST, {
      type: 'load',
      links: [{ url: video(1), sourceKey: 'x:1' }],
    });
    expect(states(list)).toEqual(['ready']);
    expect(linkToOpen(list).sourceKey).toBe('x:1');
    expect(linkProgress(list).running).toBe(false);
  });

  test('opens the first link that works, waiting for one before it only while it is looked up', () => {
    let list = start(load(1, 2, 3));
    list = ready(list, 2);
    expect(linkToOpen(list)).toBeNull();
    list = failed(list, 1);
    expect(linkToOpen(list).sourceKey).toBe('x:2');
    list = run(list, { type: 'opened' });
    expect(linkToOpen(list)).toBeNull();

    const inOrder = ready(ready(start(load(1, 2)), 2), 1);
    expect(linkToOpen(inOrder).sourceKey).toBe('x:1');
  });

  test('keeps a failed row with its reason until it is retried or removed', () => {
    let list = start(load(1, 2));
    list = ready(failed(list, 1), 2);
    expect(list.rows[0]).toMatchObject({ state: 'failed', errorCode: 'SOURCE_UNAVAILABLE' });
    expect(linkProgress(list)).toEqual({ running: false, loaded: 1, total: 2 });

    const retried = run(list, { type: 'retry', id: idOf(list, 1) });
    expect(states(retried)).toEqual(['waiting', 'ready']);
    expect(retried.rows[0].errorCode).toBeUndefined();
    expect(linkProgress(retried)).toEqual({ running: true, loaded: 0, total: 1 });

    expect(states(run(list, { type: 'remove', id: idOf(list, 1) }))).toEqual(['ready']);
  });

  test('drops what has not started when it is stopped', () => {
    const list = run(start(load(1, 2, 3, 4)), { type: 'stop' });
    expect(states(list)).toEqual(['looking', 'looking']);
    expect(linkProgress(list)).toEqual({ running: true, loaded: 0, total: 2 });
  });

  test('asks for nothing more once the site limits requests', () => {
    for (const code of ['SOURCE_BOT_CHECK', 'SOURCE_RATE_LIMITED']) {
      const list = failed(start(load(1, 2, 3, 4)), 1, code);
      expect(states(list)).toEqual(['failed', 'looking', 'failed', 'failed']);
      expect(linksToStart(list)).toEqual([]);
    }
  });

  test('puts a newer list on top and keeps what is still being looked up', () => {
    let list = start(load(1, 2, 3));
    list = failed(list, 2);
    list = run(list, { type: 'load', links: links(4, 1) });
    expect(list.rows.map((row) => row.url)).toEqual([video(4), video(1), video(2), video(3)]);
    expect(states(list)).toEqual(['waiting', 'looking', 'failed', 'waiting']);
    // The failed row of the older list is no longer counted.
    expect(linkProgress(list).total).toBe(3);
    // Only the newest list is opened.
    list = ready(list, 3);
    expect(linkToOpen(list)).toBeNull();
  });

  test('shows a video only once when two links turn out to be the same', () => {
    let list = start(load(1, 2));
    list = ready(list, 1);
    list = run(list, { type: 'ready', id: idOf(list, 2), sourceKey: 'x:1' });
    expect(list.rows.map((row) => row.url)).toEqual([video(1)]);
  });

  test('stands on top of the candidates, each link as its video once that is known', () => {
    const list = ready(start(load(1, 2)), 2);
    const candidates = [{ source_key: 'other' }, { source_key: 'x:2' }];
    expect(linkListEntries(list, candidates)).toEqual([
      { link: list.rows[0] },
      { video: candidates[1] },
      { video: candidates[0] },
    ]);
  });

  test('ignores answers for rows that are gone', () => {
    const list = start(load(1));
    const cleared = run(list, { type: 'clear' });
    expect(cleared.rows).toEqual([]);
    expect(run(cleared, { type: 'ready', id: list.rows[0].id, sourceKey: 'x:1' })).toBe(cleared);
    // Ids are not used again, so a late answer cannot land on a new row.
    const next = run(cleared, { type: 'load', links: links(2) });
    expect(next.rows[0].id).not.toBe(list.rows[0].id);
  });
});

describe('retrying all failed links', () => {
  test('queues every failed row again and leaves the others as they are', () => {
    let list = start(load(1, 2, 3, 4, 5));
    list = failed(list, 1);
    list = ready(list, 2);
    list = start(list);
    list = failed(list, 3, 'SOURCE_RATE_LIMITED');
    // The limit also failed the waiting row; the other running lookup fails on its own.
    list = failed(list, 4);
    expect(failedLinkCount(list)).toBe(4);
    const next = retryAllFailedLinks(list);
    expect(next.rows.map((row) => row.url)).toEqual(list.rows.map((row) => row.url));
    expect(states(next)).toEqual(['waiting', 'ready', 'waiting', 'waiting', 'waiting']);
    expect(next.rows.every((row) => row.errorCode === undefined)).toBe(true);
    expect(next.rows[1]).toEqual({ ...list.rows[1], inRun: false });
    expect(failedLinkCount(next)).toBe(0);
    expect(linksToStart(next)).toHaveLength(2);
    expect(linkProgress(next)).toEqual({ running: true, loaded: 0, total: 4 });
  });

  test('leaves looking and waiting rows alone while the list still runs', () => {
    let list = start(load(1, 2, 3, 4));
    list = failed(list, 1);
    list = ready(start(list), 2);
    expect(states(list)).toEqual(['failed', 'ready', 'looking', 'waiting']);
    const next = retryAllFailedLinks(list);
    expect(states(next)).toEqual(['waiting', 'ready', 'looking', 'waiting']);
    expect(next.rows.slice(1)).toEqual(list.rows.slice(1));
  });

  test('is the same list when nothing has failed', () => {
    const list = start(load(1, 2));
    expect(failedLinkCount(list)).toBe(0);
    expect(retryAllFailedLinks(list)).toBe(list);
    expect(run(list, { type: 'retry_all' })).toBe(list);
  });
});
