// Runs one spike script: `npm run spike -- <number>` → scripts/spikes/<number>-*.mjs
import { existsSync, readdirSync } from 'node:fs';

const number = process.argv[2] ?? '';
const folder = new URL('spikes/', import.meta.url);
const file =
  /^\d+$/.test(number) && existsSync(folder)
    ? readdirSync(folder).find((name) => name.startsWith(`${number}-`) && name.endsWith('.mjs'))
    : undefined;

if (file) {
  await import(new URL(file, folder));
} else {
  console.error('usage: npm run spike -- <number>  (no matching script in scripts/spikes/)');
  process.exitCode = 2;
}
