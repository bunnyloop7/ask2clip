import { existsSync, readdirSync, statSync } from 'node:fs';
import path from 'node:path';

const FORBIDDEN = [
  /^yt-dlp(?:\.exe)?$/i,
  /^ffmpeg(?:\.exe)?$/i,
  /^ffprobe(?:\.exe)?$/i,
  /^deno(?:\.exe)?$/i,
  /^node(?:\.exe)?$/i,
  /^ask2clip-harness(?:\.exe)?$/i,
  /^\.env/i,
  /cookies.*\.txt$/i,
];

function walk(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    out.push({ name: entry.name, full });
    if (entry.isDirectory()) walk(full, out);
  }
  return out;
}

const targetPath = process.argv[2];
if (!targetPath || !existsSync(targetPath)) {
  console.error('usage: node scripts/check-bundle.mjs <bundle-dir-or-app>');
  process.exit(2);
}

const stat = statSync(targetPath);
const entries = stat.isDirectory()
  ? walk(targetPath)
  : [{ name: path.basename(targetPath), full: targetPath }];

const violations = entries.filter(({ name }) => FORBIDDEN.some((re) => re.test(name)));
if (violations.length > 0) {
  for (const v of violations) {
    console.error(`FORBIDDEN bundled file: ${v.full}`);
  }
  process.exit(1);
}

console.log(`check-bundle: OK (${entries.length} entries inspected, 0 forbidden binaries/files)`);
