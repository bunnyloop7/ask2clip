// Spike ⑪: do the progress and result lines have the exact form of docs/03 §3.3?
//   npm run spike -- 11 [platform]
import { readdirSync } from 'node:fs';
import {
  downloadArgs,
  dropJob,
  lastError,
  newJob,
  perPlatform,
  save,
  sectionArgs,
  sortArgs,
  videos,
  ytdlp,
} from '../lib/spike-kit.mjs';

const PROGRESS =
  /^A2CP (\d+|NA) (\d+|NA) (\d+(?:\.\d+)?|NA) (\d+(?:\.\d+)?|NA) (\d+(?:\.\d+)?|NA)$/;
const RESULT = /^A2CF (\S+) (\w+)$/;
const mask = (line) => line.replace(/https?:\/\/\S+/g, '<url>').slice(0, 160);

const wanted = process.argv[3];
const rows = await perPlatform(videos('11', wanted), async (video) => {
  const row = { id: video.id };
  for (const [kind, extra] of [
    ['full', []],
    ['section', sectionArgs(5.25, 9.75)],
  ]) {
    const job = newJob(`11-${video.id}-${kind}`);
    const result = await ytdlp(job, [...downloadArgs(job), ...sortArgs(1080), ...extra, video.url]);
    const out = result.stdout.toString().split(/\r?\n/).filter(Boolean);
    const err = result.stderr.toString().split(/\r?\n/).filter(Boolean);
    const progress = out.filter((line) => PROGRESS.test(line));
    const totals = progress.map((line) => PROGRESS.exec(line).slice(1, 4));
    const [, format, ext] = RESULT.exec(out.at(-1) ?? '') ?? [];
    row[kind] = {
      code: result.code,
      ms: result.ms,
      progressLines: progress.length,
      withoutAnyTotal: totals.filter(([, total, estimate]) => total === 'NA' && estimate === 'NA')
        .length,
      restarts: totals.filter(([bytes], n) => n > 0 && Number(bytes) < Number(totals[n - 1][0]))
        .length,
      samples: [progress[0], progress.at(-1)],
      result: format ? `${format} ${ext}` : null,
      resultIsLastLine: Boolean(format),
      files: readdirSync(job).filter((name) => name !== 'temp'),
      otherStdout: out.filter((line) => !PROGRESS.test(line) && !RESULT.test(line)).map(mask),
      stderr: err.slice(0, 6).map(mask),
      error: lastError(result),
    };
    dropJob(job);
  }
  return row;
});
save(`11-result${wanted ? `-${wanted}` : ''}`, rows);
for (const { id, full, section } of rows) {
  for (const [kind, r] of Object.entries({ full, section })) {
    console.log(id, kind, JSON.stringify(r));
  }
}
