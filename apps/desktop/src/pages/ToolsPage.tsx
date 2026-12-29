import {
  type Bootstrap,
  errorGuidance,
  type FeatureState,
  isYtDlpOutdated,
  type MessageCatalog,
  type Settings,
  type ToolReport,
  toolName,
  toolStatusKey,
  toolSummary,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useState } from 'react';
import { attempt, parseErrorCode } from './pageActions';
import { useNotice } from './useNotice';

interface DoctorPlanPreview {
  plan_id: string;
  manager: string;
  command_preview: string;
  rollback_hint?: string | null;
}

interface ToolsPageProps {
  bootstrap: Bootstrap;
  t: MessageCatalog;
  onError: (code: string | null) => void;
  tools: ToolReport[];
  features: FeatureState[];
  isScanning: boolean;
  onScan: () => void;
  /** Checks when the page is opened and nothing is known yet. */
  onScanIfUnknown: () => void;
}

export function ToolsPage({
  bootstrap,
  t,
  onError,
  tools,
  features,
  isScanning,
  onScan,
  onScanIfUnknown,
}: ToolsPageProps) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [planPreview, setPlanPreview] = useState<DoctorPlanPreview | null>(null);
  const [toast, notify] = useNotice(t);

  const loadSettings = useCallback(
    () =>
      invoke<Settings>('settings_get')
        .then(setSettings)
        .catch((err: unknown) => onError(parseErrorCode(err))),
    [onError],
  );

  useEffect(() => {
    void loadSettings();
    onScanIfUnknown();
  }, [loadSettings, onScanIfUnknown]);

  const isYtDlpOld = isYtDlpOutdated(tools.find((report) => report.tool === 'yt_dlp')?.version);
  const summary = toolSummary(tools, features, settings?.tools.js_runtime ?? 'deno');
  const names = (ids: readonly string[]) => ids.map(toolName).join(', ');

  return (
    <section className="card">
      <div className="header-row">
        <h2>{t.navDoctor}</h2>
        <button type="button" disabled={isScanning} onClick={onScan}>
          {isScanning ? t.doctorScanning : t.doctorScan}
        </button>
      </div>
      <p className="muted">{t.toolsPurpose}</p>
      {summary.kind === 'ready' && (
        <>
          <strong role="status">{t.toolsReady}</strong>
          <div className="row wrap">
            <span>
              {bootstrap.shortcut_registered
                ? t.toolsNextPress.replace('{shortcut}', bootstrap.shortcut_global)
                : errorGuidance('SHORTCUT_REGISTRATION_FAILED', bootstrap.locale).cause}
            </span>
            <button
              type="button"
              className="btn-primary btn-sm"
              onClick={() => void attempt(onError, () => invoke('window_open_quick'))}
            >
              {t.openQuickClip}
            </button>
          </div>
        </>
      )}
      {summary.kind === 'not_ready' && (
        <div role="status">
          {summary.missing.length > 0 && (
            <p className="warn">{t.toolsMissing.replace('{tools}', names(summary.missing))}</p>
          )}
          {summary.unusable.length > 0 && (
            <p className="warn">{t.toolsUnusable.replace('{tools}', names(summary.unusable))}</p>
          )}
          {summary.otherRuntime && (
            <p className="muted">
              {t.toolsOtherRuntime.replace('{tool}', toolName(summary.otherRuntime))}
            </p>
          )}
        </div>
      )}
      <div className="tool-list">
        {tools.map((report) => {
          const tone =
            report.status === 'ready'
              ? 'badge-success'
              : report.status === 'degraded'
                ? 'badge-warn'
                : 'badge-danger';
          const statusKey = toolStatusKey(report.status);
          return (
            <div key={report.tool} className="tool-row">
              <strong>{toolName(report.tool)}</strong>
              <span className={`badge ${tone}`}>{statusKey ? t[statusKey] : report.status}</span>
              <span className="mono">{report.version ?? '-'}</span>
              <span className="muted">{report.license}</span>
              <div className="row wrap">
                <button
                  type="button"
                  className="btn-sm"
                  onClick={() =>
                    void attempt(onError, async () => {
                      const action = report.status === 'missing' ? 'install' : 'update';
                      const plan = await invoke<DoctorPlanPreview>('doctor_plan', {
                        action,
                        tool: report.tool,
                        target: null,
                      });
                      setPlanPreview(plan);
                    })
                  }
                >
                  {report.status === 'missing' ? t.doctorInstall : t.doctorUpdate}
                </button>
                <button
                  type="button"
                  className="btn-sm"
                  onClick={() =>
                    void attempt(onError, async () => {
                      if (!(await invoke('doctor_pick_tool', { tool: report.tool }))) return;
                      notify('toolPathSaved');
                      await loadSettings();
                    })
                  }
                >
                  {t.doctorPickTool}
                </button>
                <button
                  type="button"
                  className="btn-sm"
                  disabled={!settings?.tools.pinned_paths[report.tool]}
                  onClick={() =>
                    void attempt(onError, async () => {
                      await invoke('doctor_reset_tool', { tool: report.tool });
                      notify('toolPathCleared');
                      await loadSettings();
                    })
                  }
                >
                  {t.doctorResetTool}
                </button>
                <button
                  type="button"
                  className="btn-ghost btn-sm"
                  onClick={() =>
                    void attempt(onError, () =>
                      invoke('app_open_link', { linkId: report.homepage }),
                    )
                  }
                >
                  {t.doctorHomepage}
                </button>
              </div>
              {report.tool === 'yt_dlp' && isYtDlpOld && (
                <span className="warn tool-note">{t.ytDlpOutdated}</span>
              )}
            </div>
          );
        })}
      </div>
      {planPreview && (
        <div className="dock">
          <code className="mono">{planPreview.command_preview}</code>
          {planPreview.rollback_hint && <p className="muted">{planPreview.rollback_hint}</p>}
          <div className="row">
            <button
              type="button"
              className="btn-primary btn-sm"
              onClick={() =>
                void attempt(onError, async () => {
                  await invoke<string>('doctor_run_plan', { planId: planPreview.plan_id });
                  setPlanPreview(null);
                  notify('installStarted');
                })
              }
            >
              {t.doctorRunPlan}
            </button>
            <button
              type="button"
              className="btn-sm"
              onClick={() =>
                void attempt(onError, async () => {
                  await navigator.clipboard.writeText(planPreview.command_preview);
                  notify('outputCopied');
                })
              }
            >
              {t.doctorCopyCmd}
            </button>
          </div>
        </div>
      )}
      {toast}
    </section>
  );
}
