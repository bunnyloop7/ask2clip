import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const windows = process.platform === 'win32';
const root = fileURLToPath(new URL('../../', import.meta.url));
export const work = path.join(root, 'tmp', 'spikes');
export const pause = (ms) => new Promise((done) => setTimeout(done, ms));

function searchFolders() {
  const folders = (process.env.PATH ?? '').split(path.delimiter);
  if (windows) {
    const output = execFileSync('reg', ['query', 'HKCU\\Environment', '/v', 'Path'], {
      encoding: 'utf8',
    });
    folders.push(...(/REG_\w+\s+(.*)/.exec(output)?.[1].trim().split(';') ?? []));
  } else {
    folders.push(
      '/opt/homebrew/opt/ffmpeg-full/bin',
      '/usr/local/opt/ffmpeg-full/bin',
      '/opt/homebrew/bin',
      '/usr/local/bin',
    );
  }
  return folders.filter(Boolean);
}

function locate() {
  const suffix = windows ? '.exe' : '';
  const folders = searchFolders();
  const find = (...names) => {
    const folder = folders.find((dir) =>
      names.every((name) => existsSync(path.join(dir, name + suffix))),
    );
    if (!folder) throw new Error(`${names.join(' + ')} not found`);
    return names.map((name) => path.join(folder, name + suffix));
  };
  const [ytdlp] = find('yt-dlp');
  const [deno] = find('deno');
  const override = process.env.ASK2CLIP_SPIKE_FFMPEG;
  if (override) folders.unshift(override);
  const [ffmpeg, ffprobe] = find('ffmpeg', 'ffprobe');
  return { ytdlp, deno, ffmpeg, ffprobe };
}
export const tools = locate();

function launcher() {
  const source = path.join(root, 'scripts', 'spikes', 'launch.rs');
  const binary = path.join(work, windows ? 'launch.exe' : 'launch');
  if (!existsSync(binary) || statSync(binary).mtimeMs < statSync(source).mtimeMs) {
    mkdirSync(work, { recursive: true });
    execFileSync('rustc', ['--edition', '2024', '-O', '-o', binary, source], { stdio: 'inherit' });
  }
  return binary;
}
const launch = launcher();

export function toolEnv(job, { python = true } = {}) {
  const temp = path.join(job, 'temp');
  mkdirSync(temp, { recursive: true });
  const deno = path.join(temp, 'deno');
  const env = { NO_COLOR: '1', TEMP: temp, TMP: temp, TMPDIR: temp, DENO_DIR: deno };
  for (const name of windows ? ['SYSTEMROOT'] : ['HOME', 'LANG']) {
    if (process.env[name]) env[name] = process.env[name];
  }
  return python ? { ...env, PYTHONUTF8: '1', PYTHONIOENCODING: 'utf-8' } : env;
}

