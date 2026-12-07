//! Classifier benchmark + verdict tests on a real Playwright 1.65 JSON report (bench/assertions.spec.mjs),
//! one spec per assertion style, titled "<truth> | <expected> | <name>".
use redshot::classify::{classify, classify_run, results};
use serde_json::{json, Value};

fn probe() -> Value { serde_json::from_str(include_str!("../bench/assertions-report.json")).unwrap() }
fn only(titles: &[&str]) -> Value {
    let mut p = probe();
    for s in p["suites"].as_array_mut().unwrap() {
        let specs: Vec<Value> = s["specs"].as_array().unwrap().iter().filter(|sp| titles.contains(&sp["title"].as_str().unwrap())).cloned().collect();
        s["specs"] = json!(specs);
    }
    p
}
fn verdict(titles: &[&str], expected: &str) -> Value { classify(&only(titles), expected, Some("$NaN"), |_| true) }

#[test]
fn classifier_benchmark() {
    let (mut ok, mut n) = (0, 0);
    for r in results(&probe()) {
        let parts: Vec<&str> = r.title.split(" | ").collect();
        let got = if classify_run(&r, parts[1], Some("$NaN")).kind == "valid" { "valid" } else { "invalid" };
        n += 1;
        ok += (got == parts[0]) as i32;
        println!("{} {:<7} → {:<7} {}", if got == parts[0] { "✓" } else { "✗" }, parts[0], got, parts[2]);
    }
    println!("\nclassifier: {ok}/{n} correct");
    assert_eq!(ok, n);
}

#[test]
fn verdicts() {
    let v = verdict(&["valid | $42.00 | toHaveText string", "valid | $42.00 | awaited soft assertion"], "$42.00");
    assert_eq!(v["verdict"], "RED_VALID");
    assert_eq!(v["symptomMatched"], true);
    assert_eq!(verdict(&["invalid | $42.00 | wrong selector"], "$42.00")["verdict"], "RED_INVALID");
    assert_eq!(verdict(&["invalid | $42.00 | click timeout"], "$42.00")["verdict"], "RED_INVALID");
    assert_eq!(verdict(&["invalid | $42.00 | asserts the buggy value (passes)"], "$42.00")["verdict"], "GREEN");
    let other = verdict(&["valid | $42.00 | toHaveText string"], "$40.00");
    assert_eq!(other["verdict"], "RED_INVALID");
    assert!(other["why"].as_str().unwrap().contains("spec expects"));
    assert_eq!(verdict(&["valid | $42.00 | toHaveText string", "invalid | $42.00 | asserts the buggy value (passes)"], "$42.00")["verdict"], "FLAKY");
    assert_eq!(classify(&json!({"suites": []}), "$42.00", None, |_| true)["verdict"], "RED_INVALID");
}
