const SAMPLE_RATE = 48_000n;

export type FrameRate = { num: number; den: number };

export function frameCount(lengthMs: number, { num, den }: FrameRate): number {
  const second = 1000n * BigInt(den);
  const count = (2n * BigInt(lengthMs) * BigInt(num) + second) / (2n * second);
  return Math.max(1, Number(count));
}

export function sampleAt(frame: number, { num, den }: FrameRate): number {
  const rate = BigInt(num);
  return Number((2n * BigInt(frame) * SAMPLE_RATE * BigInt(den) + rate) / (2n * rate));
}

export function formatTime(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const pad = (value: number, length = 2) => String(value).padStart(length, '0');
  const start = hours > 0 ? `${hours}:${pad(minutes % 60)}` : `${minutes}`;
  return `${start}:${pad(seconds % 60)}.${pad(ms % 1000, 3)}`;
}

/** Without fractions, as in a list of chapters. */
export function formatClock(ms: number): string {
  return formatTime(Math.max(0, ms)).replace(/\.\d+$/, '');
}

/** A time as a screen reader should say it, in the language of the app. */
export function spokenTime(ms: number, locale: string): string {
  const tenths = Math.floor(ms / 100);
  const parts = (
    [
      [Math.floor(tenths / 36_000), 'hour'],
      [Math.floor(tenths / 600) % 60, 'minute'],
      [(tenths % 600) / 10, 'second'],
    ] as const
  ).filter(([value]) => value > 0);
  const spoken = (parts.length > 0 ? parts : ([[0, 'second']] as const)).map(([value, unit]) =>
    new Intl.NumberFormat(locale, { style: 'unit', unit, unitDisplay: 'long' }).format(value),
  );
  // Japanese and Chinese are written without spaces.
  return /^(ja|zh)/.test(locale) ? spoken.join('').replace(/\s/g, '') : spoken.join(' ');
}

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
