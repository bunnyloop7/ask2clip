// Repository rules from docs/05 §2.4. Messages name the file, line and rule only:
// CI logs are public, so the matched text is never printed.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';

const FORBIDDEN_FILE =
  /(?:^|\/)(?:\.env(?!\.example$)(?:\..+)?|[^/]*cookies[^/]*\.txt|[^/]+\.(?:pem|key|p12|pfx|jks|keystore|cookies|db|db-(?:journal|shm|wal)|sqlite3?|log|mp4|m4v|mkv|webm|mov|avi|flv|m4a|mp3|aac|opus|ogg|wav|flac|m3u8|vtt|srt|json3|part|ytdl))$/i;
const FIXTURE_SUBTITLE = /^tests\/fixtures\/.+\.(?:vtt|srt)$/;

const PRIVATE_TEXT = [
  ['private key', /-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----/g],
  [
    'secret token',
    /\b(?:sk-[\w-]{20,}|AKIA[0-9A-Z]{16}|gh[pousr]_\w{36,}|github_pat_\w{22,}|AIza[\w-]{35}|xox[abprs]-[\w-]{10,}|npm_\w{36}|eyJ[\w-]{10,}\.eyJ[\w-]{10,}\.[\w-]{10,})/g,
  ],
  ['Windows home path', /\b[a-z]:(?:\\+|\/)Users(?:\\+|\/)(?!Public\b)[\p{L}\p{N}_.]/giu],
  [
    'Unix home path',
    /(?<![\w.~-]|\b[A-Za-z]:)(?:\/[a-z])?\/(?:Users|home)\/(?!Shared\b)[\p{L}\p{N}_.]/gu,
  ],
];

const CODE_FILE = /\.(?:rs|[cm]?[jt]sx?|ps1|sh|py)$/;
const JS_FILE = /\.[cm]?[jt]sx?$/;
const SHELL_USE = [
  [
    'shell command string',
    /\bcmd(?:\.exe)?\s+\/[ck]\b|\b(?:ba|da|z)?sh\s+-l?c\b|\b(?:powershell|pwsh)(?:\.exe)?\s[^\n]*?-(?:c|command|e|ec|encodedcommand)\b/gi,
  ],
  [
    'shell as executable',
    /(["'`])(?:[^"'`\n]*[\\/])?(?:cmd|(?:ba|da|z)?sh|powershell|pwsh)(?:\.exe)?\1/gi,
  ],
];
const JS_SHELL_USE = [
  ['shell option', /\bshell\s*:(?!\s*false\b)/g],
  [
    'string exec',
    /\bexecSync\s*\(|(?<![.\w])exec\s*\(|\bchild_process["')\s]*\.exec\s*\(|import\s*\{[^}]*\bexec(?:Sync)?\b[^}]*\}\s*from\s*["'](?:node:)?child_process["']/g,
  ],
  [
    'child_process namespace import',
    /import\s+(?:\*\s*as\s+)?\w+\s+from\s*["'](?:node:)?child_process["']/g,
  ],
];

function findAll(file, text, rules) {
  return rules.flatMap(([rule, pattern]) =>
    [...text.matchAll(pattern)].map(
      (match) => `${file}:${text.slice(0, match.index).split('\n').length} ${rule}`,
    ),
  );
}

/** Rule 1: no secrets, home paths or private/generated file types. */
export function checkPrivateData(files) {
  return files.flatMap(({ file, text }) => [
    ...(FORBIDDEN_FILE.test(file) && !FIXTURE_SUBTITLE.test(file)
      ? [`${file} forbidden file type`]
      : []),
    ...findAll(file, text, PRIVATE_TEXT),
  ]);
}

/** Rule 2: external programs are started with an argument array, never through a shell. */
export function checkShellUse(files) {
  return files
    .filter(({ file }) => CODE_FILE.test(file))
    .flatMap(({ file, text }) =>
      findAll(file, text, JS_FILE.test(file) ? [...SHELL_USE, ...JS_SHELL_USE] : SHELL_USE),
    );
}

/** Rule 3: takes the output of the Rust test that compares the generated TypeScript file. */
export function checkGeneratedTypes(output) {
  return /\b1 passed; 0 failed\b/.test(output)
    ? []
    : ['generated TypeScript types are out of date or do not build: npm run gen:types'];
}

/** Rule 5: `crates/core` never depends on `tauri`. Takes `cargo tree --prefix none` output. */
export function checkCoreTree(tree) {
  const names = tree.split('\n').map((line) => line.trim().split(' ')[0]);
  if (names[0] !== 'ask2clip-core') return ['crates/core dependency tree is unreadable'];
  return [...new Set(names)]
    .filter((name) => /^tauri(?:-|$)/.test(name))
    .map((name) => `crates/core depends on ${name}`);
}

/** Rule 7: relative links and `문서 0N §x.y` references in Markdown resolve. */
export function checkDocs(files, exists) {
  const docs = files.filter(({ file }) => file.endsWith('.md'));
  const numberOf = (file) => /^docs\/(\d\d)_/.exec(file)?.[1];
  const sections = new Map(
    docs
      .filter(({ file }) => numberOf(file))
      .map(({ file, text }) => [
        numberOf(file),
        new Set([...text.matchAll(/^#{2,4} (\d+(?:\.\d+)?)[. ]/gm)].map((match) => match[1])),
      ]),
  );
  return docs.flatMap(({ file, text }) =>
    text.split('\n').flatMap((line, index) => {
      const at = `${file}:${index + 1}`;
      const links = [...line.matchAll(/\]\(([^)#\s]+)(?:#[^)]*)?\)/g)]
        .map((match) => match[1])
        .filter((link) => !/^[a-z]+:/i.test(link))
        .filter((link) => !exists(path.posix.join(path.posix.dirname(file), link)))
        .map((link) => `${at} broken link ${link}`);
      const refs = [
        ...line.matchAll(
          /(?:(?:문서 )?(\d\d)(?:_[A-Z_]+)? )?(§\d+(?:\.\d+)?(?:[·~,] ?§\d+(?:\.\d+)?)*)/g,
        ),
      ].flatMap((match) => {
        const doc = match[1] ?? numberOf(file);
        return [...match[2].matchAll(/§(\d+(?:\.\d+)?)/g)]
          .map((section) => section[1])
          .filter((section) => doc && !sections.get(doc)?.has(section))
          .map((section) => `${at} missing section ${doc} §${section}`);
      });
      return [...links, ...refs];
    }),
  );
}

/** Tracked files plus new files that are not ignored, so mistakes show up before a commit. */
export function readRepoFiles(root) {
  return execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard'], {
    cwd: root,
    encoding: 'utf8',
  })
    .split('\0')
    .filter((file) => file && existsSync(path.join(root, file)))
    .map((file) => {
      const bytes = readFileSync(path.join(root, file));
      return { file, text: bytes.includes(0) ? '' : bytes.toString('utf8') };
    });
}

export function checkFiles(root) {
  const files = readRepoFiles(root);
  return [
    ...checkPrivateData(files),
    ...checkShellUse(files),
    ...checkDocs(files, (file) => existsSync(path.join(root, file))),
  ];
}
