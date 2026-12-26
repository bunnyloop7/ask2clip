import type { AppStatus, Bootstrap, Locale } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useState } from 'react';
import { QuickClipView } from './QuickClipView';
import { WorkbenchView } from './WorkbenchView';

const CODEC_PROBES = [
  'video/mp4; codecs="avc1.640028"',
  'video/mp4; codecs="hvc1.1.6.L120.90"',
  'video/webm; codecs="vp9"',
  'video/mp4; codecs="av01.0.08M.08"',
  'video/webm; codecs="av01.0.08M.08"',
  'audio/mp4; codecs="mp4a.40.2"',
  'audio/webm; codecs="opus"',
];

function osLocale(): Locale | undefined {
  const tag = navigator.language.toLowerCase();
  return (['ko', 'ja', 'zh'] as const).find((locale) => tag.startsWith(locale));
}

function currentWindowKind(): 'quick' | 'workbench' {
  const value = new URLSearchParams(window.location.search).get('window');
  return value === 'quick' ? 'quick' : 'workbench';
}

function probeCodecs(): string[] {
  const video = document.createElement('video');
  return CODEC_PROBES.filter(
    (mime) =>
      (typeof MediaSource !== 'undefined' && MediaSource.isTypeSupported(mime)) ||
      video.canPlayType(mime) !== '',
  );
}

export function App() {
  const kind = currentWindowKind();
  const [bootstrap, setBootstrap] = useState<Bootstrap | null>(null);
  const [status, setStatus] = useState<AppStatus | null>(null);

  useEffect(() => {
    let active = true;
    Promise.all([invoke<Bootstrap>('app_get_bootstrap'), invoke<AppStatus>('app_get_status')]).then(
      ([boot, appStatus]) => {
        if (!active) return;
        setBootstrap(boot);
        setStatus(appStatus);
        void invoke('codec_probe_report', {
          webviewVersion: navigator.userAgent,
          supported: probeCodecs(),
        });
        const locale = osLocale();
        if (kind === 'workbench' && !boot.onboarding_done && boot.locale === 'en' && locale) {
          void invoke('settings_update', { patch: { locale } });
        }
      },
    );

    const unlistenShown = listen<{ show_id: string }>('window://shown', (event) => {
      requestAnimationFrame(() => {
        void invoke('window_report_painted', { showId: event.payload.show_id });
      });
    });

    const unlistenSettings = listen<Bootstrap>('settings://changed', (event) => {
      setBootstrap(event.payload);
    });

    const unlistenJobs = listen('job://state', () => {
      void invoke<AppStatus>('app_get_status').then((next) => {
        if (active) setStatus(next);
      });
    });

    return () => {
      active = false;
      void unlistenShown.then((fn) => fn());
      void unlistenSettings.then((fn) => fn());
      void unlistenJobs.then((fn) => fn());
    };
  }, [kind]);

  if (!bootstrap) {
    return <main className="shell">ask2clip</main>;
  }

  return kind === 'quick' ? (
    <QuickClipView bootstrap={bootstrap} status={status} />
  ) : (
    <WorkbenchView bootstrap={bootstrap} />
  );
}
