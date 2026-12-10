//! redshot: bug screenshot → red Playwright test the agent can't fake.
//! Commands: new, freeze, run, verify, unlock, status, hook, classify.
use redshot::{classify::classify, guard};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::sync::LazyLock;

static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]*test\.fail\(\);?[ \t]*//[ \t]*redshot.*\n?").unwrap());

fn die(msg: impl AsRef<str>, code: i32) -> ! { eprintln!("{}", msg.as_ref()); exit(code) }
/// The frozen expectation as shown to the user: "$42.00", or not "$NaN" for a symptom-only spec.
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

// Renders a page the way a user sees it: a screenshot and the visible text, never the source.
const OBSERVE_JS: &str = r#"
const req = require('module').createRequire(process.cwd() + '/');
let pw; try { pw = req('@playwright/test'); } catch { pw = req('playwright'); }
const [target, png, txt] = process.argv.slice(1);
const url = /^https?:\/\//.test(target) ? target : require('url').pathToFileURL(target).href;
(async () => {
  let b; try { b = await pw.chromium.launch(); } catch { b = await pw.chromium.launch({ channel: 'chrome' }); }
  try {
    const page = await b.newPage({ viewport: { width: 1280, height: 800 } });
    const res = await page.goto(url, { waitUntil: 'load' });
    const type = (res && res.headers()['content-type']) || '';
    // a dev server also serves source files (/src/App.tsx); only rendered HTML pages may be observed
    if (url.startsWith('http') && !type.includes('text/html')) { console.error('redshot observe: ' + url + ' is not an HTML page (' + (type || 'no content-type') + ')'); process.exit(3); }
    await page.waitForTimeout(300);
    await page.screenshot({ path: png, fullPage: true });
    require('fs').writeFileSync(txt, await page.evaluate(() => document.body ? document.body.innerText : ''));
  } finally { await b.close(); }
})().catch(e => { console.error('redshot observe: ' + e.message.split('\n')[0]); process.exit(1); });
"#;

// shortcut: Playwright only; add Cypress/Vitest-browser runners when someone asks.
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
            fs::write(c.case_dir(&id).join("spec.md"), format!("# {id}\n\nArtifact: {artifact}\nObserved: \"<exact text the screenshot shows>\"\nExpected: \"<exact text it should show>\"\n(If the screenshot can't show the right text, write instead: Expected: not \"<the Observed text>\")\n\nSteps:\n1. <how to reach the screen>\n")).unwrap();
            c.save(&json!({"id": id, "phase": "blind", "artifact": artifact, "created": now()}));
            let look = if img.is_some() { format!("Look at .redshot/cases/{id}/{artifact}") } else { format!("No screenshot: see the bug yourself with `redshot observe {id} <url or page.html>`") };
            println!("redshot: case {id} · blindfold on\n  1. {look}\n  2. Fill Observed/Expected/Steps in .redshot/cases/{id}/spec.md from what you saw and the user's words only\n  3. redshot freeze {id}");
        }
        "observe" => {
            // see the bug like a user while blindfolded: rendered page only, never source files
            let usage = "redshot observe <case> <http(s) URL | path/to/page.html>";
            let c = Ctx::here();
            let s = c.state(&pos(1, usage));
            let id = s["id"].as_str().unwrap().to_string();
            if !matches!(s["phase"].as_str(), Some("blind" | "repro")) { die(format!("redshot: {id} is {}; observe is for before the test is locked.", s["phase"].as_str().unwrap_or("?")), 1) }
            let target = pos(2, usage);
            let target = if target.starts_with("http://") || target.starts_with("https://") { target } else {
                let p = c.root.join(target.strip_prefix("file://").unwrap_or(&target));
                let html = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
                if !html { die("redshot observe: only http(s) URLs and .html pages. It shows what a user sees, not source files.", 1) }
                let Ok(abs) = fs::canonicalize(&p) else { die(format!("redshot observe: {} not found", p.display()), 1) };
                if !abs.starts_with(&c.root) { die("redshot observe: the page must be inside this project.", 1) }
                abs.to_string_lossy().into_owned()
            };
            let (png, txt) = (c.case_dir(&id).join("observed.png"), c.case_dir(&id).join("observed.txt"));
            let o = Command::new("node").arg("-e").arg(OBSERVE_JS).args([&target, &png.to_string_lossy().into_owned(), &txt.to_string_lossy().into_owned()])
                .current_dir(&c.root).output().unwrap_or_else(|e| die(format!("redshot: can't run node: {e}"), 1));
            if !o.status.success() { die(String::from_utf8_lossy(&o.stderr).trim().to_string(), 1) }
            let text = fs::read_to_string(&txt).unwrap_or_default();
            let shown: String = text.chars().take(2000).collect();
            println!("redshot: observed {target}\n  screenshot .redshot/cases/{id}/observed.png · text .redshot/cases/{id}/observed.txt\n---\n{shown}{}", if text.chars().count() > 2000 { "\n…" } else { "" });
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
            s["phase"] = "repro".into(); s["observed"] = observed.clone().into(); s["expected"] = expected.clone().into();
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
            if !MARKER.is_match(&fs::read_to_string(&file).unwrap_or_default()) { die("redshot: add `test.fail(); // redshot: known bug` as the first line of the test body so the suite stays green until the fix.", 1) }
            let (expected, observed) = (s["expected"].as_str().map(String::from), s["observed"].as_str().map(String::from));
            let res = classify(&playwright(&file).unwrap_or_else(|e| die(e, 1)), expected.as_deref(), observed.as_deref(), |r| r.expected_status == "failed");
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
            let matched = if res["symptomMatched"] == true { " · matches screenshot" } else { "" };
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
            fs::write(&abs, MARKER.replace(&before, "").as_ref()).unwrap();
            let titles: Vec<String> = s["titles"].as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
            let report = playwright(abs.to_str().unwrap()).unwrap_or_else(|e| { fs::write(&abs, &before).ok(); die(format!("{e}\nTest restored and still locked."), 1) });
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
            println!("redshot new <screenshot> | new --note \"...\" | observe <case> <url> | freeze <case> | run <case> <test> | verify [--base ref] | unlock <case> --fixed | status | classify <report> --expected X");
            if !matches!(cmd, "" | "help" | "--help") { exit(1) }
        }
    }
}
