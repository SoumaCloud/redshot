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
fn verdict(titles: &[&str], expected: &str) -> Value { classify(&only(titles), Some(expected), Some("$NaN"), |_| true) }

#[test]
fn classifier_benchmark() {
    let (mut ok, mut n) = (0, 0);
    for r in results(&probe()) {
        let parts: Vec<&str> = r.title.split(" | ").collect();
        let got = if classify_run(&r, Some(parts[1]), Some("$NaN")).kind == "valid" { "valid" } else { "invalid" };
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
    assert_eq!(classify(&json!({"suites": []}), Some("$42.00"), None, |_| true)["verdict"], "RED_INVALID");
}

#[test]
fn symptom_only_spec() {
    // Expected: not "$NaN": only asserting the symptom is gone counts; a guessed positive value does not
    let v = |titles: &[&str]| classify(&only(titles), None, Some("$NaN"), |_| true);
    assert_eq!(v(&["valid | $42.00 | not.toHaveText the observed value"])["verdict"], "RED_VALID");
    assert_eq!(v(&["valid | $42.00 | not.toContainText the observed symptom"])["verdict"], "RED_INVALID"); // "NaN" is part of the symptom, not all of it
    let guessed = v(&["valid | $42.00 | toHaveText string"]);
    assert_eq!(guessed["verdict"], "RED_INVALID");
    assert!(guessed["why"].as_str().unwrap().contains("only knows the symptom"));
    assert_eq!(v(&["invalid | $42.00 | not.toContainText something absent from the bug"])["verdict"], "RED_INVALID");
}
