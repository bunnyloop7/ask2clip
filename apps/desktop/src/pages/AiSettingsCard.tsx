import {
  type AiSettings,
  aiRows,
  consentNeed,
  type MessageCatalog,
  type MessageKey,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { attempt, parseErrorCode } from './pageActions';

interface BackendGate {
  backend: string;
  user_consent: boolean;
}

interface AiSettingsCardProps {
  ai: AiSettings;
  t: MessageCatalog;
  onError: (code: string | null) => void;
  /** `false` if the settings were not saved. */
  onChange: (ai: AiSettings) => Promise<boolean>;
  notify: (key: MessageKey) => void;
}

export function AiSettingsCard({ ai, t, onError, onChange, notify }: AiSettingsCardProps) {
  const provider = ai.provider ?? 'anthropic';
  const rows = aiRows(ai);
  const [modelDraft, setModelDraft] = useState(ai.model ?? '');
  const [baseUrlDraft, setBaseUrlDraft] = useState(ai.base_url ?? '');
  const [tokenBudgetDraft, setTokenBudgetDraft] = useState(String(ai.token_budget));
  const [keyDraft, setKeyDraft] = useState('');
  const [isSavingConsent, setIsSavingConsent] = useState(false);
  /** Counts what can change the answers of the backend without changing the settings. */
  const [revision, setRevision] = useState(0);
  const [answer, setAnswer] = useState<{ of: string; hasKey: boolean; consent: boolean } | null>(
    null,
  );

  // An answer counts only for the provider, model, address and key that it was given for.
  const asked = JSON.stringify([provider, ai.model, ai.base_url, revision]);
  useEffect(() => {
    if (!rows.details) return;
    let isStale = false;
    Promise.all([
      provider === 'ollama' ? false : invoke<boolean>('secrets_has_key', { provider }),
      invoke<BackendGate[]>('ai_get_gate_status'),
    ])
      .then(([hasKey, gates]) => {
        if (isStale) return;
        const consent = gates.some((gate) => gate.backend === provider && gate.user_consent);
        setAnswer({ of: asked, hasKey, consent });
      })
      .catch((err: unknown) => {
        if (!isStale) onError(parseErrorCode(err));
      });
    return () => {
      isStale = true;
    };
  }, [rows.details, provider, asked, onError]);
  const known = answer?.of === asked ? answer : null;

  const model = modelDraft.trim() || null;
  const baseUrl = baseUrlDraft.trim() || null;
  const isUnsaved = model !== ai.model || (rows.address && baseUrl !== ai.base_url);
  const need = consentNeed({ provider, model, baseUrl, hasKey: known?.hasKey ?? false });
  const hasConsent = !!known?.consent && !isUnsaved && ai.provider !== null;
  const needKeys = {
    model: t.aiConsentNeedsModel,
    address: t.aiConsentNeedsAddress,
    key: t.aiConsentNeedsKey,
  };

  /** Saves what is typed. The provider that is shown counts as chosen. */
  const saveDrafts = async (): Promise<boolean> => {
    const next = {
      ...ai,
      provider: provider as AiSettings['provider'],
      model,
      base_url: baseUrl,
    };
    const isSame =
      next.provider === ai.provider && next.model === ai.model && next.base_url === ai.base_url;
    return isSame || onChange(next);
  };

  const setConsent = async (granted: boolean) => {
    setIsSavingConsent(true);
    // Consent is about what is shown, so that has to be saved first.
    if (await saveDrafts()) {
      await attempt(onError, () =>
        invoke('ai_set_consent', { backend: provider, policyVersion: 1, granted }),
      );
    }
    setRevision((prev) => prev + 1);
    setIsSavingConsent(false);
  };

  return (
    <section className="card">
      <h3>{t.aiSection}</h3>
      <div className="row wrap">
        <select
          aria-label={t.aiSection}
          value={ai.mode}
          onChange={(event) => {
            const mode = event.target.value as AiSettings['mode'];
            setRevision((prev) => prev + 1);
            void onChange({
              ...ai,
              mode,
              provider: mode === 'api' ? (provider as AiSettings['provider']) : ai.provider,
            });
          }}
        >
          <option value="off">{t.aiModeOff}</option>
          <option value="api">{t.aiModeApi}</option>
        </select>
        {rows.details && (
          <>
            <label className="row row-tight">
              <span className="field-label">{t.aiProviderLabel}</span>
              <select
                value={provider}
                onChange={(event) =>
                  void onChange({ ...ai, provider: event.target.value as AiSettings['provider'] })
                }
              >
                <option value="anthropic">Anthropic</option>
                <option value="openai">OpenAI</option>
                <option value="gemini">Gemini</option>
                <option value="ollama">Ollama (Local)</option>
                <option value="openai_compatible">OpenAI-compatible</option>
              </select>
            </label>
            <label className="row row-tight">
              <span className="field-label">{t.aiModelLabel}</span>
              <input
                value={modelDraft}
                onChange={(event) => setModelDraft(event.target.value)}
                onBlur={() => void saveDrafts()}
              />
            </label>
          </>
        )}
      </div>
      {rows.details && (
        <>
          <div className="row wrap">
            {rows.address && (
              <label className="row grow">
                <span className="field-label">{t.aiBaseUrlLabel}</span>
                <input
                  className="grow"
                  value={baseUrlDraft}
                  onChange={(event) => setBaseUrlDraft(event.target.value)}
                  onBlur={() => void saveDrafts()}
                />
              </label>
            )}
            <label className="row row-tight">
              <span className="field-label">{t.aiTokenBudgetLabel}</span>
              <input
                type="number"
                min={512}
                max={128000}
                value={tokenBudgetDraft}
                onChange={(event) => setTokenBudgetDraft(event.target.value)}
                onBlur={() => {
                  const parsed = Number(tokenBudgetDraft);
                  if (Number.isInteger(parsed) && parsed >= 512) {
                    void onChange({ ...ai, token_budget: parsed });
                  }
                }}
              />
            </label>
          </div>
          {rows.key && (
            <div className="row wrap">
              {known && <span role="status">{known.hasKey ? t.aiKeyStored : t.aiKeyNone}</span>}
              {known?.hasKey && (
                <button
                  type="button"
                  onClick={async () => {
                    await attempt(onError, () => invoke('secrets_clear_key', { provider }));
                    setRevision((prev) => prev + 1);
                  }}
                >
                  {t.aiKeyClear}
                </button>
              )}
              <input
                type="password"
                value={keyDraft}
                onChange={(event) => setKeyDraft(event.target.value)}
                placeholder="API key"
                aria-label="API key"
              />
              <button
                type="button"
                className="btn-primary"
                disabled={!keyDraft.trim()}
                onClick={async () => {
                  const isSaved = await attempt(onError, () =>
                    invoke('secrets_set_key', { provider, key: keyDraft.trim() }),
                  );
                  setRevision((prev) => prev + 1);
                  if (!isSaved) return;
                  setKeyDraft('');
                  notify('aiKeySaved');
                }}
              >
                {t.aiKeySave}
              </button>
            </div>
          )}
          <label className="row">
            <input
              type="checkbox"
              checked={hasConsent}
              disabled={!known || isSavingConsent || (!hasConsent && need !== null)}
              onChange={(event) => void setConsent(event.target.checked)}
            />
            <span>{t.aiConsentLabel}</span>
          </label>
          {known && !hasConsent && need && <p className="muted">{needKeys[need]}</p>}
        </>
      )}
    </section>
  );
}
