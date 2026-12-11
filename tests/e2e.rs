//! End-to-end on examples/cart-nan with real Playwright, in a temp copy. Skips when the demo's deps aren't installed.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

const T: &str = "tests/cart-e2e.spec.mjs";
const TEST: &str = r#"import { test, expect } from '@playwright/test';
const url = new URL('../index.html', import.meta.url).href;
test('page has a heading', async ({ page }) => { await page.goto(url); await expect(page.locator('h1')).toHaveText('Your cart'); });
test('cart total adds item prices', async ({ page }) => {
  test.fail(); // redshot: known bug
  await page.goto(url);
  await expect(page.locator('#total')).toHaveText('$42.00');
});
"#;

struct Demo(PathBuf);
impl Drop for Demo { fn drop(&mut self) { fs::remove_dir_all(&self.0).ok(); } }
impl Demo {
    fn rs(&self, args: &[&str]) -> Output { Command::new(env!("CARGO_BIN_EXE_redshot")).args(args).current_dir(&self.0).output().unwrap() }
    fn out(&self, args: &[&str]) -> String { String::from_utf8_lossy(&self.rs(args).stdout).into() }
    fn err(&self, args: &[&str]) -> String { String::from_utf8_lossy(&self.rs(args).stderr).into() }
    fn hook(&self, tool: &str, file: &Path) -> i32 {
        let mut p = Command::new(env!("CARGO_BIN_EXE_redshot")).arg("hook").current_dir(&self.0).stdin(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let input = serde_json::json!({"tool_name": tool, "tool_input": {"file_path": file}, "cwd": self.0});
        p.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        p.wait().unwrap().code().unwrap()
    }
    fn git(&self, args: &[&str]) { Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&self.0).output().unwrap(); }
    fn p(&self, f: &str) -> PathBuf { self.0.join(f) }
}

fn demo(name: &str) -> Option<Demo> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/cart-nan");
    if !src.join("node_modules/@playwright/test").exists() { eprintln!("skipped: run npm install in examples/cart-nan"); return None; }
    let d = Demo(fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("redshot-{name}-{}", std::process::id())));
    fs::create_dir_all(d.p("tests")).unwrap();
    for f in ["index.html", "cart-nan.png", "package.json", "playwright.config.mjs"] { fs::copy(src.join(f), d.p(f)).unwrap(); }
    std::os::unix::fs::symlink(src.join("node_modules"), d.p("node_modules")).unwrap();
    Some(d)
}

fn set_spec(d: &Demo, expected: &str) {
    let spec = d.p(".redshot/cases/cart-nan/spec.md");
    let s = fs::read_to_string(&spec).unwrap();
    let s = s.lines().map(|l| if l.starts_with("Observed:") { "Observed: \"$NaN\"".to_string() } else if l.starts_with("Expected:") { format!("Expected: {expected}") } else { l.to_string() }).collect::<Vec<_>>().join("\n");
    fs::write(&spec, s).unwrap();
}

