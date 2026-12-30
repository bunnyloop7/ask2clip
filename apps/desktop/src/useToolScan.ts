import type { AppStatus, FeatureState, ToolReport } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useRef, useState } from 'react';
import { parseErrorCode } from './pages/pageActions';

/**
 * The result of the tool check. It lives in the workbench, so that a check outlasts a change of
 * page and never runs twice at once.
 */
export function useToolScan(onError: (code: string | null) => void) {
  const [tools, setTools] = useState<ToolReport[]>([]);
  const [features, setFeatures] = useState<FeatureState[]>([]);
  const [isScanning, setIsScanning] = useState(false);
  const isRunning = useRef(false);
  const isOutdated = useRef(false);
  const isKnown = useRef(false);

  const scan = useCallback(async () => {
    if (isRunning.current) return;
    isRunning.current = true;
    setIsScanning(true);
    try {
      do {
        isOutdated.current = false;
        setTools(await invoke<ToolReport[]>('doctor_scan'));
        onError(null);
      } while (isOutdated.current);
    } catch (err: unknown) {
      onError(parseErrorCode(err));
    } finally {
      isRunning.current = false;
      setIsScanning(false);
    }
  }, [onError]);

  const scanIfUnknown = useCallback(() => {
    if (!isKnown.current) void scan();
  }, [scan]);

  /** After a setting that the result depends on. A running check is followed by another. */
  const rescan = useCallback(() => {
    if (isRunning.current) isOutdated.current = true;
    else void scan();
  }, [scan]);

  useEffect(() => {
    const unlisten = listen<ToolReport[]>('doctor://changed', (event) => setTools(event.payload));
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  // Which features work follows from the newest result.
  useEffect(() => {
    if (tools.length === 0) return;
    isKnown.current = true;
    let isStale = false;
    invoke<AppStatus>('app_get_status')
      .then((status) => {
        if (!isStale) setFeatures(status.features);
      })
      .catch((err: unknown) => onError(parseErrorCode(err)));
    return () => {
      isStale = true;
    };
  }, [tools, onError]);

  return { tools, features, isScanning, scan, scanIfUnknown, rescan };
}
