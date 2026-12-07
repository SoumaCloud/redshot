# AGENTS.md — redshot

Read SPEC.md fully before writing code. It is the source of truth; if reality differs (hook fields, transcript format, reporter JSON), verify against current docs, update SPEC.md, then code.

Rules:
- Build milestones in order (M0 → M1 → …). Stop after each milestone, run `cargo test --release`, and summarise what works and what does not.
- Rust (stable), crates: regex, serde_json, sha2. Integration tests live in tests/ and run with `cargo test --release`; Playwright is only used to run the user's tests.
- Keep format-specific parsing in its single module named in SPEC.md §5.
- No dashboard, web server, telemetry or network calls beyond what SPEC.md names.
- Never modify the user's tracked files except through the explicit commands in SPEC.md; never force-push or rewrite history.
- Commits: `git commit -s` (DCO sign-off), using the configured git identity. No AI co-author trailers.
