import type { Os } from './generated/contracts';

export type ShortcutScope = 'quick' | 'workbench';
export type ShortcutTargetKind = 'none' | 'text_input' | 'interactive';

export interface KeyInput {
  code: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  isComposing: boolean;
  keyCode?: number;
  targetKind: ShortcutTargetKind;
}

export type ShortcutAction =
  | { kind: 'toggle_play' }
  | { kind: 'seek'; deltaMs: number }
  | { kind: 'step_frame'; delta: -1 | 1 }
  | { kind: 'set_in' }
  | { kind: 'set_out' }
  | { kind: 'nudge_handle'; deltaMs: number }
  | { kind: 'toggle_ab_loop' }
  | { kind: 'step_playback_rate'; delta: -1 | 1 }
  | { kind: 'toggle_cut_mode' }
  | { kind: 'send_to_workbench' }
  | { kind: 'close_quick' }
  | { kind: 'export_now' }
  | { kind: 'delete_clip' }
  | { kind: 'move_clip'; direction: -1 | 1 }
  | { kind: 'undo' }
  | { kind: 'redo' };

export function resolveShortcut(
  input: KeyInput,
  scope: ShortcutScope,
  os: Os,
): ShortcutAction | null {
  if (input.isComposing || input.keyCode === 229) return null;
  if (input.code === 'Tab') return null;

  const primaryMod =
    os === 'macos' ? input.metaKey && !input.ctrlKey : input.ctrlKey && !input.metaKey;
  const noMod = !input.ctrlKey && !input.metaKey && !input.altKey;

  if (scope === 'quick' && input.code === 'Escape' && noMod && !input.shiftKey) {
    return { kind: 'close_quick' };
  }

  if (
    scope === 'quick' &&
    input.code === 'Enter' &&
    primaryMod &&
    !input.altKey &&
    !input.shiftKey
  ) {
    return { kind: 'export_now' };
  }

  if (input.targetKind === 'text_input') return null;

  if (scope === 'workbench') {
    if (primaryMod && !input.altKey && input.code === 'KeyZ') {
      return input.shiftKey ? { kind: 'redo' } : { kind: 'undo' };
    }
    if (
      os === 'windows' &&
      primaryMod &&
      !input.altKey &&
      !input.shiftKey &&
      input.code === 'KeyY'
    ) {
      return { kind: 'redo' };
    }
    if (input.altKey && !input.ctrlKey && !input.metaKey && !input.shiftKey) {
      if (input.code === 'ArrowUp') return { kind: 'move_clip', direction: -1 };
      if (input.code === 'ArrowDown') return { kind: 'move_clip', direction: 1 };
    }
  }

  if (
    input.targetKind === 'interactive' &&
    (input.code === 'Enter' ||
      input.code === 'Space' ||
      input.code === 'ArrowLeft' ||
      input.code === 'ArrowRight' ||
      input.code === 'ArrowUp' ||
      input.code === 'ArrowDown')
  ) {
    return null;
  }

  if (!noMod) return null;

  if (input.shiftKey) {
    switch (input.code) {
      case 'ArrowLeft':
        return { kind: 'seek', deltaMs: -5000 };
      case 'ArrowRight':
        return { kind: 'seek', deltaMs: 5000 };
      case 'BracketLeft':
        return { kind: 'nudge_handle', deltaMs: -1000 };
      case 'BracketRight':
        return { kind: 'nudge_handle', deltaMs: 1000 };
      case 'Comma':
        return { kind: 'step_playback_rate', delta: -1 };
      case 'Period':
        return { kind: 'step_playback_rate', delta: 1 };
      default:
        return null;
    }
  }

  switch (input.code) {
    case 'Space':
      return { kind: 'toggle_play' };
    case 'ArrowLeft':
      return { kind: 'seek', deltaMs: -1000 };
    case 'ArrowRight':
      return { kind: 'seek', deltaMs: 1000 };
    case 'Comma':
      return { kind: 'step_frame', delta: -1 };
    case 'Period':
      return { kind: 'step_frame', delta: 1 };
    case 'KeyI':
      return { kind: 'set_in' };
    case 'KeyO':
      return { kind: 'set_out' };
    case 'BracketLeft':
      return { kind: 'nudge_handle', deltaMs: -100 };
    case 'BracketRight':
      return { kind: 'nudge_handle', deltaMs: 100 };
    case 'KeyL':
      return { kind: 'toggle_ab_loop' };
    case 'KeyC':
      return scope === 'quick' ? { kind: 'toggle_cut_mode' } : null;
    case 'KeyW':
      return scope === 'quick' ? { kind: 'send_to_workbench' } : null;
    case 'Enter':
      return scope === 'quick' ? { kind: 'export_now' } : null;
    case 'Delete':
    case 'Backspace':
      return scope === 'workbench' ? { kind: 'delete_clip' } : null;
    default:
      return null;
  }
}
