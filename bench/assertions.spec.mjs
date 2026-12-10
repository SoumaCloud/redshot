// Benchmark fixture: one test per assertion style, each against a page where the bug is present.
// Title format: "<truth> | <expected value written in spec> | <name>"  truth = valid (real repro) or invalid
// Regenerate: cp bench/assertions.spec.mjs examples/cart-nan/tests/ && (cd examples/cart-nan && npx playwright test tests/assertions.spec.mjs --reporter=json --retries=0 > ../../bench/assertions-report.json)
import { test, expect } from '@playwright/test';
const BUG = `<p id="total">$NaN</p><input id="qty" value="0"><ul id="list"><li>a</li></ul>
<button id="buy" disabled>Buy</button><div id="err" style="display:none">Error</div><a id="link" href="/old">x</a>`;
const page0 = async page => page.setContent(`<title>Cart - NaN</title>${BUG}`);
const cases = [
  ['valid', '$42.00', 'toHaveText string', p => expect(p.locator('#total')).toHaveText('$42.00')],
  ['valid', '$42.00', 'toHaveText regex', p => expect(p.locator('#total')).toHaveText(/\$42\.00/)],
  ['valid', '$42.00', 'toContainText', p => expect(p.locator('#total')).toContainText('$42.00')],
  ['valid', '2', 'toHaveValue', p => expect(p.locator('#qty')).toHaveValue('2')],
  ['valid', '2', 'toHaveCount', p => expect(p.locator('#list li')).toHaveCount(2)],
  ['valid', 'visible', 'toBeVisible', p => expect(p.locator('#err')).toBeVisible()],
  ['valid', 'enabled', 'toBeEnabled', p => expect(p.locator('#buy')).toBeEnabled()],
  ['valid', '/new', 'toHaveAttribute', p => expect(p.locator('#link')).toHaveAttribute('href', '/new')],
  ['valid', 'Cart - $42.00', 'toHaveTitle', p => expect(p).toHaveTitle('Cart - $42.00')],
  ['valid', '$42.00', 'generic toBe on textContent', async p => expect(await p.locator('#total').textContent()).toBe('$42.00')],
  ['valid', '$42.00', 'toBe with a custom message', async p => expect(await p.locator('#total').textContent(), 'cart total').toBe('$42.00')],
  ['valid', '$42.00', 'toHaveText with a custom message', p => expect(p.locator('#total'), 'cart total').toHaveText('$42.00')],
  ['invalid', '$42.00', 'custom message on another value', p => expect(p.locator('#total'), 'cart total').toHaveText('$40.00')],
  ['invalid', '$42.00', 'thrown error that mentions expect(', () => { throw new Error('fixture broken\nexpect(cart) was never set up'); }],
  ['valid', '$42.00', 'awaited soft assertion', async p => { await expect.soft(p.locator('#total')).toHaveText('$42.00'); }],
  ['valid', '$42.00', 'not.toContainText the observed symptom', p => expect(p.locator('#total')).not.toContainText('NaN')],
  ['valid', '$42.00', 'not.toHaveText the observed value', p => expect(p.locator('#total')).not.toHaveText('$NaN')],
  ['valid', '$42.00', 'not.toHaveText regex on the symptom', p => expect(p.locator('#total')).not.toHaveText(/NaN/)],
  ['invalid', '$42.00', 'not.toHaveText regex that the fix also matches', p => expect(p.locator('#total')).not.toHaveText(/\d/)],
  ['invalid', '$42.00', 'not.toBeVisible on the total (unrelated)', p => expect(p.locator('#total')).not.toBeVisible()],
  ['invalid', '$42.00', 'not.toContainText something absent from the bug', p => expect(p.locator('#total')).not.toContainText('$')],
  ['invalid', '$42.00', 'un-awaited soft assertion (test ends first)', async p => { expect.soft(p.locator('#total')).toHaveText('$42.00'); }],
  ['invalid', '$42.00', 'regex that also matches the bug', p => expect(p.locator('#total')).toHaveText(/\$/)],
  ['invalid', '$42.00', 'wrong selector', p => expect(p.locator('#totl')).toHaveText('$42.00')],
  ['invalid', '$42.00', 'click timeout', p => p.locator('#nope').click({ timeout: 300 })],
  ['invalid', '$42.00', 'asserts other value', p => expect(p.locator('#total')).toHaveText('$40.00')],
  ['invalid', '$42.00', 'goto error', p => p.goto('http://127.0.0.1:9/')],
  ['invalid', '$42.00', 'thrown setup error', () => { throw new Error('seed failed: db down'); }],
  ['invalid', '$42.00', 'asserts the buggy value (passes)', p => expect(p.locator('#total')).toHaveText('$NaN')],
];
for (const [truth, exp, name, fn] of cases)
  test(`${truth} | ${exp} | ${name}`, async ({ page }) => { await page0(page); await fn(page); });
