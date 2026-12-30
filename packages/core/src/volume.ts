/** The volume of the players. Both windows share it through the storage of the web view. */

export const VOLUME_STORAGE_KEY = 'ask2clip.volume';

export interface VolumeSetting {
  volume: number;
  muted: boolean;
}

export interface VolumeStore {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function isVolume(value: unknown): value is number {
  return typeof value === 'number' && value >= 0 && value <= 1;
}

/** `store` is a function, because asking for the storage can already fail. */
export function storedVolume(store: () => VolumeStore): VolumeSetting | null {
  try {
    const stored: unknown = JSON.parse(store().getItem(VOLUME_STORAGE_KEY) ?? 'null');
    const { volume, muted } = (stored ?? {}) as Partial<VolumeSetting>;
    return isVolume(volume) && typeof muted === 'boolean' ? { volume, muted } : null;
  } catch {
    return null;
  }
}

export function storeVolume(store: () => VolumeStore, { volume, muted }: VolumeSetting): void {
  if (!isVolume(volume)) return;
  try {
    store().setItem(VOLUME_STORAGE_KEY, JSON.stringify({ volume, muted }));
  } catch {
    // Without storage the volume holds until the app is closed.
  }
}
