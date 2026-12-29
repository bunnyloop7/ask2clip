import { listen } from '@tauri-apps/api/event';
import { useEffect, useRef } from 'react';

type Route = 'board' | 'onboarding' | 'settings' | 'doctor';

const ROUTES: readonly string[] = ['board', 'onboarding', 'settings', 'doctor'];

/**
 * Follows what the popup, the tray and a second start ask the workbench to show. The popup can
 * hand over addresses with it.
 */
export function useWorkbenchRoute(
  onRoute: (route: Route) => void,
  onUrls: (urls: string[], leftOut: number) => void,
) {
  // The listener is set up once and must reach the handlers of the newest render.
  const handlers = useRef({ onRoute, onUrls });
  useEffect(() => {
    handlers.current = { onRoute, onUrls };
  });
  useEffect(() => {
    const unlisten = listen<{ route: string; urls?: string[]; left_out?: number }>(
      'workbench://route',
      ({ payload }) => {
        if (ROUTES.includes(payload.route)) handlers.current.onRoute(payload.route as Route);
        if (payload.urls?.length) handlers.current.onUrls(payload.urls, payload.left_out ?? 0);
      },
    );
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);
}
