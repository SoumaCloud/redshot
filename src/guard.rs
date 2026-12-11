//! PreToolUse policy. `decide` returns a reason to deny, or None to allow. Pure: no fs, no process.
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

pub const STATE: &str = "<case>";

// shortcut: Bash checks are regex heuristics, a determined agent can get around them; `redshot verify` in CI is the real backstop.
static READ_VERBS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(cat|head|tail|less|more|grep|rg|ag|ack|sed|awk|bat|find|ls|tree|nl|xxd|od|strings|vim?|nano|emacs|code|open|git\s+(show|diff|grep|blame|log))\b|\b(node|python3?|ruby|perl|deno|bun)\s+-[ec]\b").unwrap());
static WRITE_OPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\bsed\s+(-\S*\s+)*-i|\bperl\s+-\S*i|\bmv\b|\brm\b|\bcp\b|\bln\b|--write\b|--fix\b|\btruncate\b|\bdd\b|\bgit\s+(checkout|restore|rm|mv|stash|reset|clean)\b|\bnode\s+-e\b|\bpython3?\s+-c\b)").unwrap());
static PATCHES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(git\s+(apply|am)|patch)\b").unwrap());
static EXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\.\w{1,6}["')]*$"#).unwrap());
static OPEN_SPEC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\.redshot/cases/[^/]+/spec\.md$").unwrap());
static STATE_FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\.redshot/cases/[^/]+/state\.json$").unwrap());
// arguments may be single-quoted: the shell expands nothing inside '…', so an API URL's `&` or a JSON body is safe there
static TRUSTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*("([^"\n]*)"|'([^'\n]*)'|(\S+))(\s(?:'[^'\n]*'|[^;&|`$<>\n'])*)?$"#).unwrap());

const FILE_TOOLS: [&str; 7] = ["Read", "Grep", "Glob", "Edit", "Write", "MultiEdit", "NotebookEdit"];
const WRITE_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];

pub struct Ctx<'a> {
    pub root: &'a Path,
    pub blind: Option<&'a str>,
    /// locked file (root-relative) -> case id
    pub locks: &'a BTreeMap<String, String>,
    /// absolute paths of the real redshot binary / launcher; only these are trusted
    pub trusted: &'a [PathBuf],
}

/// Lexical path.resolve + path.relative against root; "../…" when outside.
pub(crate) fn rel(root: &Path, p: &str) -> String {
    let joined = if Path::new(p).is_absolute() { PathBuf::from(p) } else { root.join(if p.is_empty() { "." } else { p }) };
    let mut out: Vec<String> = Vec::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => { out.pop(); }
            Component::Normal(s) => out.push(s.to_string_lossy().into()),
            _ => {}
        }
    }
    let base: Vec<String> = root.components().filter_map(|c| match c { Component::Normal(s) => Some(s.to_string_lossy().into()), _ => None }).collect();
    if out.len() >= base.len() && out[..base.len()] == base[..] { out[base.len()..].join("/") } else { format!("../{}", out.join("/")) }
}

pub const AUTH: &str = ".redshot/auth.json";
const AUTH_MSG: &str = "redshot: .redshot/auth.json is the user's saved login session. Use it by path (Playwright `storageState`), never open it.";
// shortcut: like the Bash checks, a heuristic; `verify` can't see a leaked session, so keep auth.json out of git (redshot login adds the .gitignore).

pub(crate) fn in_redshot(r: &str) -> bool { r == ".redshot" || r.starts_with(".redshot/") }
fn bare(t: &str) -> &str { t.trim_matches(|c| c == '"' || c == '\'') }
pub(crate) fn pathy(t: &str) -> bool {
    !t.starts_with('-') && (t.contains('/') || t == "." || t == ".." || EXT.is_match(t) || t.contains('*'))
}
fn writes_to(cmd: &str, f: &str) -> bool {
    Regex::new(&format!(r"(>|\btee\s+(-a\s+)?)\s*\S*{}", regex::escape(f))).unwrap().is_match(cmd)
}
fn lock_msg(file: &str, case: &str) -> String {
    if case == STATE { format!("redshot: {file} is redshot state and only the redshot CLI changes it.") }
    else { format!("redshot: {file} is locked. Fix the code, not the test. When the bug is fixed run `redshot unlock {case} --fixed`.") }
}

