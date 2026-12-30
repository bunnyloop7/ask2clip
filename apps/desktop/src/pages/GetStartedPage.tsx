import {
  type Bootstrap,
  canSaveOnboarding,
  isUseAccepted,
  type MessageCatalog,
  type OnboardingForm,
  onboardingForm,
  RESPONSIBLE_USE_VERSION,
  type Settings,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { attempt, parseErrorCode } from './pageActions';
import { useNotice } from './useNotice';

interface GetStartedPageProps {
  bootstrap: Bootstrap;
  t: MessageCatalog;
  onError: (code: string | null) => void;
  /** Only after the first time. */
  onCompleted: () => void;
}

export function GetStartedPage({ bootstrap, t, onError, onCompleted }: GetStartedPageProps) {
  const isDone = bootstrap.onboarding_done;
  const [saved, setSaved] = useState<Settings | null>(null);
  // Once it was done, the boxes wait for the settings: a guess could turn autostart on.
  const [form, setForm] = useState<OnboardingForm | null>(() =>
    isDone ? null : onboardingForm(null),
  );
  const [toast, notify] = useNotice(t);

  useEffect(() => {
    invoke<Settings>('settings_get')
      .then((loaded) => {
        setSaved(loaded);
        setForm((prev) => prev ?? onboardingForm(loaded));
      })
      .catch((err: unknown) => onError(parseErrorCode(err)));
  }, [onError]);

  const canSubmit =
    form !== null && (saved ? canSaveOnboarding(form, saved) : !isDone && form.accepted);

  const submit = async () => {
    if (!form) return;
    await attempt(onError, async () => {
      await invoke('onboarding_complete', {
        responsibleUseVersion: RESPONSIBLE_USE_VERSION,
        autostart: form.autostart,
      });
      if (!isDone) {
        onCompleted();
        return;
      }
      setSaved(await invoke<Settings>('settings_get'));
      notify('changesSaved');
    });
  };

  return (
    <section className="card settings-grid">
      <h2>{t.onboardingHeading}</h2>
      <p>{t.responsibleUseText}</p>
      <label className="row">
        <input
          type="checkbox"
          checked={form?.accepted ?? false}
          // An acceptance cannot be taken back here.
          disabled={!form || (saved !== null && isUseAccepted(saved))}
          onChange={(event) => {
            const accepted = event.target.checked;
            setForm((prev) => prev && { ...prev, accepted });
          }}
        />
        <span>{t.responsibleUseAccept}</span>
      </label>
      <label className="row">
        <input
          type="checkbox"
          checked={form?.autostart ?? false}
          disabled={!form}
          onChange={(event) => {
            const autostart = event.target.checked;
            setForm((prev) => prev && { ...prev, autostart });
          }}
        />
        <span>{t.autostartLabel}</span>
      </label>
      <button
        type="button"
        className="btn-primary"
        disabled={!canSubmit}
        onClick={() => void submit()}
      >
        {isDone ? t.saveChanges : t.finishOnboarding}
      </button>
      {toast}
    </section>
  );
}
