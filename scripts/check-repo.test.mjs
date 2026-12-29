import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { expect, test } from 'vitest';
import {
  checkCoreTree,
  checkDocs,
  checkEncoding,
  checkFiles,
  checkGeneratedTypes,
  checkI18nCatalogs,
  checkIpcCommands,
  checkPrivateData,
  checkShellUse,
} from './lib/repo-checks.mjs';

const join = (...parts) => parts.join('');
const one = (file, text) => [{ file, text }];

test.each([
  ['Windows path', join('C:', '\\Users\\', 'alice\\clip')],
  ['escaped Windows path', join('"C:', '\\\\Users\\\\', 'alice"')],
  ['forward-slash Windows path', join('D:', '/Users/', 'alice')],
  ['non-ASCII user name', join('C:', '\\Users\\', '홍길동')],
  ['macOS path', join('see /', 'Users/', 'alice/Movies')],
  ['Linux path', join('"/', 'home/', 'alice"')],
  ['Git Bash path', join('/c', '/Users/', 'alice')],
  ['API key', join('sk', '-', 'a'.repeat(24))],
  ['GitHub token', join('gh', 'p_', 'a'.repeat(36))],
  ['private key', join('-----BEGIN RSA ', 'PRIVATE KEY-----')],
])('private data: finds %s', (_name, sample) => {
  const problems = checkPrivateData(one('docs/a.md', `ok\n${sample}\n`));
  expect(problems).toHaveLength(1);
  expect(problems[0]).toMatch(/^docs\/a\.md:2 /);
  expect(problems[0]).not.toContain('alice');
});

test.each([
  '.env',
  '.env.local',
  'x/my_cookies.txt',
  'a.sqlite',
  'a.log',
  'clip.MP4',
  'docs/a.srt',
  'id.pem',
])('private data: rejects file %s', (file) => {
  expect(checkPrivateData(one(file, ''))).toEqual([`${file} forbidden file type`]);
});

test.each([
  ['.env.example', ''],
  ['tests/fixtures/subs/a.vtt', ''],
  ['docs/a.md', 'C:\\Users\\<name>\\x, /home/<name>, https://example.com/home/alice, task-list'],
])('private data: allows %s', (file, text) => {
  expect(checkPrivateData(one(file, text))).toEqual([]);
});

test('encoding: finds what is left of a broken character', () => {
  const broken = String.fromCharCode(0xfffd);
  expect(checkEncoding(one('a.tsx', `ok ×\n<b>${broken}${broken}</b>\n`))).toEqual([
    'a.tsx:2 broken character',
  ]);
});

test.each([
  ['a.rs', join('Command::new("', 'cmd")\n  .arg("/C")')],
  ['a.rs', join('Command::new("/bin/', 'sh")')],
  ['a.ps1', join('cm', 'd /c dir')],
  ['a.ts', join("'sh", " -c ls'")],
  ['a.mjs', join('power', 'shell.exe -NoProfile -Command ls')],
  ['a.mjs', join('spawn(tool, args, { shell', ': true })')],
  ['a.mjs', join('spawn(tool, args, { shell', ': isWindows })')],
  ['a.mjs', join('exec', 'Sync(command)')],
  ['a.mjs', join('import {\n  ex', "ec,\n} from 'node:child_process'")],
  ['a.mjs', join('import * as cp', " from 'child_process'")],
])('shell use: finds a bad sample in %s', (file, text) => {
  expect(checkShellUse(one(file, text))).not.toEqual([]);
});

test.each([
  ['a.mjs', "import { execFileSync } from 'node:child_process';\nexecFileSync('git', ['status']);"],
  ['a.ts', 'const match = /x/.exec(line); spawn(tool, args, { shell: false });'],
  ['a.rs', 'Command::new(tool_path).args(["-version"])'],
  ['a.md', join('Never run cmd', ' /c.')],
])('shell use: allows a good sample in %s', (file, text) => {
  expect(checkShellUse(one(file, text))).toEqual([]);
});

test('core tree: finds tauri and fails on unreadable output', () => {
  const head = 'ask2clip-core v0.1.0 (crates/core)\nserde v1.0.0\n';
  expect(checkCoreTree(head)).toEqual([]);
  expect(checkCoreTree(`${head}tauri v2.0.0\ntauri-utils v2.0.0\n`)).toHaveLength(2);
  expect(checkCoreTree('')).toHaveLength(1);
});

test('docs: finds broken links and missing sections', () => {
  const files = [
    { file: 'docs/01_A.md', text: '## 1. One\n### 1.1 Sub\nsee §1.1, 문서 02 §3 and [b](02_B.md)' },
    {
      file: 'docs/02_B.md',
      text: '## 3. Three\nsee 01 §1·§9 and §4\n[x](gone.md) [y](https://e.com)',
    },
  ];
  expect(checkDocs(files, (file) => files.some((entry) => entry.file === file))).toEqual([
    'docs/02_B.md:2 missing section 01 §9',
    'docs/02_B.md:2 missing section 02 §4',
    'docs/02_B.md:3 broken link gone.md',
  ]);
});

