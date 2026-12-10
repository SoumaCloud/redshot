//! End-to-end on examples/cart-nan with real Playwright, in a temp copy. Skips when the demo's deps aren't installed.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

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
