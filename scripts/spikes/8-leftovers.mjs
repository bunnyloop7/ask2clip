// Spike ⑧: how large is `-J`, and what do forced kills leave outside the Job folder?
//   npm run spike -- 8 size [platform]
//   npm run spike -- 8 kill
import { existsSync, readdirSync, statSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  downloadArgs,
  dropJob,
  fixedArgs,
  lastError,
  lookup,
  newJob,
  pause,
  perPlatform,
  save,
  sectionArgs,
  start,
  tools,
  urlArgs,
  videos,
  work,
} from '../lib/spike-kit.mjs';

async function size(platform) {
  const rows = await perPlatform(videos('8', platform), async (video) => {
    const job = newJob(`8-${video.id}`);
    const result = await lookup(job, video.url);
    dropJob(job);
    const row = { id: video.id, ms: result.ms, bytes: result.stdout.length };
    if (result.code !== 0) return { ...row, error: lastError(result) };
    const info = JSON.parse(result.stdout);
    return {
      ...row,
      seconds: Math.round(info.duration),
      formats: info.formats?.length,
      captions: Object.keys(info.automatic_captions ?? {}).length,
      extractor: info.extractor_key,
      licence: info.license ?? null,
      warnings: result.stderr.toString().split('\n').filter(Boolean).length,
    };
  });
  save(`8-size${platform ? `-${platform}` : ''}`, rows);
  console.table(rows);
}

/** Every path that a tool could write to by default, three levels deep, with size and time. */
function outside() {
  const home = os.homedir();
  const folders = [
    os.tmpdir(),
    path.join(home, '.cache'),
    path.join(home, '.deno'),
    path.join(home, 'yt-dlp'),
    ...['yt-dlp', 'deno', 'ffmpeg'].flatMap((name) =>
      [process.env.APPDATA, process.env.LOCALAPPDATA].map((dir) => path.join(dir ?? home, name)),
    ),
    ...[tools.ytdlp, tools.deno, tools.ffmpeg].map((tool) => path.dirname(tool)),
  ];
  const seen = new Map();
  const walk = (folder, depth) => {
    if (!existsSync(folder)) return;
    for (const entry of readdirSync(folder, { withFileTypes: true })) {
      const file = path.join(folder, entry.name);
      try {
        const { size: bytes, mtimeMs } = statSync(file);
        seen.set(file, entry.isDirectory() ? 'folder' : `${bytes} ${mtimeMs}`);
      } catch {
        continue; // removed or locked by another program in the meantime
      }
      if (entry.isDirectory() && depth > 1) walk(file, depth - 1);
    }
  };
  for (const folder of folders) walk(folder, 3);
  return seen;
}

async function kill() {
  const pick = (id) => videos('7').find((video) => video.id === id);
  // One list per platform; the lists run side by side, the kills in a list one after another.
  const lists = [
    [
      ['lookup', 'yt-s1', () => ['-J']],
      ['download', 'yt-s1', (job) => downloadArgs(job)],
    ],
    [['download', 'tt-1', (job) => downloadArgs(job)]],
    [['section', 'x-2', (job) => [...downloadArgs(job), ...sectionArgs(5.5, 60.5)]]],
  ];
  const before = outside();
  const killOne = async ([kind, id, args], round) => {
    const job = newJob(`8-kill-${kind}-${id}-${round}`);
    const { url } = pick(id);
    const { child, done } = start(job, tools.ytdlp, [
      ...fixedArgs(),
      ...args(job),
      ...urlArgs(url),
    ]);
    const after = 400 + round * 1700;
    await pause(after);
    const alive = child.exitCode === null;
    child.kill('SIGKILL');
    await done;
    const left = readdirSync(job, { recursive: true });
    const unpacked = left.filter((name) => /^temp[\\/]_MEI[^\\/]*$/.test(name)).length;
    // The Job Object has ended every program, so nothing may hold the folder open for long.
    let retries = null;
    try {
      retries = dropJob(job);
    } catch {
      // stays null: the folder could not be removed
    }
    await pause(700);
    return { kind, id, after, alive, files: left.length, unpacked, retries };
  };
  const results = lists.map(async (list) => {
    const rows = [];
    for (let round = 0; round < 5; round++) {
      for (const task of list) rows.push(await killOne(task, round));
    }
    return rows;
  });
  const rows = (await Promise.all(results)).flat();
  const added = [...outside()].filter(([file, state]) => before.get(file) !== state);
  const ours = added.filter(([file]) => /_MEI|yt-dlp|deno|ffmpeg|spike/i.test(file));
  save('8-kill', { rows, added: added.map(([file]) => file), ours: ours.map(([file]) => file) });
  console.table(rows);
  console.log(`outside: ${added.length} changed path(s), ${ours.length} from the tools`);
  const cache = path.join(work, 'yt-dlp-cache');
  console.log('app cache:', existsSync(cache) ? readdirSync(cache, { recursive: true }) : 'none');
}

const mode = process.argv[3];
if (mode === 'size') await size(process.argv[4]);
else if (mode === 'kill') await kill();
else {
  console.error('usage: npm run spike -- 8 size [platform] | kill');
  process.exitCode = 2;
}
