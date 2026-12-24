import { describe, expect, test } from 'vitest';
import { ALL_ERROR_CODES, errorGuidance, MESSAGES, messagesFor } from '../packages/core/src';

describe('4-language i18n and error catalog', () => {
  const locales = ['en', 'zh', 'ja', 'ko'];

  test('all four locales share identical non-empty message keys', () => {
    const baseKeys = Object.keys(MESSAGES.en).sort();
    expect(baseKeys.length).toBeGreaterThan(20);
    for (const locale of locales) {
      const cat = messagesFor(locale);
      expect(Object.keys(cat).sort()).toEqual(baseKeys);
      for (const key of baseKeys) {
        expect(cat[key].trim().length, `${locale}.${key}`).toBeGreaterThan(0);
      }
    }
  });

  test('every ErrorCode has non-empty cause and nextAction in all four locales', () => {
    expect(ALL_ERROR_CODES.length).toBe(57);
    for (const code of ALL_ERROR_CODES) {
      for (const locale of locales) {
        const g = errorGuidance(code, locale);
        expect(g.cause.trim().length, `${locale}.${code}.cause`).toBeGreaterThan(0);
        expect(g.nextAction.trim().length, `${locale}.${code}.nextAction`).toBeGreaterThan(0);
        expect(typeof g.retryable).toBe('boolean');
      }
    }
    expect(errorGuidance('UNKNOWN_ERROR_CODE', 'ko')).toEqual(
      errorGuidance('INTERNAL_STATE_ERROR', 'ko'),
    );
  });
});
