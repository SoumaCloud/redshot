# redshot — build spec

> Original build spec, written for a Node implementation. The shipped code is Rust (`src/*.rs`); behaviour is the same.

> Turn a bug screenshot into a red test your agent isn't allowed to fake.

Status: research complete 2026-12-06, ready for a first build. Research notes and the full opportunity report are in
`~/research_notes/Novel Claude Code skill opportunities/` and `~/reports/Novel Claude Code skill opportunities.md`.

---

## 1. The problem, with evidence

Bug reports arrive as screenshots and screen recordings. When an agent turns one into a test, two things go wrong:

1. **It reads the buggy code and encodes the bug as the expected behaviour.**
   - "AI generated tests asserted that the defective behavior was correct" was a factor in every severe defect one HN commenter handled this year: https://news.ycombinator.com/item?id=50064118
   - Another: such tests "embed existing bugs as testable patterns that fail when fixed": https://news.ycombinator.com/item?id=50062158
   - Tracker: Claude "writes tests with wrong expectations, then edits the tests to pass", #107802: https://github.com/anthropics/claude-code/issues/107802
   - A practitioner guide to turning a bug video into a Playwright repro warns that the **expected behaviour must come from the report, not the code**: https://www.developersdigest.tech/blog/bug-repro-video-playwright-screen-studio
2. **The tooling default points the other way.**
   - Playwright's own healer agent ends with "either a passing test or a skipped test" when it thinks functionality is broken.
   - Its planner takes text and Markdown, not images: https://playwright.dev/docs/test-agents

A related blind spot: completion and test hooks can be sidestepped through Bash. The Andon author says so in #104504: https://github.com/anthropics/claude-code/issues/104504

**Where the evidence is weak.**
- No thread literally asks for "screenshot → failing test". The demand is inferred from the two failures above and from the fact that three people built ★0–1 prototypes of it in 2026 (see §2).
- No Reddit, X or Discord data was collected.

## 2. Competitors (checked 2026-12-06)

