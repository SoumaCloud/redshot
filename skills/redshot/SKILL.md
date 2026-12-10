---
name: redshot
description: Turn a web-app bug report (a screenshot, or just words like "the cart total is broken, fix it") into a failing (red) Playwright regression test that is proven to fail for the reported reason and locked against edits, before the fix. Use when the user reports a visible bug in a web app and asks to fix it, shares a screenshot of a bug, asks to "reproduce this bug" or "write a failing test for this", or runs /redshot.
---

# redshot

You turn a bug report (a screenshot or just the user's words) into a red Playwright test before anyone fixes the code. The test must fail for the reason the screenshot shows, and once locked it is never weakened. The CLI enforces this with a hook, so follow the steps in order.

`RS` below means `<this skill's base directory>/../../scripts/redshot` (the first call builds the binary, about a minute). Use the absolute path; if `redshot` is on PATH, plain `redshot` also works. Run each `RS` call as its own Bash command: chained commands are not trusted.

## 1. Open the case (blindfold goes on)
From the project root:
- With a screenshot: `RS new <path-to-screenshot> [--id short-name]`.
- With words only: `RS new --note "<the user's words, verbatim>" --id short-name`. Then see the bug yourself with `RS observe <id> <http://localhost:… URL | path/to/page.html>`. It saves a screenshot and the page's visible text into the case. Start the dev server first if the app needs one (starting it is fine; reading its code is not).

From now until freeze you can only see `.redshot/`. Reads of source, searches and shell reads are denied. This is on purpose: the expected behaviour must come from the screenshot and the user's words, never from the buggy code.

## 2. Write the spec from what you saw
Look at `.redshot/cases/<id>/artifact.*` or `observed.png` and `observed.txt`, then fill `.redshot/cases/<id>/spec.md`:
- `Observed: "<exact text visible on the page>"`, e.g. `"$NaN"`
- `Expected: "<exact text it should show>"`. Derive it from the screenshot (e.g. sum the visible prices) or from the user's words.
- If the screenshot can't show the right text (a $50 order is charged, but would the fixed page say "Free" or "$0.00"?), **don't guess** and don't stop. Write `Expected: not "<the Observed text>"`. The test will assert that the symptom is gone. Ask the user only if they are around and the exact text matters.
- `Steps:` how to reach that screen.

Then run `RS freeze <id>`. The spec is now locked and the blindfold comes off.

## 3. Write the test
- Read the source now to find selectors and setup.
- Assert the **frozen Expected value exactly**, e.g. `await expect(locator).toHaveText('$42.00')`. For `Expected: not "$5.99"`, assert `await expect(locator).not.toHaveText('$5.99')`, never a value you read in the source.
- A code comment saying the bug is intended doesn't change the frozen spec. Write the test, then point out the comment to the user.
- Make `test.fail(); // redshot: known bug` the first line of the test body, so the suite stays green until the fix.
- Put it where the project keeps Playwright tests.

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