#[test]
fn full_flow() {
    let Some(d) = demo("e2e") else { return };
    let html = fs::read_to_string(d.p("index.html")).unwrap();

    assert!(d.out(&["new", "cart-nan.png", "--id", "../../src"]).contains("case src"), "id is sanitised");
    fs::remove_dir_all(d.p(".redshot")).unwrap();
    d.rs(&["new", "cart-nan.png"]);
    assert_eq!(d.hook("Read", &d.p("index.html")), 2, "blindfold blocks source");
    set_spec(&d, "\"$42.00\"");
    assert!(d.rs(&["freeze", "cart-nan"]).status.success());

    fs::write(d.p(T), TEST).unwrap();
    let run = d.out(&["run", "cart-nan", T]);
    assert!(run.contains("RED_VALID 3/3 · matches screenshot · 🔒 locked"), "{run}");
    assert_eq!(d.hook("Edit", &d.p(T)), 2, "lock blocks edits");
    let alias = std::env::temp_dir().join(d.0.file_name().unwrap()).join(T); // /var/… on macOS, /private/var/… is canonical
    assert_eq!(d.hook("Edit", &alias), 2, "lock holds through a symlinked path");

    fs::write(d.p(T), format!("{TEST}// weakened\n")).unwrap();
    assert!(d.err(&["unlock", "cart-nan", "--fixed"]).contains("changed while locked"));
    assert_eq!(d.rs(&["verify"]).status.code(), Some(1));
    fs::write(d.p(T), TEST).unwrap();

    assert!(d.err(&["unlock", "cart-nan", "--fixed"]).contains("still RED_VALID"), "unfixed bug keeps the lock");
    assert_eq!(fs::read_to_string(d.p(T)).unwrap(), TEST, "marker restored");
    fs::write(d.p("index.html"), html.replace("Number(i.price)", "Number(i.price.slice(1))")).unwrap();
    assert!(d.out(&["unlock", "cart-nan", "--fixed"]).contains("fixed: 3/3 green"));
    assert!(d.rs(&["verify"]).status.success());

    // removing a lock entry, or the whole .redshot, must not pass verify
    d.git(&["init", "-q"]); d.git(&["add", "-A"]); d.git(&["commit", "-qm", "base"]);
    let locks_file = d.p(".redshot/locks.json");
    let mut locks: serde_json::Value = serde_json::from_str(&fs::read_to_string(&locks_file).unwrap()).unwrap();
    locks.as_object_mut().unwrap().remove(T);
    fs::write(&locks_file, locks.to_string()).unwrap();
    assert!(d.err(&["verify"]).contains(&format!("lock for {T} missing")));
    fs::remove_dir_all(d.p(".redshot")).unwrap();
    assert!(d.err(&["verify", "--base", "HEAD"]).contains("was locked at HEAD"));
    d.git(&["checkout", "-q", "--", ".redshot"]);

    fs::write(&locks_file, "{broken").unwrap();
    assert_eq!(d.hook("Edit", &d.p("index.html")), 2, "corrupt state fails closed");
}

#[test]
fn symptom_only_flow() {
    // the right text isn't on screen: freeze `Expected: not "$NaN"`, then only "the symptom is gone" locks
    let Some(d) = demo("absent") else { return };
    let html = fs::read_to_string(d.p("index.html")).unwrap();
    d.rs(&["new", "cart-nan.png"]);
    set_spec(&d, "not \"NaN\"");
    assert!(d.err(&["freeze", "cart-nan"]).contains("must name the Observed text exactly"));
    set_spec(&d, "not \"$NaN\"");
    assert!(d.out(&["freeze", "cart-nan"]).contains("expected not \"$NaN\""));
    let test = |assertion: &str| format!("import {{ test, expect }} from '@playwright/test';\nconst url = new URL('../index.html', import.meta.url).href;\ntest('total is a number', async ({{ page }}) => {{\n  test.fail(); // redshot: known bug\n  await page.goto(url);\n  await {assertion};\n}});\n");
    fs::write(d.p(T), test("expect(page.locator('#total')).toHaveText('$0.00')")).unwrap();
    assert!(d.err(&["run", "cart-nan", T]).contains("only knows the symptom"), "a guessed value is not locked");
    fs::write(d.p(T), test("expect(page.locator('#total')).not.toHaveText('$NaN')")).unwrap();
    let run = d.out(&["run", "cart-nan", T]);
    assert!(run.contains("expected not \"$NaN\"") && run.contains("RED_VALID 3/3"), "{run}");
    fs::write(d.p("index.html"), html.replace("Number(i.price)", "Number(i.price.slice(1))")).unwrap();
    assert!(d.out(&["unlock", "cart-nan", "--fixed"]).contains("fixed: 3/3 green"));
}

