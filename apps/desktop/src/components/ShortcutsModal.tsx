import type { MessageCatalog, Os, ShortcutScope } from '@ask2clip/core';
import { useEffect, useRef } from 'react';

export interface ShortcutsModalProps {
  open: boolean;
  scope: ShortcutScope;
  os: Os;
  globalShortcut: string;
  t: MessageCatalog;
  onClose: () => void;
}

interface ShortcutRow {
  keys: string;
  label: string;
}

export function ShortcutsModal({
  open,
  scope,
  os,
  globalShortcut,
  t,
  onClose,
}: ShortcutsModalProps) {
  const panelRef = useRef<HTMLElement | null>(null);
  const closeBtnRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    closeBtnRef.current?.focus();

    const onKey = (event: KeyboardEvent) => {
      if (event.code === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        return;
      }
      if (event.code === 'Tab' && panelRef.current) {
        const focusable = panelRef.current.querySelectorAll<HTMLElement>(
          'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
        );
        if (focusable.length === 0) return;
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (!first || !last) return;
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener('keydown', onKey, { capture: true });
    return () => {
      window.removeEventListener('keydown', onKey, { capture: true });
      prevFocus?.focus();
    };
  }, [onClose, open]);

  if (!open) return null;

  const mod = os === 'macos' ? '⌘' : 'Ctrl';
  const alt = os === 'macos' ? '⌥' : 'Alt';

  const playbackRows: ShortcutRow[] = [
    { keys: 'Space', label: t.shortcutPlayPause },
    { keys: '← / →', label: t.shortcutSeek },
    { keys: ', / .', label: t.shortcutStepFrame },
    { keys: 'Shift+, / .', label: t.shortcutSpeed },
    { keys: 'N / Shift+N', label: t.shortcutSentence },
    { keys: 'PageUp / PageDown', label: t.shortcutChapter },
    { keys: 'K', label: t.shortcutTogglePin },
    { keys: 'G / Shift+G', label: t.shortcutJumpPin },
    { keys: 'Y', label: t.shortcutCopyTimeLink },
    { keys: 'L', label: t.abLoop },
    { keys: 'P', label: t.playSelectionBtn },
    { keys: 'Shift+P', label: t.shortcutPlayEdge },
    { keys: 'Shift+I / Shift+O', label: t.shortcutJumpEdge },
    { keys: 'M', label: t.shortcutToggleMute },
    { keys: '= / - / 0', label: t.shortcutZoomTimeline },
    { keys: 'Shift+Hover', label: t.shortcutSkimTimeline },
    ...(scope === 'quick'
      ? [
          { keys: 'Home / End', label: t.shortcutSeekBounds },
          { keys: 'H / Shift+H', label: t.shortcutHeatmapPeak },
        ]
      : [{ keys: 'Shift+Space', label: t.playBoardBtn }]),
  ];

  const trimRows: ShortcutRow[] = [
    { keys: 'I / O', label: `${t.markInBtn} / ${t.markOutBtn}` },
    { keys: '[ / ]', label: t.shortcutNudge },
    { keys: `${alt}+[ / ]`, label: t.shortcutSlipRange },
    { keys: 'S', label: t.snapToPausesBtn },
    ...(scope === 'workbench' ? [{ keys: 'B', label: t.splitClipBtn }] : []),
  ];

  const actionRows: ShortcutRow[] =
    scope === 'quick'
      ? [
          { keys: globalShortcut, label: t.shortcutGlobalOpen },
          { keys: 'C', label: t.shortcutToggleCut },
          { keys: `${mod}+Enter`, label: t.shortcutExportNow },
          { keys: 'W', label: t.sendToWorkbench },
          { keys: 'Shift+W', label: t.shortcutSendAdvance },
          { keys: `${mod}+Z`, label: t.rangeUndo },
          { keys: os === 'macos' ? '⌘+Shift+Z' : 'Ctrl+Y', label: t.rangeRedo },
          { keys: 'F', label: t.savePicture },
          { keys: `${mod}+V`, label: t.shortcutPasteRanges },
          { keys: 'Esc', label: t.close },
        ]
      : [
          { keys: globalShortcut, label: t.shortcutGlobalOpen },
          { keys: `${mod}+Z`, label: t.boardUndo },
          { keys: os === 'macos' ? '⌘+Shift+Z' : 'Ctrl+Y', label: t.boardRedo },
          { keys: `${alt}+↑ / ↓`, label: t.shortcutMoveClip },
          { keys: 'Delete', label: t.removeClip },
          { keys: '↑ / ↓', label: t.shortcutSelectClip },
          { keys: 'Home / End', label: t.shortcutSelectEnds },
          { keys: 'Shift+↑ / ↓', label: t.shortcutExtendSelection },
          { keys: `${mod}+Click`, label: t.shortcutToggleClip },
          { keys: 'Shift+Click', label: t.shortcutSelectRange },
          { keys: `${mod}+A`, label: t.shortcutSelectAll },
          { keys: 'Esc', label: t.shortcutCollapseSelection },
          { keys: 'Delete / ↑ ↓', label: t.shortcutBoardPlaying },
          { keys: `${mod}+V`, label: t.shortcutPasteRanges },
        ];

  const groups: Array<{ title: string; rows: ShortcutRow[] }> = [
    { title: t.shortcutGroupPlayback, rows: playbackRows },
    { title: t.shortcutGroupTrim, rows: trimRows },
    { title: t.shortcutGroupActions, rows: actionRows },
  ];

  return (
    <dialog className="modal-backdrop" open aria-label={t.shortcutsTitle}>
      <button type="button" className="modal-scrim" aria-label={t.close} onClick={onClose} />
      <section ref={panelRef} className="modal-panel">
        <div className="header-row">
          <h2>{t.shortcutsTitle}</h2>
          <button ref={closeBtnRef} type="button" className="btn-ghost btn-sm" onClick={onClose}>
            {t.close}
          </button>
        </div>
        <div className="shortcut-groups">
          {groups.map((group) => (
            <div key={group.title} className="shortcut-group">
              <h3>{group.title}</h3>
              {group.rows.map((row) => (
                <div key={row.keys} className="shortcut-row">
                  <span className="muted">{row.label}</span>
                  <kbd>{row.keys}</kbd>
                </div>
              ))}
            </div>
          ))}
        </div>
      </section>
    </dialog>
  );
}
