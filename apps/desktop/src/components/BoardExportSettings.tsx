import {
  type Aspect,
  boardExportPreflight,
  boardExportSummary,
  buildFixedFrame,
  type ClipEdl,
  type Cut,
  describeCompositeOutput,
  type ExportPreflightWarning,
  type ExportSettings,
  type Fit,
  FPS_PRESETS,
  type Fps,
  type MessageCatalog,
  type Quality,
  SHORT_EDGE_PRESETS,
  type SourceInfo,
} from '@ask2clip/core';

function warningText(warning: ExportPreflightWarning, t: MessageCatalog): string {
  const counted = (count: number, one: string, many: string) =>
    count === 1 ? one : many.replace('{n}', String(count));
  switch (warning.kind) {
    case 'upscale':
      return t.preflightUpscale
        .replace('{from}', String(warning.lowestEdge))
        .replace('{to}', String(warning.targetEdge));
    case 'login_full_download':
      return counted(warning.count, t.preflightLoginOne, t.preflightLoginMany);
    case 'crop_center_clipping':
      return t.preflightCrop;
    case 'fast_mkv':
      return counted(warning.count, t.preflightMkvOne, t.preflightMkvMany);
  }
}

export interface BoardExportSettingsProps {
  t: MessageCatalog;
  edl: ClipEdl;
  /** The videos that were looked up, by source key. */
  probedByKey: Readonly<Record<string, SourceInfo>>;
  value: ExportSettings;
  clipCount: number;
  totalMs: number;
  firstClipSourceEdge: number | null;
  isOpen: boolean;
  onOpenChange: (isOpen: boolean) => void;
  onChange: (next: ExportSettings) => void;
}