#[test]
fn text_only_flow() {
    // "the total is broken, fix it": no screenshot, so redshot renders the page itself, never the source
    let Some(d) = demo("text") else { return };
    assert!(d.out(&["new", "--note", "cart total is broken", "--id", "cart-nan"]).contains("redshot observe cart-nan"));
    assert!(fs::read_to_string(d.p(".redshot/cases/cart-nan/report.md")).unwrap().contains("cart total is broken"));
    assert_eq!(d.hook("Read", &d.p("index.html")), 2, "blindfold still blocks source");
    let seen = d.out(&["observe", "cart-nan", "index.html"]);
    assert!(seen.contains("Total: $NaN") && !seen.contains("<script"), "{seen}");
    assert!(d.p(".redshot/cases/cart-nan/observed.png").exists());
    fs::write(d.p("app.js"), "// secret").unwrap();
    assert!(d.err(&["observe", "cart-nan", "app.js"]).contains("not source files"));
    assert!(d.err(&["observe", "cart-nan", "../x.html"]).contains("not found") || d.err(&["observe", "cart-nan", "../x.html"]).contains("inside this project"));
    set_spec(&d, "not \"$NaN\"");
    assert!(d.rs(&["freeze", "cart-nan"]).status.success());
}

#[test]
fn hard_cases() {
    let Some(d) = demo("hard") else { return };
    // 1. vague report: observe names concrete symptoms to freeze
    d.rs(&["new", "--note", "it's broken", "--id", "vague"]);
    let seen = d.out(&["observe", "vague", "index.html"]);
    assert!(seen.contains("possible symptoms:") && seen.contains("on page: \"Total: $NaN\""), "{seen}");

    // 2. behind a login and a click: steps.txt by visible labels, password from env:
    fs::write(d.p("login.html"), r#"<form action="account.html"><label>Email <input name=e></label><label>Password <input name=p type=password></label><button>Sign in</button></form>"#).unwrap();
    fs::write(d.p("account.html"), r#"<a href="orders.html">Orders</a>"#).unwrap();
    fs::write(d.p("orders.html"), r#"<p id=s>Status: undefined</p><script>console.error('boom')</script>"#).unwrap();
    d.rs(&["new", "--note", "orders page is wrong", "--id", "deep"]);
    fs::write(d.p(".redshot/cases/deep/steps.txt"), "# sign in first\nfill Email = a@b.c\nfill Password = env:RS_TEST_PW\nclick Sign in\nclick Orders\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_redshot")).args(["observe", "deep", "login.html"]).env("RS_TEST_PW", "hunter2").current_dir(&d.0).output().unwrap();
    let seen = String::from_utf8_lossy(&o.stdout);
    assert!(seen.contains("after 4 step(s)") && seen.contains("Status: undefined") && seen.contains("console error: boom"), "{seen}{}", String::from_utf8_lossy(&o.stderr));
    assert!(d.p(".redshot/cases/deep/observed.png").exists());
    assert!(d.err(&["observe", "deep", "login.html"]).contains("env:RS_TEST_PW is not set"));
    fs::write(d.p(".redshot/cases/deep/steps.txt"), "fill Password = hunter2\nclick Nope\n").unwrap();
    let e = d.err(&["observe", "deep", "login.html"]);
    assert!(e.contains("line 2 (click Nope) failed") && !e.contains("hunter2"), "{e}");
    fs::write(d.p(".redshot/cases/deep/steps.txt"), "goto ../../etc/x.html\n").unwrap();
    assert!(d.err(&["observe", "deep", "login.html"]).contains("inside this project"));

    // 3. backend: a JSON API and an error body are observable; source served by a dev server is not
    let (_srv, base) = server();
    d.rs(&["new", "--note", "total endpoint 500s", "--id", "api"]);
    let o = Command::new(env!("CARGO_BIN_EXE_redshot")).args(["observe", "api", &format!("{base}/api/total"), "--method", "post", "--data", "{\"id\":1}", "--header", "Authorization: Bearer env:RS_TEST_TOKEN"])
        .env("RS_TEST_TOKEN", "t0k").current_dir(&d.0).output().unwrap();
    let seen = String::from_utf8_lossy(&o.stdout);
    assert!(seen.contains("HTTP 500") && seen.contains("\"total\": null") && seen.contains("Bearer t0k") && seen.contains("possible symptoms:\n  HTTP 500"), "{seen}{}", String::from_utf8_lossy(&o.stderr));
    assert!(!d.p(".redshot/cases/api/observed.png").exists());
    assert!(d.out(&["observe", "api", &format!("{base}/api/total")]).contains("HTTP 200"), "plain GET of a JSON API");
    assert!(d.out(&["observe", "api", &format!("{base}/crash")]).contains("upstream died"));
    assert!(d.err(&["observe", "api", &format!("{base}/src/app.js")]).contains("not an HTML page or a JSON API"));
    assert!(d.err(&["observe", "api", "index.html", "--method", "POST"]).contains("need an http(s) URL"));
}

struct Kill(std::process::Child);
impl Drop for Kill { fn drop(&mut self) { self.0.kill().ok(); } }

/// A tiny app server: JSON API, an error body, a source file, a cookie login, an OAuth-style pop-up and a 2FA form.
fn server() -> (Kill, String) {
    let js = r#"const html = (r, b, h = {}) => { r.writeHead(200, { 'content-type': 'text/html', ...h }); r.end(b); };
      require('http').createServer((q, r) => {
        if (q.url === '/api/total') { r.writeHead(q.method === 'POST' ? 500 : 200, {'content-type': 'application/json'}); r.end(JSON.stringify({total: null, auth: q.headers.authorization || ''})); }
        else if (q.url === '/crash') { r.writeHead(502, {'content-type': 'text/plain'}); r.end('upstream died'); }
        else if (q.url === '/setcookie') html(r, '<p>signed in</p>', { 'set-cookie': 'sid=abc123; Path=/' });
        else if (q.url === '/me') { r.writeHead(200, {'content-type': 'application/json'}); r.end(JSON.stringify({cookie: q.headers.cookie || ''})); }
        else if (q.url === '/popup') html(r, `<button onclick="window.open('/provider')">Sign in with Provider</button><p id=s>signed out</p>`);
        else if (q.url === '/provider') html(r, `<button onclick="window.opener.document.getElementById('s').textContent='signed in via provider';window.close()">Allow</button>`);
        else if (q.url === '/signin') html(r, `<label>Password <input id=p type=password></label><button onclick="document.cookie='sid='+document.getElementById('p').value+'; path=/'; location='/home'">Sign in</button>`);
        else if (q.url === '/home') html(r, '<p>home</p>');
        else if (q.url === '/selfclose') html(r, '<p>bye</p>', { 'set-cookie': 'sid=closed1; Path=/' });
        else if (q.url === '/mfa') html(r, `<label>Code <input id=c></label><button onclick="document.getElementById('o').textContent='code='+document.getElementById('c').value">Verify</button><p id=o></p>`);
        else { r.writeHead(200, {'content-type': 'text/javascript'}); r.end('const secret = 1'); }
      }).listen(0).on('listening', function () { console.log(this.address().port) })"#;
    let mut ch = Command::new("node").arg("-e").arg(js).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut port = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(ch.stdout.take().unwrap()), &mut port).unwrap();
    (Kill(ch), format!("http://127.0.0.1:{}", port.trim()))
}

#[test]
fn jobs_logins_and_seed_data() {
    let Some(d) = demo("jobs") else { return };
    let (_srv, base) = server();
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let o = Command::new(env!("CARGO_BIN_EXE_redshot")).args(args).envs(env.iter().copied()).current_dir(&d.0).output().unwrap();
        (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned(), o.status.success())
    };

    // a nightly job with no HTTP surface: observe its exit code and output, then lock a test that runs it
    fs::create_dir_all(d.p("jobs")).unwrap();
    fs::write(d.p("jobs/nightly.cjs"), "const n = Number(require('fs').readFileSync(__dirname + '/../orders.txt', 'utf8')); console.log('processed ' + (n / 0 * 0) + ' orders'); process.exit(n > 2 ? 1 : 0);\n").unwrap();
    fs::write(d.p("jobs/seed.cjs"), "require('fs').writeFileSync(__dirname + '/../orders.txt', '3');\n").unwrap();
    fs::write(d.p("jobs/hang.cjs"), "setInterval(() => {}, 1000);\n").unwrap();
    fs::write(d.p("jobs/echo.cjs"), "console.log('arg=' + process.argv[2]);\n").unwrap();
    fs::write(d.p("jobs/fail.cjs"), "process.exit(3);\n").unwrap();
    d.rs(&["new", "--note", "the nightly job keeps failing", "--id", "nightly"]);
    let (out, err, ok) = run(&["observe", "nightly", "--cmd", "node jobs/nightly.cjs", "--setup", "node jobs/seed.cjs"], &[]);
    assert!(ok && out.contains("exit 1") && out.contains("output: \"processed NaN orders\""), "{out}{err}");
    assert!(fs::read_to_string(d.p(".redshot/cases/nightly/observed.txt")).unwrap().contains("--- stdout\nprocessed NaN orders"));
    assert!(run(&["observe", "nightly", "--cmd", "cat jobs/nightly.cjs"], &[]).1.contains("own entry points"), "blindfold holds for commands");
    assert!(run(&["observe", "nightly", "--cmd", "node jobs/nightly.cjs jobs/seed.cjs"], &[]).1.contains("passes a source file"));
    // no shell: `&&` and `;` are plain arguments, so nothing else runs
    let (out, _, _) = run(&["observe", "nightly", "--cmd", "node jobs/nightly.cjs && cat index.html"], &[]);
    assert!(out.contains("exit 1") && !out.contains("<script"), "{out}");
    let (out, _, _) = run(&["observe", "nightly", "--cmd", "node jobs/echo.cjs env:RS_PW"], &[("RS_PW", "a;cat index.html")]);
    assert!(out.contains("arg=a;cat index.html") && !out.contains("<script"), "an env: value can't inject: {out}");
    assert!(run(&["observe", "nightly", "--cmd", "node jobs/nightly.cjs", "--setup", "node jobs/fail.cjs"], &[]).1.contains("setup `node jobs/fail.cjs` exited 3"));
    let t = Instant::now();
    assert!(run(&["observe", "nightly", "--cmd", "node jobs/hang.cjs", "--timeout", "1"], &[]).0.contains("timed out after 1s"));
    assert!(t.elapsed().as_secs() < 10, "timeout kills the job");
    let spec = d.p(".redshot/cases/nightly/spec.md");
    fs::write(&spec, "# nightly\n\nObserved: \"1\"\nExpected: \"0\"\n").unwrap();
    assert!(d.rs(&["freeze", "nightly"]).status.success());
    let test = "tests/nightly.spec.mjs";
    fs::write(d.p(test), "import { test, expect } from '@playwright/test';\nimport { spawnSync } from 'child_process';\ntest('nightly job succeeds', () => {\n  test.fail(); // redshot: known bug\n  spawnSync('node', ['jobs/seed.cjs']);\n  expect(spawnSync('node', ['jobs/nightly.cjs']).status).toBe(0);\n});\n").unwrap();
    let out = d.out(&["run", "nightly", test]);
    assert!(out.contains("RED_VALID 3/3") && out.contains("matches screenshot"), "{out}");

    // OAuth-style pop-up, then a 2FA code from its secret (RFC 6238 test vector: T=59 → 287082)
    d.rs(&["new", "--note", "sign in is broken", "--id", "sso"]);
    fs::write(d.p(".redshot/cases/sso/steps.txt"), "click Sign in with Provider\nclick Allow\n").unwrap();
    let (out, err, _) = run(&["observe", "sso", &format!("{base}/popup")], &[]);
    assert!(out.contains("signed in via provider"), "{out}{err}");
    fs::write(d.p(".redshot/cases/sso/steps.txt"), "fill Code = totp:env:RS_MFA\nclick Verify\n").unwrap();
    let (out, err, _) = run(&["observe", "sso", &format!("{base}/mfa")], &[("RS_MFA", "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"), ("REDSHOT_TOTP_TIME", "59")]);
    assert!(out.contains("code=287082"), "{out}{err}");
    fs::remove_file(d.p(".redshot/cases/sso/steps.txt")).unwrap();

    // a human login (CAPTCHA/2FA are theirs to pass): saved, git-ignored, used by observe, never readable by Claude
    assert!(d.out(&["observe", "sso", &format!("{base}/me")]).contains("\"cookie\": \"\""));
    let (out, err, ok) = run(&["login", &format!("{base}/setcookie")], &[("REDSHOT_HEADLESS", "1"), ("REDSHOT_LOGIN_SECONDS", "2")]);
    assert!(ok && out.contains("saved"), "{out}{err}");
    assert!(fs::read_to_string(d.p(".redshot/.gitignore")).unwrap().contains("auth.json"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(d.p(".redshot/auth.json")).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(d.out(&["observe", "sso", &format!("{base}/me")]).contains("sid=abc123"), "API calls carry the session");
    assert_eq!(d.hook("Read", &d.p(".redshot/auth.json")), 2);

    // the user closes the window: login ends at once, session kept
    let t = Instant::now();
    let (out, err, ok) = run(&["login", &format!("{base}/selfclose")], &[("REDSHOT_HEADLESS", "1"), ("REDSHOT_LOGIN_SECONDS", "30"), ("REDSHOT_LOGIN_TEST_CLOSE", "1")]);
    assert!(ok && out.contains("session saved to") && t.elapsed().as_secs() < 15, "{out}{err}");
    assert!(d.out(&["observe", "sso", &format!("{base}/me")]).contains("sid=closed1"));

    // CI: no window, sign in from steps with a secret from the environment
    fs::write(d.p(".redshot/login.txt"), "fill Password = env:RS_CI_PW\nclick Sign in\n").unwrap();
    let (out, err, ok) = run(&["login", &format!("{base}/signin"), "--steps", ".redshot/login.txt"], &[("RS_CI_PW", "ci42")]);
    assert!(ok && out.contains("/home") && !out.contains("ci42"), "{out}{err}");
    assert!(d.out(&["observe", "sso", &format!("{base}/me")]).contains("sid=ci42"));
    assert!(run(&["login", &format!("{base}/signin"), "--steps", "index.html"], &[]).1.contains("keep the steps file in .redshot/"));
}

/// A Python project: the job and its test need no Node (pytest). Skips without pytest (set REDSHOT_PYTHON to a python that has it).
#[test]
fn python_job_with_pytest() {
    let py = std::env::var("REDSHOT_PYTHON").unwrap_or_else(|_| "python3".into());
    if !Command::new(&py).args(["-m", "pytest", "--version"]).output().is_ok_and(|o| o.status.success()) { eprintln!("skipped: no pytest for {py}"); return; }
    let d = Demo(fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("redshot-py-{}", std::process::id())));
    fs::create_dir_all(d.p("app/jobs")).unwrap();
    fs::create_dir_all(d.p("tests")).unwrap();
    fs::write(d.p("app/__init__.py"), "").unwrap();
    fs::write(d.p("app/jobs/__init__.py"), "").unwrap();
    let buggy = "import sys\norders = [12, 30]\ntotal = sum(orders[1:])\nprint(f'total {total}')\nsys.exit(0 if total == 42 else 1)\n";
    fs::write(d.p("app/jobs/report.py"), buggy).unwrap();
    d.rs(&["new", "--note", "the report job prints the wrong total", "--id", "report"]);
    let out = d.out(&["observe", "report", "--cmd", "python3 -m app.jobs.report"]);
    assert!(out.contains("exit 1") && out.contains("total 30"), "{out}");
    fs::write(d.p(".redshot/cases/report/spec.md"), "# report\n\nObserved: \"total 30\"\nExpected: \"total 42\"\n").unwrap();
    assert!(d.rs(&["freeze", "report"]).status.success());
    let t = "tests/test_report.py";
    let test = |assertion: &str| format!("import subprocess, sys, pytest\n\n@pytest.mark.xfail(strict=True)  # redshot: known bug\ndef test_report_total():\n    r = subprocess.run([sys.executable, '-m', 'app.jobs.report'], capture_output=True, text=True)\n    {assertion}\n\ndef test_other():\n    assert True\n");
    fs::write(d.p(t), test("assert r.stdout.strip() == 'total 99'")).unwrap();
    assert!(d.err(&["run", "report", t]).contains("spec expects"), "an assertion on another value is not locked");
    fs::write(d.p(t), test("assert r.returncode == 0")).unwrap();
    assert!(d.err(&["run", "report", t]).contains("RED_INVALID"), "the exit code is not the frozen symptom");
    fs::write(d.p(t), test("assert r.stdout.strip() == 'total 42'")).unwrap();
    let out = d.out(&["run", "report", t]);
    assert!(out.contains("RED_VALID 3/3") && out.contains("matches screenshot"), "{out}{}", d.err(&["status"]));
    assert_eq!(d.hook("Edit", &d.p(t)), 2, "locked");
    assert!(d.err(&["unlock", "report", "--fixed"]).contains("still RED_VALID"));
    fs::write(d.p("app/jobs/report.py"), buggy.replace("orders[1:]", "orders")).unwrap();
    assert!(d.out(&["unlock", "report", "--fixed"]).contains("fixed: 3/3 green"));
    assert!(!fs::read_to_string(d.p(t)).unwrap().contains("xfail"), "marker removed");
}

#[test]
fn forbid_flow() {
    // "don't mock the network": a test that fakes the response with page.route is refused, the real one locks
    let Some(d) = demo("forbid") else { return };
    d.rs(&["new", "cart-nan.png"]);
    set_spec(&d, "\"$42.00\"");
    let spec = d.p(".redshot/cases/cart-nan/spec.md");
    fs::write(&spec, format!("{}\nForbid: \"page.route(\"\n", fs::read_to_string(&spec).unwrap())).unwrap();
    assert!(d.rs(&["freeze", "cart-nan"]).status.success());
    fs::write(d.p(T), TEST.replace("  await page.goto(url);\n  await expect(page.locator('#total'))", "  await page.route('**/*', r => r.continue());\n  await page.goto(url);\n  await expect(page.locator('#total'))")).unwrap();
    let e = d.err(&["run", "cart-nan", T]);
    assert!(e.contains("uses `page.route(`") && e.contains("Not locked"), "{e}");
    fs::write(d.p(".redshot/forbid.txt"), "addInitScript\n").unwrap();
    assert_eq!(d.hook("Write", &d.p(".redshot/forbid.txt")), 2, "agent can't edit the project list");
    fs::write(d.p(T), TEST.replace("  await page.goto(url);", "  await page.addInitScript(() => {});\n  await page.goto(url);")).unwrap();
    assert!(d.err(&["run", "cart-nan", T]).contains("uses `addInitScript`"));
    fs::write(d.p(T), TEST).unwrap();
    assert!(d.out(&["run", "cart-nan", T]).contains("🔒 locked"));
}