export function start(job, program, args, env = toolEnv(job)) {
  const variables = Object.entries(env).map(([name, value]) => `${name}=${value}`);
  const child = spawn(launch, [job, ...variables, '--', program, ...args], {
    windowsHide: true,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const began = performance.now();
  const output = { stdout: [], stderr: [] };
  for (const name of ['stdout', 'stderr']) {
    child[name].on('data', (chunk) => output[name].push(chunk));
  }
  const done = new Promise((resolve, reject) => {
    child.on('error', reject);
    child.on('close', (code) =>
      resolve({
        code,
        ms: Math.round(performance.now() - began),
        stdout: Buffer.concat(output.stdout),
        stderr: Buffer.concat(output.stderr),
      }),
    );
  });
  return { child, done };
}

export async function run(job, program, args, { env, timeout = 90_000 } = {}) {
  const { child, done } = start(job, program, args, env);
  const timer = setTimeout(() => child.kill('SIGKILL'), timeout);
  const result = await done;
  clearTimeout(timer);
  return result;
}

export const fixedArgs = () => [
  '--ignore-config',
  '--no-plugin-dirs',
  '--no-exec',
  '--no-cookies-from-browser',
  '--no-js-runtimes',
  '--js-runtimes',
  `deno:${tools.deno}`,
  '--no-remote-components',
  '--cache-dir',
  path.join(work, 'yt-dlp-cache'),
  '--no-playlist',
  '--ffmpeg-location',
  path.dirname(tools.ffmpeg),
  '--encoding',
  'utf-8',
  '--no-mtime',
  '--socket-timeout',
  '15',
  '--retries',
  '3',
  '--fragment-retries',
  '3',
  '--extractor-retries',
  '1',
];
export const FORMAT = 'bv*[format_id!$=-sr]+ba/b[format_id!$=-sr]';
export const sortArgs = (limit, { sdr = false } = {}) => [
  '-S',
  `${sdr ? 'hdr:SDR,' : ''}res${limit ? `:${limit}` : ''},fps,proto`,
];
export const downloadArgs = (job, format = FORMAT) => [
  '-P',
  job,
  '-f',
  format,
  '-o',
  'source.%(ext)s',
  '--merge-output-format',
  'mp4/mkv',
  '--newline',
  '--progress',
  '--progress-template',
  'download:A2CP %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s',
  '--print',
  'after_move:A2CF %(format_id)s %(ext)s',
];
export const sectionArgs = (from, to) => [
  '--download-sections',
  `*${from.toFixed(3)}-${to.toFixed(3)}`,
  '--downloader-args',
  'ffmpeg_o:-copyts',
];

export function urlArgs(url) {
  const { hostname } = new URL(url);
  const names = /tiktok/.test(hostname) ? 'tiktok,vm.tiktok' : 'youtube';
  const allowed = /^(x|twitter)\.com$/.test(hostname) ? 'twitter' : names;
  return ['--use-extractors', allowed, '--', url];
}
export const ytdlp = (job, args, options) => {
  const last = args.at(-1);
  const end = last.startsWith('https://') ? urlArgs(last) : [last];
  return run(job, tools.ytdlp, [...fixedArgs(), ...args.slice(0, -1), ...end], options);
};
export const lookup = (job, url, options) =>
  ytdlp(job, ['-J', '-f', FORMAT, ...sortArgs(), '--merge-output-format', 'mp4/mkv', url], options);
export const lastError = (result) =>
  result.stderr
    .toString()
    .split(/\r?\n/)
    .filter((line) => line.startsWith('ERROR:'))
    .at(-1)
    ?.replace(/https?:\/\/\S+/g, '<url>')
    .slice(0, 200) ?? null;

export function newJob(name) {
  const job = path.join(work, 'jobs', name);
  rmSync(job, { recursive: true, force: true });
  mkdirSync(job, { recursive: true });
  return job;
}
export function dropJob(job) {
  for (let left = 40; ; left--) {
    try {
      rmSync(job, { recursive: true, force: true });
      return 40 - left;
    } catch (error) {
      if (left === 0) throw error;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
    }
  }
}

export function videos(spike, wanted) {
  const all = JSON.parse(readFileSync(path.join(work, 'urls.json'), 'utf8'));
  return all.filter(
    (video) =>
      video.use.includes(spike) && (!wanted || [video.platform, video.id].includes(wanted)),
  );
}
export async function perPlatform(list, task) {
  const groups = Object.values(Object.groupBy(list, (video) => video.platform));
  const rows = await Promise.all(
    groups.map(async (group) => {
      const results = [];
      for (const video of group) {
        results.push(await task(video));
        await pause(1500);
      }
      return results;
    }),
  );
  return rows.flat();
}

export function save(name, value) {
  writeFileSync(path.join(work, `${name}.json`), `${JSON.stringify(value, null, 1)}\n`);
}
export const load = (name) => JSON.parse(readFileSync(path.join(work, `${name}.json`), 'utf8'));

export function probe(...args) {
  const output = execFileSync(tools.ffprobe, ['-v', 'error', '-of', 'json', ...args], {
    maxBuffer: 1 << 28,
  });
  return JSON.parse(output);
}

export function packets(file, stream) {
  const { packets: list, streams } = probe(
    '-select_streams',
    stream,
    '-show_entries',
    'packet=pts,duration,flags,data_hash:stream=time_base',
    '-show_data_hash',
    'MD5',
    file,
  );
  const [num, den] = (streams[0]?.time_base ?? '1/1').split('/').map(Number);
  return list
    .filter((packet) => packet.pts !== undefined && !packet.flags.includes('D'))
    .map((packet) => ({
      at: (packet.pts * num) / den,
      length: ((packet.duration ?? 0) * num) / den,
      key: packet.flags.startsWith('K'),
      hash: packet.data_hash,
    }))
    .sort((a, b) => a.at - b.at);
}

export function shift(measured, reference) {
  const once = (list) => {
    const seen = Map.groupBy(list, (packet) => packet.hash);
    return new Map([...seen].filter(([, same]) => same.length === 1).map(([h, [p]]) => [h, p.at]));
  };
  const known = once(reference);
  const deltas = [...once(measured)]
    .filter(([hash]) => known.has(hash))
    .map(([hash, at]) => (at - known.get(hash)) * 1000);
  return {
    matched: `${deltas.length}/${measured.length}`,
    minMs: deltas.length ? Number(Math.min(...deltas).toFixed(1)) : null,
    maxMs: deltas.length ? Number(Math.max(...deltas).toFixed(1)) : null,
  };
}

export const ffmpeg = (...args) =>
  execFileSync(tools.ffmpeg, ['-nostdin', '-hide_banner', '-v', 'error', '-y', ...args], {
    maxBuffer: 1 << 30,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