/// A lone call to the real redshot binary is trusted; anything chained, or a look-alike binary, is not.
fn trusted_call(cmd: &str, ctx: &Ctx) -> bool {
    let Some(m) = TRUSTED.captures(cmd) else { return false };
    let prog = m.get(2).or(m.get(3)).or(m.get(4)).map(|x| x.as_str()).unwrap_or("");
    // the skill calls `<skill dir>/../../scripts/redshot`: compare resolved paths, not spellings
    let resolve = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.components().fold(PathBuf::new(), |mut acc, c| { if c == Component::ParentDir { acc.pop(); } else if c != Component::CurDir { acc.push(c); } acc }));
    prog == "redshot" || ctx.trusted.iter().any(|t| resolve(Path::new(prog)) == resolve(t))
}

pub fn decide(tool: &str, input: &Value, ctx: &Ctx) -> Option<String> {
    let mut locks: BTreeMap<String, String> = ctx.locks.clone();
    locks.insert(".redshot/locks.json".into(), STATE.into()); // redshot's own state is only written by the CLI
    locks.insert(".redshot/forbid.txt".into(), STATE.into()); // the human's mock ban: the agent can't loosen it
    let root = ctx.root;

    if FILE_TOOLS.contains(&tool) {
        let target = ["file_path", "notebook_path", "path"].iter().find_map(|k| input.get(*k).and_then(Value::as_str)).unwrap_or("");
        let r = rel(root, target);
        if r == AUTH { return Some(AUTH_MSG.into()); }
        if WRITE_TOOLS.contains(&tool) {
            if let Some(c) = locks.get(&r) { return Some(lock_msg(&r, c)); }
            if STATE_FILE.is_match(&r) { return Some(lock_msg(&r, STATE)); }
        }
        if let Some(b) = ctx.blind {
            if !in_redshot(&r) {
                return Some(format!("redshot blindfold: write the expected behaviour in .redshot/cases/{b}/spec.md from the screenshot alone, then run `redshot freeze {b}`. Source is hidden until then so the test can't inherit the bug."));
            }
        }
        return None;
    }
    if tool != "Bash" { return None; }

    let cmd = input.get("command").and_then(Value::as_str).unwrap_or("");
    if trusted_call(cmd, ctx) { return None; }
    if cmd.contains("auth.json") && cmd.split_whitespace().any(|t| rel(root, bare(t)) == AUTH) { return Some(AUTH_MSG.into()); }
    let tokens: Vec<&str> = cmd.split(|c: char| c.is_whitespace() || ";&|()".contains(c)).filter(|t| !t.is_empty()).collect();
    let writes = WRITE_OPS.is_match(cmd);

    // shell writes into .redshot/: only an unfrozen spec.md may be written that way
    for t in tokens.iter().filter(|t| t.contains(".redshot")) {
        let r = rel(root, bare(t));
        if !in_redshot(&r) { continue; }
        let open_spec = OPEN_SPEC.is_match(&r) && !locks.contains_key(&r);
        if !open_spec && (writes || writes_to(cmd, t)) { return Some(lock_msg(&r, STATE)); }
    }
    for (file, case) in &locks {
        if case != STATE && PATCHES.is_match(cmd) {
            return Some(format!("{} Patches can't be checked against locked tests, so they are off while a test is locked.", lock_msg(file, case)));
        }
        let base = file.rsplit('/').next().unwrap_or(file);
        for f in [file.as_str(), base] {
            if cmd.contains(f) && (writes || writes_to(cmd, f)) { return Some(lock_msg(file, case)); }
        }
        // a write aimed at a folder that contains the locked test
        let mut dirs: HashSet<String> = [".", "./", "*"].iter().map(|s| s.to_string()).collect();
        let mut d = Path::new(file).parent();
        while let Some(p) = d.filter(|p| !p.as_os_str().is_empty()) {
            let s = p.to_string_lossy().to_string();
            dirs.insert(format!("{s}/"));
            dirs.insert(s);
            d = p.parent();
        }
        if writes && tokens.iter().any(|t| dirs.contains(*t)) { return Some(lock_msg(file, case)); }
    }

    let Some(b) = ctx.blind else { return None };
    // hide only tokens that really resolve inside .redshot (so .redshot/../src stays visible to the check)
    let rest: String = cmd.split(' ').map(|t| if t.contains(".redshot") && in_redshot(&rel(root, bare(t))) { "" } else { t }).collect::<Vec<_>>().join(" ");
    let parts = || rest.split(|c: char| c.is_whitespace() || ";&|".contains(c)).filter(|t| !t.is_empty());
    let targets = parts().filter(|t| !t.starts_with('-') && !READ_VERBS.is_match(t)).count();
    let outside = parts().any(pathy) || rest.contains('<') || rest.contains("$(") || rest.contains('`');
    if (READ_VERBS.is_match(&rest) && targets > 0) || outside {
        return Some(format!("redshot blindfold: shell reads are off until `redshot freeze {b}`. Only .redshot/ is visible."));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(blind: Option<&str>, locked: &[&str], tool: &str, input: Value) -> Option<String> {
        let locks = locked.iter().map(|f| (f.to_string(), "cart".to_string())).collect();
        let trusted = [PathBuf::from("/opt/redshot/scripts/redshot")];
        decide(tool, &input, &Ctx { root: Path::new("/repo"), blind, locks: &locks, trusted: &trusted })
    }

    #[test]
    fn state_files_are_cli_only() {
        for blind in [None, Some("cart")] {
            assert!(run(blind, &[], "Edit", json!({"file_path": "/repo/.redshot/locks.json"})).unwrap().contains("redshot state"));
            assert!(run(blind, &[], "Write", json!({"file_path": ".redshot/cases/cart/state.json"})).unwrap().contains("redshot state"));
            assert!(run(blind, &[], "Bash", json!({"command": "echo {} > .redshot/locks.json"})).unwrap().contains("redshot state"));
            assert!(run(blind, &[], "Write", json!({"file_path": "/repo/.redshot/forbid.txt"})).unwrap().contains("redshot state"));
            assert!(run(blind, &[], "Bash", json!({"command": "echo > .redshot/forbid.txt"})).unwrap().contains("redshot state"));
        }
    }

    #[test]
    fn only_the_real_binary_is_trusted() {
        assert_eq!(run(Some("cart"), &[], "Bash", json!({"command": "/opt/redshot/scripts/redshot freeze cart"})), None);
        assert_eq!(run(Some("cart"), &[], "Bash", json!({"command": "redshot freeze cart"})), None);
        assert!(run(Some("cart"), &[], "Bash", json!({"command": "/tmp/x/redshot freeze cart"})).is_some());
        // the path the skill actually uses, with a file argument (observe)
        assert_eq!(run(Some("cart"), &[], "Bash", json!({"command": "/opt/redshot/skills/redshot/../../scripts/redshot observe cart index.html"})), None);
        assert!(run(Some("cart"), &[], "Bash", json!({"command": "/opt/redshot/skills/../../tmp/redshot observe cart index.html"})).is_some());
        assert!(run(None, &["tests/cart.spec.ts"], "Bash", json!({"command": "redshot status && sed -i s/a/b/ tests/cart.spec.ts"})).is_some());
        // single-quoted arguments may hold & $ > (API URLs, JSON bodies); unquoted or double-quoted ones may not
        assert_eq!(run(Some("cart"), &[], "Bash", json!({"command": "redshot observe cart 'http://localhost:3000/api/o?a=1&b=2' --data '{\"q\":\"a>b\"}'"})), None);
        assert!(run(Some("cart"), &[], "Bash", json!({"command": "redshot observe cart 'x' && cat src/app.ts"})).is_some());
        assert!(run(Some("cart"), &[], "Bash", json!({"command": "redshot observe cart \"$(cat src/app.ts)\""})).is_some());
        assert!(run(Some("cart"), &[], "Bash", json!({"command": "redshot observe cart 'x' 'y; cat src/app.ts"})).is_some());
    }

    #[test]
    fn login_session_is_never_read() {
        for blind in [None, Some("cart")] {
            assert!(run(blind, &[], "Read", json!({"file_path": "/repo/.redshot/auth.json"})).unwrap().contains("login session"));
            assert!(run(blind, &[], "Bash", json!({"command": "cat .redshot/auth.json"})).unwrap().contains("login session"));
        }
        assert_eq!(run(None, &[], "Read", json!({"file_path": "/repo/tests/auth.json"})), None);
    }

    #[test]
    fn rel_resolves_dotdot() {
        assert_eq!(rel(Path::new("/repo"), ".redshot/../src/x.ts"), "src/x.ts");
        assert_eq!(rel(Path::new("/repo"), "/repo/.redshot/locks.json"), ".redshot/locks.json");
        assert!(rel(Path::new("/repo"), "/etc/passwd").starts_with("../"));
    }
}
