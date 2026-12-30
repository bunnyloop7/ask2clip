import { describe, expect, test } from 'vitest';
import { storedVolume, storeVolume, VOLUME_STORAGE_KEY } from '../packages/core/src/index.ts';

function memory(initial) {
  const items = new Map(initial === undefined ? [] : [[VOLUME_STORAGE_KEY, initial]]);
  const store = {
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => items.set(key, value),
  };
  return () => store;
}

describe('the remembered volume', () => {
  test('is read as it was stored', () => {
    const store = memory();
    expect(storedVolume(store)).toBeNull();
    storeVolume(store, { volume: 0.25, muted: true });
    expect(storedVolume(store)).toEqual({ volume: 0.25, muted: true });
  });

  test('is ignored if it is out of range or not readable', () => {
    for (const text of [
      '',
      'loud',
      'null',
      '5',
      '{"volume":1.5,"muted":false}',
      '{"volume":-0.1,"muted":false}',
      '{"volume":"0.5","muted":false}',
      '{"volume":0.5}',
    ]) {
      expect(storedVolume(memory(text)), text).toBeNull();
    }
  });

  test('is not stored out of range', () => {
    const store = memory();
    for (const volume of [2, -1, Number.NaN]) storeVolume(store, { volume, muted: false });
    expect(storedVolume(store)).toBeNull();
  });

  test('does without a store that is not available', () => {
    const unavailable = () => {
      throw new Error('denied');
    };
    expect(storedVolume(unavailable)).toBeNull();
    expect(() => storeVolume(unavailable, { volume: 1, muted: false })).not.toThrow();
  });
});
