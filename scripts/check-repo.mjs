import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { checkCoreTree, checkFiles } from './lib/repo-checks.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const tree = execFileSync(
  'cargo',
  [
    'tree',
    '--locked',
    '--package=ask2clip-core',
    '--edges=normal,build,dev',
    '--target=all',
    '--prefix=none',
  ],
  { cwd: root, encoding: 'utf8' },
);

const problems = [...checkFiles(root), ...checkCoreTree(tree)];
for (const problem of problems) console.error(problem);
console.log(`check-repo: ${problems.length} problem(s)`);
process.exitCode = problems.length ? 1 : 0;
