/** What Get started, the settings and the tool page show. */
import type {
  AiSettings,
  FeatureId,
  FeatureState,
  JsRuntime,
  Settings,
  ToolId,
  ToolReport,
} from './generated/contracts';
import type { MessageKey } from './i18n';

export const RESPONSIBLE_USE_VERSION = 1;

export interface OnboardingForm {
  accepted: boolean;
  autostart: boolean;
}

type OnboardingSaved = Pick<Settings, 'onboarding' | 'autostart'>;

export function isUseAccepted({ onboarding }: OnboardingSaved): boolean {
  return onboarding.completed && onboarding.responsible_use_version >= RESPONSIBLE_USE_VERSION;
}

/** A first start offers autostart; later the box shows the setting, so that saving keeps it. */
export function onboardingForm(saved: OnboardingSaved | null): OnboardingForm {
  if (!saved?.onboarding.completed) return { accepted: false, autostart: true };
  return { accepted: isUseAccepted(saved), autostart: saved.autostart };
}

export function canSaveOnboarding(form: OnboardingForm, saved: OnboardingSaved): boolean {
  return form.accepted && (!isUseAccepted(saved) || form.autostart !== saved.autostart);
}

/** The saved one can be tried again if another program had it when the app started. */
export function canApplyShortcut(draft: string, saved: string, isRegistered: boolean): boolean {
  const next = draft.trim();
  return next !== '' && (next !== saved || !isRegistered);
}

export interface AiRows {
  /** Provider, model, budget and consent. */
  details: boolean;
  address: boolean;
  key: boolean;
}

export function aiRows(ai: Pick<AiSettings, 'mode' | 'provider'>): AiRows {
  const details = ai.mode === 'api';
  const provider = ai.provider ?? 'anthropic';
  return {
    details,
    address: details && (provider === 'openai_compatible' || provider === 'ollama'),
    key: details && provider !== 'ollama',
  };
}

/** What has to be there before a consent can be about something. */
export function consentNeed(ai: {
  provider: string;
  model: string | null;
  baseUrl: string | null;
  hasKey: boolean;
}): 'model' | 'address' | 'key' | null {
  if (!ai.model) return 'model';
  if (ai.provider === 'openai_compatible' && !ai.baseUrl) return 'address';
  if (ai.provider !== 'ollama' && !ai.hasKey) return 'key';
  return null;
}

const PLATFORM_NAMES: Record<string, string> = { youtube: 'YouTube', tiktok: 'TikTok', x: 'X' };

export function platformName(id: string): string {
  return PLATFORM_NAMES[id] ?? id;
}

const TOOL_NAMES: Record<string, string> = {
  yt_dlp: 'yt-dlp',
  ffmpeg: 'FFmpeg',
  ffprobe: 'FFprobe',
  deno: 'Deno',
  node: 'Node.js',
};

export function toolName(id: string): string {
  return TOOL_NAMES[id] ?? id;
}

const TOOL_STATUS_KEYS: Record<string, MessageKey> = {
  ready: 'toolStatusReady',
  degraded: 'toolStatusDegraded',
  missing: 'toolStatusMissing',
  unsupported_version: 'toolStatusUnsupported',
  rejected: 'toolStatusRejected',
  unknown: 'toolStatusUnknown',
};

export function toolStatusKey(status: string): MessageKey | null {
  return TOOL_STATUS_KEYS[status] ?? null;
}

/** Looking a video up and cutting it. Joining, HDR and AI are extras. */
const NEEDED_FEATURES: readonly FeatureId[] = ['probe', 'youtube_full', 'cut_fast', 'cut_precise'];

export type ToolSummary =
  | { kind: 'unknown' }
  | { kind: 'ready' }
  | {
      kind: 'not_ready';
      missing: ToolId[];
      /** Installed, but it cannot do what is needed. */
      unusable: ToolId[];
      /** The JavaScript runtime that is ready but not the chosen one. */
      otherRuntime: JsRuntime | null;
    };

export function toolSummary(
  reports: readonly ToolReport[],
  features: readonly FeatureState[],
  jsRuntime: JsRuntime,
): ToolSummary {
  if (reports.length === 0 || features.length === 0) return { kind: 'unknown' };
  const has = (id: FeatureId) => features.some((f) => f.id === id && f.available);
  if (NEEDED_FEATURES.every(has)) return { kind: 'ready' };

  const report = (tool: ToolId) => reports.find((r) => r.tool === tool);
  const status = (tool: ToolId) => report(tool)?.status ?? 'missing';
  // An FFmpeg that only lacks filters for the extras still cuts.
  const ffmpegFails =
    ['missing', 'rejected', 'unknown'].includes(status('ffmpeg')) ||
    !!report('ffmpeg')?.missing_features.some(
      (f) => f === 'h264_encoder' || f === 'version_unreadable',
    );
  const ffprobeFails = status('ffprobe') !== 'ready';

  const blocked: ToolId[] = [];
  if (!has('probe')) blocked.push('yt_dlp');
  // With yt-dlp working, a cut feature that is off can only be down to FFmpeg.
  const onlyFfmpegLeft = has('probe') && !ffprobeFails && !has('cut_precise');
  if (ffmpegFails || onlyFfmpegLeft) blocked.push('ffmpeg');
  if (ffprobeFails) blocked.push('ffprobe');
  if (!has('youtube_full') && status(jsRuntime) !== 'ready') blocked.push(jsRuntime);
  if (blocked.length === 0) return { kind: 'unknown' };

  const other = jsRuntime === 'deno' ? 'node' : 'deno';
  return {
    kind: 'not_ready',
    missing: blocked.filter((tool) => status(tool) === 'missing'),
    unusable: blocked.filter((tool) => status(tool) !== 'missing'),
    otherRuntime: blocked.includes(jsRuntime) && status(other) === 'ready' ? other : null,
  };
}

export type WorkbenchRoute = 'board' | 'onboarding' | 'settings' | 'doctor';

/** The board is of no use before Get started is done. */
export function workbenchRoute(route: WorkbenchRoute, onboardingDone: boolean): WorkbenchRoute {
  return route === 'board' && !onboardingDone ? 'onboarding' : route;
}
