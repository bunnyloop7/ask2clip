import {
  type AppError,
  type Bootstrap,
  errorGuidance,
  type JsRuntime,
  type Locale,
  messagesFor,
  type Settings,
  type ToolReport,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useState } from 'react';

type WorkbenchTab = 'onboarding' | 'settings' | 'doctor';

interface DoctorPlanPreview {
  plan_id: string;
  manager: string;
  command_preview: string;
  rollback_hint?: string | null;
}

interface WorkbenchViewProps {
  bootstrap: Bootstrap;
}

function parseErrorCode(err: unknown): string {
  if (typeof err === 'object' && err !== null && 'code' in err) {
    return String((err as AppError).code);
  }
  return 'INTERNAL_STATE_ERROR';
}

export function WorkbenchView({ bootstrap }: WorkbenchViewProps) {
  const t = messagesFor(bootstrap.locale);
  const [tab, setTab] = useState<WorkbenchTab>(
    bootstrap.onboarding_done ? 'settings' : 'onboarding',
  );
  const [settings, setSettings] = useState<Settings | null>(null);
  const [tools, setTools] = useState<ToolReport[]>([]);
  const [planPreview, setPlanPreview] = useState<DoctorPlanPreview | null>(null);
  const [acceptedUse, setAcceptedUse] = useState(bootstrap.onboarding_done);
  const [autostartChoice, setAutostartChoice] = useState(true);
  const [shortcutDraft, setShortcutDraft] = useState(bootstrap.shortcut_global);
  const [outputDisplay, setOutputDisplay] = useState('Videos/ask2clip');
  const [errorCode, setErrorCode] = useState<string | null>(null);

  const loadSettings = useCallback(async () => {
    try {
      const loaded = await invoke<Settings>('settings_get');
      setSettings(loaded);
      setShortcutDraft(loaded.shortcut_global);
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  }, []);

  const runDoctor = useCallback(async () => {
    try {
      const reports = await invoke<ToolReport[]>('doctor_scan');
      setTools(reports);
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  }, []);

  useEffect(() => {
    void loadSettings();
    void runDoctor();
    const unlistenRoute = listen<{ route: string }>('workbench://route', (event) => {
      const next = event.payload.route;
      if (next === 'onboarding' || next === 'settings' || next === 'doctor') {
        setTab(next);
      }
    });
    const unlistenDoctor = listen<ToolReport[]>('doctor://changed', (event) => {
      setTools(event.payload);
    });
    return () => {
      void unlistenRoute.then((fn) => fn());
      void unlistenDoctor.then((fn) => fn());
    };
  }, [loadSettings, runDoctor]);

  const updateSettings = async (patch: Record<string, unknown>) => {
    try {
      const updated = await invoke<Settings>('settings_update', { patch });
      setSettings(updated);
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  };

  const guidance = errorCode ? errorGuidance(errorCode, bootstrap.locale) : null;

  return (
    <main className="shell" data-window="workbench">
      <header className="header-row">
        <h1>{t.workbenchTitle}</h1>
        <nav className="row" aria-label="Workbench navigation">
          <button
            type="button"
            aria-current={tab === 'onboarding' ? 'page' : undefined}
            onClick={() => setTab('onboarding')}
          >
            {t.navOnboarding}
          </button>
          <button
            type="button"
            aria-current={tab === 'settings' ? 'page' : undefined}
            onClick={() => setTab('settings')}
          >
            {t.navSettings}
          </button>
          <button
            type="button"
            aria-current={tab === 'doctor' ? 'page' : undefined}
            onClick={() => setTab('doctor')}
          >
            {t.navDoctor}
          </button>
        </nav>
      </header>

      {guidance && (
        <section className="alert" role="alert">
          <strong>{guidance.cause}</strong>
          <span>{guidance.nextAction}</span>
        </section>
      )}

      {tab === 'onboarding' && (
        <section className="card">
          <h2>{t.onboardingHeading}</h2>
          <p>{t.responsibleUseText}</p>
          <label className="row">
            <input
              type="checkbox"
              checked={acceptedUse}
              onChange={(event) => setAcceptedUse(event.target.checked)}
            />
            <span>{t.responsibleUseAccept}</span>
          </label>
          <label className="row">
            <input
              type="checkbox"
              checked={autostartChoice}
              onChange={(event) => setAutostartChoice(event.target.checked)}
            />
            <span>{t.autostartLabel}</span>
          </label>
          <button
            type="button"
            disabled={!acceptedUse}
            onClick={async () => {
              try {
                await invoke('onboarding_complete', {
                  responsibleUseVersion: 1,
                  autostart: autostartChoice,
                });
                setTab('doctor');
                setErrorCode(null);
              } catch (err: unknown) {
                setErrorCode(parseErrorCode(err));
              }
            }}
          >
            {t.finishOnboarding}
          </button>
        </section>
      )}

      {tab === 'settings' && (
        <section className="card">
          <label className="row">
            <span>{t.languageLabel}</span>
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

          <div className="row">
            <label className="row grow">
              <span>{t.shortcutLabel}</span>
              <input
                value={shortcutDraft}
                onChange={(event) => setShortcutDraft(event.target.value)}
              />
            </label>
            <button
              type="button"
              onClick={async () => {
                try {
                  await invoke('shortcut_set', { accelerator: shortcutDraft });
                  setErrorCode(null);
                } catch (err: unknown) {
                  setErrorCode(parseErrorCode(err));
                }
              }}
            >
              {t.saveShortcut}
            </button>
          </div>

          <div className="row wrap">
            <span>
              {t.outputDirLabel}: {outputDisplay}
            </span>
            <button
              type="button"
              onClick={async () => {
                try {
                  const next = await invoke<string | null>('settings_pick_output_dir');
                  if (next) setOutputDisplay(next);
                } catch (err: unknown) {
                  setErrorCode(parseErrorCode(err));
                }
              }}
            >
              {t.pickFolder}
            </button>
            <button
              type="button"
              onClick={async () => {
                const next = await invoke<string>('settings_reset_output_dir');
                setOutputDisplay(next);
              }}
            >
              {t.resetFolder}
            </button>
          </div>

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

          <label className="row">
            <span>{t.jsRuntimeLabel}</span>
            <select
              value={settings?.tools.js_runtime ?? 'deno'}
              onChange={(event) =>
                void updateSettings({
                  tools: { js_runtime: event.target.value as JsRuntime },
                })
              }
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

          <button
            type="button"
            onClick={async () => {
              const reset = await invoke<Settings>('settings_reset');
              setSettings(reset);
              setErrorCode(null);
            }}
          >
            {t.resetSettings}
          </button>
        </section>
      )}

      {tab === 'doctor' && (
        <section className="card">
          <div className="header-row">
            <h2>{t.navDoctor}</h2>
            <button type="button" onClick={() => void runDoctor()}>
              {t.doctorScan}
            </button>
          </div>
          <div className="tool-list">
            {tools.map((report) => (
              <div key={report.tool} className="tool-row">
                <strong>{report.tool}</strong>
                <span className="badge">{report.status}</span>
                <span>{report.version ?? '-'}</span>
                <span className="muted">{report.license}</span>
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      const action = report.status === 'missing' ? 'install' : 'update';
                      const plan = await invoke<DoctorPlanPreview>('doctor_plan', {
                        action,
                        tool: report.tool,
                        target: null,
                      });
                      setPlanPreview(plan);
                      setErrorCode(null);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {report.status === 'missing' ? t.doctorInstall : t.doctorUpdate}
                </button>
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      await invoke('doctor_pick_tool', { tool: report.tool });
                      setErrorCode(null);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {t.doctorPickTool}
                </button>
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      await invoke('doctor_reset_tool', { tool: report.tool });
                      setErrorCode(null);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {t.doctorResetTool}
                </button>
                <button
                  type="button"
                  onClick={() => void invoke('app_open_link', { linkId: report.homepage })}
                >
                  {t.doctorHomepage}
                </button>
              </div>
            ))}
          </div>
          {planPreview && (
            <div className="card">
              <code>{planPreview.command_preview}</code>
              {planPreview.rollback_hint && <p className="muted">{planPreview.rollback_hint}</p>}
              <div className="row">
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      await invoke<string>('doctor_run_plan', { planId: planPreview.plan_id });
                      setPlanPreview(null);
                      setErrorCode(null);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {t.doctorRunPlan}
                </button>
                <button
                  type="button"
                  onClick={() => void navigator.clipboard.writeText(planPreview.command_preview)}
                >
                  {t.doctorCopyCmd}
                </button>
              </div>
            </div>
          )}
        </section>
      )}
    </main>
  );
}