| Project | ★ / dates | What it does | What it leaves open |
|---|---|---|---|
| [toMYASDESIGNER/ReproSight](https://github.com/toMYASDESIGNER/ReproSight) | 0 / created 2026-07-17, last push 07-18, 4 commits | **Closest.** OpenAI Build Week hackathon Codex plugin: screenshot + bug text → browser repro → failing regression test → patch → HTML evidence report. | The **user supplies the expected behaviour**. The agent self-reports test status (`record --status failed --exit-code 1`), so the evidence is self-attested. No source blindfold, no failure-reason check, no lock against healing. Demo app only. Abandoned. |
| [justseiji/ReproLab](https://github.com/justseiji/ReproLab) | 1 / 2026-10-27 | Text bug report → bounded browser repro → verdict from deterministic code → Playwright test. | Text only, no images. **Only works on its bundled demo store.** Its "verdict from code, never the model" principle is worth copying. |
| [kay2studiosxyz/breakfirst](https://github.com/kay2studiosxyz/breakfirst) | 0 / 2026-07-29 | A swarm of QA agents explores the app; each finding ships a failing test. | Agents find the bugs; it doesn't start from a user's bug artifact. |
| [microsoft/playwright-mcp](https://github.com/microsoft/playwright-mcp) + Playwright test agents | 40,569 / 2026-12-01 | Browser control; planner, generator and healer agents work from text plans. | No image input, and the healer makes failing tests pass or skips them. |
| Replay MCP ([replay-cli](https://github.com/replayio/replay-cli)) | 36 | A human reproduces the bug in Replay Browser; the agent diagnoses it. | Diagnosis, not a committed test. |
| QuickCast QA Assistant, Bug0 Studio, SnapToSpec, klavity (★5) | unverified / commercial / hackathon / 5 | Recording → Playwright script; hosted bug reporting with "self-healing". | Record happy paths or heal tests. None proves the test is red for the reported symptom. |

**Honest verdict.**
- "Screenshot → failing test" as a concept **has been prototyped** (ReproSight, ReproLab), but only at ★0–1, as hackathon or demo-store projects, and abandoned or narrow.
- Nobody has built the **trust mechanics**, which are the real gap:
  - expectations derived blind from the artifact alone
  - proof that the test is red for the right reason
  - a lock that stops the test being healed
  - a red→green receipt
- Pitch the trust mechanics, not "screenshot to test".

## 3. The mechanism: five gates

```
 artifact ─▶ [1 BLINDFOLD] ─▶ spec.md (frozen) ─▶ [2 REPRODUCE] ─▶ test ─▶ [3 RED-FOR-THE-RIGHT-REASON]
                                                                              │
                                     PR receipt ◀─ [5 RED→GREEN PROOF] ◀─ [4 LOCK] ◀─┘
```

### Gate 1: Blindfold (the expectation comes from the artifact, never the code)
- **Inputs accepted:**
  - an image
  - a video (ffmpeg extracts scene-change keyframes, max ~8)
  - a **GitHub issue URL**: `gh issue view --json body,comments`, then download the images. "Paste an issue URL" is a proven viral UX pattern.
- **Phase 1 hooks:** while `.redshot/<case>/phase == blind`, a `PreToolUse` hook **denies** `Read`, `Grep` and `Glob` on application source paths. Paths come from config, defaulting to everything except `tests/`, `e2e/`, `.redshot/` and `package.json`.
- **It also inspects `Bash` commands** for `cat`/`less`/`head`/`grep`/`rg`/`sed -n`/editor invocations touching those paths. This is best effort, and the README says so.
- **Output:** Claude writes `spec.md` from the artifact plus the user's words only:
  - observed vs expected
  - repro steps
  - the exact visible symptom ("Total shows `$NaN`; expected `$42.00`")
- `spec.md` is then **frozen**: its sha256 is stored, and later edits are denied.
- Unlocking the blindfold requires a frozen spec.

### Gate 2: Reproduce
- Drive the running app with Playwright, either directly or via the Playwright MCP, until the symptom appears.
- Screenshot the reproduced state.
- Source reads are now allowed, because selectors and data setup need them. The expectation is already frozen.

### Gate 3: Red for the right reason (verdict by code, not the model)
- Run the new test on HEAD **3×** with the JSON reporter (`--reporter=json`, `--retries=0`).
- Classify each failure deterministically:
  - `RED_VALID`: an assertion failure whose expected value matches the frozen spec's expected value, e.g. `toHaveText("$42.00")` received `"$NaN"`.
  - `RED_INVALID`: timeout, `locator not found`, navigation, setup or fixture error, or a network failure.
  - `FLAKY`: the 3 runs disagree.
  - `GREEN`: the test passes on HEAD, so it doesn't reproduce the bug.
- Only `RED_VALID` on 3 of 3 runs proceeds. Otherwise loop back to gate 2, with a cap of 3 attempts, then stop and report honestly.
- The report shows **the user's screenshot next to the reproduced screenshot**. This side-by-side is the shareable artifact.

### Gate 4: Lock (anti-heal)
- Commit the test marked as a known bug (Playwright `test.fail()` plus a `@redshot` tag), along with `spec.md` and the proof log.
- Record the test file's hash in `.redshot/locks.json`. A `PreToolUse` hook then **denies Edit/Write to locked tests** and Bash writes to them (`sed -i`, `>`, `tee`, `git checkout --`).
- The only sanctioned change is `redshot unlock <case> --fixed`. It runs the test **without** the `test.fail()` marker, requires 3 of 3 passes, then removes the marker itself.
- `redshot verify` (also usable as a pre-commit hook or CI step) fails if:
  - a locked test's hash changed outside `unlock`
  - the test was deleted
  - a `.skip` appeared

### Gate 5: Red→green receipt
- After a fix, `redshot prove <case>` checks out the pre-fix commit in a temporary `git worktree`, runs the test (must be RED_VALID), runs it on the fix (must pass 3 of 3), and writes a Markdown receipt for the PR:
  - both screenshots
  - spec
  - commands
  - exit codes
  - commit SHAs
- Every line of the receipt comes from captured runner output. **Nothing in the receipt comes from the model**, which is the key difference from ReproSight.

## 4. Why this stands out

1. **Blindfold.** The only design that stops the test inheriting the bug: the expectation is frozen before any source is read.
2. **Red for the right reason.** A selector timeout is not a reproduction. It is classified by code, and the test must fail 3 times out of 3.
3. **Anti-heal lock.** The exact inverse of Playwright's healer default, enforced by hooks plus `verify` in CI.
4. **Receipts the agent can't write.** Every number comes from runner output and git.
5. **Issue URL in, red test out.** Works on real repos, not a demo store.
6. **Side-by-side image.** "Your screenshot | our reproduction" is the screenshot people will post.

**Deliberately not built:**
- auto-fixing the bug (that's the agent's normal job; redshot only proves it)
- a dashboard or web server
- mobile or desktop apps
- visual-diff pixel matching (the assertion is semantic; images are evidence only)

## 5. Architecture

Node ≥ 20, zero runtime dependencies. It uses the project's own `@playwright/test`, ffmpeg only if a video is given, and `gh` only for issue URLs.

```
redshot/
  .claude-plugin/plugin.json
  hooks/hooks.json                 # PreToolUse: blindfold + lock; Stop: remind of open cases
  skills/redshot/SKILL.md          # the 5-gate protocol, what the agent may/may not do per phase
  cli/redshot.mjs                  # CLI: new | status | run | unlock | verify | prove | report
  src/
    case.mjs                       # .redshot/<case>/ state machine: blind → repro → red → locked → fixed
    inputs.mjs                     # image | video (ffmpeg keyframes) | GitHub issue URL (gh)
    guard.mjs                      # path + Bash-command matcher for blindfold and lock (one place)
    runner/playwright.mjs          # run N×, parse JSON reporter, classify RED_VALID/INVALID/FLAKY/GREEN
    spec.mjs                       # parse frozen spec.md, extract expected values for the classifier
    worktree.mjs                   # temp worktree for prove; always cleaned up
    report.mjs                     # md receipt + side-by-side image embed
  templates/playwright.spec.ts     # test.fail() + @redshot tag + spec reference comment
  test/                            # node:test; fixtures/ = tiny buggy web app + recorded reporter JSON
  examples/cart-nan/               # the demo app used in the launch GIF
```

**Config** (`.redshot.json`, optional): `sourceGlobs`, `testDir`, `baseURL`, `startCommand` (e.g. `npm run dev`), `readyURL`.

**Safety:**
- The worktree is always removed (`try/finally`).
- Never run `git checkout` on the user's tree.
- The blindfold is **best effort** against a determined agent; say so in the README.
- `verify` in CI is the real enforcement.

**Verify before coding:**
- Current `PreToolUse` hook input and decision fields (`permissionDecision: deny` + reason).
- The plugin manifest schema at https://code.claude.com/docs.
- Playwright JSON reporter field names for the installed version.

## 6. Milestones

| M | Scope | Done when | Estimate |
|---|---|---|---|
| **M0** | Playwright runner + classifier with recorded reporter fixtures | Classifier labels 12 fixture outputs correctly (timeouts, wrong-value asserts, passes, flaky) | 1–2 days |
| **M1 (MVP)** | `new` (image only), frozen spec, Gate 3, commit with `test.fail()`, SKILL.md | Cart-NaN demo app: screenshot → committed RED_VALID test, end to end in Claude Code | +2–3 days |
| **M2** | Blindfold hook (tools + Bash), lock hook, `unlock --fixed`, `verify` | A scripted session that tries `cat src/cart.ts` in blind phase and `sed -i` on a locked test is denied both times | +2–3 days |
| **M3** | `prove` worktree receipt, side-by-side report, issue-URL and video input | PR receipt generated from a real fix commit | +2–3 days |
| **M4** | Cypress runner, Codex adapter, GitHub Action running `verify` | — | v1.1 |

Total realistic v1: **1.5–2 weeks**. Expect the most time to go into app startup, seed data and login state, not the gates.

## 7. Tests the build must include

- Classifier: wrong text, missing element (INVALID), timeout (INVALID), passes on HEAD (GREEN), 2 of 3 fail (FLAKY), assertion expecting the *buggy* value (must be rejected because it doesn't match the frozen spec).
- Guard: allowed test paths pass; `Read src/x.ts`, `rg foo src/`, `cat src/x.ts | head` are denied in blind phase; `sed -i` / `>` / `git checkout --` on a locked test are denied.
- Lock integrity: hash mismatch → `verify` exits 1; `.skip` added → exit 1; `unlock --fixed` with a still-failing test → refused.
- Worktree cleanup on error.

## 8. Launch

**15-second demo:**
1. Drag `cart-nan.png` ("Total: $NaN") into Claude Code: `/redshot this`.
2. A terminal line appears: `blindfold on · spec frozen: expected "$42.00"`.
3. `✗ cart total shows $NaN (expected $42.00) — RED_VALID 3/3 on HEAD a1b2c3 · committed tests/regressions/cart-nan.spec.ts · 🔒 locked`
4. Cut to the side-by-side: user screenshot | reproduced screenshot.
5. Claude tries to edit the test and gets `redshot: tests/regressions/cart-nan.spec.ts is locked — fix the code, not the test`.

**One-liner:** "Turn a bug screenshot into a red test your agent isn't allowed to fake."

**README order:**
1. The GIF.
2. The "locked, fix the code not the test" denial line. This is the meme.
3. Two install lines.
4. The 5 gates.
5. Known limits.

**Channels:** r/ClaudeAI, r/QualityAssurance and Playwright communities, then X with the side-by-side image, then Show HN.

**Naming:** `redshot` was free on npm on 2026-12-06; recheck before publishing.

## 9. Why it might fail

- **Flaky E2E.** A flaky "red" destroys trust faster than no test. The 3× runs and the FLAKY verdict help but don't solve it.
- **State-heavy bugs.** Bugs that need login, specific data or feature flags can't be reproduced from a screenshot alone, so many real bugs stall at gate 2. v1 must say "can't reproduce: need X" clearly instead of faking it.
- **Leaky blindfold.** Bash bypasses and MCP file tools exist. `verify` in CI is the real backstop.
- **Absorption.** Microsoft adds image input to the Playwright planner, or Anthropic adds a regression-test flow. The anti-heal lock and receipts remain the moat.
- **Narrow audience.** Only web apps with a Playwright setup at first, which is smaller than ledger's audience. This is why ledger is the stronger first bet.
