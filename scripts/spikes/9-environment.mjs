// Spike ⑨: is non-ASCII text intact with the short list of variables from docs/03 §3.1?
//   npm run spike -- 9
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import {
  dropJob,
  fixedArgs,
  newJob,
  pause,
  run,
  save,
  toolEnv,
  tools,
  videos,
} from '../lib/spike-kit.mjs';

const SCRIPT = {
  ko: /\p{Script=Hangul}/u,
  ja: /[\p{Script=Hiragana}\p{Script=Katakana}]/u,
  zh: /\p{Script=Han}/u,
};
const FOLDER = { ko: '작업 폴더', ja: '作業フォルダ', zh: '工作文件夹' };
const UI = { ko: 'ko', ja: 'ja', zh: 'zh-CN' };
const decode = (bytes) => {
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return null; // not UTF-8
  }
};
const intact = (text, language) =>
  text !== null && !/[\uFFFD?]{2,}|\uFFFD/.test(text) && SCRIPT[language].test(text);

const VARIANTS = {
  'design list': { env: (job) => toolEnv(job), encoding: true },
  'without the Python variables': { env: (job) => toolEnv(job, { python: false }), encoding: true },
  'without the Python variables and --encoding': {
    env: (job) => toolEnv(job, { python: false }),
    encoding: false,
  },
};

const rows = [];
const list = videos('9');
for (const [variant, { env, encoding }] of Object.entries(VARIANTS)) {
  // The two shorter lists are only compared on one video for each language.
  const chosen =
    variant === 'design list'
      ? list
      : list.filter((video, n) => list.findIndex((v) => v.lang === video.lang) === n);
  for (const video of chosen) {
    const { lang } = video;
    const outer = newJob(`9-${video.id}`);
    const job = newJob(`9-${video.id}/${FOLDER[lang]}`);
    const fixed = fixedArgs().filter(
      (arg, n, all) => encoding || (arg !== '--encoding' && all[n - 1] !== '--encoding'),
    );
    const ui = ['--extractor-args', `youtube:lang=${UI[lang]}`];
    const title = await run(
      job,
      tools.ytdlp,
      [
        ...fixed,
        ...ui,
        '--skip-download',
        '--no-simulate',
        '-P',
        job,
        '-o',
        'source.%(ext)s',
        '--write-info-json',
        '--print',
        'title',
        '--print',
        'filename',
        video.url,
      ],
      { env: env(job) },
    );
    await pause(1200);
    // An id that does not exist: YouTube answers in the requested language on stderr.
    const missing = 'https://www.youtube.com/watch?v=aaaaaaaaaaa';
    const failed = await run(job, tools.ytdlp, [...fixed, ...ui, '-J', missing], { env: env(job) });
    await pause(1200);
    const infoFile = path.join(job, 'source.info.json');
    const saved = existsSync(infoFile) ? JSON.parse(readFileSync(infoFile, 'utf8')).title : null;
    const [printed, filename] = decode(title.stdout)?.trim().split(/\r?\n/) ?? [null, null];
    const error = decode(failed.stderr);
    rows.push({
      variant,
      id: video.id,
      lang,
      titleIntact: intact(printed, lang) && printed === saved,
      folderIntact: Boolean(filename?.includes(FOLDER[lang])),
      errorIsUtf8: error !== null,
      errorIntact: intact(error, lang),
      error: error?.trim().split('\n').at(-1).slice(0, 120) ?? null,
      title: printed,
    });
    dropJob(outer);
  }
}
save('9-result', rows);
console.table(rows.map(({ title, error, ...row }) => row));
for (const row of rows) console.log(row.id, '|', row.title, '|', row.error);
