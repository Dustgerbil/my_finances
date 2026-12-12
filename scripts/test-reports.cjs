// Generate fixture: REPORT_FIXTURE_PATH=/tmp/finance-report-fixture.json cargo test --manifest-path src-tauri/Cargo.toml reports_serialize_ui_fixture
// Run against npm run dev with NODE_PATH pointing to an existing Playwright runtime.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const origin = process.env.TEST_ORIGIN || 'http://127.0.0.1:1420';
const fixture = JSON.parse(fs.readFileSync(process.env.REPORT_FIXTURE_PATH || '/tmp/finance-report-fixture.json', 'utf8'));
(async () => {
  console.log("Launching report browser checks");
  const browser = await chromium.launch({ headless: true, executablePath: process.env.TEST_BROWSER, timeout: 20000 });
  console.log("Browser ready");
  try {
    const page = await browser.newPage({ viewport: { width: 1050, height: 900 } });
    const errors = [];
    page.on('pageerror', error => { errors.push(error.message); console.error(error.stack); });
    page.on('console', message => { if (message.type() === 'error') console.error(message.text()); });
    await page.route('**/__test_tauri_mocks.js', route => route.fulfill({ contentType: 'text/javascript', body: fs.readFileSync(require.resolve('@tauri-apps/api/mocks').replace(/\.cjs$/, '.js'), 'utf8') }));
    await page.route(url => url.origin === origin && url.pathname === "/", async route => {
      const response = await route.fetch();
      const html = await response.text();
      const entry = /<script[^>]*type="module"[^>]*src="(\/(?:src\/main\.tsx|assets\/index[^"?]*\.js)(?:\?[^"\s]*)?)"[^>]*><\/script>/;
      assert.ok(entry.test(html), "App entry point must be intercepted");
      const entryPath = html.match(entry)[1];
      const script = `<script type="module">
        import { mockIPC } from '/__test_tauri_mocks.js';
        const emit = (event) => window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event });
        window.fixture = ${JSON.stringify(fixture)};
        window.isTauri = true; window.requests = []; window.failReport = false; window.emptyReport = false; window.printCalls = 0;
        window.changed = () => emit('db-changed');
        mockIPC(async (cmd, args) => {
          if (cmd === 'get_sync_status') return { read_only: false, has_cache: true };
          if (cmd === 'print_financial_report') { window.printCalls++; return; }
          if (cmd === 'get_financial_report') {
            requests.push(args);
            if (failReport) throw new Error('Test report read failure');
            const r = structuredClone(fixture);
            r.start_date = args.startDate; r.end_date = args.endDate; r.include_ignored = args.includeIgnored;
            if (emptyReport) { r.accounts = []; r.mortgages = []; r.equities = []; r.net_worth_history = []; r.opening = r.closing = { assets: null, debt: null, net_worth: null, missing_accounts: [] }; r.net_worth_change = null; r.months = []; }
            return r;
          }
          return null;
        }, { shouldMockEvents: true });
        await import('${entryPath}');
      </script>`;
      await route.fulfill({ response, body: html.replace(entry, script) });
    });
    await page.goto(`${origin}/#/reports`);
    await page.getByRole('heading', { name: 'Monthly Summary', exact: true }).waitFor();
    await page.getByLabel('Period', { exact: true }).selectOption('custom');
    await page.getByLabel('From', { exact: true }).fill('2026-10-01');
    await page.getByLabel('To', { exact: true }).fill('2026-10-15');
    await page.getByRole('button', { name: 'Apply', exact: true }).click();
    await page.getByText('1 Oct 2026 – 15 Oct 2026', { exact: true }).waitFor();
    assert.equal(await page.locator('.report-metrics').getByText('$835.00', { exact: true }).count(), 1);
    await page.screenshot({ path: '/tmp/reports-summary.png', fullPage: true });
    await page.getByRole('button', { name: 'What Changed', exact: true }).click();
    const newRow = page.getByRole('row').filter({ hasText: 'New KiwiSaver' });
    assert.match(await newRow.innerText(), /Incomplete history/);
    assert.match(await page.getByRole('row').filter({ hasText: 'Reconciliation difference' }).innerText(), /\+\$60.00/);
    assert.match(await page.getByRole('row').filter({ hasText: 'Old KiwiSaver' }).innerText(), /Retired/);
    await page.getByRole('button', { name: 'Mortgage Progress', exact: true }).click();
    await page.getByText('30 Apr 2027', { exact: true }).waitFor();
    await page.getByRole('button', { name: 'Home Equity', exact: true }).click();
    await page.getByText('65.0%', { exact: true }).waitFor();
    await page.screenshot({ path: '/tmp/reports-equity.png', fullPage: true });
    console.log('PASS all reports, coverage, reconciliation, payoff and equity');

    await page.getByLabel('Period', { exact: true }).selectOption('quarter');
    await page.getByLabel('Quarter containing', { exact: true }).selectOption('2026-09');
    await page.getByRole('button', { name: 'Apply', exact: true }).click();
    await page.getByText('1 Jul 2026 – 30 Sept 2026', { exact: true }).waitFor();
    const query = await page.evaluate(() => requests.at(-1));
    assert.equal(query.startDate, '2026-07-01'); assert.equal(query.endDate, '2026-09-30');
    await page.getByLabel('Accounts', { exact: true }).selectOption('all');
    await page.getByRole('button', { name: 'Apply', exact: true }).click();
    await page.getByText(/All NZD accounts, including ignored accounts/).waitFor();
    assert.equal(await page.evaluate(() => requests.at(-1).includeIgnored), true);
    await page.getByLabel('Period', { exact: true }).selectOption('custom');
    await page.getByLabel('From', { exact: true }).fill('2026-10-15');
    await page.getByLabel('To', { exact: true }).fill('2026-10-01');
    assert.equal(await page.getByRole('button', { name: 'Apply', exact: true }).isDisabled(), true);
    await page.getByLabel('From', { exact: true }).fill('2026-10-01');
    await page.getByLabel('To', { exact: true }).fill('2026-10-15');
    await page.getByLabel('Accounts', { exact: true }).selectOption('main');
    await page.getByRole('button', { name: 'Apply', exact: true }).click();
    await page.getByText('1 Oct 2026 – 15 Oct 2026', { exact: true }).waitFor();
    console.log('PASS quarter, custom dates, invalid range and account scope');

    await page.getByRole('button', { name: 'Print preview', exact: true }).click();
    assert.equal(await page.locator('.report-section').count(), 4);
    await page.getByRole('button', { name: 'Print / Save as PDF', exact: true }).click();
    await page.waitForFunction(() => window.printCalls === 1);
    await page.emulateMedia({ media: 'print' });
    await page.pdf({ path: '/tmp/reports-print.pdf', format: 'A4', printBackground: true });
    assert.equal(await page.locator('.report-controls').isVisible(), false);
    await page.emulateMedia({ media: 'screen' });
    await page.getByRole('button', { name: 'Close print preview', exact: true }).click();
    await page.setViewportSize({ width: 390, height: 844 });
    for (const name of ['Monthly Summary', 'What Changed', 'Mortgage Progress', 'Home Equity']) {
      await page.getByRole('button', { name, exact: true }).click();
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, name + ' fits phone viewport');
    }
    await page.screenshot({ path: '/tmp/reports-phone.png', fullPage: true });
    console.log('PASS native print dispatch, printable PDF and mobile layout');

    await page.getByLabel('From', { exact: true }).focus();
    const before = await page.evaluate(() => requests.length);
    await page.evaluate(() => changed());
    await page.waitForTimeout(2200);
    assert.equal(await page.evaluate(() => requests.length), before);
    await page.evaluate(() => document.activeElement.blur());
    await page.waitForTimeout(2200);
    assert.ok(await page.evaluate(() => requests.length) > before);
    await page.evaluate(() => { failReport = true; return changed(); });
    await page.waitForTimeout(2200);
    await page.getByRole('alert').filter({ hasText: 'Test report read failure' }).waitFor();
    assert.equal(await page.getByRole('heading', { name: 'Home Equity', exact: true }).count(), 1);
    await page.evaluate(() => { failReport = false; emptyReport = true; });
    await page.getByRole('button', { name: 'Retry', exact: true }).click();
    await page.getByText(/No account balances were recorded/).waitFor();
    await page.getByText(/No property accounts or assets with linked loans/).waitFor();
    assert.deepEqual(errors, []);
    console.log('PASS focus-safe updates, recoverable errors and empty data');
  } catch (error) {
    const page = browser.contexts()[0]?.pages()[0];
    if (page) { console.error(await page.evaluate(() => ({ mocked: !!window.fixture, ipc: typeof window.__TAURI_INTERNALS__?.invoke }))); console.error(await page.locator('body').innerText()); await page.screenshot({ path: '/tmp/reports-failure.png', fullPage: true }); }
    throw error;
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
