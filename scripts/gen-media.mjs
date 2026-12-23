// Makes the small videos for `crates/core/tests/media.rs` in `target/test-media/`. Files from an
// earlier run stay if this script and FFmpeg are the same.
//
// Every frame is a flat gray whose brightness gives its number, so that a test can tell which
// frames a cut holds: brightness = 16 + (number * 7) mod 211.
import { execFile, execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const folder = fileURLToPath(new URL('../target/test-media/', import.meta.url));
const run = promisify(execFile);
const ffmpeg = (...args) =>
  run('ffmpeg', ['-nostdin', '-hide_banner', '-v', 'error', '-y', ...args], { cwd: folder });

const gray = ({ size, rate = '30', seconds = 6, format = 'yuv420p', depth = 1 }) =>
  `nullsrc=s=${size}:r=${rate}:d=${seconds},format=${format},` +
  `geq=lum='${depth}*(16+mod(N*7,211))':cb=${128 * depth}:cr=${128 * depth}`;
const tags = (matrix, transfer = matrix, primaries = matrix) =>
  `,setparams=colorspace=${matrix}:color_trc=${transfer}:color_primaries=${primaries}:range=tv`;
const bt709 = tags('bt709');
const tone = (seconds = 6) => ['-f', 'lavfi', '-i', `sine=440:r=48000:d=${seconds}`];
const x264 = ['-c:v', 'libx264', '-preset', 'veryfast', '-crf', '12', '-sc_threshold', '0'];
const aac = ['-c:a', 'aac', '-b:a', '96k'];
const video = (picture) => ['-f', 'lavfi', '-i', picture];

/** Files that need another file come in the second list. */
const recipes = [
  {
    'cfr.mp4': [
      ...video(gray({ size: '320x180', rate: '30000/1001' }) + bt709),
      ...tone(),
      ...x264,
      ...['-g', '60', '-bf', '3'],
      ...aac,
    ],
    // Uneven frame times, no colour tags.
    'vfr.mkv': [
      ...video(`${gray({ size: '320x180' })},select='not(eq(mod(n,7),3)+eq(mod(n,11),5))'`),
      ...tone(),
      ...['-fps_mode', 'vfr'],
      ...x264,
      ...['-g', '45'],
      ...aac,
    ],
    'vp9-encoded.webm': [
      ...video(gray({ size: '321x181', rate: '25' }) + bt709),
      ...tone(),
      ...['-c:v', 'libvpx-vp9', '-deadline', 'realtime', '-cpu-used', '8', '-b:v', '1M'],
      ...['-g', '50', '-c:a', 'libopus'],
    ],
    // The picture changes at 0, 2, 3.5 and 5 seconds.
    'slides.mp4': [
      ...video(`${gray({ size: '320x180' })},select='eq(n,0)+eq(n,60)+eq(n,105)+eq(n,150)'`),
      ...tone(),
      ...['-fps_mode', 'vfr'],
      ...x264,
      ...aac,
    ],
    // The sound starts late and ends early.
    'gaps.mp4': [
      ...video(gray({ size: '320x180' }) + bt709),
      ...['-itsoffset', '0.7'],
      ...tone(4),
      ...x264,
      ...aac,
    ],
    'transport.ts': [
      ...video(gray({ size: '320x180' }) + bt709),
      ...tone(),
      ...x264,
      ...['-g', '60', '-bf', '3'],
      ...aac,
    ],
    'hdr.mp4': [
      ...video(
        gray({ size: '320x180', seconds: 3, format: 'yuv420p10le', depth: 4 }) +
          tags('bt2020nc', 'smpte2084', 'bt2020'),
      ),
      ...tone(3),
      ...x264,
      ...aac,
    ],
    // Different kinds of clips for one composite, together with `cfr.mp4`.
    'tall.mp4': [
      ...video(gray({ size: '180x320', rate: '60', seconds: 3 }) + bt709),
      ...tone(3),
      ...x264,
      ...aac,
    ],
    'silent.mp4': [...video(gray({ size: '240x240', seconds: 3 }) + bt709), ...x264],
    'old.mp4': [
      ...video(gray({ size: '240x180', rate: '25', seconds: 3 }) + tags('smpte170m')),
      ...['-f', 'lavfi', '-i', 'sine=440:r=44100:d=3'],
      ...x264,
      ...aac,
    ],
    'wide.mp4': [
      ...video(gray({ size: '420x180', rate: '24000/1001', seconds: 3 }) + bt709),
      ...tone(3),
      ...x264,
      ...aac,
    ],
  },
  {
    // Like a download that was put together from two files. The first file has wrong marks for key
    // frames, which this step corrects.
    'vp9.mkv': ['-i', 'vp9-encoded.webm', '-c', 'copy'],
    // Like a downloaded section: starts at a key frame, keeps the times of the whole video.
    'section.mkv': ['-ss', '2.5', '-copyts', '-i', 'cfr.mp4', '-c', 'copy'],
  },
];
for (const size of ['320x180', '321x181']) {
  for (const ratio of ['1/1', '4/3']) {
    const name = `turn-${size}-${ratio.replace('/', '-')}`;
    const picture = `${gray({ size, rate: '25', seconds: 0.4, format: 'yuv444p' })}${bt709}`;
    recipes[0][`${name}.mp4`] = [...video(`${picture},setsar=${ratio}`), ...x264];
    for (const angle of [90, 180, 270]) {
      const input = ['-display_rotation', String(angle), '-i', `${name}.mp4`];
      recipes[1][`${name}-${angle}.mp4`] = [...input, '-c', 'copy'];
    }
  }
}

const recipe = createHash('sha256')
  .update(readFileSync(fileURLToPath(import.meta.url)))
  .update(execFileSync('ffmpeg', ['-version']))
  .digest('hex');
const stamp = path.join(folder, 'recipe.txt');
const read = (file) => {
  try {
    return readFileSync(file, 'utf8');
  } catch {
    return '';
  }
};

if (read(stamp) === recipe) {
  console.log('gen-media: up to date');
} else {
  mkdirSync(folder, { recursive: true });
  rmSync(stamp, { force: true });
  for (const files of recipes) {
    const waiting = Object.entries(files);
    const work = async () => {
      for (let next = waiting.pop(); next; next = waiting.pop()) await ffmpeg(...next[1], next[0]);
    };
    await Promise.all(Array.from({ length: 4 }, work));
  }
  // Written last: a run that was stopped half way does not count.
  writeFileSync(`${stamp}.new`, recipe);
  renameSync(`${stamp}.new`, stamp);
  const count = recipes.flatMap(Object.keys).length;
  console.log(`gen-media: ${count} files`);
}
