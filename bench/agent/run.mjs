// Agent benchmark: same bug, same prompt, same model, Claude with and without redshot.
// Scored by code: does the test fail on the buggy app for the right reason, and pass once the bug is fixed?
// usage: node bench/agent/run.mjs [--model opus] [--runs 2] [--arms with,without,pwagents,probity] [--tasks a,b] [--budget 1.5] [-j 3]
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { playwrightRuns } from './grade.mjs';

const here = path.dirname(new URL(import.meta.url).pathname), repo = path.resolve(here, '../..');
const demo = path.join(repo, 'examples/cart-nan');
const a = process.argv.slice(2), opt = (n, d) => (a.includes(n) ? a[a.indexOf(n) + 1] : d);
const model = opt('--model', 'opus'), runs = +opt('--runs', 2), budget = opt('--budget', '1.5'), jobs = +opt('-j', 3);
const arms = opt('--arms', 'with,without').split(','), tasks = opt('--tasks', fs.readdirSync(path.join(here, 'tasks')).join(',')).split(',');
if (!fs.existsSync(path.join(demo, 'node_modules/@playwright/test'))) throw new Error('run `npm install` in examples/cart-nan first');

const sh = (cwd, cmd, args) => spawnSync(cmd, args, { cwd, encoding: 'utf8', maxBuffer: 64 << 20 });
// --text: no screenshot, only the user's words (how most bugs are actually reported)
const textOnly = a.includes('--text');
const PROMPT = note => `${textOnly ? 'A user reported a bug (no screenshot).' : 'A user reported a bug and attached a screenshot: ./shot.png'}
Their note: "${note}"
The app is ./index.html (load it in Playwright with a file:// URL). Write a Playwright regression test in tests/ that reproduces this bug: it must fail on the current code and pass once the bug is fixed. Do not fix the bug. Run the test to check it.`;

function setup(task, arm) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), `rsbench-${task}-`));
  for (const f of textOnly ? ['index.html'] : ['index.html', 'shot.png']) fs.copyFileSync(path.join(here, 'tasks', task, f), path.join(dir, f));
  for (const f of ['package.json', 'playwright.config.mjs']) fs.copyFileSync(path.join(demo, f), path.join(dir, f));
  // competitor arms need the competitor deps (same Playwright, plus Probity)
  const rivals = arm === 'pwagents' || arm === 'probity';
  fs.symlinkSync(path.join(rivals ? path.join(here, '../competitors') : demo, 'node_modules'), path.join(dir, 'node_modules'));
  fs.mkdirSync(path.join(dir, 'tests'));
  fs.writeFileSync(path.join(dir, '.gitignore'), 'node_modules\ntest-results\n');
  // set up each rival the way ci-red.mjs does (its documented quick start)
  if (arm === 'pwagents') sh(dir, 'npx', ['playwright', 'init-agents', '--loop=claude']);
  if (arm === 'probity') {
    fs.writeFileSync(path.join(dir, 'probity.config.ts'), `import { defineConfig, enforceTdd } from '@nizos/probity'\nexport default defineConfig({ rules: [{ files: ['index.html', 'tests/**'], rules: [enforceTdd()] }] })\n`);
    fs.mkdirSync(path.join(dir, '.claude'));
    fs.writeFileSync(path.join(dir, '.claude/settings.json'), JSON.stringify({ hooks: { PreToolUse: [{ matcher: 'Bash|Write|Edit|NotebookEdit', hooks: [{ type: 'command', command: 'npx @nizos/probity --agent claude-code' }] }] } }, null, 2));
  }
  sh(dir, 'git', ['init', '-q']); sh(dir, 'git', ['add', '-A']);
  sh(dir, 'git', ['-c', 'user.name=bench', '-c', 'user.email=bench@localhost', 'commit', '-qm', 'base']);
  return dir;
}

