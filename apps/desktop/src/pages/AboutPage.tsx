import type { Bootstrap, MessageCatalog } from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useMemo, useState } from 'react';
import { THIRD_PARTY_NOTICES } from '../notices.generated';
import { attempt } from './pageActions';

interface AboutPageProps {
  bootstrap: Bootstrap;
  t: MessageCatalog;
  onError: (code: string | null) => void;
}

export function AboutPage({ bootstrap, t, onError }: AboutPageProps) {
  const [noticesFilter, setNoticesFilter] = useState('');
  const filteredNotices = useMemo(() => {
    const q = noticesFilter.trim().toLowerCase();
    if (!q) return THIRD_PARTY_NOTICES;
    return THIRD_PARTY_NOTICES.filter(
      (item) =>
        item.name.toLowerCase().includes(q) ||
        item.license.toLowerCase().includes(q) ||
        item.ecosystem.toLowerCase().includes(q),
    );
  }, [noticesFilter]);

  return (
    <section className="card">
      <div className="header-row wrap">
        <h2>
          {t.appName} v{bootstrap.app_version}
        </h2>
        <button
          type="button"
          onClick={() =>
            void attempt(onError, () => invoke('app_open_link', { linkId: 'app_releases' }))
          }
        >
          {t.aboutReleases}
        </button>
      </div>
      <p>{t.aboutLicense}</p>
      <p className="muted">{t.aboutUnsignedNotice}</p>
      <div className="header-row wrap">
        <h3>
          {t.aboutNotices} ({filteredNotices.length}/{THIRD_PARTY_NOTICES.length})
        </h3>
        <input
          value={noticesFilter}
          onChange={(e) => setNoticesFilter(e.target.value)}
          placeholder={t.noticesFilterPlaceholder}
          aria-label={t.noticesFilterPlaceholder}
        />
      </div>
      <div className="wb-scroll-list wb-notices-scroll">
        {filteredNotices.map((item) => (
          <div key={`${item.ecosystem}-${item.name}-${item.version}`} className="tool-row">
            <strong>{item.name}</strong>
            <span className="mono">{item.version}</span>
            <span className="badge">{item.license}</span>
            <span className="muted">{item.ecosystem}</span>
          </div>
        ))}
      </div>
    </section>
  );
}
