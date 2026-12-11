//! `observe --cmd/--setup`: only the project's own entry points, run without a shell.
//! The agent can't change project files while blindfolded, so an entry point that already exists can't be turned into a source dump.
use crate::guard::{in_redshot, pathy, rel};
use regex::Regex;
use std::fs;
use std::path::Path;

const FORMS: &str = "redshot: --cmd/--setup take one of the project's own entry points:\n  npm|pnpm|yarn|bun run <script in package.json> · make <target in the Makefile>\n  node|python3|ruby|php|bash|sh|bun|tsx <file in the project> · python3 -m <module in the project> · deno run [--allow-…] <file>\n  ./path/to/executable · cargo run [--release] [--bin name] · go run <package in the project>\n  ansible-playbook <playbook.yml in the project> [-i inventory] [--limit …] [-e …]";
// shortcut: extension list, not content sniffing; add one here when a language is missing.
const CODE: &[&str] = &["js", "mjs", "cjs", "ts", "mts", "cts", "tsx", "jsx", "py", "rb", "go", "rs", "java", "kt", "php", "cs", "c", "cc", "cpp", "h", "hpp", "swift", "scala", "ex", "exs", "vue", "svelte", "sql", "sh", "pl", "lua"];

/// Words of a command line, honouring '…' and "…" (no escapes, no expansion: nothing runs through a shell).
pub fn split(cmd: &str) -> Result<Vec<String>, String> {
    let (mut out, mut cur, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for ch in cmd.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => { quote = Some(ch); any = true; }
            (None, c) if c.is_whitespace() => { if any || !cur.is_empty() { out.push(std::mem::take(&mut cur)); } any = false; }
            (None, c) => cur.push(c),
        }
    }
    if quote.is_some() { return Err("redshot: unclosed quote in the command.".into()); }
    if any || !cur.is_empty() { out.push(cur); }
    if out.is_empty() { return Err("redshot: the command is empty.".into()); }
    Ok(out)
}

