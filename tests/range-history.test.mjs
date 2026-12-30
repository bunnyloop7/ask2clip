import { describe, expect, test } from 'vitest';
import {
  canRedoRange,
  canUndoRange,
  emptyRangeHistory,
  initRangeHistory,
  MAX_RANGE_HISTORY,
  pushRangeHistory,
  redoRangeHistory,
  undoRangeHistory,
} from '../packages/core/src';

const range = (inMs, outMs = inMs + 1000) => ({ inMs, outMs });

describe('quick clip range history', () => {
  test('starts empty, or with the range of the opened video', () => {
    expect(emptyRangeHistory()).toEqual({ past: [], present: null, future: [] });
    expect(initRangeHistory(range(0))).toEqual({ past: [], present: range(0), future: [] });
    expect(canUndoRange(initRangeHistory(range(0)))).toBe(false);
    expect(canRedoRange(initRangeHistory(range(0)))).toBe(false);
  });

  test('ignores a push of the present range', () => {
    const history = initRangeHistory(range(0));
    expect(pushRangeHistory(history, range(0))).toBe(history);
  });

  test('a change of either edge is a new entry', () => {
    const history = pushRangeHistory(initRangeHistory(range(0, 1000)), range(0, 2000));
    expect(history.past).toEqual([range(0, 1000)]);
    expect(history.present).toEqual(range(0, 2000));
  });

  test('does not change the history it was given', () => {
    const history = initRangeHistory(range(0));
    pushRangeHistory(history, range(1));
    expect(history).toEqual({ past: [], present: range(0), future: [] });
  });

  test('keeps the newest 50 past ranges', () => {
    expect(MAX_RANGE_HISTORY).toBe(50);
    let history = initRangeHistory(range(0));
    for (let i = 1; i <= 60; i += 1) history = pushRangeHistory(history, range(i));
    expect(history.past).toHaveLength(50);
    expect(history.past[0]).toEqual(range(10));
    expect(history.present).toEqual(range(60));
  });

  test('undoes and redoes in order', () => {
    let history = initRangeHistory(range(0));
    history = pushRangeHistory(pushRangeHistory(history, range(1)), range(2));
    let step = undoRangeHistory(history);
    expect(step.entry).toEqual(range(1));
    step = undoRangeHistory(step.history);
    expect(step.entry).toEqual(range(0));
    expect(canUndoRange(step.history)).toBe(false);
    expect(canRedoRange(step.history)).toBe(true);
    step = redoRangeHistory(step.history);
    expect(step.entry).toEqual(range(1));
    step = redoRangeHistory(step.history);
    expect(step.entry).toEqual(range(2));
    expect(step.history).toEqual(history);
  });

  test('a new range after an undo drops the redo ranges', () => {
    const history = pushRangeHistory(initRangeHistory(range(0)), range(1));
    const undone = undoRangeHistory(history).history;
    const pushed = pushRangeHistory(undone, range(5));
    expect(canRedoRange(pushed)).toBe(false);
    expect(pushed.past).toEqual([range(0)]);
  });

  test('does nothing at either end', () => {
    for (const history of [emptyRangeHistory(), initRangeHistory(range(0))]) {
      expect(undoRangeHistory(history)).toEqual({ history, entry: null });
      expect(redoRangeHistory(history)).toEqual({ history, entry: null });
    }
  });
});
