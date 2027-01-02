import {
  type AdjustPlan,
  adjustableClips,
  adjustSummary,
  CHUNK_COUNT_PRESETS,
  CHUNK_DURATION_PRESETS_MS,
  type ChunkMode,
  type ClipEdl,
  type ClipLabelContext,
  formatClock,
  MAX_CLIP_LABEL_CHARS,
  type MessageCatalog,
  parseTime,
  parseTimeShift,
  planAutoLabel,
  planBatchLabel,
  planChunkClips,
  planDeduplicate,
  planFit,
  planInvert,
  planJoin,
  planReplaceLabels,
  planShift,
  planSlip,
} from '@ask2clip/core';
import { useEffect, useMemo, useRef, useState } from 'react';

export interface AdjustClipsPanelProps {
  t: MessageCatalog;
  edl: ClipEdl;
  selectedIds: readonly string[];
  labelContext: Readonly<Record<string, ClipLabelContext>>;
  /** `false` if the board has not changed. */
  onApply: (plan: AdjustPlan) => Promise<boolean>;
  onClose: () => void;
}

const LENGTH_PRESETS_MS = [30_000, 60_000, 180_000];

/** An empty field moves nothing. `null`: the text is not a change of a time. */
const shiftOf = (text: string) => (text.trim() ? parseTimeShift(text) : 0);

