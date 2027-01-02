import type { Os } from './generated/contracts';

export type ShortcutScope = 'quick' | 'workbench';
/** A `button` needs Enter, Space and the sideways arrows, but not the keys of the clip list. */
export type ShortcutTargetKind = 'none' | 'text_input' | 'button' | 'interactive';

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
  | { kind: 'slip_range'; deltaMs: number }
  | { kind: 'toggle_ab_loop' }
  | { kind: 'play_selection'; edgeOnly: boolean }
  | { kind: 'snap_to_pauses' }
  | { kind: 'jump_sentence'; direction: -1 | 1 }
  | { kind: 'step_playback_rate'; delta: -1 | 1 }
  | { kind: 'toggle_cut_mode' }
  | { kind: 'send_to_workbench'; advance?: boolean }
  | { kind: 'save_picture' }
  | { kind: 'close_quick' }
  | { kind: 'export_now' }
  | { kind: 'delete_clip' }
  | { kind: 'move_clip'; direction: -1 | 1 }
  | { kind: 'select_clip'; to: 'previous' | 'next' | 'first' | 'last'; extend: boolean }
  | { kind: 'select_all_clips' }
  | { kind: 'collapse_selection' }
  | { kind: 'undo' }
  | { kind: 'redo' }
  | { kind: 'play_board' }
  | { kind: 'split_clip' }
  | { kind: 'jump_to_edge'; edge: 'in' | 'out' }
  | { kind: 'toggle_mute' }
  | { kind: 'seek_bound'; to: 'start' | 'end' }
  | { kind: 'zoom_timeline'; mode: 'in' | 'out' | 'reset' }
  | { kind: 'jump_heatmap_peak'; direction: -1 | 1 }
  | { kind: 'jump_chapter'; direction: -1 | 1 }
  | { kind: 'toggle_pin' }
  | { kind: 'jump_pin'; direction: -1 | 1 }
  | { kind: 'copy_time_link' }
  | { kind: 'toggle_shortcuts_help' };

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

  // After the text fields, which keep their own undo.
  if (primaryMod && !input.altKey && input.code === 'KeyZ') {
    return input.shiftKey ? { kind: 'redo' } : { kind: 'undo' };
  }
  if (os === 'windows' && primaryMod && !input.altKey && !input.shiftKey && input.code === 'KeyY') {
    return { kind: 'redo' };
  }

  if (scope === 'workbench') {
    if (primaryMod && !input.altKey && !input.shiftKey && input.code === 'KeyA') {
      return { kind: 'select_all_clips' };
    }
    if (input.altKey && !input.ctrlKey && !input.metaKey && !input.shiftKey) {
      if (input.code === 'ArrowUp') return { kind: 'move_clip', direction: -1 };
      if (input.code === 'ArrowDown') return { kind: 'move_clip', direction: 1 };
    }
  }

  if (input.altKey && !input.ctrlKey && !input.metaKey && input.targetKind !== 'interactive') {
    if (input.code === 'BracketLeft') {
      return { kind: 'slip_range', deltaMs: input.shiftKey ? -1000 : -100 };
    }
    if (input.code === 'BracketRight') {
      return { kind: 'slip_range', deltaMs: input.shiftKey ? 1000 : 100 };
    }
  }

  const isOfControl =
    input.code === 'Enter' ||
    input.code === 'Space' ||
    input.code === 'ArrowLeft' ||
    input.code === 'ArrowRight';
  if (input.targetKind === 'button' && isOfControl) return null;
  if (
    input.targetKind === 'interactive' &&
    (isOfControl ||
      input.code === 'ArrowUp' ||
      input.code === 'ArrowDown' ||
      input.code === 'Home' ||
      input.code === 'End' ||
      input.code === 'PageUp' ||
      input.code === 'PageDown')
  ) {
    return null;
  }

  if (!noMod) return null;

  const select = (
    to: 'previous' | 'next' | 'first' | 'last',
    extend = false,
  ): ShortcutAction | null => (scope === 'workbench' ? { kind: 'select_clip', to, extend } : null);

  const zoom = (mode: 'in' | 'out' | 'reset'): ShortcutAction | null =>
    input.targetKind === 'interactive' ? null : { kind: 'zoom_timeline', mode };

  const peak = (direction: -1 | 1): ShortcutAction | null =>
    scope === 'quick' && input.targetKind !== 'interactive'
      ? { kind: 'jump_heatmap_peak', direction }
      : null;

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
      case 'Slash':
        return { kind: 'toggle_shortcuts_help' };
      case 'KeyP':
        return { kind: 'play_selection', edgeOnly: true };
      case 'KeyN':
        return { kind: 'jump_sentence', direction: -1 };
      case 'KeyI':
        return { kind: 'jump_to_edge', edge: 'in' };
      case 'KeyO':
        return { kind: 'jump_to_edge', edge: 'out' };
      case 'KeyH':
        return peak(-1);
      case 'KeyG':
        return input.targetKind !== 'interactive' ? { kind: 'jump_pin', direction: -1 } : null;
      case 'KeyW':
        return scope === 'quick' ? { kind: 'send_to_workbench', advance: true } : null;
      case 'Space':
        return scope === 'workbench' ? { kind: 'play_board' } : null;
      case 'ArrowUp':
        return select('previous', true);
      case 'ArrowDown':
        return select('next', true);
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
    case 'KeyP':
      return { kind: 'play_selection', edgeOnly: false };
    case 'KeyS':
      return { kind: 'snap_to_pauses' };
    case 'KeyN':
      return { kind: 'jump_sentence', direction: 1 };
    case 'KeyB':
      return scope === 'workbench' ? { kind: 'split_clip' } : null;
    case 'KeyM':
      return { kind: 'toggle_mute' };
    case 'KeyH':
      return peak(1);
    case 'KeyK':
      return input.targetKind !== 'interactive' ? { kind: 'toggle_pin' } : null;
    case 'KeyG':
      return input.targetKind !== 'interactive' ? { kind: 'jump_pin', direction: 1 } : null;
    case 'KeyY':
      return input.targetKind !== 'interactive' ? { kind: 'copy_time_link' } : null;
    case 'PageUp':
      return { kind: 'jump_chapter', direction: -1 };
    case 'PageDown':
      return { kind: 'jump_chapter', direction: 1 };
    case 'Equal':
      return zoom('in');
    case 'Minus':
      return zoom('out');
    case 'Digit0':
      return zoom('reset');
    case 'KeyC':
      return scope === 'quick' ? { kind: 'toggle_cut_mode' } : null;
    case 'KeyW':
      return scope === 'quick' ? { kind: 'send_to_workbench' } : null;
    case 'KeyF':
      return scope === 'quick' ? { kind: 'save_picture' } : null;
    case 'Enter':
      return scope === 'quick' ? { kind: 'export_now' } : null;
    case 'ArrowUp':
      return select('previous');
    case 'ArrowDown':
      return select('next');
    case 'Home':
      return scope === 'quick' ? { kind: 'seek_bound', to: 'start' } : select('first');
    case 'End':
      return scope === 'quick' ? { kind: 'seek_bound', to: 'end' } : select('last');
    case 'Escape':
      return scope === 'workbench' ? { kind: 'collapse_selection' } : null;
    case 'Delete':
    case 'Backspace':
      return scope === 'workbench' ? { kind: 'delete_clip' } : null;
    default:
      return null;
  }
}

