// Spike ②: start error and time taken of fast and precise cuts.
//   npm run spike -- 2 local | <platform> | <video id>
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import {
  downloadArgs,
  dropJob,
  ffmpeg,
  lastError,
  newJob,
  packets,
  pause,
  perPlatform,
  probe,
  save,
  sectionArgs,
  sortArgs,
  tools,
  videos,
  ytdlp,
} from '../lib/spike-kit.mjs';

const MAP = ['-map', '0:v:0', '-map', '0:a:0?', '-sn', '-dn'];
MAP.push('-map_metadata', '-1', '-map_chapters', '-1');
const [W, H] = [32, 18];
const micro = (seconds) => (Math.floor(seconds * 1e6 + 0.001) / 1e6).toFixed(6);
const timed = (task) => {
  const began = performance.now();
  task();
  return Math.round(performance.now() - began);
};

/** Small gray pictures of every frame, for telling frames apart. */
function pictures(file) {
  const filter = `scale=${W}:${H}:flags=area,format=gray`;
  const args = ['-map', '0:v:0', '-fps_mode', 'passthrough', '-vf', filter, '-f', 'rawvideo', '-'];
  const raw = ffmpeg('-i', file, ...args);
  return Array.from({ length: raw.length / (W * H) }, (_, n) =>
    raw.subarray(n * W * H, (n + 1) * W * H),
  );
}
const distance = (a, b) => a.reduce((sum, value, n) => sum + (value - b[n]) ** 2, 0) / a.length;

/** Offset in frames of the best match around `expected`; ties count as a match. */
function frameError(picture, source, expected) {
  const near = [];
  for (let n = Math.max(0, expected - 10); n <= Math.min(source.length - 1, expected + 10); n++) {
    near.push([Math.abs(n - expected), distance(picture, source[n]), n - expected]);
  }
  const best = Math.min(...near.map(([, d]) => d));
  return near.filter(([, d]) => d <= best + 0.05).sort((a, b) => a[0] - b[0])[0][2];
}

function cut(job, file, inAt, outAt, reference) {
  const origin = Number(probe('-show_format', file).format.start_time);
  const frames = packets(file, 'v:0').map((packet) => packet.at - origin);
  const [a, b] = [inAt - origin, outAt - origin];
  const chosen = frames.filter((at) => at >= a - 1e-6 && at < b - 1e-6);
  const next = frames.find((at) => at >= b - 1e-6) ?? chosen.at(-1) + (chosen[1] - chosen[0]);
  const length = (next - chosen[0]).toFixed(6);
  const hasAudio = packets(file, 'a:0').length > 0;

  const fast = path.join(job, `fast${path.extname(file)}`);
  const fastMs = timed(() =>
    ffmpeg(
      '-ss',
      micro(a),
      '-i',
      file,
      '-t',
      (b - a).toFixed(3),
      ...MAP,
      '-c',
      'copy',
      '-avoid_negative_ts',
      'make_zero',
      fast,
    ),
  );
  const head = packets(fast, 'v:0')[0];
  const shown = reference.packets.find((packet) => packet.hash === head.hash);

  const precise = path.join(job, 'precise.mp4');
  const audio = `aresample=async=1:first_pts=0,apad=whole_dur=${length},atrim=duration=${length},asetpts=PTS-STARTPTS`;
  const preciseMs = timed(() =>
    ffmpeg(
      '-ss',
      micro(chosen[0]),
      '-i',
      file,
      ...MAP,
      '-frames:v',
      String(chosen.length),
      '-fps_mode',
      'passthrough',
      '-enc_time_base:v',
      '1:120000',
      '-vf',
      'pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p',
      ...(hasAudio ? ['-af', audio, '-c:a', 'aac', '-b:a', '192k'] : []),
      '-c:v',
      'libx264',
      '-preset',
      'veryfast',
      '-crf',
      '18',
      '-movflags',
      '+faststart',
      precise,
    ),
  );
  const result = pictures(precise);
  const first = reference.packets.findIndex((packet) => packet.at >= inAt - 1e-6);
  const last = reference.packets.filter((packet) => packet.at < outAt - 1e-6).length - 1;
  const streams = probe('-show_streams', precise).streams;
  const out = packets(precise, 'v:0');
  const steps = out.map((packet, n) =>
    Math.abs(packet.at - (reference.packets[first + n].at - reference.packets[first].at)),
  );
  return {
    fastStartsEarlyMs: shown ? Math.round((inAt - shown.at) * 1000) : null,
    fastMs,
    preciseFrames: `${result.length}/${last - first + 1}`,
    firstFrameError: frameError(result[0], reference.pictures, first),
    lastFrameError: frameError(result.at(-1), reference.pictures, last),
    maxTimeErrorMs: Number((Math.max(...steps) * 1000).toFixed(3)),
    avLengthGapMs: hasAudio
      ? Math.round((Number(streams[0].duration) - Number(streams[1].duration)) * 1000)
      : null,
    preciseMs,
  };
}

