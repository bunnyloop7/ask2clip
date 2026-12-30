import {
  type Bootstrap,
  canApplyShortcut,
  type JsRuntime,
  type Locale,
  type MessageCatalog,
  type Platform,
  platformName,
  recordAcceleratorFromKey,
  type Settings,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useRef, useState } from 'react';
import { AiSettingsCard } from './AiSettingsCard';
import { attempt, parseErrorCode } from './pageActions';
import { useNotice } from './useNotice';

interface CacheUsageView {
  sources_bytes: number;
  proxies_bytes: number;
  transcripts_bytes: number;
  ytdlp_bytes: number;
  total_bytes: number;
  /** Of the drive of the output folder. `null` if the system does not say. */
  output_free_bytes: number | null;
}

/** Below this, the next long export may not fit. */
const LOW_FREE_BYTES = 2 * 1024 * 1024 * 1024;

interface SettingsPageProps {
  bootstrap: Bootstrap;
  t: MessageCatalog;
  onError: (code: string | null) => void;
  /** After a change that the tool check depends on. */
  onToolSettingsChanged: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GiB`;
}

export function SettingsPage({ bootstrap, t, onError, onToolSettingsChanged }: SettingsPageProps) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [cacheUsage, setCacheUsage] = useState<CacheUsageView | null>(null);
  const [shortcutDraft, setShortcutDraft] = useState(bootstrap.shortcut_global);
  const [recordingShortcut, setRecordingShortcut] = useState(false);
  const [isConfirmingReset, setIsConfirmingReset] = useState(false);
  /** A reset starts the fields of the AI card anew. */
  const [resetCount, setResetCount] = useState(0);
  const [toast, notify] = useNotice(t);
  const resetButtonRef = useRef<HTMLButtonElement | null>(null);
  const cancelButtonRef = useRef<HTMLButtonElement | null>(null);
  const wasConfirmingRef = useRef(false);

  const defaultOutputDisplay = bootstrap.os === 'macos' ? 'Movies/ask2clip' : 'Videos/ask2clip';
  const savedShortcut = settings?.shortcut_global ?? bootstrap.shortcut_global;
  const [isRegistered, setIsRegistered] = useState(bootstrap.shortcut_registered);

  const loadCacheUsage = useCallback(() => {
    invoke<CacheUsageView>('cache_get_usage')
      .then(setCacheUsage)
      .catch((err: unknown) => onError(parseErrorCode(err)));
  }, [onError]);

  useEffect(() => {
    invoke<Settings>('settings_get')
      .then((loaded) => {
        setSettings(loaded);
        setShortcutDraft(loaded.shortcut_global);
      })
      .catch((err: unknown) => onError(parseErrorCode(err)));
    loadCacheUsage();
  }, [onError, loadCacheUsage]);

  useEffect(() => {
    if (!isConfirmingReset) {
      if (wasConfirmingRef.current) resetButtonRef.current?.focus();
      wasConfirmingRef.current = false;
      return;
    }
    wasConfirmingRef.current = true;
    cancelButtonRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code !== 'Escape' || event.isComposing) return;
      event.preventDefault();
      setIsConfirmingReset(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [isConfirmingReset]);

  const updateSettings = useCallback(
    (patch: Record<string, unknown>) =>
      attempt(onError, async () => {
        setSettings(await invoke<Settings>('settings_update', { patch }));
      }),
    [onError],
  );

  const resetSettings = async () => {
    setIsConfirmingReset(false);
    await attempt(onError, async () => {
      const reset = await invoke<Settings>('settings_reset');
      setSettings(reset);
      setShortcutDraft(reset.shortcut_global);
      setResetCount((prev) => prev + 1);
      // The output folder may be the default one again.
      loadCacheUsage();
      onToolSettingsChanged();
      notify('resetDone');
    });
  };

  return (
    <div className="settings-grid">
      <section className="card">
        <h3>{t.settingsGeneralSection}</h3>
        <label className="row wrap">
          <span className="field-label">{t.languageLabel}</span>
          <select
            value={settings?.locale ?? bootstrap.locale}
            onChange={(event) => void updateSettings({ locale: event.target.value as Locale })}
          >
            <option value="en">English</option>
            <option value="zh">简体中文</option>
            <option value="ja">日本語</option>
            <option value="ko">한국어</option>
          </select>
        </label>

        <label className="row">
          <input
            type="checkbox"
            checked={settings?.autostart ?? false}
            onChange={(event) => void updateSettings({ autostart: event.target.checked })}
          />
          <span>{t.autostartLabel}</span>
        </label>

        <div className="row wrap">
          <label className="row grow">
            <span className="field-label">{t.shortcutLabel}</span>
            <input
              className="grow mono"
              value={recordingShortcut ? t.shortcutRecording : shortcutDraft}
              readOnly={recordingShortcut}
              onChange={(event) => {
                if (!recordingShortcut) setShortcutDraft(event.target.value);
              }}
              onKeyDown={(event) => {
                if (!recordingShortcut) return;
                event.preventDefault();
                if (event.code === 'Escape') {
                  setRecordingShortcut(false);
                  return;
                }
                const recorded = recordAcceleratorFromKey(
                  {
                    code: event.code,
                    ctrlKey: event.ctrlKey,
                    altKey: event.altKey,
                    shiftKey: event.shiftKey,
                    metaKey: event.metaKey,
                    isComposing: event.nativeEvent.isComposing,
                    keyCode: event.keyCode,
                  },
                  bootstrap.os,
                );
                if (recorded) {
                  setShortcutDraft(recorded);
                  setRecordingShortcut(false);
                }
              }}
              onBlur={() => setRecordingShortcut(false)}
            />
          </label>
          <button
            type="button"
            className={recordingShortcut ? 'pill-active' : undefined}
            onMouseDown={(event) => event.preventDefault()}
            onClick={(event) => {
              const next = !recordingShortcut;
              setRecordingShortcut(next);
              if (next) {
                const input =
                  event.currentTarget.parentElement?.querySelector<HTMLInputElement>('input');
                input?.focus();
              }
            }}
          >
            {t.shortcutRecord}
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={!canApplyShortcut(shortcutDraft, savedShortcut, isRegistered)}
            onClick={async () => {
              setRecordingShortcut(false);
              await attempt(onError, async () => {
                const boot = await invoke<Bootstrap>('shortcut_set', {
                  accelerator: shortcutDraft.trim(),
                });
                setShortcutDraft(boot.shortcut_global);
                setIsRegistered(boot.shortcut_registered);
                setSettings((prev) => prev && { ...prev, shortcut_global: boot.shortcut_global });
                notify('shortcutApplied');
              });
            }}
          >
            {t.saveShortcut}
          </button>
        </div>

        <div className="row wrap">
          <span className="muted grow ellipsis">
            {t.outputDirLabel}: {settings?.output_dir ?? defaultOutputDisplay}
          </span>
          <button
            type="button"
            onClick={() =>
              void attempt(onError, async () => {
                const next = await invoke<string | null>('settings_pick_output_dir');
                if (!next) return;
                setSettings((prev) => prev && { ...prev, output_dir: next });
                loadCacheUsage();
              })
            }
          >
            {t.pickFolder}
          </button>
          <button
            type="button"
            disabled={!settings?.output_dir}
            onClick={() =>
              void attempt(onError, async () => {
                await invoke('settings_reset_output_dir');
                setSettings((prev) => prev && { ...prev, output_dir: null });
                loadCacheUsage();
              })
            }
          >
            {t.resetFolder}
          </button>
        </div>

        {bootstrap.os !== 'macos' && (
          <label className="row">
            <input
              type="checkbox"
              checked={settings?.detect.address_bar ?? true}
              onChange={(event) =>
                void updateSettings({ detect: { address_bar: event.target.checked } })
              }
            />
            <span>{t.addressBarLabel}</span>
          </label>
        )}
      </section>

      <section className="card">
        <h3>{t.settingsToolsSection}</h3>
        <label className="row wrap">
          <span className="field-label">{t.jsRuntimeLabel}</span>
          <select
            value={settings?.tools.js_runtime ?? 'deno'}
            onChange={async (event) => {
              const js_runtime = event.target.value as JsRuntime;
              if (await updateSettings({ tools: { js_runtime } })) onToolSettingsChanged();
            }}
          >
            <option value="deno">Deno</option>
            <option value="node">Node.js</option>
          </select>
        </label>

        <label className="row">
          <input
            type="checkbox"
            checked={settings?.tools.allow_remote_components ?? false}
            onChange={(event) =>
              void updateSettings({
                tools: { allow_remote_components: event.target.checked },
              })
            }
          />
          <span>{t.remoteComponentsLabel}</span>
        </label>
      </section>

      {settings && (
        <AiSettingsCard
          key={resetCount}
          ai={settings.ai}
          t={t}
          onError={onError}
          onChange={(ai) => updateSettings({ ai })}
          notify={notify}
        />
      )}

      <section className="card">
        <h3>{t.cookiesSection}</h3>
        {(['youtube', 'tiktok', 'x'] as const).map((plat: Exclude<Platform, 'threads'>) => (
          <div key={plat} className="row wrap">
            <strong style={{ minWidth: 72 }}>{platformName(plat)}</strong>
            <span className="muted grow ellipsis">{settings?.cookies[plat] ?? '-'}</span>
            <button
              type="button"
              className="btn-sm"
              onClick={() =>
                void attempt(onError, async () => {
                  const updated = await invoke<Settings | null>('cookies_set_file', {
                    platform: plat,
                  });
                  if (updated) setSettings(updated);
                })
              }
            >
              {t.cookiePick}
            </button>
            <button
              type="button"
              className="btn-sm"
              disabled={!settings?.cookies[plat]}
              onClick={() =>
                void attempt(onError, async () => {
                  setSettings(await invoke<Settings>('cookies_clear', { platform: plat }));
                })
              }
            >
              {t.cookieClear}
            </button>
          </div>
        ))}
      </section>

      <section className="card">
        <h3>{t.settingsStorageSection}</h3>
        {cacheUsage?.output_free_bytes != null && (
          <p className={cacheUsage.output_free_bytes < LOW_FREE_BYTES ? 'warn' : 'muted'}>
            {t.outputFreeSpace.replace('{size}', formatBytes(cacheUsage.output_free_bytes))}
          </p>
        )}
        <div className="row wrap">
          <span className="muted grow mono">
            {t.cacheSection}: {cacheUsage ? formatBytes(cacheUsage.total_bytes) : '-'}
          </span>
          <button
            type="button"
            disabled={!cacheUsage?.total_bytes}
            onClick={() =>
              void attempt(onError, async () => {
                setCacheUsage(await invoke<CacheUsageView>('cache_clear', { kind: null }));
              })
            }
          >
            {t.cacheClear}
          </button>
          <button
            type="button"
            onClick={() =>
              void attempt(onError, async () => {
                if (await invoke<boolean>('diagnostics_export')) notify('diagnosticsSaved');
              })
            }
          >
            {t.diagnosticsExport}
          </button>
          {isConfirmingReset ? (
            <div className="row wrap">
              <strong>{t.resetAsk}</strong>
              <button type="button" className="btn-danger" onClick={() => void resetSettings()}>
                {t.resetConfirm}
              </button>
              <button
                ref={cancelButtonRef}
                type="button"
                onClick={() => setIsConfirmingReset(false)}
              >
                {t.cancel}
              </button>
            </div>
          ) : (
            <button
              ref={resetButtonRef}
              type="button"
              className="btn-danger"
              onClick={() => setIsConfirmingReset(true)}
            >
              {t.resetSettings}
            </button>
          )}
        </div>
        {isConfirmingReset && <p className="muted">{t.resetExplain}</p>}
      </section>
      {toast}
    </div>
  );
}
