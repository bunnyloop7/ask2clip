import {
  dropJob,
  FORMAT,
  fixedArgs,
  lastError,
  newJob,
  pause,
  run,
  save,
  sortArgs,
  tools,
  videos,
} from '../lib/spike-kit.mjs';

const wanted = process.argv[3];
const list = videos('6', wanted);

const rows = [];
for (const video of list) {
  const job = newJob(`6-${video.id}`);
  const result = await run(job, tools.ytdlp, [
    ...fixedArgs(),
    '-J',
    '-f',
    FORMAT,
    ...sortArgs(),
    '--merge-output-format',
    'mp4/mkv',
    '--',
    video.url,
  ]);
  dropJob(job);
  if (result.code !== 0) {
    rows.push({
      id: video.id,
      code: result.code,
      ms: result.ms,
      extractor: null,
      hasVideo: false,
      formats: 0,
      error: lastError(result),
    });
  } else {
    const info = JSON.parse(result.stdout);
    const formats = Array.isArray(info.formats) ? info.formats : [];
    const hasVideo = formats.some((fmt) => fmt.vcodec && fmt.vcodec !== 'none');
    rows.push({
      id: video.id,
      code: result.code,
      ms: result.ms,
      extractor: info.extractor_key ?? null,
      durationSec: typeof info.duration === 'number' ? Math.round(info.duration) : null,
      hasVideo,
      formats: formats.length,
      error: null,
    });
  }
  await pause(1500);
}

const ok = rows.filter((row) => row.code === 0 && row.hasVideo).length;
const summary = { total: rows.length, ok };

save(`6-threads${wanted ? `-${wanted}` : ''}`, { rows, summary });
console.table(rows);
console.log(summary);
