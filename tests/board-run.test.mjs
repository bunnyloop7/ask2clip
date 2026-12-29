import { describe, expect, test } from 'vitest';
import { nextBoardStep } from '../packages/core/src';

const clips = [
  { id: 'a', in_ms: 0, out_ms: 5_000 },
  { id: 'b', in_ms: 10_000, out_ms: 12_000 },
  { id: 'c', in_ms: 1_000, out_ms: 3_000 },
];

/** Runs the events and collects the clips that have to be played. */
function play(events) {
  let run = null;
  const played = [];
  for (const event of events) {
    const step = nextBoardStep(run, event);
    run = step.run;
    if (step.playId) played.push(step.playId);
  }
  return { run, played };
}

const start = (fromId = null, list = clips) => ({ type: 'start', clips: list, fromId });
const ended = { type: 'ended' };
const failed = { type: 'failed' };

describe('playing the board in its order', () => {
  test('plays every clip once and stops after the last', () => {
    expect(play([start(), ended, ended])).toMatchObject({
      run: { index: 2 },
      played: ['a', 'b', 'c'],
    });
    expect(play([start(), ended, ended, ended])).toEqual({ run: null, played: ['a', 'b', 'c'] });
  });

  test('starts at the selected clip', () => {
    expect(play([start('b'), ended, ended])).toEqual({ run: null, played: ['b', 'c'] });
    expect(play([start('b')]).run.index).toBe(1);
    expect(play([start('gone')]).played).toEqual(['a']);
  });

  test('plays a single clip', () => {
    expect(play([start(null, clips.slice(0, 1)), ended])).toEqual({ run: null, played: ['a'] });
  });

  test('does nothing with an empty board or without a run', () => {
    expect(play([start(null, [])])).toEqual({ run: null, played: [] });
    expect(play([ended, failed, { type: 'stop' }, { type: 'board', clips }])).toEqual({
      run: null,
      played: [],
    });
  });

  test('goes on after a clip that fails in the middle', () => {
    expect(play([start(), ended, failed, ended])).toEqual({ run: null, played: ['a', 'b', 'c'] });
  });

  test('ends when the last clip fails', () => {
    expect(play([start(), ended, ended, failed])).toEqual({ run: null, played: ['a', 'b', 'c'] });
  });

  test('ends where the user stops it', () => {
    expect(play([start(), ended, { type: 'stop' }, ended])).toEqual({
      run: null,
      played: ['a', 'b'],
    });
  });

  test('keeps running while the board keeps its order and ranges', () => {
    const { run } = play([start()]);
    const step = nextBoardStep(run, { type: 'board', clips: clips.map((clip) => ({ ...clip })) });
    expect(step).toEqual({ run, playId: null });
    expect(step.run).toBe(run);
  });

  test.each([
    ['a clip is deleted', [clips[0], clips[2]]],
    ['a clip is added', [...clips, { id: 'd', in_ms: 0, out_ms: 1_000 }]],
    ['the order changes', [clips[1], clips[0], clips[2]]],
    ['a range changes', [clips[0], { ...clips[1], out_ms: 13_000 }, clips[2]]],
  ])('ends when %s during the run', (_, changed) => {
    expect(play([start(), { type: 'board', clips: changed }, ended])).toEqual({
      run: null,
      played: ['a'],
    });
  });
});