/** The mode stays in sight. The rest is folded away behind a line that says what will happen. */
export function BoardExportSettings({
  t,
  edl,
  probedByKey,
  value,
  clipCount,
  totalMs,
  firstClipSourceEdge,
  isOpen,
  onOpenChange,
  onChange,
}: BoardExportSettingsProps) {
  const toComposite = () =>
    onChange({
      ...value,
      mode: 'composite',
      cut: 'precise',
      composite: value.composite ?? {
        frame: { kind: 'match_first_clip', short_edge: 1080 },
        fps: { kind: 'match_first_clip' },
        fit: 'blur_pad',
        video_codec: 'h264',
        audio_codec: 'aac',
        container: 'mp4',
      },
    });

  const warnings = boardExportPreflight(edl, probedByKey);

  return (
    <section className="card">
      <div className="header-row wrap">
        <h2>{t.boardExportHeading}</h2>
        <fieldset className="segmented" aria-label={t.exportMode}>
          <button
            type="button"
            className={`segmented-btn ${value.mode === 'individual' ? 'segmented-active' : ''}`}
            onClick={() => onChange({ ...value, mode: 'individual' })}
          >
            {t.modeIndividual}
          </button>
          <button
            type="button"
            className={`segmented-btn ${value.mode === 'composite' ? 'segmented-active' : ''}`}
            onClick={toComposite}
          >
            {t.modeComposite}
          </button>
        </fieldset>
      </div>

      <details
        className="export-settings"
        open={isOpen}
        onToggle={(event) => onOpenChange(event.currentTarget.open)}
      >
        <summary tabIndex={0}>{boardExportSummary(value, clipCount, totalMs, t)}</summary>
        <div className="export-settings-body">
          {value.mode === 'composite' && value.composite && (
            <div className="tool-list">
              <div className="field-stack">
                <span className="field-label">{t.aspectRatio}</span>
                <fieldset className="segmented segmented-fill" aria-label={t.aspectRatio}>
                  {(
                    [
                      ['match_first_clip', t.aspectMatchShort],
                      ['16:9', '16:9'],
                      ['9:16', '9:16'],
                      ['1:1', '1:1'],
                      ['4:5', '4:5'],
                    ] as const
                  ).map(([val, label]) => {
                    const comp = value.composite;
                    if (!comp) return null;
                    const currentVal =
                      comp.frame.kind === 'fixed' ? comp.frame.aspect : 'match_first_clip';
                    return (
                      <button
                        key={val}
                        type="button"
                        className={`segmented-btn ${currentVal === val ? 'segmented-active' : ''}`}
                        onClick={() => {
                          const shortEdge = (
                            comp.frame.kind === 'fixed'
                              ? Math.min(comp.frame.width, comp.frame.height)
                              : comp.frame.short_edge
                          ) as 2160 | 1440 | 1080 | 720 | 480;
                          const validEdge = SHORT_EDGE_PRESETS.includes(shortEdge)
                            ? shortEdge
                            : 1080;
                          const nextFrame =
                            val === 'match_first_clip'
                              ? ({
                                  kind: 'match_first_clip',
                                  short_edge: validEdge,
                                } as const)
                              : buildFixedFrame(val as Aspect, validEdge);
                          onChange({
                            ...value,
                            composite: { ...comp, frame: nextFrame },
                          });
                        }}
                      >
                        {label}
                      </button>
                    );
                  })}
                </fieldset>
              </div>

              <div className="field-stack">
                <span className="field-label">{t.fitMode}</span>
                <fieldset className="segmented segmented-fill" aria-label={t.fitMode}>
                  {(
                    [
                      ['blur_pad', t.fitBlurPad],
                      ['letterbox', t.fitLetterbox],
                      ['crop_center', t.fitCropCenter],
                    ] as const
                  ).map(([fitVal, label]) => {
                    const comp = value.composite;
                    if (!comp) return null;
                    return (
                      <button
                        key={fitVal}
                        type="button"
                        className={`segmented-btn ${comp.fit === fitVal ? 'segmented-active' : ''}`}
                        onClick={() =>
                          onChange({
                            ...value,
                            composite: { ...comp, fit: fitVal as Fit },
                          })
                        }
                      >
                        {label}
                      </button>
                    );
                  })}
                </fieldset>
              </div>
            </div>
          )}

          <div className="inspector-grid">
            {value.mode === 'individual' && (
              <label className="field-stack">
                <span className="field-label">{t.cutMode}</span>
                <select
                  value={value.cut}
                  onChange={(e) => onChange({ ...value, cut: e.target.value as Cut })}
                >
                  <option value="fast">{t.cutFast}</option>
                  <option value="precise">{t.cutPrecise}</option>
                </select>
              </label>
            )}

            <label className="field-stack">
              <span className="field-label">{t.quality}</span>
              <select
                value={
                  value.quality === 'original' ? 'original' : String(value.quality.max_short_edge)
                }
                onChange={(e) => {
                  const raw = e.target.value;
                  const quality: Quality =
                    raw === 'original'
                      ? 'original'
                      : { max_short_edge: Number(raw) as 2160 | 1440 | 1080 | 720 | 480 };
                  onChange({ ...value, quality });
                }}
              >
                <option value="original">{t.qualityOriginal}</option>
                {SHORT_EDGE_PRESETS.map((edge) => (
                  <option key={edge} value={String(edge)}>
                    {edge}p
                  </option>
                ))}
              </select>
            </label>

            {value.mode === 'composite' && value.composite && (
              <>
                <label className="field-stack">
                  <span className="field-label">{t.resolutionShortEdge}</span>
                  <select
                    value={String(
                      value.composite.frame.kind === 'fixed'
                        ? Math.min(value.composite.frame.width, value.composite.frame.height)
                        : value.composite.frame.short_edge,
                    )}
                    onChange={(e) => {
                      const comp = value.composite;
                      if (!comp) return;
                      const edge = Number(e.target.value) as 2160 | 1440 | 1080 | 720 | 480;
                      const nextFrame =
                        comp.frame.kind === 'fixed'
                          ? buildFixedFrame(comp.frame.aspect, edge)
                          : ({ kind: 'match_first_clip', short_edge: edge } as const);
                      onChange({
                        ...value,
                        composite: { ...comp, frame: nextFrame },
                      });
                    }}
                  >
                    {SHORT_EDGE_PRESETS.map((edge) => (
                      <option key={edge} value={String(edge)}>
                        {edge}p
                      </option>
                    ))}
                  </select>
                </label>

                <label className="field-stack">
                  <span className="field-label">{t.frameRateLabel}</span>
                  <select
                    value={
                      value.composite.fps.kind === 'match_first_clip'
                        ? 'match_first_clip'
                        : `${value.composite.fps.num}/${value.composite.fps.den}`
                    }
                    onChange={(e) => {
                      const comp = value.composite;
                      if (!comp) return;
                      const val = e.target.value;
                      let nextFps: Fps = { kind: 'match_first_clip' };
                      if (val !== 'match_first_clip') {
                        const [numStr, denStr] = val.split('/');
                        nextFps = {
                          kind: 'fixed',
                          num: Number(numStr),
                          den: Number(denStr),
                        };
                      }
                      onChange({
                        ...value,
                        composite: { ...comp, fps: nextFps },
                      });
                    }}
                  >
                    <option value="match_first_clip">{t.fpsMatchFirst}</option>
                    {FPS_PRESETS.map((preset) => (
                      <option key={preset.label} value={`${preset.num}/${preset.den}`}>
                        {preset.label} fps
                      </option>
                    ))}
                  </select>
                </label>
              </>
            )}
          </div>

          {(value.mode === 'composite' || value.cut === 'precise') && (
            <label className="row" title={t.normalizeLoudnessHint}>
              <input
                type="checkbox"
                checked={Boolean(value.normalize_loudness)}
                onChange={(e) =>
                  onChange({
                    ...value,
                    normalize_loudness: e.target.checked,
                  })
                }
              />
              <span>{t.normalizeLoudnessLabel}</span>
            </label>
          )}

          {value.mode === 'composite' && value.composite && (
            <p className="muted mono">
              {t.outputSpecPreview}:{' '}
              {describeCompositeOutput(value.composite, t, firstClipSourceEdge)}
            </p>
          )}

          {warnings.length > 0 && (
            <ul className="muted">
              {warnings.map((warning) => (
                <li key={warning.kind}>{warningText(warning, t)}</li>
              ))}
            </ul>
          )}
        </div>
      </details>
    </section>
  );
}
