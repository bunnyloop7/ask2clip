import type { StoryboardSprite } from './generated/contracts';
import { type StoryboardTileMatch, storyboardTileAt } from './review';

export const MAX_SCENE_SHEETS = 12;

export interface ScenePictureState {
  /** A preview is being prepared. */
  isPreparing: boolean;
  /** A handle is moving through a part that is not loaded. */
  isScrubbingOutside: boolean;
  /** A new file has not shown a picture at the wanted time yet. */
  isAwaitingFrame: boolean;
  isPlaying: boolean;
}

/** Whether the storyboard picture stands in for the video. A video that plays is never covered. */
export function isScenePictureShown(state: ScenePictureState): boolean {
  if (state.isAwaitingFrame) return true;
  return !state.isPlaying && (state.isPreparing || state.isScrubbingOutside);
}

export function sheetCovers(sheet: StoryboardSprite, ms: number): boolean {
  // Both times are rounded, so allow for that where one sheet ends and the next begins.
  const end = sheet.start_ms + sheet.interval_ms * sheet.count + sheet.count;
  return ms >= sheet.start_ms && ms < end;
}

/** The tile of a sharp sheet if one shows `ms`, else that of the small storyboard. */
export function sceneTileAt(
  small: readonly StoryboardSprite[],
  sharp: readonly StoryboardSprite[],
  ms: number,
): StoryboardTileMatch | null {
  // Without the small storyboard there is nothing to stand in for the video.
  const base = storyboardTileAt(small, ms);
  if (!base) return null;
  const sheet = sharp.find((candidate) => sheetCovers(candidate, ms));
  return (sheet && storyboardTileAt([sheet], ms)) || base;
}

/** The newest sheets, one per start. */
export function addSceneSheet(
  sheets: readonly StoryboardSprite[],
  next: StoryboardSprite,
): StoryboardSprite[] {
  const others = sheets.filter((sheet) => sheet.start_ms !== next.start_ms);
  return [...others, next].slice(-MAX_SCENE_SHEETS);
}
