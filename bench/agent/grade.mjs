// Run Playwright in `dir` and classify every result with the Rust binary (`redshot classify -`).
import path from 'node:path';
import { spawnSync } from 'node:child_process';
const bin = path.resolve(path.dirname(new URL(import.meta.url).pathname), '../../target/release/redshot');
const run = (cmd, args, opts) => spawnSync(cmd, args, { encoding: 'utf8', maxBuffer: 64 << 20, ...opts });
if (run(bin, ['help']).error) throw new Error('build first: cargo build --release');
export function playwrightRuns(dir, files, expected, observed) {
  const report = run('npx', ['playwright', 'test', ...files, '--reporter=json', '--retries=0'], { cwd: dir }).stdout;
  const res = run(bin, ['classify', '-', '--expected', expected, ...(observed ? ['--observed', observed] : [])], { input: report });
  if (res.status !== 0) throw new Error(res.stderr);
  return JSON.parse(res.stdout).runs; // [{ title, status, expectedStatus, kind, why, received }]
}
