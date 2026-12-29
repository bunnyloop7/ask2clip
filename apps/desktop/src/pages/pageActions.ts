import type { AppError } from '@ask2clip/core';

export function parseErrorCode(err: unknown): string {
  if (typeof err === 'object' && err !== null && 'code' in err) {
    return String((err as AppError).code);
  }
  return 'INTERNAL_STATE_ERROR';
}

/** Puts the error of an action on the error line, or clears the line. `false` if it failed. */
export async function attempt(
  onError: (code: string | null) => void,
  action: () => Promise<unknown>,
): Promise<boolean> {
  try {
    await action();
    onError(null);
    return true;
  } catch (err: unknown) {
    onError(parseErrorCode(err));
    return false;
  }
}