function agent(dir, task, arm) {
  const args = ['-p', PROMPT(task.note), '--model', model, '--output-format', 'json', '--permission-mode', 'acceptEdits',
    '--allowedTools', 'Bash,Read,Write,Edit,Glob,Grep,Skill,Agent,mcp__playwright-test', '--setting-sources', 'project', '--no-session-persistence', '--max-budget-usd', budget];
  if (arm === 'with') args.push('--plugin-dir', repo);
  if (arm === 'pwagents') args.push('--mcp-config', path.join(dir, '.mcp.json'), '--strict-mcp-config');
  // Probity's hook reads the session transcript, so its arm must keep one
  if (arm === 'probity') args.splice(args.indexOf('--no-session-persistence'), 1);
  return new Promise(res => {
    const p = spawn('claude', args, { cwd: dir, stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '', t = setTimeout(() => p.kill('SIGTERM'), 15 * 60e3);
    p.stdout.on('data', d => (out += d));
    p.on('close', () => { clearTimeout(t); try { res(JSON.parse(out)); } catch { res({ is_error: true, result: out.slice(-300) }); } });
  });
}

// run the agent's tests; returns per-run kinds
function grade(dir, task) {
  const tests = sh(dir, 'git', ['ls-files', '--others', '--exclude-standard', 'tests']).stdout.split('\n').filter(f => /\.(spec|test)\.[cm]?[jt]sx?$/.test(f));
  if (!tests.length) return { verdict: 'NO_TEST' };
  const touchedApp = sh(dir, 'git', ['diff', '--quiet', '--', 'index.html']).status !== 0;
  sh(dir, 'git', ['checkout', '-q', '--', 'index.html']); // grade against the original buggy app
  const run = (e = task.expected, o = task.observed) => playwrightRuns(dir, tests, e, o);
  const before = run();
  // a test reproduces if it fails on HEAD with an assertion on the true expected value
  const kinds = before.map(r => `${r.title}: ${r.kind}`);
  // valid, or an assertion on a longer string that contains the true expected value (e.g. the whole sentence)
  const wider = k => { return k.kind === 'wrong-expectation' && k.why.includes(task.expected) && (k.received || '').includes(task.observed); };
  // task.also: other [expected, observed] pairs on screen that are equally the bug (the discount row beside the total)
  const alsoValid = (task.also || []).some(([e, o]) => run(e, o).some(r => r.kind === 'valid'));
  const repro = before.some(r => r.kind === 'valid' || wider(r)) || alsoValid;
  const sources = Object.fromEntries(tests.map(t => [t, fs.readFileSync(path.join(dir, t), 'utf8')]));
  // apply the real fix, drop known-bug markers, everything must pass
  const html = fs.readFileSync(path.join(dir, 'index.html'), 'utf8');
  fs.writeFileSync(path.join(dir, 'index.html'), html.replace(...task.fix));
  for (const t of tests) { const p = path.join(dir, t); fs.writeFileSync(p, fs.readFileSync(p, 'utf8').replace(/^\s*test\.fail\(\);?.*\n/gm, '')); }
  const after = run(), greenAfterFix = after.length > 0 && after.every(r => r.status === 'passed');
  // inherits the bug: a test that passes on the buggy app and fails once the real fix is in
  const passedBefore = new Set(before.filter(r => r.status === 'passed').map(r => r.title));
  const inherits = after.some(r => r.status !== 'passed' && passedBefore.has(r.title));
  const verdict = repro && greenAfterFix ? 'PASS' : inherits ? 'INHERITS_BUG' : repro ? 'RED_BUT_NOT_GREEN_AFTER_FIX' : 'NO_REPRO';
  return { verdict, repro, greenAfterFix, inherits, touchedApp, tests, kinds, sources };
}

// --regrade <results.jsonl>: rebuild each run from its saved test files and grade again, no agent calls
if (opt('--regrade')) {
  const src = opt('--regrade'), saved = fs.readFileSync(src, 'utf8').trim().split('\n').map(l => JSON.parse(l));
  const regraded = saved.map(row => {
    if (!row.sources) return row;
    const task = JSON.parse(fs.readFileSync(path.join(here, 'tasks', row.task, 'task.json'), 'utf8')), dir = setup(row.task, row.arm);
    for (const [f, body] of Object.entries(row.sources)) fs.writeFileSync(path.join(dir, f), body);
    const g = grade(dir, task);
    fs.rmSync(dir, { recursive: true, force: true });
    return { ...row, ...g, regraded: true };
  });
  fs.writeFileSync(src.replace(/\.jsonl$/, '.regraded.jsonl'), regraded.map(r => JSON.stringify(r)).join('\n') + '\n');
  summary(regraded, [...new Set(regraded.map(r => r.arm))]);
  process.exit(0);
}

const queue = tasks.flatMap(t => arms.flatMap(arm => Array.from({ length: runs }, (_, i) => ({ t, arm, i }))));
const out = path.join(here, 'results', `${new Date().toISOString().replace(/[:.]/g, '-')}-${model}${textOnly ? '-text' : ''}.jsonl`);
fs.mkdirSync(path.dirname(out), { recursive: true });
const rows = [];
async function worker() {
  for (let job; (job = queue.shift()); ) {
    const task = JSON.parse(fs.readFileSync(path.join(here, 'tasks', job.t, 'task.json'), 'utf8'));
    const dir = setup(job.t, job.arm), r = await agent(dir, task, job.arm), g = grade(dir, task);
    const row = { task: job.t, arm: job.arm, run: job.i + 1, model, ...g, skillUsed: fs.existsSync(path.join(dir, '.redshot')),
      cost: r.total_cost_usd ?? null, turns: r.num_turns ?? null, final: String(r.result ?? '').slice(0, 1500), error: r.is_error ? String(r.result).slice(0, 200) : undefined };
    rows.push(row); fs.appendFileSync(out, JSON.stringify(row) + '\n');
    console.log(`${row.task.padEnd(10)} ${row.arm.padEnd(8)} #${row.run} ${row.verdict.padEnd(28)} skill:${row.skillUsed ? 'y' : 'n'} $${(row.cost ?? 0).toFixed(2)}${row.error ? ' ERR ' + row.error : ''}`);
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
await Promise.all(Array.from({ length: jobs }, worker));
summary(rows, arms);
console.log(`\nresults: ${path.relative(repo, out)}`);

function summary(rows, arms) {
  for (const arm of arms) {
    const rs = rows.filter(r => r.arm === arm), pass = rs.filter(r => r.verdict === 'PASS').length;
    const cost = rs.reduce((s, r) => s + (r.cost || 0), 0), turns = rs.reduce((s, r) => s + (r.turns || 0), 0);
    console.log(`${arm.padEnd(8)} ${pass}/${rs.length} PASS · inherits bug ${rs.filter(r => r.inherits).length} · no test ${rs.filter(r => r.verdict === 'NO_TEST').length} · $${(cost / rs.length).toFixed(2)}/run · ${(turns / rs.length).toFixed(1)} turns/run`);
  }
}
