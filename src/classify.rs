//! Decide, from Playwright's JSON report alone, whether a test is red for the reason the frozen spec names.
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use std::sync::LazyLock;

static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
static EXPECTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^Expected[^:\n]*:\s*(.*)$").unwrap());
static RECEIVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^Received[^:\n]*:\s*(.*)$").unwrap());
// Playwright's own assertion header, e.g. `expect(received).toBe(expected)` or `expect(locator).toHaveText(expected) failed`
static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^expect\((received|locator|page|apiResponse)\)\.(not\.)?\w+\(").unwrap());
static REGEX_LIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/(.*)/([a-z]*)$").unwrap());

pub struct Run { pub title: String, pub status: String, pub expected_status: String, pub message: String }
pub struct Kind { pub kind: &'static str, pub why: String, pub received: Option<String> }

pub fn results(report: &Value) -> Vec<Run> {
    fn walk(s: &Value, out: &mut Vec<Run>) {
        for sp in s["specs"].as_array().into_iter().flatten() {
            for t in sp["tests"].as_array().into_iter().flatten() {
                for r in t["results"].as_array().into_iter().flatten() {
                    let err = r["errors"].get(0).filter(|e| !e.is_null()).unwrap_or(&r["error"]);
                    out.push(Run {
                        title: sp["title"].as_str().unwrap_or("").into(),
                        status: r["status"].as_str().unwrap_or("").into(),
                        expected_status: t["expectedStatus"].as_str().unwrap_or("").into(),
                        message: ANSI.replace_all(err["message"].as_str().unwrap_or(""), "").into(),
                    });
                }
            }
        }
        for c in s["suites"].as_array().into_iter().flatten() { walk(c, out); }
    }
    let mut out = Vec::new();
    for s in report["suites"].as_array().into_iter().flatten() { walk(s, &mut out); }
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.starts_with('"') { if let Ok(v) = serde_json::from_str::<String>(s) { return v; } }
    for q in ['"', '\'', '`'] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) { return s[1..s.len() - 1].into(); }
    }
    s.into()
}

/// Playwright prints JS regex literals; compile the common subset. Unsupported syntax → None (treated as no match).
fn js_regex(lit: &str) -> Option<Regex> {
    let c = REGEX_LIT.captures(lit.trim())?;
    let flags = &c[2];
    RegexBuilder::new(&c[1]).case_insensitive(flags.contains('i')).multi_line(flags.contains('m')).dot_matches_new_line(flags.contains('s')).build().ok()
}

fn first_line(s: &str) -> String { s.lines().next().unwrap_or("").to_string() }

/// `expected: None` means the spec only knows the symptom (`Expected: not "<observed>"`): the test must assert it is gone.
pub fn classify_run(run: &Run, expected: Option<&str>, observed: Option<&str>) -> Kind {
    let k = |kind, why: String, received| Kind { kind, why, received };
    if run.status == "passed" { return k("pass", String::new(), None); }
    let msg = &run.message;
    // expect(value, "message") prints the message first, then the usual expect(...) block
    let assertion = msg.starts_with("Error: expect(") || (msg.starts_with("Error: ") && msg.lines().skip(1).any(|l| HEADER.is_match(l)));
    if !assertion { return k("invalid", if msg.is_empty() { run.status.clone() } else { first_line(msg) }, None); }
    if msg.contains("element(s) not found") { return k("not-found", "locator matched nothing".into(), None); }
    let exp = EXPECTED.captures(msg).map(|c| c[1].to_string());
    // a failing not.toBe(x) / not.toEqual(x) prints no Received line: the received value is x itself (e.g. an API status)
    let equal_neg = msg.contains(").not.toBe(") || msg.contains(").not.toEqual(") || msg.contains(").not.toStrictEqual(");
    let rec = RECEIVED.captures(msg).map(|c| c[1].to_string())
        .or_else(|| exp.as_deref().and_then(|e| e.trim().strip_prefix("not ")).filter(|_| equal_neg).map(String::from));
    let (Some(exp), Some(rec)) = (exp, rec) else {
        return k("invalid", first_line(msg), None);
    };
    let received = unquote(&rec);
    // not.toHaveText("$NaN") / not.toContainText("NaN"): asserting the symptom is gone is the right reason
    // when the forbidden text is part of what the screenshot shows and not part of the correct value
    if let Some(neg) = exp.trim().strip_prefix("not ") {
        let hits = |s: &str| match js_regex(neg) {
            Some(re) => re.is_match(s),
            None => { let f = unquote(neg); !f.is_empty() && !neg.trim().starts_with('/') && s.contains(&f) }
        };
        // with no known right value, only forbidding the exact symptom is safe: not.toContainText("$") would also forbid a correct "$42.00"
        let exact = |o: &str| match js_regex(neg) {
            Some(re) => re.find(o).is_some_and(|m| m.start() == 0 && m.end() == o.len()),
            None => unquote(neg) == o,
        };
        return match observed {
            Some(o) if expected.is_none() && !exact(o) => k("wrong-expectation", format!("asserts {exp}; with Expected: not \"{o}\", forbid exactly \"{o}\""), Some(received)),
            Some(o) if hits(o) && !expected.is_some_and(|e| hits(e)) => k("valid", String::new(), Some(received)),
            _ => k("wrong-expectation", format!("asserts {exp}, which is not the reported symptom"), Some(received)),
        };
    }
    let Some(expected) = expected else {
        let o = observed.unwrap_or("");
        return k("wrong-expectation", format!("asserts {exp}, but the spec only knows the symptom: assert it is gone, e.g. not.toHaveText(\"{o}\")"), Some(received));
    };
    let matches = match js_regex(&exp) {
        Some(re) => re.is_match(expected) && !re.is_match(&received),
        None if REGEX_LIT.is_match(exp.trim()) => false,
        None => unquote(&exp) == expected,
    };
    if matches { k("valid", String::new(), Some(received)) }
    else { k("wrong-expectation", format!("asserts {exp}, spec expects \"{expected}\""), Some(received)) }
}

/// verdict: RED_VALID | RED_INVALID | FLAKY | GREEN. `keep` picks the tests that count.
pub fn classify(report: &Value, expected: Option<&str>, observed: Option<&str>, keep: impl Fn(&Run) -> bool) -> Value {
    let runs: Vec<(Run, Kind)> = results(report).into_iter().filter(|r| keep(r)).map(|r| { let k = classify_run(&r, expected, observed); (r, k) }).collect();
    let all = |kind: &str| !runs.is_empty() && runs.iter().all(|(_, k)| k.kind == kind);
    let (verdict, why) = if runs.is_empty() { ("RED_INVALID", "no test ran".to_string()) }
        else if all("valid") { ("RED_VALID", String::new()) }
        else if all("pass") { ("GREEN", "passes on HEAD: it does not reproduce the bug".into()) }
        else if runs.iter().any(|(_, k)| k.kind == "pass") { ("FLAKY", "some runs passed, some failed".into()) }
        else { ("RED_INVALID", runs.iter().find(|(_, k)| k.kind != "valid").map(|(_, k)| k.why.clone()).unwrap_or_default()) };
    let symptom = verdict == "RED_VALID" && observed.is_some_and(|o| runs.iter().all(|(_, k)| k.received.as_deref().is_some_and(|r| r.contains(o))));
    json!({
        "verdict": verdict, "why": why, "symptomMatched": symptom,
        "runs": runs.iter().map(|(r, k)| json!({"title": r.title, "status": r.status, "expectedStatus": r.expected_status, "kind": k.kind, "why": k.why, "received": k.received})).collect::<Vec<_>>(),
    })
}
