// Spike ⑦: do downloaded sections keep the source timestamps, and which lead margin is enough?
//   npm run spike -- 7 [platform]
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import {
  downloadArgs,
  dropJob,
  lastError,
  lookup,
  newJob,
  packets,
  perPlatform,
  probe,
  save,
  sectionArgs,
  shift,
  sortArgs,
  videos,
  ytdlp,
} from '../lib/spike-kit.mjs';

const FORMATS = {
  youtube: {
    'H.264 + AAC, DASH': 'bv[vcodec^=avc1][protocol=https]+ba[ext=m4a][protocol=https]',
    'VP9 + Opus, DASH': 'bv[vcodec^=vp][protocol=https]+ba[acodec=opus][protocol=https]',
    'H.264 + AAC, HLS': 'bv[vcodec^=avc1][protocol^=m3u8]+ba[protocol^=m3u8]/b[protocol^=m3u8]',
  },
  tiktok: {
    'H.264, single file': 'b[vcodec=h264][width>0]',
    'H.265, single file': 'b[vcodec=h265]',
    'H.264, download format': 'b[format_id=download]',
  },
  x: {
    'H.264, single file': 'b[protocol=https]',
    'H.264 + AAC, HLS': 'bv[protocol^=m3u8]+ba[protocol^=m3u8]',
  },
};
// Only some YouTube videos have AV1, so it gets a video of its own.
const AV1 = { 'AV1 + AAC, DASH': 'bv[vcodec^=av01][protocol=https]+ba[ext=m4a][protocol=https]' };
const LENGTH = 6;
const wanted = process.argv[3];
const list = videos('7', wanted);

const describe = (file, start, reference) => {
  const video = packets(file, 'v:0');
  const audio = packets(file, 'a:0');
  const end = (list) => Math.max(...list.map((packet) => packet.at + packet.length));
  const key = video.filter((packet) => packet.key && packet.at <= start + 0.0005).at(-1);
  return {
    container: path.extname(file).slice(1),
    containerStart: Number(probe('-show_format', file).format.start_time),
    videoStart: video[0].at,
    audioStart: audio[0]?.at ?? null,
    coversStart: video[0].at <= start + 0.0005 && (audio[0]?.at ?? 0) <= start + 0.1,
    coversEnd: end(video) >= start + LENGTH - 0.05 && end(audio) >= start + LENGTH - 0.1,
    // Silence at the head of a fast cut: it begins at the key frame, not at the requested time.
    fastCutSilenceMs:
      key && audio[0] ? Math.max(0, Math.round((audio[0].at - key.at) * 1000)) : null,
    keyBeforeStartMs: key ? Math.round((start - key.at) * 1000) : null,
    ...(reference && {
      videoShift: shift(video, reference.video),
      audioShift: shift(audio, reference.audio),
    }),
  };
};

const rows = await perPlatform(list, async (video) => {
  const base = newJob(`7-${video.id}`);
  const found = await lookup(base, video.url);
  if (found.code !== 0) return [{ id: video.id, error: lastError(found) }];
  const info = path.join(base, 'info.json');
  writeFileSync(info, found.stdout);
  const start = video.long ? 2400.35 : 31.35;
  const results = [];
  for (const [name, format] of Object.entries(video.av1 ? AV1 : FORMATS[video.platform])) {
    const fetch = async (label, extra) => {
      const job = newJob(`7-${video.id}-${label}`);
      const args = [
        ...downloadArgs(job, format),
        ...sortArgs(480),
        ...extra,
        '--load-info-json',
        info,
      ];
      const result = await ytdlp(job, args);
      const ext = /^A2CF (\S+) (\w+)\s*$/m.exec(result.stdout.toString());
      return { job, result, file: ext && path.join(job, `source.${ext[2]}`), chosen: ext?.[1] };
    };
    let reference = null;
    if (!video.long) {
      const full = await fetch('full', []);
      if (!full.file) {
        results.push({ id: video.id, name, error: lastError(full.result) });
        dropJob(full.job);
        continue;
      }
      reference = { video: packets(full.file, 'v:0'), audio: packets(full.file, 'a:0') };
      results.push({
        id: video.id,
        name,
        format: full.chosen,
        margin: 'full',
        containerStart: Number(probe('-show_format', full.file).format.start_time),
        videoStart: reference.video[0].at,
        audioStart: reference.audio[0]?.at ?? null,
      });
      dropJob(full.job);
    }
    for (const margin of [0, 2, 10]) {
      const tail = margin === 10 ? 0 : margin;
      const part = await fetch(`m${margin}`, sectionArgs(start - margin, start + LENGTH + tail));
      results.push({
        id: video.id,
        name,
        format: part.chosen,
        margin,
        ms: part.result.ms,
        ...(part.file
          ? describe(part.file, start, reference)
          : { error: lastError(part.result), stderr: part.result.stderr.toString().slice(-400) }),
      });
      dropJob(part.job);
    }
  }
  dropJob(base);
  return results;
});
save(`7-result${wanted ? `-${wanted}` : ''}`, rows.flat());
for (const row of rows.flat()) console.log(JSON.stringify(row));
