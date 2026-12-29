import type { MessageCatalog, MessageKey } from '@ask2clip/core';
import { useCallback, useEffect, useState } from 'react';

const NOTICE_MS = 3_500;

/** For an action whose success cannot be seen. Keeps the key, so that it follows the language. */
export function useNotice(t: MessageCatalog) {
  const [notice, setNotice] = useState<{ key: MessageKey } | null>(null);
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [notice]);
  const notify = useCallback((key: MessageKey) => setNotice({ key }), []);
  const toast = notice && (
    <div className="toast-bar" role="status">
      <span>{t[notice.key]}</span>
    </div>
  );
  return [toast, notify] as const;
}
