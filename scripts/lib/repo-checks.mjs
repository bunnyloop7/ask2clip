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

export function checkPrivateData(files) {
  return files.flatMap(({ file, text }) => [
    ...(FORBIDDEN_FILE.test(file) && !FIXTURE_SUBTITLE.test(file)
      ? [`${file} forbidden file type`]
      : []),
    ...findAll(file, text, PRIVATE_TEXT),
  ]);
}

/** U+FFFD is what is left of text that went through a tool with another encoding. */
export function checkEncoding(files) {
  return files.flatMap(({ file, text }) => findAll(file, text, [['broken character', /\ufffd+/g]]));
}

export function checkShellUse(files) {
  return files
    .filter(({ file }) => CODE_FILE.test(file))
    .flatMap(({ file, text }) =>
      findAll(file, text, JS_FILE.test(file) ? [...SHELL_USE, ...JS_SHELL_USE] : SHELL_USE),
    );
}

export function checkGeneratedTypes(output) {
  return /\b1 passed; 0 failed\b/.test(output)
    ? []
    : ['generated TypeScript types are out of date or do not build: npm run gen:types'];
}

export function checkCoreTree(tree) {
  const names = tree.split('\n').map((line) => line.trim().split(' ')[0]);
  if (names[0] !== 'ask2clip-core') return ['crates/core dependency tree is unreadable'];
  return [...new Set(names)]
    .filter((name) => /^tauri(?:-|$)/.test(name))
    .map((name) => `crates/core depends on ${name}`);
}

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

export function checkIpcCommands(files) {
  const byPath = new Map(files.map(({ file, text }) => [file, text]));
  const doc = byPath.get('docs/02_ARCHITECTURE_AND_CONTRACTS.md');
  const buildRs = byPath.get('apps/desktop/src-tauri/build.rs');
  const ipcRs = byPath.get('apps/desktop/src-tauri/src/ipc/mod.rs');
  const quickToml = byPath.get('apps/desktop/src-tauri/permissions/quick.toml');
  const workbenchToml = byPath.get('apps/desktop/src-tauri/permissions/workbench.toml');
  const quickCap = byPath.get('apps/desktop/src-tauri/capabilities/quick.json');
  const workbenchCap = byPath.get('apps/desktop/src-tauri/capabilities/workbench.json');

  if (!buildRs && !ipcRs) return [];

  const problems = [];
  for (const [name, content] of [
    ['docs/02_ARCHITECTURE_AND_CONTRACTS.md', doc],
    ['apps/desktop/src-tauri/build.rs', buildRs],
    ['apps/desktop/src-tauri/src/ipc/mod.rs', ipcRs],
    ['apps/desktop/src-tauri/permissions/quick.toml', quickToml],
    ['apps/desktop/src-tauri/permissions/workbench.toml', workbenchToml],
    ['apps/desktop/src-tauri/capabilities/quick.json', quickCap],
    ['apps/desktop/src-tauri/capabilities/workbench.json', workbenchCap],
  ]) {
    if (!content) problems.push(`${name} missing for IPC command check`);
  }
  if (problems.length > 0) return problems;

  const docSection = /### 4\.1 명령([\s\S]*?)### 4\.2/.exec(doc)?.[1] ?? '';
  const docQuick = new Set();
  const docWorkbench = new Set();
  const docAll = new Set();
  for (const line of docSection.split('\n')) {
    if (!line.startsWith('| `')) continue;
    const cols = line.split('|').map((c) => c.trim());
    const cmdCell = cols[1] ?? '';
    const windowCell = cols[2] ?? '';
    const names = [...cmdCell.matchAll(/`([a-z][a-z0-9_]+)`/g)].map((m) => m[1]);
    for (const name of names) {
      docAll.add(name);
      if (windowCell === '공통' || windowCell === 'quick') docQuick.add(name);
      if (windowCell === '공통' || windowCell === 'workbench') docWorkbench.add(name);
    }
  }

  const buildBlock = /const COMMANDS:\s*&\[&str\]\s*=\s*&\[([\s\S]*?)\];/.exec(buildRs)?.[1] ?? '';
  const buildSet = new Set([...buildBlock.matchAll(/"([a-z][a-z0-9_]+)"/g)].map((m) => m[1]));

  const handlerBlock = /tauri::generate_handler!\[([\s\S]*?)\]/.exec(ipcRs)?.[1] ?? '';
  const handlerSet = new Set([...handlerBlock.matchAll(/\b([a-z][a-z0-9_]+)\b/g)].map((m) => m[1]));

  const parsePermToml = (text) =>
    new Set([...text.matchAll(/"allow-([a-z][a-z0-9-]+)"/g)].map((m) => m[1].replaceAll('-', '_')));
  const quickSet = parsePermToml(quickToml);
  const workbenchSet = parsePermToml(workbenchToml);

  const compare = (label, actual, expected) => {
    for (const name of expected) {
      if (!actual.has(name)) problems.push(`${label} missing command ${name}`);
    }
    for (const name of actual) {
      if (!expected.has(name)) problems.push(`${label} unexpected command ${name}`);
    }
  };

  compare('build.rs', buildSet, docAll);
  compare('invoke_handler', handlerSet, docAll);
  compare('permissions/quick.toml', quickSet, docQuick);
  compare('permissions/workbench.toml', workbenchSet, docWorkbench);

  for (const [name, raw] of [
    ['capabilities/quick.json', quickCap],
    ['capabilities/workbench.json', workbenchCap],
  ]) {
    if (/"(?:fs|shell|http|dialog|opener|autostart|core:window):/.test(raw)) {
      problems.push(`${name} grants forbidden WebView plugin permission`);
    }
  }

  return problems;
}

export function checkI18nCatalogs(files) {
  const locales = ['en', 'zh', 'ja', 'ko'];
  const entries = locales.map((loc) => [
    loc,
    files.find(({ file }) => file === `packages/core/src/i18n/${loc}.ts`)?.text,
  ]);
  if (entries.every(([, text]) => !text)) return [];

  const problems = [];
  const keySets = new Map();
  for (const [loc, text] of entries) {
    if (!text) {
      problems.push(`packages/core/src/i18n/${loc}.ts missing`);
      continue;
    }
    const body =
      /export const \w+(?::\s*\w+)?\s*=\s*\{([\s\S]*?)\}(?:\s*as const)?;/m.exec(text)?.[1] ?? '';
    const keys = new Set([...body.matchAll(/^\s*([A-Za-z][A-Za-z0-9_]*)\s*:/gm)].map((m) => m[1]));
    keySets.set(loc, keys);
  }
  const base = keySets.get('en');
  if (!base) return problems;
  for (const [loc, keys] of keySets) {
    if (loc === 'en') continue;
    for (const key of base) {
      if (!keys.has(key)) problems.push(`packages/core/src/i18n/${loc}.ts missing key ${key}`);
    }
    for (const key of keys) {
      if (!base.has(key)) problems.push(`packages/core/src/i18n/${loc}.ts extra key ${key}`);
    }
  }
  return problems;
}

export function checkFiles(root) {
  const files = readRepoFiles(root);
  return [
    ...checkPrivateData(files),
    ...checkEncoding(files),
    ...checkShellUse(files),
    ...checkDocs(files, (file) => existsSync(path.join(root, file))),
    ...checkIpcCommands(files),
    ...checkI18nCatalogs(files),
  ];
}
