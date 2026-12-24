import {
  type AiPreview,
  type AiResult,
  type AppError,
  type Bootstrap,
  type Candidate,
  type ClipEdl,
  type Cue,
  cuesToRange,
  errorGuidance,
  type Fit,
  formatTime,
  type Hit,
  type JsRuntime,
  type Locale,
  MAX_BOARD_CLIP_MS,
  messagesFor,
  type Platform,
  type Settings,
  type SourceInfo,
  type ToolReport,
} from '@ask2clip/core';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useState } from 'react';
import { THIRD_PARTY_NOTICES } from './notices.generated';

type WorkbenchTab = 'board' | 'onboarding' | 'settings' | 'doctor' | 'about';

interface DoctorPlanPreview {
  plan_id: string;
  manager: string;
  command_preview: string;
  rollback_hint?: string | null;
}

interface BoardView {
  rev: number;
  edl: ClipEdl;
}

interface CacheUsageView {
  sources_bytes: number;
  proxies_bytes: number;
  transcripts_bytes: number;
  ytdlp_bytes: number;
  total_bytes: number;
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

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function WorkbenchView({ bootstrap }: WorkbenchViewProps) {
  const t = messagesFor(bootstrap.locale);
  const [tab, setTab] = useState<WorkbenchTab>(bootstrap.onboarding_done ? 'board' : 'onboarding');
  const [settings, setSettings] = useState<Settings | null>(null);
  const [tools, setTools] = useState<ToolReport[]>([]);
  const [planPreview, setPlanPreview] = useState<DoctorPlanPreview | null>(null);
  const [board, setBoard] = useState<BoardView | null>(null);
  const [boardCorrupted, setBoardCorrupted] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [candidates, setCandidates] = useState<Candidate[]>([]);
  const [selectedSource, setSelectedSource] = useState<SourceInfo | null>(null);
  const [cues, setCues] = useState<Cue[]>([]);
  const [cueAnchor, setCueAnchor] = useState<number | null>(null);
  const [localTerm, setLocalTerm] = useState('');
  const [hits, setHits] = useState<Hit[]>([]);
  const [aiIntent, setAiIntent] = useState('');
  const [aiPreview, setAiPreview] = useState<AiPreview | null>(null);
  const [aiResult, setAiResult] = useState<AiResult | null>(null);
  const [aiKeyDraft, setAiKeyDraft] = useState('');
  const [aiModelDraft, setAiModelDraft] = useState('');
  const [cacheUsage, setCacheUsage] = useState<CacheUsageView | null>(null);
  const [acceptedUse, setAcceptedUse] = useState(bootstrap.onboarding_done);
  const [autostartChoice, setAutostartChoice] = useState(true);
  const [shortcutDraft, setShortcutDraft] = useState(bootstrap.shortcut_global);
  const [outputDisplay, setOutputDisplay] = useState('Videos/ask2clip');
  const [errorCode, setErrorCode] = useState<string | null>(null);

  const loadBoard = useCallback(async () => {
    try {
      const view = await invoke<BoardView>('edl_get_board');
      setBoard(view);
      setBoardCorrupted(false);
    } catch (err: unknown) {
      const code = parseErrorCode(err);
      if (code === 'EDL_CORRUPTED') {
        setBoardCorrupted(true);
      }
      setErrorCode(code);
    }
  }, []);

  const loadSettings = useCallback(async () => {
    try {
      const loaded = await invoke<Settings>('settings_get');
      setSettings(loaded);
      setShortcutDraft(loaded.shortcut_global);
      const usage = await invoke<CacheUsageView>('cache_get_usage');
      setCacheUsage(usage);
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
    void loadBoard();
    void loadSettings();
    void runDoctor();
    const unlistenRoute = listen<{ route: string }>('workbench://route', (event) => {
      const next = event.payload.route;
      if (next === 'board' || next === 'onboarding' || next === 'settings' || next === 'doctor') {
        setTab(next);
      }
    });
    const unlistenDoctor = listen<ToolReport[]>('doctor://changed', (event) => {
      setTools(event.payload);
    });
    const unlistenEdl = listen<{ rev: number }>('edl://changed', () => {
      void loadBoard();
    });
    const unlistenAi = listen<{ request_id: string; state: string }>('ai://state', (event) => {
      if (event.payload.state === 'completed') {
        void invoke<AiResult>('ai_get_result', { requestId: event.payload.request_id })
          .then((res) => setAiResult(res))
          .catch(() => {});
      }
    });
    return () => {
      void unlistenRoute.then((fn) => fn());
      void unlistenDoctor.then((fn) => fn());
      void unlistenEdl.then((fn) => fn());
      void unlistenAi.then((fn) => fn());
    };
  }, [loadBoard, loadSettings, runDoctor]);

  const updateSettings = async (patch: Record<string, unknown>) => {
    try {
      const updated = await invoke<Settings>('settings_update', { patch });
      setSettings(updated);
      setErrorCode(null);
    } catch (err: unknown) {
      setErrorCode(parseErrorCode(err));
    }
  };

  const applyBoardOps = async (ops: Record<string, unknown>[]) => {
    if (!board) return;
    try {
      await invoke('edl_apply_ops', { baseRev: board.rev, ops });
      await loadBoard();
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
            aria-current={tab === 'board' ? 'page' : undefined}
            onClick={() => setTab('board')}
          >
            {t.navBoard}
          </button>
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
          <button
            type="button"
            aria-current={tab === 'about' ? 'page' : undefined}
            onClick={() => setTab('about')}
          >
            {t.navAbout}
          </button>
        </nav>
      </header>

      {guidance && (
        <section className="alert" role="alert">
          <strong>{guidance.cause}</strong>
          <span>{guidance.nextAction}</span>
        </section>
      )}

      {tab === 'board' && (
        <section className="card">
          {boardCorrupted && (
            <div className="row wrap">
              <button
                type="button"
                onClick={async () => {
                  await invoke('edl_recover_board', { action: 'restore_backup' });
                  await loadBoard();
                }}
              >
                Restore backup
              </button>
              <button
                type="button"
                onClick={async () => {
                  await invoke('edl_recover_board', { action: 'start_fresh' });
                  await loadBoard();
                }}
              >
                Start fresh
              </button>
            </div>
          )}

          <form
            className="row"
            onSubmit={async (event) => {
              event.preventDefault();
              if (!searchQuery.trim()) return;
              try {
                const found = await invoke<Candidate[]>('search_sources', {
                  requestId: `search_${Date.now()}`,
                  queries: [searchQuery.trim()],
                });
                setCandidates(found);
                setErrorCode(null);
              } catch (err: unknown) {
                setErrorCode(parseErrorCode(err));
              }
            }}
          >
            <input
              className="grow"
              value={searchQuery}
              onChange={(event) => setSearchQuery(event.target.value)}
              placeholder={t.searchPlaceholder}
              aria-label={t.searchPlaceholder}
            />
            <button type="submit">{t.searchBtn}</button>
          </form>

          {candidates.length > 0 && (
            <div className="tool-list">
              {candidates.map((cand) => (
                <div key={cand.source_key} className="tool-row">
                  <strong className="ellipsis">{cand.title}</strong>
                  <span className="muted">
                    {cand.duration_ms ? formatTime(cand.duration_ms) : '-'}
                  </span>
                  <button
                    type="button"
                    onClick={async () => {
                      try {
                        const info = await invoke<SourceInfo>('probe_source', {
                          requestId: `cand_${Date.now()}`,
                          url: null,
                          sourceKey: cand.source_key,
                        });
                        setSelectedSource(info);
                        if (info.subtitles.length > 0) {
                          await invoke('fetch_transcripts', {
                            items: [{ source_key: info.source_key, lang: null }],
                          });
                        }
                      } catch (err: unknown) {
                        setErrorCode(parseErrorCode(err));
                      }
                    }}
                  >
                    {t.probeSource}
                  </button>
                </div>
              ))}
            </div>
          )}

          {selectedSource && (
            <div className="card">
              <div className="header-row">
                <strong className="ellipsis">{selectedSource.title}</strong>
                <span>{formatTime(selectedSource.duration_ms)}</span>
              </div>
              <div className="row">
                <input
                  className="grow"
                  value={localTerm}
                  onChange={(event) => setLocalTerm(event.target.value)}
                  placeholder={t.transcriptSearch}
                />
                <button
                  type="button"
                  onClick={async () => {
                    const loadedCues = await invoke<Cue[]>('transcript_get', {
                      sourceKey: selectedSource.source_key,
                      lang: '',
                      range: null,
                    }).catch(() => [] as Cue[]);
                    setCues(loadedCues);
                    const foundHits = await invoke<Hit[]>('transcript_search_local', {
                      sourceKey: selectedSource.source_key,
                      terms: localTerm
                        .split(/\s+/)
                        .map((s) => s.trim())
                        .filter(Boolean),
                    });
                    setHits(foundHits);
                  }}
                >
                  {t.transcriptSearch}
                </button>
              </div>
              <div className="row">
                <input
                  className="grow"
                  value={aiIntent}
                  onChange={(event) => setAiIntent(event.target.value)}
                  placeholder={t.aiPreviewBtn}
                />
                <button
                  type="button"
                  disabled={!aiIntent.trim()}
                  onClick={async () => {
                    try {
                      const prev = await invoke<AiPreview>('ai_preview_request', {
                        kind: 'segment_proposal',
                        intent: aiIntent.trim(),
                        scope: { source_keys: [selectedSource.source_key] },
                        excludeInspected: false,
                      });
                      setAiPreview(prev);
                      setErrorCode(null);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {t.aiPreviewBtn}
                </button>
              </div>
              {aiPreview && (
                <div className="card">
                  <div className="row wrap">
                    <span className="badge">
                      {aiPreview.destination.provider}/{aiPreview.destination.model}
                    </span>
                    <span className="muted">~{aiPreview.est_tokens} tok</span>
                    {aiPreview.redaction_count > 0 && (
                      <span className="badge">redacted: {aiPreview.redaction_count}</span>
                    )}
                  </div>
                  <pre className="muted">{aiPreview.payload_preview.slice(0, 600)}</pre>
                  <button
                    type="button"
                    onClick={async () => {
                      try {
                        await invoke<string>('ai_submit', { previewId: aiPreview.preview_id });
                        setAiPreview(null);
                        setErrorCode(null);
                      } catch (err: unknown) {
                        setErrorCode(parseErrorCode(err));
                      }
                    }}
                  >
                    {t.aiSubmitBtn}
                  </button>
                </div>
              )}
              {aiResult?.proposals && aiResult.proposals.length > 0 && (
                <div className="tool-list">
                  {aiResult.proposals.map((prop) => (
                    <div key={prop.proposal_id} className="tool-row">
                      <span className="badge">
                        {formatTime(prop.in_ms)} - {formatTime(prop.out_ms)}
                      </span>
                      <strong className="ellipsis">{prop.label}</strong>
                      <span className="muted ellipsis">{prop.reason}</span>
                      <button
                        type="button"
                        onClick={() =>
                          void applyBoardOps([
                            {
                              op: 'accept_proposal',
                              request_id: aiResult.request_id,
                              items: [{ proposal_id: prop.proposal_id, user_range: null }],
                            },
                          ])
                        }
                      >
                        {t.aiAcceptProposal}
                      </button>
                    </div>
                  ))}
                </div>
              )}
              {hits.length > 0 && (
                <div className="tool-list">
                  {hits.slice(0, 8).map((hit) => (
                    <div key={`${hit.kind}-${hit.start_ms}`} className="tool-row">
                      <span className="badge">{formatTime(hit.start_ms)}</span>
                      <span className="ellipsis">{hit.text}</span>
                      <button
                        type="button"
                        onClick={() =>
                          void applyBoardOps([
                            {
                              op: 'add_clip',
                              source: { source_key: selectedSource.source_key },
                              in_ms: hit.start_ms,
                              out_ms: Math.min(
                                selectedSource.duration_ms,
                                Math.max(hit.end_ms, hit.start_ms + 500),
                              ),
                              label: null,
                              before_clip_id: null,
                            },
                          ])
                        }
                      >
                        {t.sendToWorkbench}
                      </button>
                    </div>
                  ))}
                </div>
              )}
              {cues.length > 0 && (
                <div className="tool-list">
                  {cues.slice(0, 20).map((cue, idx) => (
                    <button
                      key={`${cue.start_ms}-${cue.end_ms}-${cue.text.slice(0, 12)}`}
                      type="button"
                      className="chip"
                      onClick={(event) => {
                        if (event.shiftKey && cueAnchor !== null) {
                          const selected = cuesToRange(
                            cues,
                            cueAnchor,
                            idx,
                            selectedSource.duration_ms,
                            MAX_BOARD_CLIP_MS,
                          );
                          if (selected) {
                            void applyBoardOps([
                              {
                                op: 'add_clip',
                                source: { source_key: selectedSource.source_key },
                                in_ms: selected.inMs,
                                out_ms: selected.outMs,
                                label: null,
                                before_clip_id: null,
                              },
                            ]);
                          }
                        } else {
                          setCueAnchor(idx);
                        }
                      }}
                    >
                      {formatTime(cue.start_ms)} {cue.text}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          <div className="row wrap">
            <button type="button" onClick={() => void invoke('edl_undo')}>
              {t.boardUndo}
            </button>
            <button type="button" onClick={() => void invoke('edl_redo')}>
              {t.boardRedo}
            </button>
            <button type="button" onClick={() => void invoke('edl_export_file')}>
              {t.boardExport}
            </button>
            <button type="button" onClick={() => void invoke('edl_import_file')}>
              {t.boardImport}
            </button>
          </div>

          {board && (
            <>
              <div className="row wrap">
                <label className="row">
                  <span>{t.exportMode}</span>
                  <select
                    value={board.edl.export.mode}
                    onChange={(event) => {
                      const mode = event.target.value as 'individual' | 'composite';
                      const nextExport =
                        mode === 'composite'
                          ? {
                              ...board.edl.export,
                              mode,
                              cut: 'precise',
                              composite: board.edl.export.composite ?? {
                                frame: { kind: 'fixed', aspect: '9:16', width: 1080, height: 1920 },
                                fps: { kind: 'fixed', num: 30, den: 1 },
                                fit: 'blur_pad',
                                video_codec: 'h264',
                                audio_codec: 'aac',
                                container: 'mp4',
                              },
                            }
                          : { ...board.edl.export, mode };
                      void applyBoardOps([{ op: 'set_export', export: nextExport }]);
                    }}
                  >
                    <option value="individual">{t.modeIndividual}</option>
                    <option value="composite">{t.modeComposite}</option>
                  </select>
                </label>
                {board.edl.export.mode === 'composite' && board.edl.export.composite && (
                  <label className="row">
                    <span>{t.fitMode}</span>
                    <select
                      value={board.edl.export.composite.fit}
                      onChange={(event) => {
                        const fit = event.target.value as Fit;
                        if (!board.edl.export.composite) return;
                        void applyBoardOps([
                          {
                            op: 'set_export',
                            export: {
                              ...board.edl.export,
                              composite: { ...board.edl.export.composite, fit },
                            },
                          },
                        ]);
                      }}
                    >
                      <option value="blur_pad">Blur Pad</option>
                      <option value="letterbox">Letterbox</option>
                      <option value="crop_center">Crop Center</option>
                    </select>
                  </label>
                )}
                <button
                  type="button"
                  disabled={board.edl.sequence.length === 0}
                  onClick={async () => {
                    try {
                      await invoke('export_board', {
                        idempotencyKey: `bd_${board.rev}_${Date.now()}`,
                        baseRev: board.rev,
                      });
                      setErrorCode(null);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {t.exportClip}
                </button>
              </div>

              <div className="tool-list">
                {board.edl.sequence.map((clipId, index) => {
                  const clip = board.edl.clips.find((c) => c.clip_id === clipId);
                  if (!clip) return null;
                  const src = board.edl.sources.find((s) => s.source_id === clip.source_id);
                  return (
                    <div key={clip.clip_id} className="tool-row">
                      <strong>#{index + 1}</strong>
                      <span className="ellipsis">{clip.label || src?.title || clip.clip_id}</span>
                      <span className="badge">
                        {formatTime(clip.in_ms)} - {formatTime(clip.out_ms)}
                      </span>
                      <button
                        type="button"
                        disabled={index === 0}
                        onClick={() =>
                          void applyBoardOps([
                            {
                              op: 'move_clip',
                              clip_id: clip.clip_id,
                              before_clip_id: board.edl.sequence[index - 1] ?? null,
                            },
                          ])
                        }
                      >
                        {t.moveUp}
                      </button>
                      <button
                        type="button"
                        disabled={index === board.edl.sequence.length - 1}
                        onClick={() =>
                          void applyBoardOps([
                            {
                              op: 'move_clip',
                              clip_id: clip.clip_id,
                              before_clip_id: board.edl.sequence[index + 2] ?? null,
                            },
                          ])
                        }
                      >
                        {t.moveDown}
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          void applyBoardOps([{ op: 'remove_clip', clip_id: clip.clip_id }])
                        }
                      >
                        {t.removeClip}
                      </button>
                    </div>
                  );
                })}
              </div>
            </>
          )}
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

          <div className="card">
            <strong>{t.aiSection}</strong>
            <div className="row wrap">
              <select
                value={settings?.ai.mode ?? 'off'}
                onChange={(event) => {
                  if (!settings) return;
                  void updateSettings({
                    ai: { ...settings.ai, mode: event.target.value },
                  });
                }}
              >
                <option value="off">{t.aiModeOff}</option>
                <option value="api">{t.aiModeApi}</option>
              </select>
              <label className="row">
                <span>{t.aiProviderLabel}</span>
                <select
                  value={settings?.ai.provider ?? 'anthropic'}
                  onChange={(event) => {
                    if (!settings) return;
                    void updateSettings({
                      ai: { ...settings.ai, provider: event.target.value },
                    });
                  }}
                >
                  <option value="anthropic">Anthropic</option>
                  <option value="openai">OpenAI</option>
                  <option value="gemini">Gemini</option>
                  <option value="ollama">Ollama (Local)</option>
                  <option value="openai_compatible">OpenAI-compatible</option>
                </select>
              </label>
              <label className="row">
                <span>{t.aiModelLabel}</span>
                <input
                  value={aiModelDraft || settings?.ai.model || ''}
                  onChange={(event) => setAiModelDraft(event.target.value)}
                  onBlur={() => {
                    if (!settings || !aiModelDraft.trim()) return;
                    void updateSettings({
                      ai: { ...settings.ai, model: aiModelDraft.trim() },
                    });
                  }}
                />
              </label>
            </div>
            <div className="row wrap">
              <input
                type="password"
                value={aiKeyDraft}
                onChange={(event) => setAiKeyDraft(event.target.value)}
                placeholder="API key"
              />
              <button
                type="button"
                disabled={!aiKeyDraft.trim()}
                onClick={async () => {
                  try {
                    const provider = settings?.ai.provider ?? 'anthropic';
                    await invoke('secrets_set_key', { provider, key: aiKeyDraft.trim() });
                    setAiKeyDraft('');
                    setErrorCode(null);
                  } catch (err: unknown) {
                    setErrorCode(parseErrorCode(err));
                  }
                }}
              >
                {t.aiKeySave}
              </button>
              <button
                type="button"
                onClick={async () => {
                  const provider = settings?.ai.provider ?? 'anthropic';
                  await invoke('secrets_clear_key', { provider });
                }}
              >
                {t.aiKeyClear}
              </button>
              <button
                type="button"
                onClick={async () => {
                  try {
                    const provider = settings?.ai.provider ?? 'anthropic';
                    await invoke('ai_set_consent', {
                      backend: provider,
                      policyVersion: 1,
                      granted: true,
                    });
                    setErrorCode(null);
                  } catch (err: unknown) {
                    setErrorCode(parseErrorCode(err));
                  }
                }}
              >
                {t.aiConsentLabel}
              </button>
            </div>
          </div>

          <div className="card">
            <strong>{t.cookiesSection}</strong>
            {(['youtube', 'tiktok', 'x'] as Platform[]).map((plat) => (
              <div key={plat} className="row wrap">
                <span>{plat}</span>
                <span className="muted">
                  {plat === 'youtube'
                    ? (settings?.cookies.youtube ?? '-')
                    : plat === 'tiktok'
                      ? (settings?.cookies.tiktok ?? '-')
                      : (settings?.cookies.x ?? '-')}
                </span>
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      const updated = await invoke<Settings | null>('cookies_set_file', {
                        platform: plat,
                      });
                      if (updated) setSettings(updated);
                    } catch (err: unknown) {
                      setErrorCode(parseErrorCode(err));
                    }
                  }}
                >
                  {t.cookiePick}
                </button>
                <button
                  type="button"
                  onClick={async () => {
                    const updated = await invoke<Settings>('cookies_clear', { platform: plat });
                    setSettings(updated);
                  }}
                >
                  {t.cookieClear}
                </button>
              </div>
            ))}
          </div>

          <div className="row wrap">
            <span>
              {t.cacheSection}: {cacheUsage ? formatBytes(cacheUsage.total_bytes) : '-'}
            </span>
            <button
              type="button"
              onClick={async () => {
                const next = await invoke<CacheUsageView>('cache_clear', { kind: null });
                setCacheUsage(next);
              }}
            >
              {t.cacheClear}
            </button>
            <button type="button" onClick={() => void invoke('diagnostics_export')}>
              {t.diagnosticsExport}
            </button>
          </div>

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
      {tab === 'about' && (
        <section className="card">
          <div className="header-row">
            <h2>
              {t.appName} v{bootstrap.app_version}
            </h2>
            <button
              type="button"
              onClick={() => void invoke('app_open_link', { linkId: 'app_releases' })}
            >
              {t.aboutReleases}
            </button>
          </div>
          <p>{t.aboutLicense}</p>
          <p className="muted">{t.aboutUnsignedNotice}</p>
          <h3>
            {t.aboutNotices} ({THIRD_PARTY_NOTICES.length})
          </h3>
          <div className="tool-list">
            {THIRD_PARTY_NOTICES.map((item) => (
              <div key={`${item.ecosystem}-${item.name}-${item.version}`} className="tool-row">
                <strong>{item.name}</strong>
                <span>{item.version}</span>
                <span className="badge">{item.license}</span>
                <span className="muted">{item.ecosystem}</span>
              </div>
            ))}
          </div>
        </section>
      )}
    </main>
  );
}