const MODIFIER_CODES = new Set([
  'ShiftLeft',
  'ShiftRight',
  'ControlLeft',
  'ControlRight',
  'AltLeft',
  'AltRight',
  'MetaLeft',
  'MetaRight',
]);

function keyTokenFromCode(code: string): string | null {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F(?:[1-9]|1[0-2])$/.test(code)) return code;
  switch (code) {
    case 'Space':
      return 'Space';
    case 'Minus':
      return '-';
    case 'Equal':
      return '=';
    case 'BracketLeft':
      return '[';
    case 'BracketRight':
      return ']';
    case 'Slash':
      return '/';
    case 'Period':
      return '.';
    case 'Comma':
      return ',';
    default:
      return null;
  }
}

/** Converts a physical key combination into a global-shortcut accelerator string. */
export function recordAcceleratorFromKey(
  input: Pick<
    KeyInput,
    'code' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'metaKey' | 'isComposing' | 'keyCode'
  >,
  os: Os,
): string | null {
  if (input.isComposing || input.keyCode === 229 || MODIFIER_CODES.has(input.code)) return null;
  const key = keyTokenFromCode(input.code);
  if (!key) return null;
  if (!input.ctrlKey && !input.altKey && !input.metaKey) return null;
  const parts: string[] = [];
  if (input.ctrlKey) parts.push('Ctrl');
  if (input.altKey) parts.push(os === 'macos' ? 'Option' : 'Alt');
  if (input.metaKey) parts.push(os === 'macos' ? 'Command' : 'Super');
  if (input.shiftKey) parts.push('Shift');
  parts.push(key);
  return parts.join('+');
}