const describe = (file) => ({ packets: packets(file, 'v:0'), pictures: pictures(file) });

function local() {
  const picture = (rate, size = '640x360') =>
    `nullsrc=s=${size}:r=${rate}:d=20,geq=lum='16+mod(N*7,211)':cb=128:cr=128,format=yuv420p`;
  const x264 = (gop, ...more) => ['-c:v', 'libx264', '-preset', 'veryfast', '-g', gop, ...more];
  const jitter = "settb=1/1000,setpts='(N/30+0.011*sin(N*1.7))/TB'";
  const kinds = {
    'H.264 30 fps, MP4': ['mp4', picture('30'), x264('150', '-sc_threshold', '0')],
    'H.264 24000/1001, MP4': ['mp4', picture('24000/1001'), x264('120', '-sc_threshold', '0')],
    'H.264 60000/1001 with B-frames, MP4': [
      'mp4',
      picture('60000/1001'),
      x264('300', '-bf', '3', '-sc_threshold', '0', '-flags', '-cgop'),
    ],
    'H.264 variable rate, MKV': [
      'mkv',
      `${picture('30')},${jitter}`,
      [
        ...x264('150', '-sc_threshold', '0'),
        '-fps_mode',
        'passthrough',
        '-enc_time_base:v',
        '1:1000',
      ],
    ],
    'VP9 + Opus, MKV': [
      'mkv',
      picture('30'),
      [
        '-c:v',
        'libvpx-vp9',
        '-deadline',
        'realtime',
        '-cpu-used',
        '8',
        '-b:v',
        '1M',
        '-g',
        '150',
        '-c:a',
        'libopus',
      ],
    ],
    'H.265 25 fps, odd size, MP4': [
      'mp4',
      picture('25', '641x361').replace('yuv420p', 'yuv444p'),
      [
        '-c:v',
        'libx265',
        '-preset',
        'ultrafast',
        '-x265-params',
        'log-level=error:keyint=125:scenecut=0',
      ],
    ],
  };
  const rows = [];
  for (const [name, [ext, source, codec]] of Object.entries(kinds)) {
    const job = newJob('2-local');
    const file = path.join(job, `source.${ext}`);
    ffmpeg(
      '-f',
      'lavfi',
      '-i',
      source,
      '-f',
      'lavfi',
      '-i',
      'sine=440:d=20',
      '-shortest',
      ...codec,
      file,
    );
    rows.push({ name, ...cut(job, file, 13.01, 18.01, describe(file)) });
    dropJob(job);
  }
  return rows;
}

const platform = (name) =>
  perPlatform(videos('2', name), async (video) => {
    const job = newJob(`2-${video.id}`);
    const fetch = async (label, extra) => {
      const part = newJob(`2-${video.id}-${label}`);
      const args = [...downloadArgs(part), ...sortArgs(480, { sdr: true }), ...extra, video.url];
      let result = await ytdlp(part, args);
      if (result.code !== 0) {
        // YouTube refuses a media URL now and then (HTTP 403). A fresh lookup gives a new one.
        console.error(`${video.id} ${label}: ${lastError(result)}, trying once more`);
        await pause(2000);
        result = await ytdlp(part, args);
      }
      const ext = /^A2CF (\S+) (\w+)\s*$/m.exec(result.stdout.toString());
      if (!ext) throw new Error(`${video.id} ${label}: ${lastError(result)}`);
      return { part, file: path.join(part, `source.${ext[2]}`), format: ext[1], ms: result.ms };
    };
    try {
      const full = await fetch('full', []);
      const reference = describe(full.file);
      const seconds = Number(probe('-show_format', full.file).format.duration);
      const inAt = Math.min(31, Math.floor(seconds / 2)) + 0.35;
      const outAt = inAt + Math.min(6, Math.floor(seconds - inAt - 1));
      const fast = await fetch('fast', sectionArgs(Math.max(0, inAt - 10), outAt));
      const precise = await fetch('precise', sectionArgs(inAt - 2, outAt + 2));
      const rows = [
        ['full', full],
        ['section, 10 s lead', fast],
        ['section, 2 s margins', precise],
      ].map(([source, part]) => ({
        id: video.id,
        source,
        format: part.format,
        fetchMs: part.ms,
        ...cut(job, part.file, inAt, outAt, reference),
      }));
      for (const { part } of [full, fast, precise]) dropJob(part);
      return rows;
    } catch (error) {
      return [{ id: video.id, error: error.message.slice(0, 400) }];
    } finally {
      dropJob(job);
    }
  });

const mode = process.argv[3];
if (mode) {
  const rows = mode === 'local' ? local() : (await platform(mode)).flat();
  const version = execFileSync(tools.ffmpeg, ['-version'], { encoding: 'utf8' }).split(' ')[2];
  save(`2-${mode}`, { ffmpeg: version, rows });
  for (const row of rows) console.log(JSON.stringify(row));
} else {
  console.error('usage: npm run spike -- 2 local | <platform> | <video id>');
  process.exitCode = 2;
}
