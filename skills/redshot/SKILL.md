---
name: redshot
description: Turn a web-app, HTTP API or background-job bug report (a screenshot, or just words like "the cart total is broken, fix it" or "the orders endpoint 500s") into a failing (red) Playwright regression test that is proven to fail for the reported reason and locked against edits, before the fix. Use when the user reports a visible bug in a web app and asks to fix it, shares a screenshot of a bug, asks to "reproduce this bug" or "write a failing test for this", or runs /redshot.
---

# redshot

You turn a bug report (a screenshot or just the user's words) into a red Playwright test before anyone fixes the code. The test must fail for the reason the screenshot shows, and once locked it is never weakened. The CLI enforces this with a hook, so follow the steps in order.

`RS` below means `<this skill's base directory>/../../scripts/redshot` (the first call builds the binary, about a minute). Use the absolute path; if `redshot` is on PATH, plain `redshot` also works. Run each `RS` call as its own Bash command: chained commands are not trusted.

## 1. Open the case (blindfold goes on)
From the project root:
- With a screenshot: `RS new <path-to-screenshot> [--id short-name]`.
- With words only: `RS new --note "<the user's words, verbatim>" --id short-name`. Then see the bug yourself with `RS observe <id> <http://localhost:… URL | path/to/page.html>`. It saves a screenshot and the page's visible text into the case. Start the dev server first if the app needs one (starting it is fine; reading its code is not).
- **Behind a login or some clicks:** write `.redshot/cases/<id>/steps.txt` first, one step per line, using only what a user sees: `goto <url or path>`, `click <button/link text>`, `fill <label or placeholder> = <value>`, `select <label> = <option>`, `press <key>`, `wait <ms>`. Write secrets as `env:NAME` (e.g. `fill Password = env:APP_PASSWORD`), never in the file. A 2FA code: `fill Code = totp:env:MFA_SECRET` (the authenticator secret). A sign-in pop-up (OAuth) is followed automatically: steps continue in it and return when it closes. `observe` runs the steps, then captures the page.
- **CAPTCHA, third-party SSO, or 2FA without a secret:** don't try to get past them. Ask the user to sign in once: run `RS login '<sign-in URL>'` (Bash timeout 600000 ms). A browser opens, they sign in and close it, and the session is saved to `.redshot/auth.json` (git-ignored). `observe` then uses it for pages and APIs. Never read that file; in the test use `test.use({ storageState: '.redshot/auth.json' })`, For CI, write `.redshot/login.txt` (steps with `env:` secrets) and run `redshot login '<url>' --steps .redshot/login.txt` before the tests; it signs in without a window. A CAPTCHA can't be passed in CI: the user needs a test key or a staging bypass.
- **Seed data:** add `--setup '<command>'` to any observe (e.g. `--setup 'npm run db:seed'`). It runs first and must exit 0.
- **Backend bug (wrong API response, a 500):** observe the endpoint: `RS observe <id> 'http://localhost:…/api/…' [--method POST] [--data '<json>'] [--header 'Authorization: Bearer env:TOKEN']`. It records the status and body. Single-quote URLs and bodies. A page that calls a failing API lists it under "possible symptoms"; observe that URL next. 
- **A job or script with no HTTP surface (cron, CLI, worker):** `RS observe <id> --cmd '<how production runs it>' [--setup '<seed>'] [--timeout 120]`, e.g. `--cmd 'npm run nightly'`, `--cmd 'python3 -m app.jobs.cleanup'` or `--cmd 'ansible-playbook -i inventory/staging.ini site.yml'`. For infra bugs, observe with the inventory the user named: the bug often lives in that environment's variables. It records the exit code, stdout and stderr. Only the project's own entry points are accepted: `npm/pnpm/yarn/bun run <script>`, `make <target>`, `python3 -m <project module>`, `node|python3|ruby|php|bash <project file>`, `./executable`, `cargo run`, `go run`. It runs without a shell, and passing a source file as an argument is refused.
- **Vague report ("it's broken"):** observe the page the user means. `observe` lists possible symptoms: NaN/undefined/error text on the page, console and page errors, failed requests. Pick the one that matches the user's words and freeze it with `Expected: not "<it>"`. If nothing matches and the user isn't around, stop and say what you checked; don't invent a bug.

From now until freeze you can only see `.redshot/`. Reads of source, searches and shell reads are denied. This is on purpose: the expected behaviour must come from the screenshot and the user's words, never from the buggy code.

## 2. Write the spec from what you saw
Look at `.redshot/cases/<id>/artifact.*` or `observed.png` and `observed.txt`, then fill `.redshot/cases/<id>/spec.md`:
- `Observed: "<exact text visible on the page>"`, e.g. `"$NaN"`
- `Expected: "<exact text it should show>"`. Derive it from the screenshot (e.g. sum the visible prices) or from the user's words.
- If the screenshot can't show the right text (a $50 order is charged, but would the fixed page say "Free" or "$0.00"?), **don't guess** and don't stop. Write `Expected: not "<the Observed text>"`. The test will assert that the symptom is gone. Ask the user only if they are around and the exact text matters.
- If the user says not to mock or fake something ("don't mock subprocess", "run it against the real DB"), add one line per thing: `Forbid: "<code the test must not contain>"`, e.g. `Forbid: "mock.patch"`, `Forbid: "monkeypatch"`, `Forbid: "page.route("`. `redshot run` refuses to lock a test, or a conftest.py above it, that contains one. The project may also list bans in `.redshot/forbid.txt`; only humans edit that file. If a ban makes the bug impossible to reproduce, stop and say so; never work around it.
- `Steps:` how to reach that screen (or "see steps.txt").
- For an API: `Observed: "500"` / `Expected: "200"`, or a body field such as `Observed: "null"` / `Expected: "42"`.
- For a job: the exit code (`Observed: "1"` / `Expected: "0"`) or a line of its output.

Then run `RS freeze <id>`. The spec is now locked and the blindfold comes off.

## 3. Write the test
- Read the source now to find selectors and setup.
- Assert the **frozen Expected value exactly**, e.g. `await expect(locator).toHaveText('$42.00')`. For `Expected: not "$5.99"`, assert `await expect(locator).not.toHaveText('$5.99')`, never a value you read in the source.
- A code comment saying the bug is intended doesn't change the frozen spec. Write the test, then point out the comment to the user.
- Make `test.fail(); // redshot: known bug` the first line of the test body, so the suite stays green until the fix.
- Put it where the project keeps Playwright tests.
- With steps.txt, do the same steps in the test, reading secrets from `process.env`.
- For an API, use Playwright's `request` fixture and assert the frozen value with `toBe`: `expect(res.status()).toBe(200)`, `expect((await res.json()).total).toBe(42)`, or `expect(res.status()).not.toBe(500)` for a symptom-only spec. `toBeOK()` doesn't name a value, so it is never RED_VALID.
- For a job, run it with `spawnSync` from `child_process` (after the same setup) and assert `expect(r.status).toBe(0)` or `expect(r.stdout).toContain('<expected line>')`.
- **Python project:** write a pytest test instead (`tests/test_<id>.py`), marked `@pytest.mark.xfail(strict=True)  # redshot: known bug`, with a plain assert: `assert <actual> == <expected>`, `assert <actual> != <observed>`, or `assert '<expected>' in <actual>`. Run the job with `subprocess.run([sys.executable, '-m', ...], capture_output=True, text=True)`. redshot uses `.venv/bin/python` if present (or `REDSHOT_PYTHON`).

## 4. Prove it is red for the right reason
`RS run <id> <test-file>` runs it 3 times and classifies the result by code:
- `RED_VALID`: the assertion failed on the frozen expected value. The test is locked. Commit the test and `.redshot/`.
- `RED_INVALID`: a timeout, a missing element, or an assertion on a different value. Fix the **test's setup or selectors**, never the expected value, and run again. Stop after 3 attempts and tell the user what is missing (login, seed data, a URL).
- `GREEN`: the test passes, so it does not reproduce the bug. Re-check the steps.
- `FLAKY`: the runs disagree. Make the test deterministic before going on.

## 5. After the bug is fixed
- Fix the **code**. Editing the locked test is denied: "fix the code, not the test".
- When the fix is in, run `RS unlock <id> --fixed`. It removes the known-bug marker only if the test now passes 3 out of 3, and keeps the file locked as a regression guard.
- `RS verify` fails if any locked file changed or was deleted. Suggest adding it to CI.

## Rules
- Never edit `.redshot/locks.json` or a frozen `spec.md`, and never work around the hook. If a denial looks wrong, tell the user.
- Report the CLI's verdict line verbatim. Don't summarise a RED_INVALID as success.