export function AdjustClipsPanel({
  t,
  edl,
  selectedIds,
  labelContext,
  onApply,
  onClose,
}: AdjustClipsPanelProps) {
  const [startText, setStartText] = useState('');
  const [endText, setEndText] = useState('');
  const [slipText, setSlipText] = useState('');
  const [lengthText, setLengthText] = useState('');
  const [chunkKind, setChunkKind] = useState<'duration' | 'count'>('duration');
  const [chunkLengthText, setChunkLengthText] = useState('');
  const [chunkCountText, setChunkCountText] = useState('');
  const [isJoinAfter, setIsJoinAfter] = useState(true);
  const [labelText, setLabelText] = useState('');
  const [isNumbered, setIsNumbered] = useState(false);
  const [findLabelText, setFindLabelText] = useState('');
  const [replaceLabelText, setReplaceLabelText] = useState('');
  const [ignoreCase, setIgnoreCase] = useState(true);
  const [isApplying, setIsApplying] = useState(false);
  const startRef = useRef<HTMLInputElement>(null);
  const slipRef = useRef<HTMLInputElement>(null);
  const lengthRef = useRef<HTMLInputElement>(null);
  const chunkRef = useRef<HTMLInputElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => startRef.current?.focus(), []);

  useEffect(() => {
    // On the document, so that it runs before the shortcuts of the window.
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code !== 'Escape' || event.isComposing || event.defaultPrevented) return;
      // An open menu takes the key for itself.
      if (document.querySelector('details.menu[open]')) return;
      event.preventDefault();
      onCloseRef.current();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, []);

  // The caller makes a new array on every render, also during playback: compare the ids.
  const selectedKey = selectedIds.join('\n');
  const clips = useMemo(() => adjustableClips(edl, selectedKey.split('\n')), [edl, selectedKey]);
  const count = clips.filter((clip) => clip.isChosen).length;

  const startMs = shiftOf(startText);
  const endMs = shiftOf(endText);
  const slipMs = shiftOf(slipText);
  const lengthMs = parseTime(lengthText);
  const shiftPlan = useMemo(
    () =>
      startMs === null || endMs === null ? null : planShift(clips, startMs, endMs, isJoinAfter),
    [clips, startMs, endMs, isJoinAfter],
  );
  const slipPlan = useMemo(
    () => (slipMs === null ? null : planSlip(clips, slipMs, isJoinAfter)),
    [clips, slipMs, isJoinAfter],
  );
  const fitPlan = useMemo(
    () => (lengthMs === null ? null : planFit(clips, lengthMs)),
    [clips, lengthMs],
  );
  const chunkMode = useMemo<ChunkMode | null>(() => {
    if (chunkKind === 'duration') {
      const ms = parseTime(chunkLengthText);
      return ms === null ? null : { kind: 'duration', chunkMs: ms };
    }
    const raw = chunkCountText.trim();
    if (!/^\d+$/.test(raw)) return null;
    return { kind: 'count', count: Number(raw) };
  }, [chunkCountText, chunkKind, chunkLengthText]);
  const chunkResult = useMemo(
    () => (chunkMode === null ? null : planChunkClips(clips, chunkMode)),
    [clips, chunkMode],
  );
  const chunkPlan: AdjustPlan = {
    ops: chunkResult?.ops ?? [],
    changed: chunkResult?.beforeCount ?? 0,
    beforeMs: 0,
    afterMs: 0,
    joinedFrom: 0,
    joinedInto: 0,
    atEdge: 0,
    isOffTarget: false,
    joinedTo: new Map(),
  };
  const hasChunkInput =
    chunkKind === 'duration' ? chunkLengthText.trim() !== '' : chunkCountText.trim() !== '';
  const chunkPreview = chunkResult?.tooMany
    ? t.adjustChunkTooMany
    : chunkResult && chunkResult.beforeCount > 0
      ? (chunkResult.beforeCount === 1 ? t.adjustChunkClipOne : t.adjustChunkClips)
          .replace('{from}', String(chunkResult.beforeCount))
          .replace('{to}', String(chunkResult.afterCount))
      : hasChunkInput
        ? t.adjustNothing
        : '';
  const joinPlan = useMemo(() => planJoin(clips), [clips]);
  const invert = useMemo(() => planInvert(clips), [clips]);
  const invertPlan: AdjustPlan = {
    ops: invert.ops,
    changed: invert.beforeCount,
    beforeMs: invert.beforeMs,
    afterMs: invert.afterMs,
    joinedFrom: 0,
    joinedInto: 0,
    atEdge: 0,
    isOffTarget: false,
    joinedTo: new Map(),
  };
  const invertPreview = invert.tooMany
    ? [t.adjustInvertTooMany]
    : invert.afterCount === 0
      ? [t.adjustInvertNothing]
      : [
          t.adjustInvertClips
            .replace('{from}', String(invert.beforeCount))
            .replace('{to}', String(invert.afterCount)),
          // Also where the total stays the same.
          t.adjustTotal
            .replace('{from}', formatClock(invert.beforeMs))
            .replace('{to}', formatClock(invert.afterMs)),
        ];

  const labels = useMemo(
    () => planBatchLabel(clips, labelText, isNumbered),
    [clips, labelText, isNumbered],
  );
  const labelPlan: AdjustPlan = {
    ops: labels.ops,
    changed: labels.changed,
    beforeMs: 0,
    afterMs: 0,
    joinedFrom: 0,
    joinedInto: 0,
    atEdge: 0,
    isOffTarget: false,
    joinedTo: new Map(),
  };
  const labelPreview = () => {
    const { changed, sampleFirst, sampleLast } = labels;
    if (changed === 0) return t.adjustNothing;
    // Without a sample, the labels are cleared: that happens to all of them or to none.
    if (!sampleFirst) {
      return changed === 1
        ? t.batchLabelClearOne
        : t.batchLabelClears.replace('{n}', String(changed));
    }
    const sample = sampleFirst === sampleLast ? sampleFirst : `${sampleFirst} \u2026 ${sampleLast}`;
    const message = changed === 1 ? t.batchLabelChangeOne : t.batchLabelChanges;
    // A function, so that a `$` in the label stays as it is.
    return message.replace('{n}', String(changed)).replace('{sample}', () => sample);
  };

  const autoLabels = useMemo(() => planAutoLabel(clips, labelContext), [clips, labelContext]);
  const autoLabelPlan: AdjustPlan = { ...labelPlan, ...autoLabels };
  const replacedLabels = useMemo(
    () => planReplaceLabels(clips, findLabelText, replaceLabelText, { ignoreCase }),
    [clips, findLabelText, replaceLabelText, ignoreCase],
  );
  const replaceLabelPlan: AdjustPlan = { ...labelPlan, ...replacedLabels };
  const replaceLabelPreview = () => {
    const { changed, sampleFirst, sampleLast } = replacedLabels;
    if (findLabelText.trim() === '') return '';
    if (changed === 0) return t.adjustNothing;
    if (!sampleFirst) {
      return changed === 1
        ? t.batchLabelClearOne
        : t.batchLabelClears.replace('{n}', String(changed));
    }
    const sample = sampleFirst === sampleLast ? sampleFirst : `${sampleFirst} \u2026 ${sampleLast}`;
    const message = changed === 1 ? t.batchLabelChangeOne : t.batchLabelChanges;
    return message.replace('{n}', String(changed)).replace('{sample}', () => sample);
  };
  const duplicates = useMemo(() => planDeduplicate(clips), [clips]);
  const dedupePlan: AdjustPlan = {
    ...labelPlan,
    ops: duplicates.ops,
    changed: duplicates.removed,
    beforeMs: clips.reduce(
      (sum, clip) => (clip.isChosen ? sum + clip.out_ms - clip.in_ms : sum),
      0,
    ),
    afterMs: clips.reduce(
      (sum, clip) =>
        clip.isChosen && !duplicates.ops.some((op) => op.clip_id === clip.id)
          ? sum + clip.out_ms - clip.in_ms
          : sum,
      0,
    ),
  };
  const countText = (n: number, none: string, one: string, many: string) =>
    n === 0 ? none : n === 1 ? one : many.replace('{n}', String(n));

  const apply = async (event: React.FormEvent, plan: AdjustPlan | null, after?: () => void) => {
    event.preventDefault();
    if (!plan || plan.ops.length === 0 || isApplying) return;
    setIsApplying(true);
    if (await onApply(plan)) after?.();
    setIsApplying(false);
  };

  const canApply = (plan: AdjustPlan | null) => !isApplying && !!plan && plan.ops.length > 0;

  /** What applying would do. `hasInput`: something was typed that may change nothing. */
  const preview = (plan: AdjustPlan | null, hasInput: boolean) => {
    const lines = plan ? adjustSummary(plan, t) : [];
    const isIdle = hasInput && plan?.ops.length === 0;
    return (
      <p className="muted adjust-preview" aria-live="polite">
        {[...(isIdle ? [t.adjustNothing] : []), ...lines].join(' \u00b7 ')}
      </p>
    );
  };

  const fillEdges = (start: string, end: string) => {
    setStartText(start);
    setEndText(end);
    // Enter in the field applies it.
    startRef.current?.focus();
  };

  const heading =
    count === clips.length
      ? count === 1
        ? t.adjustOneHeading
        : t.adjustAllHeading.replace('{n}', String(count))
      : t.adjustSelectedHeading.replace('{n}', String(count));

  return (
    <section className="adjust-panel" aria-label={heading}>
      <div className="header-row">
        <h3>{heading}</h3>
        <button type="button" className="btn-ghost btn-sm" onClick={onClose}>
          {t.close}
        </button>
      </div>

      <form onSubmit={(event) => void apply(event, shiftPlan, () => fillEdges('', ''))}>
        <fieldset>
          <legend>{t.adjustEdgesLegend}</legend>
          <div className="row wrap row-tight">
            <label className="row row-tight">
              {t.startTime}
              <input
                ref={startRef}
                type="text"
                className="adjust-time mono"
                placeholder="-0.5"
                value={startText}
                aria-invalid={startMs === null}
                onChange={(event) => setStartText(event.target.value)}
              />
            </label>
            <label className="row row-tight">
              {t.endTime}
              <input
                type="text"
                className="adjust-time mono"
                placeholder="+500ms"
                value={endText}
                aria-invalid={endMs === null}
                onChange={(event) => setEndText(event.target.value)}
              />
            </label>
            <button type="submit" className="btn-sm" disabled={!canApply(shiftPlan)}>
              {t.adjustMoveBtn}
            </button>
          </div>
          <div className="row wrap row-tight">
            <button type="button" className="pill-btn" onClick={() => fillEdges('-0.5', '+0.5')}>
              {t.adjustMoreHalf}
            </button>
            <button type="button" className="pill-btn" onClick={() => fillEdges('-1', '+1')}>
              {t.adjustMoreOne}
            </button>
            <button type="button" className="pill-btn" onClick={() => fillEdges('+0.5', '-0.5')}>
              {t.adjustLessHalf}
            </button>
          </div>
          <label className="row row-tight">
            <input
              type="checkbox"
              checked={isJoinAfter}
              onChange={(event) => setIsJoinAfter(event.target.checked)}
            />
            {t.adjustJoinAfter}
          </label>
          {preview(shiftPlan, Boolean(startMs || endMs))}
        </fieldset>
      </form>

      <form onSubmit={(event) => void apply(event, slipPlan, () => setSlipText(''))}>
        <fieldset>
          <legend>{t.adjustSlipLegend}</legend>
          <div className="row wrap row-tight">
            <input
              ref={slipRef}
              type="text"
              className="adjust-time mono"
              placeholder="+1"
              aria-label={t.adjustSlipLegend}
              aria-invalid={slipMs === null}
              value={slipText}
              onChange={(event) => setSlipText(event.target.value)}
            />
            {(['-1', '-0.5', '+0.5', '+1'] as const).map((step) => (
              <button
                key={step}
                type="button"
                className="pill-btn mono"
                onClick={() => {
                  setSlipText(step);
                  slipRef.current?.focus();
                }}
              >
                {step}s
              </button>
            ))}
            <button type="submit" className="btn-sm" disabled={!canApply(slipPlan)}>
              {t.adjustSlipBtn}
            </button>
          </div>
          {preview(slipPlan, Boolean(slipMs))}
        </fieldset>
      </form>

      <form onSubmit={(event) => void apply(event, fitPlan)}>
        <fieldset>
          <legend>{t.adjustFitLegend}</legend>
          <div className="row wrap row-tight">
            <input
              ref={lengthRef}
              type="text"
              className="adjust-time mono"
              placeholder="1:00"
              aria-label={t.adjustFitLegend}
              aria-invalid={lengthText.trim() !== '' && lengthMs === null}
              value={lengthText}
              onChange={(event) => setLengthText(event.target.value)}
            />
            {LENGTH_PRESETS_MS.map((ms) => (
              <button
                key={ms}
                type="button"
                className="pill-btn mono"
                onClick={() => {
                  setLengthText(formatClock(ms));
                  lengthRef.current?.focus();
                }}
              >
                {formatClock(ms)}
              </button>
            ))}
            <button type="submit" className="btn-sm" disabled={!canApply(fitPlan)}>
              {t.adjustFitBtn}
            </button>
          </div>
          {preview(fitPlan, lengthMs !== null)}
        </fieldset>
      </form>

      <form
        onSubmit={(event) =>
          void apply(event, chunkPlan, () => {
            setChunkLengthText('');
            setChunkCountText('');
          })
        }
      >
        <fieldset>
          <legend>{t.adjustChunkLegend}</legend>
          <div className="row wrap row-tight">
            <button
              type="button"
              className={`pill-btn ${chunkKind === 'duration' ? 'pill-active' : ''}`}
              onClick={() => setChunkKind('duration')}
            >
              {t.adjustChunkByLength}
            </button>
            <button
              type="button"
              className={`pill-btn ${chunkKind === 'count' ? 'pill-active' : ''}`}
              onClick={() => setChunkKind('count')}
            >
              {t.adjustChunkByCount}
            </button>
            {chunkKind === 'duration' ? (
              <>
                <input
                  ref={chunkRef}
                  type="text"
                  className="adjust-time mono"
                  placeholder="1:00"
                  aria-label={t.adjustChunkByLength}
                  aria-invalid={hasChunkInput && chunkMode === null}
                  value={chunkLengthText}
                  onChange={(event) => setChunkLengthText(event.target.value)}
                />
                {CHUNK_DURATION_PRESETS_MS.map((ms) => (
                  <button
                    key={ms}
                    type="button"
                    className="pill-btn mono"
                    onClick={() => {
                      setChunkLengthText(formatClock(ms));
                      chunkRef.current?.focus();
                    }}
                  >
                    {formatClock(ms)}
                  </button>
                ))}
              </>
            ) : (
              <>
                <input
                  ref={chunkRef}
                  type="text"
                  inputMode="numeric"
                  className="adjust-time mono"
                  placeholder="2"
                  aria-label={t.adjustChunkCountLabel}
                  aria-invalid={hasChunkInput && chunkMode === null}
                  value={chunkCountText}
                  onChange={(event) => setChunkCountText(event.target.value)}
                />
                {CHUNK_COUNT_PRESETS.map((parts) => (
                  <button
                    key={parts}
                    type="button"
                    className="pill-btn mono"
                    onClick={() => {
                      setChunkCountText(String(parts));
                      chunkRef.current?.focus();
                    }}
                  >
                    ×{parts}
                  </button>
                ))}
              </>
            )}
            <button type="submit" className="btn-sm" disabled={!canApply(chunkPlan)}>
              {t.adjustChunkBtn}
            </button>
          </div>
          <p className="muted adjust-preview" aria-live="polite">
            {chunkPreview}
          </p>
        </fieldset>
      </form>

      <form onSubmit={(event) => void apply(event, joinPlan)}>
        <button type="submit" className="btn-sm" disabled={!canApply(joinPlan)}>
          {t.adjustJoinBtn}
        </button>
        {preview(joinPlan, false)}
      </form>

      <form onSubmit={(event) => void apply(event, labelPlan)}>
        <fieldset>
          <legend>{t.batchLabelLegend}</legend>
          <div className="row wrap row-tight">
            <input
              type="text"
              className="batch-label-input"
              placeholder={t.batchLabelPlaceholder}
              aria-label={t.batchLabelPlaceholder}
              maxLength={MAX_CLIP_LABEL_CHARS}
              value={labelText}
              onChange={(event) => setLabelText(event.target.value)}
            />
            <label className="row row-tight">
              <input
                type="checkbox"
                checked={isNumbered}
                onChange={(event) => setIsNumbered(event.target.checked)}
              />
              {t.batchLabelNumbered}
            </label>
            <button type="submit" className="btn-sm" disabled={!canApply(labelPlan)}>
              {t.batchLabelApply}
            </button>
          </div>
          <p className="muted adjust-preview" aria-live="polite">
            {labelPreview()}
          </p>
        </fieldset>
      </form>

      <form
        onSubmit={(event) =>
          void apply(event, replaceLabelPlan, () => {
            setFindLabelText('');
            setReplaceLabelText('');
          })
        }
      >
        <fieldset>
          <legend>{t.replaceLabelLegend}</legend>
          <div className="row wrap row-tight">
            <input
              type="text"
              className="batch-label-input"
              placeholder={t.replaceLabelFind}
              aria-label={t.replaceLabelFind}
              maxLength={MAX_CLIP_LABEL_CHARS}
              value={findLabelText}
              onChange={(event) => setFindLabelText(event.target.value)}
            />
            <input
              type="text"
              className="batch-label-input"
              placeholder={t.replaceLabelWith}
              aria-label={t.replaceLabelWith}
              maxLength={MAX_CLIP_LABEL_CHARS}
              value={replaceLabelText}
              onChange={(event) => setReplaceLabelText(event.target.value)}
            />
            <label className="row row-tight">
              <input
                type="checkbox"
                checked={ignoreCase}
                onChange={(event) => setIgnoreCase(event.target.checked)}
              />
              {t.replaceLabelIgnoreCase}
            </label>
            <button type="submit" className="btn-sm" disabled={!canApply(replaceLabelPlan)}>
              {t.replaceLabelApply}
            </button>
          </div>
          <p className="muted adjust-preview" aria-live="polite">
            {replaceLabelPreview()}
          </p>
        </fieldset>
      </form>

      <form onSubmit={(event) => void apply(event, autoLabelPlan)}>
        <button type="submit" className="btn-sm" disabled={!canApply(autoLabelPlan)}>
          {t.autoLabelBtn}
        </button>
        <p className="muted adjust-preview" aria-live="polite">
          {countText(autoLabels.changed, t.autoLabelNone, t.autoLabelOne, t.autoLabelMany)}
        </p>
      </form>

      <form onSubmit={(event) => void apply(event, dedupePlan)}>
        <button type="submit" className="btn-sm" disabled={!canApply(dedupePlan)}>
          {t.dedupeBtn}
        </button>
        <p className="muted adjust-preview" aria-live="polite">
          {countText(duplicates.removed, t.dedupeNone, t.dedupeOne, t.dedupeMany)}
        </p>
      </form>

      <form onSubmit={(event) => void apply(event, invertPlan)}>
        <button type="submit" className="btn-sm" disabled={!canApply(invertPlan)}>
          {t.adjustInvertBtn}
        </button>
        <p className="muted adjust-preview" aria-live="polite">
          {invertPreview.join(' \u00b7 ')}
        </p>
      </form>
    </section>
  );
}
