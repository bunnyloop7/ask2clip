import type { AppStatus, Bootstrap } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useState } from 'react';

type WindowKind = 'quick' | 'workbench';

function currentWindowKind(): WindowKind {
  const value = new URLSearchParams(window.location.search).get('window');
  return value === 'quick' ? 'quick' : 'workbench';
}

export function App() {
  const kind = currentWindowKind();
  const [bootstrap, setBootstrap] = useState<Bootstrap | null>(null);
  const [status, setStatus] = useState<AppStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    Promise.all([invoke<Bootstrap>('app_get_bootstrap'), invoke<AppStatus>('app_get_status')])
      .then(([boot, appStatus]) => {
        if (!active) return;
        setBootstrap(boot);
        setStatus(appStatus);
      })
      .catch((err: unknown) => {
        if (!active) return;
        setError(err instanceof Error ? err.message : String(err));
      });

    const unlistenShown = listen<{ show_id: string }>('window://shown', (event) => {
      requestAnimationFrame(() => {
        void invoke('window_report_painted', { showId: event.payload.show_id });
      });
    });

    const unlistenSettings = listen<Bootstrap>('settings://changed', (event) => {
      setBootstrap(event.payload);
    });

    return () => {
      active = false;
      void unlistenShown.then((fn) => fn());
      void unlistenSettings.then((fn) => fn());
    };
  }, []);

  return (
    <main className="shell" data-window={kind}>
      <h1>{kind === 'quick' ? 'Quick Clip' : 'ask2clip Workbench'}</h1>
      {error && <p role="alert">{error}</p>}
      {bootstrap && (
        <section>
          <p>
            v{bootstrap.app_version} · {bootstrap.locale} · {bootstrap.shortcut_global}
          </p>
          <p>
            Onboarding: {bootstrap.onboarding_done ? 'done' : 'pending'} · AI:{' '}
            {bootstrap.ai_destination ?? 'OFF'}
          </p>
        </section>
      )}
      {status && <p>Active jobs: {status.active_jobs}</p>}
      {kind === 'quick' && (
        <div className="row">
          <button
            type="button"
            onClick={() => void invoke('window_open_workbench', { route: 'settings' })}
          >
            Settings
          </button>
          <button type="button" onClick={() => void invoke('window_hide_quick')}>
            Close
          </button>
        </div>
      )}
    </main>
  );
}
