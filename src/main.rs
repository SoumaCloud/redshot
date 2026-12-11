//! redshot: bug report → red Playwright test the agent can't fake.
//! Commands: new, observe, login, freeze, run, verify, unlock, status, hook, classify.
use redshot::{classify::classify, command, guard};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::time::{Duration, Instant};
use std::sync::LazyLock;

static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*(test\.fail\(\);?[ \t]*//|@pytest\.mark\.xfail\(strict=True\)[ \t]*#)[ \t]*redshot.*\n?").unwrap());

fn die(msg: impl AsRef<str>, code: i32) -> ! { eprintln!("{}", msg.as_ref()); exit(code) }
/// env:NAME is replaced from the environment, so passwords and tokens never sit in the case files.
fn expand(v: &str) -> String {
    Regex::new(r"env:([A-Za-z_][A-Za-z0-9_]*)").unwrap().replace_all(v, |m: &regex::Captures| {
        std::env::var(&m[1]).unwrap_or_else(|_| die(format!("redshot: env:{} is not set", &m[1]), 1))
    }).into_owned()
}
/// The frozen expectation as shown to the user: "$42.00", or not "$NaN" for a symptom-only spec.
/// Code the test may not contain: the case's frozen `Forbid:` lines plus the project's .redshot/forbid.txt
/// (which the agent can't edit). Checked in the test, every conftest.py above it, and the project files they
/// import (Python modules, relative JS/TS imports), so a helper can't smuggle the mock in. Returns "<file> uses `<text>`".
// shortcut: literal substrings, static imports only; dynamic imports (importlib, require(variable)) are not followed.
fn forbidden(root: &Path, s: &Value, test: &Path) -> Option<String> {
    let mut rules: Vec<String> = s["forbid"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
    rules.extend(fs::read_to_string(root.join(".redshot/forbid.txt")).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from));
    if rules.is_empty() { return None }
    let root = &fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let test = if test.is_absolute() { test.to_path_buf() } else { root.join(test) };
    let test = fs::canonicalize(&test).unwrap_or(test);
    let mut todo = vec![test.clone()];
    let mut d = test.parent();
    while let Some(dir) = d.filter(|d| d.starts_with(root)) { todo.push(dir.join("conftest.py")); d = dir.parent(); }
    let py = Regex::new(r"(?m)^\s*(?:from\s+(\.*[\w.]*)\s+import\s+\(?\s*([\w\s,]+)|import\s+([\w.]+(?:\s*,\s*[\w.]+)*))").unwrap();
    let js = Regex::new(r#"(?:\bfrom|\bimport|require\()\s*\(?\s*['"](\.{1,2}/[^'"]+)['"]"#).unwrap();
    let mut seen = HashSet::new();
    while let Some(f) = todo.pop() {
        if seen.len() > 500 || !seen.insert(f.clone()) { continue }
        let Ok(code) = fs::read_to_string(&f) else { continue };
        if let Some(r) = rules.iter().find(|r| code.contains(r.as_str())) { return Some(format!("{} uses `{r}`", f.strip_prefix(root).unwrap_or(&f).display())) }
        let dir = f.parent().unwrap_or(root).to_path_buf();
        let mut cands: Vec<PathBuf> = vec![];
        if f.extension().is_some_and(|e| e == "py") {
            for m in py.captures_iter(&code) {
                // `from pkg import a, b` may name submodules: try pkg/a too
                let names: Vec<&str> = m.get(2).map(|n| n.as_str().split([',', '\n']).map(|x| x.split_whitespace().next().unwrap_or("")).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
                let mods: Vec<String> = match (m.get(1), m.get(3)) {
                    (Some(rel), _) => {
                        let dots = rel.as_str().chars().take_while(|c| *c == '.').count();
                        let name = rel.as_str()[dots..].replace('.', "/");
                        let with = |n: &str| names.iter().map(|x| if n.is_empty() { x.to_string() } else { format!("{n}/{x}") }).chain([n.to_string()]).collect::<Vec<_>>();
                        if dots == 0 { with(&name) } else {
                            let base = (1..dots).fold(dir.clone(), |b, _| b.parent().map(Path::to_path_buf).unwrap_or(b));
                            for n in with(&name) {
                                let p = if n.is_empty() { base.join("__init__") } else { base.join(&n) };
                                cands.extend([p.with_extension("py"), p.join("__init__.py")]);
                            }
                            continue;
                        }
                    }
                    (None, Some(list)) => list.as_str().split(',').map(|x| x.trim().replace('.', "/")).collect(),
                    _ => continue,
                };
                for name in mods.iter().filter(|n| !n.is_empty()) {
                    for base in [root.to_path_buf(), root.join("src"), dir.clone()] {
                        cands.extend([base.join(format!("{name}.py")), base.join(name).join("__init__.py")]);
                    }
                }
            }
        } else {
            for m in js.captures_iter(&code) {
                let p = dir.join(&m[1]);
                cands.push(p.clone());
                cands.extend(["js", "mjs", "cjs", "ts", "mts", "tsx"].iter().flat_map(|e| [PathBuf::from(format!("{}.{e}", p.display())), p.join(format!("index.{e}"))]));
            }
        }
        for c in cands {
            let Ok(c) = fs::canonicalize(&c) else { continue };
            let skip = c.components().any(|x| matches!(x.as_os_str().to_str(), Some("node_modules" | ".venv" | "venv" | "site-packages" | ".redshot")));
            if c.starts_with(root) && c.is_file() && !skip { todo.push(c) }
        }
    }
    None
}

fn shown(s: &Value) -> String {
    match s["expected"].as_str() { Some(e) => format!("\"{e}\""), None => format!("not \"{}\"", s["observed"].as_str().unwrap_or("")) }
}

fn sha(f: &Path) -> String {
    let bytes = fs::read(f).unwrap_or_else(|e| die(format!("redshot: can't read {}: {e}", f.display()), 1));
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}
fn find_root(from: &Path) -> Option<PathBuf> {
    let mut d = fs::canonicalize(from).unwrap_or_else(|_| from.to_path_buf());
    loop {
        if d.join(".redshot").is_dir() { return Some(d); }
        if !d.pop() { return None; }
    }
}
fn read_json(f: &Path) -> Result<Option<Value>, String> {
    match fs::read_to_string(f) {
        Ok(s) => serde_json::from_str(&s).map(Some).map_err(|e| format!("{}: {e}", f.display())),
        Err(_) => Ok(None),
    }
}
fn write_json(f: &Path, v: &Value) {
    fs::create_dir_all(f.parent().unwrap()).ok();
    fs::write(f, serde_json::to_string_pretty(v).unwrap() + "\n").unwrap_or_else(|e| die(format!("redshot: can't write {}: {e}", f.display()), 1));
}

struct Ctx { root: PathBuf, dir: PathBuf }
impl Ctx {
    fn new(root: PathBuf) -> Self { let dir = root.join(".redshot"); Ctx { root, dir } }
    fn here() -> Self { let cwd = std::env::current_dir().unwrap(); Ctx::new(find_root(&cwd).unwrap_or(cwd)) }
    fn case_dir(&self, id: &str) -> PathBuf { self.dir.join("cases").join(id) }
    fn rel(&self, p: &Path) -> String {
        let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap().join(p) };
        let abs = fs::canonicalize(&abs).unwrap_or(abs);
        abs.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| abs.to_string_lossy().into())
    }
    fn state(&self, id: &str) -> Value {
        match read_json(&self.case_dir(id).join("state.json")) {
            Ok(Some(v)) => v,
            Ok(None) => die(format!("redshot: no case \"{id}\". Run `redshot status`."), 1),
            Err(e) => die(format!("redshot: unreadable state {e}"), 1),
        }
    }
    fn save(&self, s: &Value) { write_json(&self.case_dir(s["id"].as_str().unwrap()).join("state.json"), s) }
    fn cases(&self) -> Result<Vec<Value>, String> {
        let Ok(entries) = fs::read_dir(self.dir.join("cases")) else { return Ok(vec![]) };
        let mut ids: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
        ids.sort();
        ids.iter().map(|id| Ok(read_json(&self.case_dir(id).join("state.json"))?.unwrap_or(json!({"id": id, "phase": "?"})))).collect()
    }
    fn locks(&self) -> Result<BTreeMap<String, Value>, String> {
        Ok(read_json(&self.dir.join("locks.json"))?.and_then(|v| v.as_object().cloned()).map(|m| m.into_iter().collect()).unwrap_or_default())
    }
    fn locks_or_die(&self) -> BTreeMap<String, Value> { self.locks().unwrap_or_else(|e| die(format!("redshot: unreadable {e}"), 1)) }
    fn save_locks(&self, l: &BTreeMap<String, Value>) { write_json(&self.dir.join("locks.json"), &json!(l)) }
}

// Shows a bug the way a user (or an API client) sees it: rendered page or HTTP response, never source files.
// argv[1] is a JSON config: {target, png, txt, root, method, data, headers, steps, auth, saveAuth}. Prints one JSON line: {mode, status, symptoms}.
const OBSERVE_JS: &str = r#"
const req = require('module').createRequire(process.cwd() + '/');
const fs = require('fs'), { pathToFileURL, fileURLToPath } = require('url');
const cfg = JSON.parse(process.argv[1]);
const fail = (m, code = 1) => { console.error('redshot observe: ' + m); process.exit(code); };
const one = s => String(s).split('\n')[0].slice(0, 200);
const url = /^https?:\/\//.test(cfg.target) ? cfg.target : pathToFileURL(cfg.target).href;
// an API answer: JSON at any status, or any non-HTML error body. A dev server serves source as JS/TS/plain text with 200, so those stay hidden.
function record(status, type, body) {
  const json = /[\/+]json\b/i.test(type);
  if (!json && status < 400) fail(cfg.target + ' is not an HTML page or a JSON API (' + (type || 'no content-type') + ')', 3);
  let pretty = body; if (json) { try { pretty = JSON.stringify(JSON.parse(body), null, 2); } catch {} }
  fs.writeFileSync(cfg.txt, 'HTTP ' + status + '\n' + pretty + '\n');
  console.log(JSON.stringify({ mode: 'api', status, symptoms: status >= 400 ? ['HTTP ' + status] : [] }));
}
// 2FA: `totp:<base32 secret>` becomes the current 6-digit code (RFC 6238, SHA-1, 30 s)
function totp(secret) {
  const bits = [...secret.replace(/[\s=]/g, '').toUpperCase()].map(c => {
    const v = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'.indexOf(c); if (v < 0) fail('totp: the secret is not base32'); return v.toString(2).padStart(5, '0');
  }).join('');
  const key = Buffer.from(bits.match(/.{8}/g).map(b => parseInt(b, 2)));
  const ctr = Buffer.alloc(8); ctr.writeBigUInt64BE(BigInt(Math.floor(Number(process.env.REDSHOT_TOTP_TIME || Date.now() / 1000) / 30))); // the env var is for tests
  const h = require('crypto').createHmac('sha1', key).update(ctr).digest(), o = h[19] & 15;
  return String((h.readUInt32BE(o) & 0x7fffffff) % 1e6).padStart(6, '0');
}
const value = v => v.startsWith('totp:') ? totp(v.slice(5)) : v;
(async () => {
  let pw; try { pw = req('@playwright/test'); } catch { pw = req('playwright'); }
  const storageState = cfg.auth || undefined; // the session `redshot login` saved
  if (cfg.method || cfg.data != null) {
    const headers = { ...cfg.headers };
    if (cfg.data != null && !Object.keys(headers).some(h => h.toLowerCase() === 'content-type')) headers['content-type'] = 'application/json';
    const api = await pw.request.newContext({ storageState });
    const r = await api.fetch(url, { method: cfg.method || 'GET', headers, data: cfg.data ?? undefined, failOnStatusCode: false });
    record(r.status(), r.headers()['content-type'] || '', await r.text());
    return api.dispose();
  }
  let b; try { b = await pw.chromium.launch(); } catch { b = await pw.chromium.launch({ channel: 'chrome' }); }
  try {
    const ctx = await b.newContext({ viewport: { width: 1280, height: 800 }, extraHTTPHeaders: cfg.headers, storageState });
    const symptoms = new Set();
    const watch = p => {
      p.on('console', m => { if (m.type() === 'error') symptoms.add('console error: ' + one(m.text())); });
      p.on('pageerror', e => symptoms.add('page error: ' + one(e.message)));
      p.on('response', r => { if (r.status() >= 400) symptoms.add('HTTP ' + r.status() + ' ' + r.request().method() + ' ' + r.url()); });
    };
    let page = await ctx.newPage();
    watch(page);
    // a sign-in pop-up (OAuth): steps continue in it, and go back to the opener when it closes
    ctx.on('page', p => { watch(p); const back = page; page = p; p.on('close', () => { if (page === p) page = back; }); });
    const res = await page.goto(url, { waitUntil: 'load' });
    const type = (res && res.headers()['content-type']) || '';
    if (url.startsWith('http') && !type.includes('text/html')) {
      if (cfg.steps.length) fail(cfg.target + ' is not an HTML page, so steps can\'t run on it', 3);
      return record(res.status(), type, await res.text());
    }
    // steps.txt: reach the screen like a user, by visible labels only
    const nav = async x => {
      const u = new URL(x, page.url());
      if (!/^(https?|file):$/.test(u.protocol)) fail('goto: only http(s) URLs and pages in this project');
      if (u.protocol === 'file:' && !fileURLToPath(u).startsWith(cfg.root + '/')) fail('goto: the page must be inside this project');
      await page.goto(u.href, { waitUntil: 'load' });
    };
    const click = x => page.getByRole('button', { name: x, exact: true }).or(page.getByRole('link', { name: x, exact: true })).or(page.getByText(x, { exact: true })).first();
    const field = x => page.getByLabel(x, { exact: true }).or(page.getByPlaceholder(x, { exact: true })).first();
    for (const [i, raw] of cfg.steps.entries()) {
      const line = raw.trim();
      if (!line || line.startsWith('#')) continue;
      const [, verb, rest] = line.match(/^(\S+)\s*(.*)$/);
      const shown = line.replace(/ = .*/, ' = …'); // never echo a typed value: it may be a password
      const kv = () => { const j = rest.indexOf(' = '); if (j < 0) fail('steps.txt line ' + (i + 1) + ': write "' + verb + ' <label> = <value>"'); return [rest.slice(0, j).trim(), rest.slice(j + 3)]; };
      const t = { timeout: 10000 };
      try {
        switch (verb.toLowerCase()) {
          case 'goto': await nav(rest); break;
          case 'click': {
            const pop = ctx.waitForEvent('page', { timeout: 750 }).catch(() => null);
            await click(rest).click(t).catch(e => { if (!/closed/i.test(e.message)) throw e; }); // a pop-up may close itself on submit
            const p = await pop; if (p) await p.waitForLoadState('load').catch(() => {});
            break;
          }
          case 'fill': { const [k, v] = kv(); await field(k).fill(value(v), t); break; }
          case 'select': { const [k, v] = kv(); await field(k).selectOption(v, t); break; }
          case 'press': await page.keyboard.press(rest); break;
          case 'wait': await page.waitForTimeout(Math.min(Number(rest) || 0, 10000)); break;
          default: fail('steps.txt line ' + (i + 1) + ': unknown step "' + verb + '". Use goto, click, fill, select, press or wait.');
        }
      } catch (e) { fail('steps.txt line ' + (i + 1) + ' (' + shown + ') failed: ' + one(e.message), 4); }
    }
    await page.waitForLoadState('load');
    await page.waitForTimeout(300);
    if (cfg.saveAuth) { await ctx.storageState({ path: cfg.saveAuth }); console.log(JSON.stringify({ mode: 'login', url: page.url() })); return; }
    const ct = await page.evaluate(() => document.contentType);
    if (ct !== 'text/html' && ct !== 'application/xhtml+xml') fail('the steps ended on ' + page.url() + ' (' + ct + '), not an HTML page', 3);
    await page.screenshot({ path: cfg.png, fullPage: true });
    const text = await page.evaluate(() => document.body ? document.body.innerText : '');
    fs.writeFileSync(cfg.txt, text);
    // text a correct page rarely shows: gives a vague report ("it's broken") something concrete to freeze
    for (const l of text.split('\n')) if (/\b(NaN|undefined|null|Infinity|Invalid Date)\b|\[object Object\]|something went wrong|\berror\b/i.test(l)) symptoms.add('on page: "' + l.trim().slice(0, 200) + '"');
    console.log(JSON.stringify({ mode: 'page', status: res ? res.status() : null, symptoms: [...symptoms].slice(0, 20) }));
  } finally { await b.close(); }
})().catch(e => fail(one(e.message) + (e.cause ? ' (' + one(e.cause.code || e.cause.message) + ')' : '')));
"#;

/// Checks a command against command::check, then runs it without a shell (env: values can't inject) in its own process group.
/// Returns (exit code, or None on timeout; stdout; stderr).
fn exec(cmd: &str, root: &Path, secs: u64) -> (Option<i32>, String, String) {
    use std::os::unix::process::CommandExt;
    let argv = command::split(cmd).and_then(|a| command::check(&a, root).map(|_| a)).unwrap_or_else(|e| die(e, 1));
    let argv: Vec<String> = argv.iter().map(|a| expand(a)).collect();
    // a program given as a path is relative to the project, not to wherever redshot was started
    let prog = if argv[0].contains('/') { root.join(&argv[0]).to_string_lossy().into_owned() } else { argv[0].clone() };
    let mut ch = Command::new(&prog).args(&argv[1..]).current_dir(root).process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .unwrap_or_else(|e| die(format!("redshot: can't run {}: {e}", argv[0]), 1));
    fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || { let mut v = Vec::new(); r.read_to_end(&mut v).ok(); String::from_utf8_lossy(&v).into_owned() })
    }
    let (out, err) = (drain(ch.stdout.take().unwrap()), drain(ch.stderr.take().unwrap()));
    let start = Instant::now();
    let code = loop {
        if let Some(st) = ch.try_wait().ok().flatten() { break Some(st.code().unwrap_or(-1)); }
        if start.elapsed() >= Duration::from_secs(secs) {
            Command::new("kill").args(["-9", &format!("-{}", ch.id())]).output().ok(); // the whole group, so no child keeps the pipes open
            ch.wait().ok();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    (code, out.join().unwrap_or_default(), err.join().unwrap_or_default())
}

// Opens a real browser for the user to sign in (CAPTCHA, 2FA, SSO pop-ups are theirs to pass), saving the session until they close it.
const LOGIN_JS: &str = r#"
const req = require('module').createRequire(process.cwd() + '/');
let pw; try { pw = req('@playwright/test'); } catch { pw = req('playwright'); }
const [target, out] = process.argv.slice(1);
(async () => {
  const headless = !!process.env.REDSHOT_HEADLESS; // tests only
  let b; try { b = await pw.chromium.launch({ headless }); } catch { b = await pw.chromium.launch({ headless, channel: 'chrome' }); }
  const ctx = await b.newContext();
  const page = await ctx.newPage();
  await page.goto(target);
  if (process.env.REDSHOT_LOGIN_TEST_CLOSE) setTimeout(() => page.close(), 1500); // tests: the same close event as the user shutting the tab
  const until = Date.now() + 1000 * Number(process.env.REDSHOT_LOGIN_SECONDS || 600);
  let saved = false;
  while (ctx.pages().length && Date.now() < until) {
    try { await ctx.storageState({ path: out }); saved = true; } catch {}
    await new Promise(r => setTimeout(r, 1000));
  }
  const open = ctx.pages().length > 0;
  await b.close().catch(() => {});
  console.log(saved ? (open ? 'timeout' : 'closed') : 'nothing');
})().catch(e => { console.error('redshot login: ' + e.message.split('\n')[0]); process.exit(1); });
"#;

/// The test runner for a file: pytest for .py, otherwise Playwright. `marked` runs only the known-bug tests.
fn runner(file: &str, marked: bool) -> Result<Value, String> {
    if file.ends_with(".py") { pytest(file, marked) } else { playwright(file) }
}

/// Python, so jobs in Python projects need no Node: pytest 3×, its JUnit XML reshaped into Playwright's report for the classifier.
fn pytest(file: &str, marked: bool) -> Result<Value, String> {
    let py = std::env::var("REDSHOT_PYTHON").ok()
        .or_else(|| [".venv/bin/python", "venv/bin/python"].iter().find(|p| Path::new(p).is_file()).map(|p| p.to_string()))
        .unwrap_or_else(|| "python3".into());
    let xml = std::env::temp_dir().join(format!("redshot-pytest-{}.xml", std::process::id()));
    let mut specs: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for _ in 0..3 {
        fs::remove_file(&xml).ok();
        let mut cmd = Command::new(&py);
        // --runxfail: report the real assertion of a known-bug test instead of "xfailed"
        cmd.args(["-m", "pytest", file, "-q", "-vv", "-p", "no:cacheprovider", "--runxfail", &format!("--junitxml={}", xml.display())]);
        if marked { cmd.args(["-m", "xfail"]); }
        let o = cmd.output().map_err(|e| format!("redshot: can't run {py}: {e}"))?;
        let Ok(text) = fs::read_to_string(&xml) else {
            return Err(format!("redshot: pytest produced no report (is pytest installed for {py}? set REDSHOT_PYTHON).\n{}", String::from_utf8_lossy(&o.stderr).chars().take(800).collect::<String>()));
        };
        for (name, status, message) in junit(&text) {
            specs.entry(name).or_default().push(json!({"status": status, "errors": [{"message": message}]}));
        }
    }
    fs::remove_file(&xml).ok();
    let expected = if marked { "failed" } else { "passed" };
    let specs: Vec<Value> = specs.into_iter().map(|(t, r)| json!({"title": t, "tests": [{"expectedStatus": expected, "results": r}]})).collect();
    Ok(json!({"suites": [{"specs": specs}]}))
}

/// (test name, passed|failed|skipped, message in Playwright's shape) for each JUnit <testcase>.
fn junit(xml: &str) -> Vec<(String, &'static str, String)> {
    let un = |s: &str| s.replace("&#10;", "\n").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&");
    let case = Regex::new(r#"(?s)<testcase\b[^>]*?\bname="([^"]*)"[^>]*?(/>|>(.*?)</testcase>)"#).unwrap();
    let fail = Regex::new(r#"<(failure|error)\b[^>]*?\bmessage="([^"]*)""#).unwrap();
    case.captures_iter(xml).map(|c| {
        let body = c.get(3).map_or("", |m| m.as_str());
        match fail.captures(body) {
            Some(f) => (un(&c[1]), "failed", py_assert(&un(&f[2]))),
            None if body.contains("<skipped") => (un(&c[1]), "skipped", String::new()),
            None => (un(&c[1]), "passed", String::new()),
        }
    }).collect()
}

/// pytest's `assert a == b` / `!=` / `in` / `not in` as the expect() message Playwright would print; anything else stays as is (RED_INVALID).
fn py_assert(msg: &str) -> String {
    let line = msg.lines().next().unwrap_or("");
    let Some(expr) = line.strip_prefix("AssertionError: assert ").or_else(|| line.strip_prefix("assert ")) else { return msg.to_string() };
    // split at the operator outside quotes
    let (mut q, mut esc) = (None, false);
    let b = expr.as_bytes();
    for i in 0..b.len() {
        let ch = b[i] as char;
        if esc { esc = false; continue }
        match (q, ch) {
            (Some(_), '\\') => esc = true,
            (Some(x), c) if c == x => q = None,
            (None, '\'' | '"') => q = Some(ch),
            (None, ' ') => for (op, m) in [(" == ", "toBe"), (" != ", "not.toBe"), (" not in ", "not.toContain"), (" in ", "toContain")] {
                if !expr[i..].starts_with(op) { continue }
                let (l, r) = (&expr[..i], &expr[i + op.len()..]);
                // `a == b`: a is what the code gave; `x in y`: x is what should be in y
                let (exp, rec) = if op.contains("in") { (l, r) } else { (r, l) };
                let neg = if m.starts_with("not.") { "not " } else { "" };
                return format!("Error: expect(received).{m}(expected)\n\nExpected: {neg}{exp}\nReceived: {rec}\n");
            },
            _ => {}
        }
    }
    msg.to_string()
}

// shortcut: Playwright and pytest; add Cypress/Vitest-browser runners when someone asks.
fn playwright(file: &str) -> Result<Value, String> {
    let o = Command::new("npx").args(["playwright", "test", file, "--reporter=json", "--retries=0", "--repeat-each=3"]).output()
        .map_err(|e| format!("redshot: can't run npx: {e}"))?;
    serde_json::from_slice(&o.stdout).map_err(|_| {
        let s = if o.stderr.is_empty() { &o.stdout } else { &o.stderr };
        format!("redshot: Playwright produced no JSON report.\n{}", String::from_utf8_lossy(&s[..s.len().min(800)]))
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let pos = |i: usize, usage: &str| args.get(i).filter(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| die(format!("usage: {usage}"), 1));
    let opt = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let flag = |n: &str| args.iter().any(|a| a == n);
    let now = || Command::new("date").arg("-u").arg("+%Y-%m-%dT%H:%M:%SZ").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();

    match cmd {
        "new" => {
            let usage = "redshot new <screenshot> [--note \"what the user said\"] [--id name]  (or: redshot new --note \"...\")";
            let note = opt("--note").filter(|n| !n.trim().is_empty());
            let img = match args.get(1).filter(|a| !a.starts_with("--")) { Some(i) => Some(i.clone()), None if note.is_some() => None, None => die(format!("usage: {usage}"), 1) };
            if let Some(i) = &img { if !Path::new(i).is_file() { die(format!("redshot: {i} not found"), 1) } }
            let c = Ctx::here();
            let stem = opt("--id").or_else(|| img.as_ref().map(|i| Path::new(i).file_stem().unwrap().to_string_lossy().into()))
                .unwrap_or_else(|| note.as_deref().unwrap_or("").split_whitespace().take(4).collect::<Vec<_>>().join("-"));
            let id = Regex::new("[^a-z0-9]+").unwrap().replace_all(&stem.to_lowercase(), "-").trim_matches('-').to_string();
            if id.is_empty() { die("redshot: pick a case name with --id (letters and digits).", 1) }
            if c.case_dir(&id).exists() { die(format!("redshot: case \"{id}\" exists. Pick another --id."), 1) }
            fs::create_dir_all(c.case_dir(&id)).unwrap();
            let artifact = match &img {
                Some(i) => {
                    let a = format!("artifact{}", Path::new(i).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
                    fs::copy(i, c.case_dir(&id).join(&a)).unwrap();
                    a
                }
                None => "report.md".to_string(),
            };
            if let Some(n) = &note { fs::write(c.case_dir(&id).join("report.md"), format!("# What the user said\n\n{n}\n")).unwrap(); }
            fs::write(c.case_dir(&id).join("spec.md"), format!("# {id}\n\nArtifact: {artifact}\nObserved: \"<exact text the screenshot shows>\"\nExpected: \"<exact text it should show>\"\n(Optional, one per line: Forbid: \"<code the test must not use>\", e.g. Forbid: \"mock.patch\" when the user says not to mock it)\n(If the screenshot can't show the right text, write instead: Expected: not \"<the Observed text>\")\n\nSteps:\n1. <how to reach the screen>\n")).unwrap();
            c.save(&json!({"id": id, "phase": "blind", "artifact": artifact, "created": now()}));
            let look = if img.is_some() { format!("Look at .redshot/cases/{id}/{artifact}") } else { format!("No screenshot: see the bug yourself with `redshot observe {id} <url or page.html>`, or for a job, playbook or script `redshot observe {id} --cmd '<how production runs it>'`") };
            println!("redshot: case {id} · blindfold on\n  1. {look}\n  2. Fill Observed/Expected/Steps in .redshot/cases/{id}/spec.md from what you saw and the user's words only\n  3. redshot freeze {id}");
        }
        "observe" => {
            // see the bug like a user while blindfolded: rendered page or HTTP response only, never source files
            let usage = "redshot observe <case> <http(s) URL | path/to/page.html> [--method POST] [--data '<body>'] [--header 'Name: value']… [--setup '<cmd>']\n       redshot observe <case> --cmd '<command>' [--setup '<cmd>'] [--timeout secs]";
            let c = Ctx::here();
            let s = c.state(&pos(1, usage));
            let id = s["id"].as_str().unwrap().to_string();
            if !matches!(s["phase"].as_str(), Some("blind" | "repro")) { die(format!("redshot: {id} is {}; observe is for before the test is locked.", s["phase"].as_str().unwrap_or("?")), 1) }
            let env = expand;
            let secs: u64 = opt("--timeout").map(|t| t.parse().unwrap_or_else(|_| die("redshot observe: --timeout takes seconds", 1))).unwrap_or(120);
            let cmd = opt("--cmd");
            if let Some(cm) = &cmd { command::split(cm).and_then(|a| command::check(&a, &c.root)).unwrap_or_else(|e| die(e, 1)); }
            // seed data or any other preparation, before the bug is looked at
            if let Some(shown) = opt("--setup") {
                let (code, o, e) = exec(&shown, &c.root, secs);
                if code != Some(0) {
                    let tail: String = format!("{o}{e}").chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
                    die(format!("redshot observe: setup `{shown}` {}\n{tail}", code.map_or(format!("timed out after {secs}s"), |c| format!("exited {c}"))), 1)
                }
            }
            let txt = c.case_dir(&id).join("observed.txt");
            if let Some(shown) = cmd {
                // a job or script with no HTTP surface: what it prints and how it exits is what a user sees
                if c.case_dir(&id).join("steps.txt").exists() { die("redshot observe: steps.txt is for pages; move it aside to observe a command.", 1) }
                fs::remove_file(c.case_dir(&id).join("observed.png")).ok();
                let (code, o, e) = exec(&shown, &c.root, secs);
                let status = code.map_or(format!("timed out after {secs}s"), |c| format!("exit {c}"));
                fs::write(&txt, format!("$ {shown}\n{status}\n--- stdout\n{o}\n--- stderr\n{e}\n")).unwrap();
                let mut symptoms: Vec<String> = if code == Some(0) { vec![] } else { vec![status.clone()] };
                let bad = Regex::new(r"(?i)\b(error|exception|traceback|panic(ked)?|fatal|failed|NaN|undefined)\b").unwrap();
                symptoms.extend(o.lines().chain(e.lines()).filter(|l| bad.is_match(l)).map(|l| format!("output: \"{}\"", l.trim().chars().take(200).collect::<String>())).take(20));
                let all = fs::read_to_string(&txt).unwrap_or_default();
                let cut: String = all.chars().take(2000).collect();
                let more = if all.chars().count() > 2000 { "\n…" } else { "" };
                let found = if symptoms.is_empty() { "\n---\nno symptom spotted (exit 0, no error lines)".to_string() } else { format!("\n---\npossible symptoms:\n  {}", symptoms.join("\n  ")) };
                println!("redshot: observed `{shown}` · {status}\n  output .redshot/cases/{id}/observed.txt\n---\n{cut}{more}{found}");
                return;
            }
            let target = pos(2, usage);
            let http = target.starts_with("http://") || target.starts_with("https://");
            let target = if http { target } else {
                let p = c.root.join(target.strip_prefix("file://").unwrap_or(&target));
                let html = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
                if !html { die("redshot observe: only http(s) URLs and .html pages. It shows what a user sees, not source files.", 1) }
                let Ok(abs) = fs::canonicalize(&p) else { die(format!("redshot observe: {} not found", p.display()), 1) };
                if !abs.starts_with(&c.root) { die("redshot observe: the page must be inside this project.", 1) }
                abs.to_string_lossy().into_owned()
            };
            let (method, data) = (opt("--method").map(|m| m.to_uppercase()), opt("--data").map(|d| env(&d)));
            if (method.is_some() || data.is_some()) && !http { die("redshot observe: --method and --data need an http(s) URL.", 1) }
            let mut headers = serde_json::Map::new();
            for w in args.windows(2).filter(|w| w[0] == "--header") {
                let Some((k, v)) = w[1].split_once(':') else { die("redshot observe: write --header 'Name: value'", 1) };
                headers.insert(k.trim().into(), env(v.trim()).into());
            }
            let steps_file = c.case_dir(&id).join("steps.txt");
            let steps: Vec<String> = fs::read_to_string(&steps_file).map(|t| t.lines().map(env).collect()).unwrap_or_default();
            if !steps.is_empty() && (method.is_some() || data.is_some()) { die("redshot observe: steps.txt is for pages; drop --method/--data, or move steps.txt aside for an API call.", 1) }
            let png = c.case_dir(&id).join("observed.png");
            fs::remove_file(&png).ok(); // a page screenshot from an earlier observe must not pass for this one
            let cfg = json!({"target": target, "png": png, "txt": txt, "root": c.root, "method": method, "data": data, "headers": headers, "steps": steps,
                "auth": Some(c.root.join(guard::AUTH)).filter(|a| a.is_file())});
            let o = Command::new("node").arg("-e").arg(OBSERVE_JS).arg(cfg.to_string())
                .current_dir(&c.root).output().unwrap_or_else(|e| die(format!("redshot: can't run node: {e}"), 1));
            if !o.status.success() { die(String::from_utf8_lossy(&o.stderr).trim().to_string(), 1) }
            let r: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| die(format!("redshot observe: unexpected output: {}", String::from_utf8_lossy(&o.stdout).trim()), 1));
            let text = fs::read_to_string(&txt).unwrap_or_default();
            let cut: String = text.chars().take(2000).collect();
            let more = if text.chars().count() > 2000 { "\n…" } else { "" };
            let saved = if r["mode"] == "api" { format!("response .redshot/cases/{id}/observed.txt") } else { format!("screenshot .redshot/cases/{id}/observed.png · text .redshot/cases/{id}/observed.txt") };
            let ran = if steps.is_empty() { String::new() } else { format!(" after {} step(s)", steps.iter().filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#')).count()) };
            let symptoms: Vec<&str> = r["symptoms"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let found = if symptoms.is_empty() { "\n---\nno symptom spotted (no error text, console error or failed request)".to_string() } else { format!("\n---\npossible symptoms:\n  {}", symptoms.join("\n  ")) };
            println!("redshot: observed {target}{ran}\n  {saved}\n---\n{cut}{more}{found}");
        }
        "login" => {
            let usage = "redshot login <http(s) URL of the sign-in page> [--steps .redshot/login.txt]";
            let target = pos(1, usage);
            if !(target.starts_with("http://") || target.starts_with("https://")) { die(format!("usage: {usage}"), 1) }
            let c = Ctx::here();
            fs::create_dir_all(&c.dir).unwrap();
            // the session is a secret: keep it out of git
            let gi = c.dir.join(".gitignore");
            let cur = fs::read_to_string(&gi).unwrap_or_default();
            if !cur.lines().any(|l| l.trim() == "auth.json") { fs::write(&gi, format!("{cur}auth.json\n")).unwrap(); }
            let auth = c.root.join(guard::AUTH);
            if let Some(f) = opt("--steps") {
                // CI: no window, no person. Sign in by visible labels, secrets from env:NAME.
                let p = fs::canonicalize(c.root.join(&f)).unwrap_or_else(|_| die(format!("redshot login: {f} not found"), 1));
                if !p.starts_with(&c.dir) { die("redshot login: keep the steps file in .redshot/ (e.g. .redshot/login.txt).", 1) }
                let steps: Vec<String> = fs::read_to_string(&p).unwrap_or_default().lines().map(expand).collect();
                let tmp = std::env::temp_dir().join(format!("redshot-login-{}", std::process::id()));
                let cfg = json!({"target": target, "png": tmp.with_extension("png"), "txt": tmp.with_extension("txt"), "root": c.root, "headers": {}, "steps": steps, "saveAuth": auth});
                let o = Command::new("node").arg("-e").arg(OBSERVE_JS).arg(cfg.to_string()).current_dir(&c.root).output()
                    .unwrap_or_else(|e| die(format!("redshot: can't run node: {e}"), 1));
                if !o.status.success() { die(String::from_utf8_lossy(&o.stderr).trim().replace("redshot observe:", "redshot login:"), 1) }
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).ok();
                let at: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
                println!("redshot login: signed in with {f}, ended on {}; session saved to .redshot/auth.json (git-ignored).", at["url"].as_str().unwrap_or("?"));
                return;
            }
            eprintln!("redshot login: a browser window is opening at {target}.\n  Sign in yourself (CAPTCHA, 2FA and SSO pop-ups included), then close the window. Up to 10 minutes.");
            let o = Command::new("node").arg("-e").arg(LOGIN_JS).args([target.as_str(), &auth.to_string_lossy()])
                .current_dir(&c.root).stderr(Stdio::inherit()).output().unwrap_or_else(|e| die(format!("redshot: can't run node: {e}"), 1));
            if !o.status.success() { exit(1) }
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).ok();
            match String::from_utf8_lossy(&o.stdout).trim() {
                "nothing" => die("redshot login: the window closed before anything was saved. Try again.", 1),
                "timeout" => println!("redshot login: time limit reached; saved the session as it was then to .redshot/auth.json (git-ignored)."),
                _ => println!("redshot login: session saved to .redshot/auth.json (git-ignored). observe uses it; in a test use `test.use({{ storageState: '.redshot/auth.json' }})`."),
            }
        }
        "freeze" => {
            let c = Ctx::here();
            let mut s = c.state(&pos(1, "redshot freeze <case>"));
            let id = s["id"].as_str().unwrap().to_string();
            if s["phase"] != "blind" { die(format!("redshot: {id} is already {}", s["phase"].as_str().unwrap_or("?")), 1) }
            let spec_file = c.case_dir(&id).join("spec.md");
            let spec = fs::read_to_string(&spec_file).unwrap_or_default();
            let field = |k: &str| Regex::new(&format!(r#"(?m)^{k}:\s*"(.*)"\s*$"#)).unwrap().captures(&spec).map(|m| m[1].to_string());
            let needs = "redshot: spec.md needs real quoted Observed: \"...\" and Expected: \"...\" lines (or Expected: not \"<Observed>\" when the screenshot can't show the right text).";
            let Some(observed) = field("Observed").filter(|o| !o.is_empty() && !o.starts_with('<')) else { die(needs, 1) };
            // Expected: not "<observed>": the right text isn't knowable from the screenshot, only that the symptom must go
            let absent = Regex::new(r#"(?m)^Expected:\s*not\s+"(.*)"\s*$"#).unwrap().captures(&spec).map(|m| m[1].to_string());
            let expected = match (field("Expected"), absent) {
                (Some(e), _) if !e.is_empty() && !e.starts_with('<') => Some(e),
                (None, Some(a)) if a == observed => None,
                (None, Some(_)) => die("redshot: Expected: not \"...\" must name the Observed text exactly.", 1),
                _ => die(needs, 1),
            };
            if expected.as_deref() == Some(observed.as_str()) { die("redshot: Observed and Expected are identical; that is not a bug.", 1) }
            let mut locks = c.locks_or_die();
            locks.insert(c.rel(&spec_file), json!({"case": id, "hash": sha(&spec_file)}));
            c.save_locks(&locks);
            let forbid: Vec<String> = Regex::new(r#"(?m)^Forbid:\s*"(.*)"\s*$"#).unwrap().captures_iter(&spec).map(|m| m[1].to_string()).filter(|f| !f.is_empty() && !f.starts_with('<')).collect();
            s["phase"] = "repro".into(); s["observed"] = observed.clone().into(); s["expected"] = expected.clone().into();
            if !forbid.is_empty() { s["forbid"] = json!(forbid); }
            c.save(&s);
            let assert = match &expected { Some(e) => format!("asserting \"{e}\""), None => format!("asserting the symptom is gone, e.g. `expect(locator).not.toHaveText(\"{observed}\")`,") };
            println!("redshot: spec frozen · expected {} · blindfold off\n  Write a Playwright test {assert} with `test.fail(); // redshot: known bug` as the first line of the test body, then:\n  redshot run {id} <test-file>", shown(&s));
        }
        "run" => {
            let c = Ctx::here();
            let mut s = c.state(&pos(1, "redshot run <case> <test-file>"));
            let file = pos(2, "redshot run <case> <test-file>");
            let id = s["id"].as_str().unwrap().to_string();
            if !matches!(s["phase"].as_str(), Some("repro" | "red")) { die(format!("redshot: {id} is {}; run needs a frozen spec.", s["phase"].as_str().unwrap_or("?")), 1) }
            if !MARKER.is_match(&fs::read_to_string(&file).unwrap_or_default()) { die("redshot: mark the test as a known bug so the suite stays green until the fix: `test.fail(); // redshot: known bug` as the first line of a Playwright test, or `@pytest.mark.xfail(strict=True)  # redshot: known bug` above a pytest test.", 1) }
            if let Some(hit) = forbidden(&c.root, &s, Path::new(&file)) { die(format!("redshot: {hit}, which this case forbids. Reproduce the bug against the real thing, without it. Not locked."), 1) }
            let (expected, observed) = (s["expected"].as_str().map(String::from), s["observed"].as_str().map(String::from));
            let res = classify(&runner(&file, true).unwrap_or_else(|e| die(e, 1)), expected.as_deref(), observed.as_deref(), |r| r.expected_status == "failed");
            let runs = res["runs"].as_array().unwrap();
            let head = runs.first().and_then(|r| r["received"].as_str()).map(|r| format!(" (got \"{r}\")")).unwrap_or_default();
            let mut proof = res.clone();
            proof["file"] = c.rel(Path::new(&file)).into(); proof["at"] = now().into(); proof["head"] = git(&["rev-parse", "--short", "HEAD"]).into();
            write_json(&c.case_dir(&id).join("proof.json"), &proof);
            if res["verdict"] != "RED_VALID" {
                die(format!("✗ {}: {}{head}\n  Not locked. Fix the test, not the expectation, and run again.", res["verdict"].as_str().unwrap(), res["why"].as_str().unwrap()), 1)
            }
            let rel = c.rel(Path::new(&file));
            let mut locks = c.locks_or_die();
            locks.insert(rel.clone(), json!({"case": id, "hash": sha(Path::new(&file))}));
            c.save_locks(&locks);
            let mut titles: Vec<&str> = runs.iter().filter_map(|r| r["title"].as_str()).collect();
            titles.dedup();
            s["phase"] = "locked".into(); s["test"] = rel.clone().into(); s["titles"] = json!(titles);
            c.save(&s);
            let seen = if s["artifact"].as_str().is_some_and(|a| a.starts_with("artifact.")) { "screenshot" } else { "observed bug" };
            let matched = if res["symptomMatched"] == true { format!(" · matches {seen}") } else { String::new() };
            println!("✗ expected {}{head}: RED_VALID {n}/{n}{matched} · 🔒 locked {rel}", shown(&s), n = runs.len());
        }
        "verify" => {
            let c = Ctx::here();
            let locks = c.locks_or_die();
            let mut bad: Vec<String> = Vec::new();
            // every frozen spec and locked test must still have its lock entry
            for s in c.cases().unwrap_or_else(|e| die(format!("redshot: unreadable {e}"), 1)) {
                let id = s["id"].as_str().unwrap_or("?");
                let spec = format!(".redshot/cases/{id}/spec.md");
                if s["phase"] != "blind" && !locks.contains_key(&spec) { bad.push(format!("{id}: spec lock missing")) }
                if matches!(s["phase"].as_str(), Some("locked" | "fixed")) {
                    let t = s["test"].as_str().unwrap_or("");
                    if !locks.contains_key(t) { bad.push(format!("{id}: lock for {t} missing")) }
                }
            }
            // --base <ref>: everything locked at the base must still be locked (catches a deleted .redshot)
            if let Some(base) = opt("--base") {
                match git(&["show", &format!("{base}:.redshot/locks.json")]) {
                    None => println!("redshot verify: no locks at {base}"),
                    Some(text) => for f in serde_json::from_str::<Value>(&text).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default().keys() {
                        if !locks.contains_key(f) { bad.push(format!("{f}: was locked at {base}, lock now missing")) }
                    },
                }
            }
            for (f, l) in &locks {
                let abs = c.root.join(f);
                if !abs.is_file() { bad.push(format!("{f}: deleted")) }
                else if l["hash"].as_str() != Some(&sha(&abs)) { bad.push(format!("{f}: changed outside `redshot unlock`")) }
            }
            if !bad.is_empty() { die(format!("redshot verify failed:\n  {}", bad.join("\n  ")), 1) }
            println!("redshot verify: {} locked file(s) intact", locks.len());
        }
        "unlock" => {
            let c = Ctx::here();
            let mut s = c.state(&pos(1, "redshot unlock <case> --fixed"));
            let id = s["id"].as_str().unwrap().to_string();
            if !flag("--fixed") { die("redshot: unlock only happens with --fixed, after the bug is fixed.", 1) }
            if s["phase"] != "locked" { die(format!("redshot: {id} is {}, not locked", s["phase"].as_str().unwrap_or("?")), 1) }
            let test = s["test"].as_str().unwrap().to_string();
            let abs = c.root.join(&test);
            let before = fs::read_to_string(&abs).unwrap_or_else(|e| die(format!("redshot: can't read {test}: {e}"), 1));
            let mut locks = c.locks_or_die();
            if locks.get(&test).and_then(|l| l["hash"].as_str()) != Some(&sha(&abs)) { die(format!("redshot: {test} changed while locked. Restore it (git checkout) before unlocking."), 1) }
            if let Some(hit) = forbidden(&c.root, &s, &abs) { die(format!("redshot: {hit}, which this case forbids. Fix the code, not the test setup. Still locked."), 1) }
            fs::write(&abs, MARKER.replace(&before, "").as_ref()).unwrap();
            let titles: Vec<String> = s["titles"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
            let report = runner(abs.to_str().unwrap(), false).unwrap_or_else(|e| { fs::write(&abs, &before).ok(); die(format!("{e}\nTest restored and still locked."), 1) });
            let res = classify(&report, s["expected"].as_str(), s["observed"].as_str(), |r| titles.is_empty() || titles.contains(&r.title));
            if res["verdict"] != "GREEN" {
                fs::write(&abs, &before).ok();
                let why = res["why"].as_str().filter(|w| !w.is_empty()).map(|w| format!(" ({w})")).unwrap_or_default();
                die(format!("redshot: still {}{why}. The bug is not fixed. Test restored and still locked.", res["verdict"].as_str().unwrap()), 1)
            }
            locks.insert(test.clone(), json!({"case": id, "hash": sha(&abs)}));
            c.save_locks(&locks);
            s["phase"] = "fixed".into(); s["fixedAt"] = git(&["rev-parse", "--short", "HEAD"]).into();
            c.save(&s);
            let n = res["runs"].as_array().map_or(0, Vec::len);
            println!("✓ {id} fixed: {n}/{n} green · known-bug marker removed · test stays locked as a regression guard");
        }
        "status" => {
            let cases = Ctx::here().cases().unwrap_or_else(|e| die(format!("redshot: unreadable {e}"), 1));
            if cases.is_empty() { println!("redshot: no cases. Start with `redshot new <screenshot>`.") }
            for s in cases {
                let exp = if s["observed"].is_string() { format!("expects {}", shown(&s)) } else { String::new() };
                println!("{:<24} {:<7} {exp} {}", s["id"].as_str().unwrap_or("?"), s["phase"].as_str().unwrap_or("?"), s["test"].as_str().unwrap_or(""));
            }
        }
        "hook" => {
            // Claude Code PreToolUse: exit 2 + stderr blocks the call and tells Claude why.
            let mut raw = String::new();
            std::io::stdin().read_to_string(&mut raw).ok();
            let Ok(input) = serde_json::from_str::<Value>(&raw) else { exit(0) };
            let cwd = input["cwd"].as_str().map(PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap());
            let Some(root) = find_root(&cwd) else { exit(0) };
            let c = Ctx::new(root.clone());
            let paused = "redshot: .redshot state is unreadable, so edits are paused. Ask the user to run `redshot status` and repair it.";
            let cases = c.cases().unwrap_or_else(|_| die(paused, 2));
            let locks: BTreeMap<String, String> = c.locks().unwrap_or_else(|_| die(paused, 2)).into_iter().map(|(f, l)| (f, l["case"].as_str().unwrap_or("?").to_string())).collect();
            let blind = cases.iter().find(|s| s["phase"] == "blind").and_then(|s| s["id"].as_str()).map(String::from);
            let mut trusted: Vec<PathBuf> = std::env::current_exe().into_iter().collect();
            if let Ok(p) = std::env::var("CLAUDE_PLUGIN_ROOT") { trusted.push(Path::new(&p).join("scripts/redshot")) }
            let ctx = guard::Ctx { root: &root, blind: blind.as_deref(), locks: &locks, trusted: &trusted };
            // root is canonical, so resolve symlinks in file paths too (/var → /private/var, a symlinked checkout)
            let mut tool_input = input["tool_input"].clone();
            for k in ["file_path", "notebook_path", "path"] {
                let Some(p) = tool_input.get(k).and_then(Value::as_str).map(PathBuf::from) else { continue };
                if !p.is_absolute() { continue }
                // canonicalize the nearest existing ancestor, keep the not-yet-created rest
                if let Some((base, real)) = p.ancestors().find_map(|a| fs::canonicalize(a).ok().map(|r| (a, r))) {
                    tool_input[k] = real.join(p.strip_prefix(base).unwrap()).to_string_lossy().into_owned().into()
                }
            }
            if let Some(reason) = guard::decide(input["tool_name"].as_str().unwrap_or(""), &tool_input, &ctx) { die(reason, 2) }
        }
        "classify" => {
            // redshot classify <report.json|-> --expected X [--observed Y]: the verdict as JSON (for CI and benchmarks).
            // Without --expected, only asserting the --observed symptom is gone counts.
            let f = args.get(1).cloned().unwrap_or_else(|| die("usage: redshot classify <report.json|-> --expected <value> [--observed <value>]", 1));
            let mut text = String::new();
            if f == "-" { std::io::stdin().read_to_string(&mut text).ok(); } else { text = fs::read_to_string(&f).unwrap_or_else(|e| die(format!("redshot: {f}: {e}"), 1)) }
            let report: Value = serde_json::from_str(if text.trim().is_empty() { "{}" } else { &text }).unwrap_or_else(|e| die(format!("redshot: {f}: {e}"), 1));
            let (expected, observed) = (opt("--expected"), opt("--observed"));
            if expected.is_none() && observed.is_none() { die("redshot classify: give --expected, --observed or both", 1) }
            println!("{}", classify(&report, expected.as_deref(), observed.as_deref(), |_| true));
        }
        _ => {
            println!("redshot new <screenshot> | new --note \"...\" | observe <case> <url> | observe <case> --cmd '<job>' | login <url> | freeze <case> | run <case> <test> | verify [--base ref] | unlock <case> --fixed | status | classify <report> --expected X");
            if !matches!(cmd, "" | "help" | "--help") { exit(1) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forbid_checks_test_conftest_and_project_list() {
        let root = std::env::temp_dir().join(format!("redshot-forbid-{}", std::process::id()));
        fs::create_dir_all(root.join("tests/infra")).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        fs::create_dir_all(root.join(".redshot")).unwrap();
        let t = root.join("tests/infra/test_deploy.py");
        fs::write(&t, "import subprocess\ndef test_x(): assert run() == 0\n").unwrap();
        let s = json!({"forbid": ["mock.patch"]});
        assert_eq!(forbidden(&root, &s, &t), None);
        fs::write(root.join("tests/conftest.py"), "from unittest import mock\n@pytest.fixture(autouse=True)\ndef f():\n  with mock.patch('subprocess.run'): yield\n").unwrap();
        assert_eq!(forbidden(&root, &s, &t).unwrap(), "tests/conftest.py uses `mock.patch`");
        fs::remove_file(root.join("tests/conftest.py")).unwrap();
        fs::create_dir_all(root.join("tests/helpers")).unwrap();
        fs::write(root.join("tests/helpers/__init__.py"), "").unwrap();
        fs::write(root.join("tests/helpers/fakes.py"), "from unittest import mock\nrun = mock.patch('subprocess.run')\n").unwrap();
        fs::write(&t, "from tests.helpers import fakes\ndef test_x(): assert fakes.run\n").unwrap();
        assert_eq!(forbidden(&root, &s, &t).unwrap(), "tests/helpers/fakes.py uses `mock.patch`");
        fs::write(&t, "from ..helpers.fakes import run\n").unwrap();
        assert_eq!(forbidden(&root, &s, &t).unwrap(), "tests/helpers/fakes.py uses `mock.patch`");
        fs::write(&t, "import os, tests.helpers.fakes\n").unwrap();
        assert_eq!(forbidden(&root, &s, &t).unwrap(), "tests/helpers/fakes.py uses `mock.patch`");
        fs::write(root.join("tests/infra/x.spec.mjs"), "import { f } from '../helpers/net';\n").unwrap();
        fs::write(root.join("tests/helpers/net.mjs"), "export const f = p => p.route('**', r => r.fulfill({}));\n").unwrap();
        assert_eq!(forbidden(&root, &json!({"forbid": ["fulfill("]}), &root.join("tests/infra/x.spec.mjs")).unwrap(), "tests/helpers/net.mjs uses `fulfill(`");
        fs::write(&t, "import subprocess\ndef test_x(): assert run() == 0\n").unwrap();
        fs::write(root.join(".redshot/forbid.txt"), "# never fake the playbook\n\nsubprocess\n").unwrap();
        assert_eq!(forbidden(&root, &json!({}), &t).unwrap(), "tests/infra/test_deploy.py uses `subprocess`");
        fs::remove_dir_all(&root).ok();
    }
}
