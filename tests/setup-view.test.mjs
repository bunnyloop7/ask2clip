import { describe, expect, it } from 'vitest';
import {
  aiRows,
  canApplyShortcut,
  canSaveOnboarding,
  consentNeed,
  messagesFor,
  onboardingForm,
  platformName,
  toolName,
  toolStatusKey,
  toolSummary,
  workbenchRoute,
} from '../packages/core/src/index.ts';

const done = (autostart, version = 1) => ({
  onboarding: { completed: true, responsible_use_version: version },
  autostart,
});
const firstStart = {
  onboarding: { completed: false, responsible_use_version: 0 },
  autostart: false,
};

describe('Get started form', () => {
  it('keeps the boxes of a first start as before', () => {
    expect(onboardingForm(null)).toEqual({ accepted: false, autostart: true });
    expect(onboardingForm(firstStart)).toEqual({ accepted: false, autostart: true });
  });

  it('starts with the real settings once it has been done', () => {
    expect(onboardingForm(done(false))).toEqual({ accepted: true, autostart: false });
    expect(onboardingForm(done(true))).toEqual({ accepted: true, autostart: true });
    expect(onboardingForm(done(true, 0))).toEqual({ accepted: false, autostart: true });
  });

  it('saves only an accepted form that changes something', () => {
    expect(canSaveOnboarding({ accepted: false, autostart: true }, firstStart)).toBe(false);
    expect(canSaveOnboarding({ accepted: true, autostart: true }, firstStart)).toBe(true);
    expect(canSaveOnboarding({ accepted: true, autostart: false }, done(false))).toBe(false);
    expect(canSaveOnboarding({ accepted: true, autostart: true }, done(false))).toBe(true);
    expect(canSaveOnboarding({ accepted: true, autostart: false }, done(false, 0))).toBe(true);
  });
});

describe('settings buttons and AI rows', () => {
  it('applies a shortcut only if it is new and not empty', () => {
    expect(canApplyShortcut('Ctrl+Alt+C', 'Ctrl+Alt+C', true)).toBe(false);
    expect(canApplyShortcut('Ctrl+Alt+C', 'Ctrl+Alt+C', false)).toBe(true);
    expect(canApplyShortcut(' Ctrl+Alt+C ', 'Ctrl+Alt+C', true)).toBe(false);
    expect(canApplyShortcut('  ', 'Ctrl+Alt+C', false)).toBe(false);
    expect(canApplyShortcut('Ctrl+Alt+V', 'Ctrl+Alt+C', true)).toBe(true);
  });

  it('shows the rows that the mode and the provider use', () => {
    const none = { details: false, address: false, key: false };
    expect(aiRows({ mode: 'off', provider: 'ollama' })).toEqual(none);
    expect(aiRows({ mode: 'cli', provider: null })).toEqual(none);
    expect(aiRows({ mode: 'api', provider: null })).toEqual({
      details: true,
      address: false,
      key: true,
    });
    expect(aiRows({ mode: 'api', provider: 'openai_compatible' })).toEqual({
      details: true,
      address: true,
      key: true,
    });
    expect(aiRows({ mode: 'api', provider: 'ollama' })).toEqual({
      details: true,
      address: true,
      key: false,
    });
  });

  it('names what a consent still needs', () => {
    const full = { provider: 'anthropic', model: 'm', baseUrl: null, hasKey: true };
    expect(consentNeed(full)).toBeNull();
    expect(consentNeed({ ...full, model: null })).toBe('model');
    expect(consentNeed({ ...full, hasKey: false })).toBe('key');
    expect(consentNeed({ ...full, provider: 'ollama', hasKey: false })).toBeNull();
    expect(consentNeed({ ...full, provider: 'openai_compatible' })).toBe('address');
  });
});