/// Ok when argv starts with a project entry point and passes it no source file. `env:NAME` is allowed only in arguments.
pub fn check(argv: &[String], root: &Path) -> Result<(), String> {
    let a: Vec<&str> = argv.iter().map(String::as_str).collect();
    let file_in = |p: &str| { let r = rel(root, p); !r.starts_with("../") && !in_redshot(&r) && root.join(&r).is_file() };
    let prog = a[0];
    if prog.contains('/') && !file_in(prog) { return Err(format!("redshot: {prog} is not a file in this project (or it is in .redshot).")); }
    let base = Path::new(prog).file_name().and_then(|b| b.to_str()).unwrap_or("");
    let arg = |i: usize| a.get(i).copied().unwrap_or("");
    let scripts = || fs::read_to_string(root.join("package.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["scripts"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>())).unwrap_or_default();
    let interp = Regex::new(r"^(node|python3?(\.\d+)?|ruby|php|bash|sh|zsh|bun|tsx|ts-node)$").unwrap();
    let entry = match base {
        "npm" | "pnpm" | "bun" if arg(1) == "run" && scripts().iter().any(|s| s == arg(2)) => 3,
        "yarn" if arg(1) == "run" && scripts().iter().any(|s| s == arg(2)) => 3,
        "yarn" if scripts().iter().any(|s| s == arg(1)) => 2,
        "make" => {
            let mk = ["Makefile", "makefile", "GNUmakefile"].iter().find_map(|f| fs::read_to_string(root.join(f)).ok()).unwrap_or_default();
            let t = arg(1);
            if t.is_empty() || t.starts_with('-') || !Regex::new(&format!(r"(?m)^{}\s*:", regex::escape(t))).unwrap().is_match(&mk) { return Err(FORMS.into()); }
            2
        }
        b if b.starts_with("python") && interp.is_match(b) && arg(1) == "-m" => {
            let m = arg(2).replace('.', "/");
            let found = ["", "src/"].iter().any(|d| file_in(&format!("{d}{m}.py")) || file_in(&format!("{d}{m}/__main__.py")));
            if m.is_empty() || m.contains("..") || !found { return Err(format!("redshot: python -m {} is not a module of this project.", arg(2))); }
            3
        }
        b if interp.is_match(b) && !arg(1).starts_with('-') && file_in(arg(1)) => 2,
        "deno" if arg(1) == "run" => {
            let i = 2 + a[2..].iter().take_while(|t| t.starts_with("--allow-") || **t == "-A").count();
            if !file_in(arg(i)) { return Err(FORMS.into()); }
            i + 1
        }
        "cargo" if arg(1) == "run" && root.join("Cargo.toml").is_file() => {
            let mut i = 2;
            while let Some(t) = a.get(i) {
                match *t {
                    "--release" | "-q" | "--quiet" => i += 1,
                    "--bin" | "-p" | "--package" | "--example" if a.get(i + 1).is_some_and(|n| !n.starts_with('-')) => i += 2,
                    "--" => { i += 1; break }
                    _ => return Err(FORMS.into()),
                }
            }
            i
        }
        // infra: the playbook as production runs it; its options are checked below like any argument (no .py inventories or vault scripts)
        "ansible-playbook" if a[1..].iter().any(|t| (t.ends_with(".yml") || t.ends_with(".yaml")) && file_in(t)) => 1,
        "go" if arg(1) == "run" && { let r = rel(root, arg(2)); !arg(2).is_empty() && !r.starts_with("../") && !in_redshot(&r) && root.join(&r).exists() } => 3,
        _ if prog.contains('/') => {
            use std::os::unix::fs::PermissionsExt;
            if fs::metadata(root.join(rel(root, prog))).map(|m| m.permissions().mode() & 0o111 == 0).unwrap_or(true) { return Err(format!("redshot: {prog} is not executable.")); }
            1
        }
        _ => return Err(FORMS.into()),
    };
    let entry = entry.min(a.len());
    if a[..entry].iter().any(|t| t.contains("env:")) { return Err("redshot: env:NAME may only stand in an argument, not in the program or script name.".into()); }
    for t in &a[entry..] {
        let v = t.split_once('=').map_or(*t, |(_, v)| v);
        if !pathy(v) { continue }
        let r = rel(root, v);
        if r.starts_with("../") || in_redshot(&r) { return Err(format!("redshot: {t} is outside the project or inside .redshot.")); }
        if Path::new(&r).extension().and_then(|e| e.to_str()).is_some_and(|e| CODE.contains(&e.to_ascii_lowercase().as_str())) {
            return Err(format!("redshot: {t} passes a source file to the command; that would show code while the blindfold is on."));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_a_shell_without_expanding() {
        assert_eq!(split(r#"node a.js 'x y' "p;w" $HOME"#).unwrap(), ["node", "a.js", "x y", "p;w", "$HOME"]);
        assert_eq!(split("a ''").unwrap(), ["a", ""]);
        assert!(split("a 'b").is_err() && split("  ").is_err());
    }

    #[test]
    fn only_project_entry_points() {
        let d = std::env::temp_dir().join(format!("redshot-cmd-{}", std::process::id()));
        let root = fs::canonicalize({ fs::create_dir_all(d.join("app/jobs")).unwrap(); fs::create_dir_all(d.join("bin")).unwrap(); fs::create_dir_all(d.join(".redshot")).unwrap(); fs::create_dir_all(d.join("inventory")).unwrap(); &d }).unwrap();
        fs::write(root.join("package.json"), r#"{"scripts":{"nightly":"node jobs/n.js","db:seed":"x"}}"#).unwrap();
        fs::write(root.join("Makefile"), "cleanup:\n\techo hi\n").unwrap();
        for f in ["jobs.js", "app/jobs/cleanup.py", "app/__init__.py", ".redshot/leak.py", "src.ts", "Cargo.toml", "site.yml", "inventory/prod.ini", ".redshot/x.yml"] { fs::write(root.join(f), "").unwrap(); }
        fs::write(root.join("bin/job"), "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("bin/job"), fs::Permissions::from_mode(0o755)).unwrap();
        let ok = |c: &str| check(&split(c).unwrap(), &root);
        for c in ["npm run nightly", "pnpm run db:seed", "yarn nightly", "make cleanup", "python3 -m app.jobs.cleanup --dry-run", "node jobs.js --date 2026-01-01",
                  "./bin/job", "bin/job --user env:USER", "cargo run --release --bin nightly -- --once", "node jobs.js --out=out/report.json",
                  "ansible-playbook site.yml", "ansible-playbook -i inventory/prod.ini site.yml --limit web1 -e env=staging --check --diff"] {
            assert_eq!(ok(c), Ok(()), "{c}");
        }
        for c in ["cat src.ts", "node -e 1", "node -p 1", "python3 -c 1", "python3 -m tokenize src.ts", "python3 -m json.tool", "npm run lint", "npm exec cat",
                  "make", "make -f x", "bash -c ls", "node .redshot/leak.py", "python3 .redshot/leak.py", "node jobs.js src.ts", "node jobs.js --config=src.ts",
                  "node jobs.js ../x", "./jobs.js", "/bin/cat src.ts", "env cat src.ts", "npx cat src.ts", "node env:X", "cargo run --manifest-path x", "go run /tmp/x", "less src.ts",
                  "ansible-playbook", "ansible-playbook /tmp/x.yml", "ansible-playbook .redshot/x.yml", "ansible-playbook site.yml -i inv.py", "ansible-playbook site.yml --vault-password-file=app/jobs/cleanup.py"] {
            assert!(ok(c).is_err(), "{c}");
        }
        fs::remove_dir_all(&root).ok();
    }
}
