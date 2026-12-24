import { statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import {
  downloadArgs,
  dropJob,
  ffmpeg,
  lastError,
  lookup,
  newJob,
  pause,
  probe,
  save,
  sectionArgs,
  sortArgs,
  videos,
  ytdlp,
} from '../lib/spike-kit.mjs';

const wanted = process.argv[3];
const list = videos('5', wanted);
const WINDOW_SEC = 60;
const PREVIEW_FORMAT =
  'b[ext=mp4][vcodec^=avc1][acodec!=none][height<=480]/bv*[protocol^=m3u8][height<=480]+ba[protocol^=m3u8]/b[height<=480]/bv*[format_id!$=-sr]+ba/b[format_id!$=-sr]';

const percentile = (values, ratio) => {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return sorted[index];
};

const prepareProxy = (job, file) => {
  const ext = path.extname(file).slice(1).toLowerCase();
  const info = probe('-show_streams', file);
  const video = info.streams.find((stream) => stream.codec_type === 'video');
  const audio = info.streams.find((stream) => stream.codec_type === 'audio');
  const vcodec = video?.codec_name ?? '';
  const acodec = audio?.codec_name ?? '';

  if (ext === 'mp4' && vcodec === 'h264' && (!audio || acodec === 'aac')) {
    return { path: 'native', prepareMs: 0, vcodec, acodec };
  }

  const began = performance.now();
  if (
    ext === 'mkv' &&
    ['vp8', 'vp9', 'av1'].includes(vcodec) &&
    (!audio || ['opus', 'vorbis'].includes(acodec))
  ) {
    const out = path.join(job, 'preview.webm');
    ffmpeg(
      '-i',
      file,
      '-map',
      '0:v:0',
      '-map',
      '0:a:0?',
      '-sn',
      '-dn',
      '-map_metadata',
      '-1',
      '-map_chapters',
      '-1',
      '-c',
      'copy',
      out,
    );
    return { path: 'remux_webm', prepareMs: Math.round(performance.now() - began), vcodec, acodec };
  }

  const out = path.join(job, 'preview.mp4');
  ffmpeg(
    '-i',
    file,
    '-map',
    '0:v:0',
    '-map',
    '0:a:0?',
    '-sn',
    '-dn',
    '-map_metadata',
    '-1',
    '-map_chapters',
    '-1',
    '-vf',
    'scale=trunc(iw/2)*2:trunc(ih/2)*2:out_color_matrix=bt709:out_range=tv,setsar=1,format=yuv420p',
    '-fps_mode',
    'passthrough',
    '-enc_time_base:v',
    '1:120000',
    '-c:v',
    'libx264',
    '-preset',
    'ultrafast',
    '-crf',
    '26',
    '-profile:v',
    'high',
    '-pix_fmt',
    'yuv420p',
    '-g',
    '30',
    ...(audio ? ['-c:a', 'aac', '-b:a', '128k', '-ac', '2'] : []),
    '-movflags',
    '+faststart',
    out,
  );
  return { path: 'proxy_h264', prepareMs: Math.round(performance.now() - began), vcodec, acodec };
};

const rows = [];
for (const video of list) {
  const job = newJob(`5-${video.id}`);
  const found = await lookup(job, video.url);
  if (found.code !== 0) {
    rows.push({
      id: video.id,
      lookupMs: found.ms,
      fetchMs: null,
      prepareMs: null,
      totalMs: null,
      error: lastError(found),
    });
    dropJob(job);
    await pause(1500);
    continue;
  }
  const infoPath = path.join(job, 'info.json');
  writeFileSync(infoPath, found.stdout);
  const info = JSON.parse(found.stdout);
  const duration = typeof info.duration === 'number' ? info.duration : 0;
  const start =
    typeof video.at === 'number'
      ? video.at
      : Math.max(0, Math.floor(Math.max(0, duration - WINDOW_SEC) / 2));
  const end = Math.min(duration || start + WINDOW_SEC, start + WINDOW_SEC);

  const fetched = await ytdlp(job, [
    ...downloadArgs(job, PREVIEW_FORMAT),
    ...sortArgs(480, { sdr: true }),
    ...sectionArgs(start, end),
    '--load-info-json',
    infoPath,
  ]);
  const match = /^A2CF (\S+) (\w+)\s*$/m.exec(fetched.stdout.toString());
  const file = match ? path.join(job, `source.${match[2]}`) : null;
  if (fetched.code !== 0 || !file) {
    rows.push({
      id: video.id,
      durationSec: Math.round(duration),
      lookupMs: found.ms,
      fetchMs: fetched.ms,
      prepareMs: null,
      totalMs: null,
      error: lastError(fetched),
    });
    dropJob(job);
    await pause(1500);
    continue;
  }

  const prep = prepareProxy(job, file);
  const totalMs = fetched.ms + prep.prepareMs;
  rows.push({
    id: video.id,
    durationSec: Math.round(duration),
    windowStartSec: start,
    format: match[1],
    ext: match[2],
    bytes: statSync(file).size,
    lookupMs: found.ms,
    fetchMs: fetched.ms,
    prepareMs: prep.prepareMs,
    totalMs,
    path: prep.path,
    vcodec: prep.vcodec,
    acodec: prep.acodec,
    error: null,
  });
  dropJob(job);
  await pause(1500);
}

const totals = rows.map((row) => row.totalMs).filter((value) => typeof value === 'number');
const p50Ms = percentile(totals, 0.5);
const p95Ms = percentile(totals, 0.95);
const summary = {
  total: rows.length,
  ok: totals.length,
  p50Ms,
  p95Ms,
  verdict: p50Ms === null ? 'stop' : p50Ms <= 6000 ? 'proceed' : p50Ms <= 10000 ? 'adjust' : 'stop',
};

save(`5-preview${wanted ? `-${wanted}` : ''}`, { rows, summary });
console.table(rows);
console.log(summary);