describe('names', () => {
  it('writes platforms and tools as their makers do, and keeps unknown ids', () => {
    expect(['youtube', 'tiktok', 'x', 'other'].map(platformName)).toEqual([
      'YouTube',
      'TikTok',
      'X',
      'other',
    ]);
    expect(['yt_dlp', 'ffmpeg', 'ffprobe', 'deno', 'node', 'other'].map(toolName)).toEqual([
      'yt-dlp',
      'FFmpeg',
      'FFprobe',
      'Deno',
      'Node.js',
      'other',
    ]);
  });

  it('has a label in every language for each tool state', () => {
    const states = ['ready', 'degraded', 'missing', 'unsupported_version', 'rejected', 'unknown'];
    for (const state of states) {
      for (const locale of ['en', 'zh', 'ja', 'ko']) {
        expect(messagesFor(locale)[toolStatusKey(state)]).toBeTruthy();
      }
    }
    expect(toolStatusKey('other')).toBeNull();
  });
});

const report = (tool, status = 'ready', missing_features = []) => ({
  tool,
  status,
  missing_features,
});
const reports = (changed = {}) =>
  ['yt_dlp', 'ffmpeg', 'ffprobe', 'deno', 'node'].map((tool) => changed[tool] ?? report(tool));
const features = (...unavailable) =>
  ['probe', 'youtube_full', 'cut_fast', 'cut_precise', 'composite', 'hdr_to_sdr', 'ai'].map(
    (id) => ({ id, available: !unavailable.includes(id) }),
  );

describe('tools that are needed', () => {
  it('says nothing before a result', () => {
    expect(toolSummary([], features(), 'deno')).toEqual({ kind: 'unknown' });
    expect(toolSummary(reports(), [], 'deno')).toEqual({ kind: 'unknown' });
  });

  it('is ready with one JavaScript runtime and without the extras', () => {
    const list = reports({ node: report('node', 'missing') });
    expect(toolSummary(list, features('composite', 'hdr_to_sdr', 'ai'), 'deno')).toEqual({
      kind: 'ready',
    });
  });

  it('names what is missing', () => {
    const list = reports({ ffmpeg: report('ffmpeg', 'missing') });
    expect(toolSummary(list, features('cut_fast', 'cut_precise'), 'deno')).toEqual({
      kind: 'not_ready',
      missing: ['ffmpeg'],
      unusable: [],
      otherRuntime: null,
    });
  });

  it('names the chosen runtime and the one that is installed instead', () => {
    const list = reports({ deno: report('deno', 'missing') });
    expect(toolSummary(list, features('youtube_full'), 'deno')).toEqual({
      kind: 'not_ready',
      missing: ['deno'],
      unusable: [],
      otherRuntime: 'node',
    });
  });

  it('keeps an installed tool apart from a missing one', () => {
    const noEncoder = reports({ ffmpeg: report('ffmpeg', 'degraded', ['h264_encoder']) });
    expect(toolSummary(noEncoder, features('cut_precise'), 'deno')).toMatchObject({
      missing: [],
      unusable: ['ffmpeg'],
    });
    const nothing = reports({
      yt_dlp: report('yt_dlp', 'missing'),
      ffmpeg: report('ffmpeg', 'degraded', ['h264_encoder']),
      ffprobe: report('ffprobe', 'missing'),
    });
    expect(
      toolSummary(nothing, features('probe', 'youtube_full', 'cut_fast', 'cut_precise'), 'deno'),
    ).toMatchObject({ missing: ['yt_dlp', 'ffprobe'], unusable: ['ffmpeg'] });
  });

  it('does not blame an FFmpeg that only lacks extras', () => {
    const list = reports({
      yt_dlp: report('yt_dlp', 'missing'),
      ffmpeg: report('ffmpeg', 'unsupported_version', ['xfade']),
    });
    expect(
      toolSummary(list, features('probe', 'youtube_full', 'cut_fast', 'cut_precise'), 'deno'),
    ).toMatchObject({ missing: ['yt_dlp'], unusable: [] });
  });
});

describe('where the workbench goes', () => {
  it('shows Get started instead of an empty board until it is done', () => {
    expect(workbenchRoute('board', false)).toBe('onboarding');
    expect(workbenchRoute('board', true)).toBe('board');
    expect(workbenchRoute('doctor', false)).toBe('doctor');
    expect(workbenchRoute('settings', false)).toBe('settings');
    expect(workbenchRoute('onboarding', true)).toBe('onboarding');
  });
});
