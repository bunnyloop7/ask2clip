// CI gate: a missing or incomplete FFmpeg fails the build instead of skipping media tests.
import { execFileSync } from 'node:child_process';

const run = (tool, ...args) => execFileSync(tool, ['-hide_banner', ...args], { encoding: 'utf8' });
const names = (listing) => new Set(listing.split('\n').map((line) => line.trim().split(/\s+/)[1]));

const problems = [];
for (const tool of ['ffmpeg', 'ffprobe']) {
  const version = /^\w+ version n?(\d+)\.\d+/.exec(run(tool, '-version'));
  if (!(Number(version?.[1]) >= 9)) problems.push(`${tool} 9.0 or newer is required`);
}
if (!names(run('ffmpeg', '-encoders')).has('libx264')) problems.push('missing encoder libx264');
const filters = names(run('ffmpeg', '-filters'));
for (const filter of ['zscale', 'tonemap']) {
  if (!filters.has(filter)) problems.push(`missing filter ${filter}`);
}

for (const problem of problems) console.error(problem);
console.log(`check-ffmpeg: ${problems.length} problem(s)`);
process.exitCode = problems.length ? 1 : 0;
