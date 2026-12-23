// Spike ⑩: how long does a saved lookup (`-J`) keep working with `--load-info-json`?
//   npm run spike -- 10 save          look the videos up and store the results
//   npm run spike -- 10 use <label>   download from the stored results
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import {
  downloadArgs,
  dropJob,
  lastError,
  load,
  lookup,
  newJob,
  perPlatform,
  save,
  sectionArgs,
  sortArgs,
  videos,
  work,
  ytdlp,
} from '../lib/spike-kit.mjs';

const [mode, label] = process.argv.slice(3);
const infoFile = (video) => path.join(work, `10-info-${video.id}.json`);
const each = (task) => perPlatform(videos('10'), task);

if (mode === 'save') {
  const rows = await each(async (video) => {
    const job = newJob(`10-save-${video.id}`);
    const result = await lookup(job, video.url);
    if (result.code === 0) writeFileSync(infoFile(video), result.stdout);
    dropJob(job);
    return {
      id: video.id,
      code: result.code,
      ms: result.ms,
      at: Date.now(),
      error: lastError(result),
    };
  });
  save('10-save', rows);
  console.table(rows);
} else if (mode === 'use' && label) {
  const saved = load('10-save');
  const rows = await each(async (video) => {
    const age = (Date.now() - saved.find((row) => row.id === video.id).at) / 60_000;
    const row = { id: video.id, ageMinutes: Number(age.toFixed(1)) };
    for (const [kind, extra] of [
      ['full', sortArgs(144)],
      ['section', [...sortArgs(144), ...sectionArgs(5.5, 8.5)]],
    ]) {
      if (kind === 'full' && video.long) continue;
      const job = newJob(`10-${label}-${video.id}-${kind}`);
      const result = await ytdlp(job, [
        ...downloadArgs(job),
        ...extra,
        '--load-info-json',
        infoFile(video),
      ]);
      row[kind] = /^A2CF /m.test(result.stdout.toString()) && result.code === 0;
      row[`${kind}Ms`] = result.ms;
      row.error ??= lastError(result);
      dropJob(job);
    }
    return row;
  });
  save(`10-use-${label}`, rows);
  console.table(rows);
} else {
  console.error('usage: npm run spike -- 10 save | use <label>');
  process.exitCode = 2;
}
