import type { MessageCatalog, Os, ShortcutScope } from '@ask2clip/core';
import { useEffect } from 'react';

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
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.code === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey, { capture: true });
    return () => window.removeEventListener('keydown', onKey, { capture: true });
  }, [onClose, open]);

  if (!open) return null;

  const mod = os === 'macos' ? '⌘' : 'Ctrl';
  const alt = os === 'macos' ? '⌥' : 'Alt';

  const playbackRows: ShortcutRow[] = [
    { keys: 'Space', label: t.shortcutPlayPause },
    { keys: '← / →', label: t.shortcutSeek },
    { keys: ', / .', label: t.shortcutStepFrame },
    { keys: 'Shift+, / .', label: t.shortcutSpeed },
    { keys: 'L', label: t.abLoop },
  ];

  const trimRows: ShortcutRow[] = [
    { keys: 'I / O', label: `${t.markInBtn} / ${t.markOutBtn}` },
    { keys: '[ / ]', label: t.shortcutNudge },
  ];

  const actionRows: ShortcutRow[] =
    scope === 'quick'
      ? [
          { keys: globalShortcut, label: t.shortcutGlobalOpen },
          { keys: 'C', label: t.shortcutToggleCut },
          { keys: `${mod}+Enter`, label: t.shortcutExportNow },
          { keys: 'W', label: t.sendToWorkbench },
          { keys: 'Esc', label: t.close },
        ]
      : [
          { keys: globalShortcut, label: t.shortcutGlobalOpen },
          { keys: `${mod}+Z`, label: t.boardUndo },
          { keys: os === 'macos' ? '⌘+Shift+Z' : 'Ctrl+Y', label: t.boardRedo },
          { keys: `${alt}+↑ / ↓`, label: t.shortcutMoveClip },
          { keys: 'Delete', label: t.removeClip },
        ];

  const groups: Array<{ title: string; rows: ShortcutRow[] }> = [
    { title: t.shortcutGroupPlayback, rows: playbackRows },
    { title: t.shortcutGroupTrim, rows: trimRows },
    { title: t.shortcutGroupActions, rows: actionRows },
  ];

  return (
    <dialog className="modal-backdrop" open aria-label={t.shortcutsTitle}>
      <button type="button" className="modal-scrim" aria-label={t.close} onClick={onClose} />
      <section className="modal-panel">
        <div className="header-row">
          <h2>{t.shortcutsTitle}</h2>
          <button type="button" className="btn-ghost btn-sm" onClick={onClose}>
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