test('scans tracked and new files of a real Git repository, but not ignored ones', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'ask2clip-check-'));
  try {
    const homePath = join('C:', '\\Users\\', 'alice');
    execFileSync('git', ['init', '--quiet'], { cwd: root });
    mkdirSync(path.join(root, 'src'));
    writeFileSync(path.join(root, '.gitignore'), 'ignored.txt\n');
    writeFileSync(path.join(root, 'ignored.txt'), homePath);
    writeFileSync(path.join(root, 'tracked.txt'), homePath);
    execFileSync('git', ['add', 'tracked.txt'], { cwd: root });
    writeFileSync(path.join(root, 'src', 'new.mjs'), join('spawn(a, b, { shell', ': true });'));
    expect(checkFiles(root).sort()).toEqual([
      'src/new.mjs:1 shell option',
      'tracked.txt:1 Windows home path',
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test.each([
  ['current', 'test result: ok. 1 passed; 0 failed; 0 ignored', 0],
  ['out of date', 'test result: FAILED. 0 passed; 1 failed; 0 ignored', 1],
  ['test was renamed', 'test result: ok. 0 passed; 0 failed; 0 ignored', 1],
  ['did not build', '', 1],
])('generated types: %s', (_name, output, problems) => {
  expect(checkGeneratedTypes(output)).toHaveLength(problems);
});

test('ipc commands: catches missing, extra, wrong-window, and forbidden capability permissions', () => {
  const base = [
    {
      file: 'docs/02_ARCHITECTURE_AND_CONTRACTS.md',
      text: [
        '### 4.1 명령',
        '| 명령 | 호출 창 | 입력 | 비고 |',
        '| --- | --- | --- | --- |',
        '| `app_boot` | 공통 | | |',
        '| `quick_only` | quick | | |',
        '| `wb_only` | workbench | | |',
        '### 4.2 이벤트',
      ].join('\n'),
    },
    {
      file: 'apps/desktop/src-tauri/build.rs',
      text: 'const COMMANDS: &[&str] = &["app_boot", "quick_only", "wb_only"];',
    },
    {
      file: 'apps/desktop/src-tauri/src/ipc/mod.rs',
      text: 'tauri::generate_handler![app_boot, quick_only, wb_only]',
    },
    {
      file: 'apps/desktop/src-tauri/permissions/quick.toml',
      text: 'permissions = ["allow-app-boot", "allow-quick-only"]',
    },
    {
      file: 'apps/desktop/src-tauri/permissions/workbench.toml',
      text: 'permissions = ["allow-app-boot", "allow-wb-only"]',
    },
    {
      file: 'apps/desktop/src-tauri/capabilities/quick.json',
      text: '{"permissions":["core:event:default","quick-clip-commands"]}',
    },
    {
      file: 'apps/desktop/src-tauri/capabilities/workbench.json',
      text: '{"permissions":["core:event:default","workbench-commands"]}',
    },
  ];
  expect(checkIpcCommands(base)).toEqual([]);

  const broken = base.map((entry) =>
    entry.file.endsWith('quick.toml')
      ? { ...entry, text: 'permissions = ["allow-app-boot", "allow-wb-only"]' }
      : entry.file.endsWith('quick.json')
        ? { ...entry, text: '{"permissions":["fs:default","quick-clip-commands"]}' }
        : entry,
  );
  expect(checkIpcCommands(broken).sort()).toEqual([
    'capabilities/quick.json grants forbidden WebView plugin permission',
    'permissions/quick.toml missing command quick_only',
    'permissions/quick.toml unexpected command wb_only',
  ]);
});

test('i18n catalogs: catches missing and extra locale keys', () => {
  const valid = ['en', 'zh', 'ja', 'ko'].map((loc) => ({
    file: `packages/core/src/i18n/${loc}.ts`,
    text: `export const ${loc} = {\n  hello: 'hi',\n  bye: 'bye',\n};`,
  }));
  expect(checkI18nCatalogs(valid)).toEqual([]);

  const broken = valid.map((entry) =>
    entry.file.endsWith('ko.ts')
      ? { ...entry, text: "export const ko = {\n  hello: '안녕',\n  extra: 'x',\n};" }
      : entry,
  );
  expect(checkI18nCatalogs(broken)).toEqual([
    'packages/core/src/i18n/ko.ts missing key bye',
    'packages/core/src/i18n/ko.ts extra key extra',
  ]);
});
