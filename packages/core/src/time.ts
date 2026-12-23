const SAMPLE_RATE = 48_000n;

/** Frames per second as a fraction. */
export type FrameRate = { num: number; den: number };

/** Frames in a clip of this length, rounded half up, at least one. Same rule as in Rust. */
export function frameCount(lengthMs: number, { num, den }: FrameRate): number {
  const second = 1000n * BigInt(den);
  const count = (2n * BigInt(lengthMs) * BigInt(num) + second) / (2n * second);
  return Math.max(1, Number(count));
}

/** The 48 kHz sample at which a frame of the whole output starts. Same rule as in Rust. */
export function sampleAt(frame: number, { num, den }: FrameRate): number {
  const rate = BigInt(num);
  return Number((2n * BigInt(frame) * SAMPLE_RATE * BigInt(den) + rate) / (2n * rate));
}

/** `0:05.250`, `12:34.000`, `1:02:03.500` */
export function formatTime(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const pad = (value: number, length = 2) => String(value).padStart(length, '0');
  const start = hours > 0 ? `${hours}:${pad(minutes % 60)}` : `${minutes}`;
  return `${start}:${pad(seconds % 60)}.${pad(ms % 1000, 3)}`;
}

/**
 * Reads `90`, `1:30`, `1:02:03` and `1:02:03.500`, also in full-width characters. The first number
 * may be of any size, the ones after a colon stop at 59. `null` if the text is not a time.
 */
export function parseTime(text: string): number | null {
  const plain = text.replace(/[０-９：．]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0));
  const match = /^(\d+)((?::[0-5]?\d){0,2})(?:\.(\d{1,3}))?$/.exec(plain.trim());
  if (!match) return null;
  const [, first = '', rest = '', fraction = ''] = match;
  const seconds = rest
    .split(':')
    .slice(1)
    .reduce((total, part) => total * 60 + Number(part), Number(first));
  const ms = seconds * 1000 + Number(fraction.padEnd(3, '0'));
  return Number.isSafeInteger(ms) ? ms : null;
}
