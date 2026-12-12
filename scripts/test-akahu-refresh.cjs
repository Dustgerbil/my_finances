// Uses the existing shared Playwright runtime; no dependency or live bank access.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const origin = process.env.TEST_ORIGIN || 'http://127.0.0.1:1420';

(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.TEST_BROWSER });
  const page = await browser.newPage({ viewport: { width: 1100, height: 850 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.route(`${origin}/**`, async route => {
    if (new URL(route.request().url()).pathname !== '/') return route.continue();
    const response = await route.fetch();
    const html = await response.text();
    await route.fulfill({ response, body: html.replace(/<script type="module" src="\/src\/main\.tsx[^"]*"><\/script>/, `<script type="module">
      import { mockIPC } from '/node_modules/@tauri-apps/api/mocks.js';
      import { emit } from '/node_modules/@tauri-apps/api/event.js';
      const readOnly = new URLSearchParams(location.search).has('readonly');
      const now = new Date().toISOString();
      const yesterday = new Date(Date.now() - 25 * 3600000).toISOString();
      const account = id => ({ id, name: id === 'bank' ? 'Test Bank' : 'Test Sharesies', type: 'SAVINGS', institution: id === 'bank' ? 'Bank' : 'Sharesies', currency: 'NZD', is_manual: false, is_ignored: false, interest_rate: null, repayment_amount: null, repayment_frequency: null, repayment_frequency_unit: null, rate_expiry: null, initial_next_repayment_date: null });
      window.fixture = { balance: 100, calls: [], refreshes: 0, status: { revision: 0, phase: 'idle', message: '' } };
      const freshness = id => ({ source_updated_at: id === 'bank' ? now : yesterday, downloaded_at: now, status: 'ACTIVE' });
      window.progress = async (phase, message) => { fixture.status = { revision: fixture.status.revision + 1, phase, message }; await emit('akahu-refresh-status', fixture.status); };
      window.newBalances = async () => { fixture.balance = 250; await emit('db-changed'); };
      const sync = { read_only: readOnly, has_cache: true, message: 'Saved data', source_updated_at: now, published_at: now, last_sync_at: now };
      mockIPC(async (cmd, args) => {
        fixture.calls.push(cmd);
        if (cmd === 'get_sync_status' || cmd === 'sync_mobile_snapshot') return sync;
        if (cmd === 'get_autofetch_setting') return false;
        if (cmd === 'has_akahu_credentials') return true;
        if (cmd === 'get_akahu_refresh_status') return { ...fixture.status };
        if (cmd === 'fetch_akahu_balances') {
          fixture.refreshes++;
          await progress('downloading', 'Downloading available balances…');
          const initial = { ...fixture.status };
          await progress('refreshing', 'Available balances loaded. Checking for provider updates in the background…');
          await new Promise(resolve => setTimeout(resolve, 120));
          return initial; // Deliberately older than the most recent event.
        }
        if (cmd === 'get_dashboard') return { accounts: ['bank', 'sharesies'].map(id => ({ account: account(id), is_retired: false, combined: null, freshness: freshness(id), latest_balance: id === 'bank' ? fixture.balance : 500, previous_balance: 90, latest_date: now.slice(0, 10), max_balance: 600 })), changes: {}, trend: [] };
        if (cmd === 'get_accounts_summary' || cmd === 'get_other_accounts_summary') return ['bank', 'sharesies'].map(id => ({ account: account(id), is_retired: false, combined: null, freshness: freshness(id), latest_balance: id === 'bank' ? fixture.balance : 500, previous_balance: 90, latest_date: now.slice(0, 10), max_balance: 600 }));
        if (cmd === 'get_account_changes') return [];
        if (cmd === 'add_manual_account_value') {
          fixture.manualEntry = args.request;
          return null;
        }
        if (cmd === 'get_account_history') {
          const balance = fixture.manualEntry?.account_id === args.accountId ? fixture.manualEntry.balance : 500;
          return { account: account(args.accountId), freshness: freshness(args.accountId), is_retired: false, values: [{ id: 1, account_id: args.accountId, balance, recorded_date: now.slice(0, 10) }], current_balance: balance, previous_balance: 400, min_balance: 400, max_balance: balance, min_balance_date: now.slice(0, 10), max_balance_date: now.slice(0, 10), asset_links: null, asset_financing: null, combined_financing: null, composition: null, next_repayment_date: null, estimated_repayment_date: null, repayment_estimate_status: null };
        }
        return null;
      }, { shouldMockEvents: true });
      await import('/src/main.tsx');
    </script>`) });
  });
  try {
    await page.goto(origin);
    const bank = page.getByRole('button', { name: 'View Test Bank account details' });
    const sharesies = page.getByRole('button', { name: 'View Test Sharesies account details' });
    await bank.waitFor();
    assert.match(await sharesies.innerText(), /Provider updated 1 day ago/);
    assert.equal(await sharesies.locator('.account-freshness-older').count(), 1);
    await page.getByRole('button', { name: 'Refresh now', exact: true }).click();
    await page.getByRole('button', { name: 'Checking in background…' }).waitFor();
    await page.waitForTimeout(250);
    assert.equal(await page.getByRole('button', { name: 'Checking in background…' }).isDisabled(), true);
    assert.equal(await page.evaluate(() => fixture.refreshes), 1);
    await page.evaluate(() => newBalances());
    await page.waitForFunction(() => document.querySelector('[aria-label="View Test Bank account details"]').textContent.includes('$250.00'));
    assert.match(await sharesies.innerText(), /Provider updated 1 day ago/);
    assert.equal(await page.getByRole('button', { name: 'Checking in background…' }).count(), 1);
    console.log('PASS balances update while a provider remains stale; late command result cannot overwrite newer status');

    await sharesies.click();
    await page.getByRole('heading', { name: 'Test Sharesies', exact: false }).waitFor();
    assert.match(await page.locator('.detail-stats .account-freshness').innerText(), /Provider updated 1 day ago[\s\S]*Downloaded:/);
    const balanceInput = page.getByLabel("Add today's balance for this account");
    await balanceInput.fill('525.50');
    await balanceInput.press('Enter');
    await page.getByText('Value added', { exact: true }).waitFor();
    await page.waitForFunction(() => document.querySelector('.stat-current')?.textContent.includes('$525.50'));
    assert.deepEqual(await page.evaluate(() => fixture.manualEntry), { account_id: 'sharesies', balance: 525.5 });
    assert.equal(await page.getByRole('button', { name: 'Delete last value' }).count(), 0);
    await page.getByRole('button', { name: /Back/ }).first().click();
    await page.getByRole('button', { name: 'Checking in background…' }).waitFor();
    assert.equal(await page.evaluate(() => fixture.refreshes), 1, 'navigation must not start another refresh');
    await page.evaluate(() => progress('warning', 'Downloaded balances. Sharesies still has older data.'));
    await page.getByRole('button', { name: 'Refresh now', exact: true }).waitFor();
    assert.equal(await page.getByRole('button', { name: 'Refresh now', exact: true }).isEnabled(), true);
    console.log('PASS source/download times are distinct; status survives navigation and finishes without a timeout error');
    await page.screenshot({ path: '/tmp/my-finances-akahu-refresh.png', fullPage: true });

    await page.goto(`${origin}/?readonly=1`);
    await page.getByRole('heading', { name: 'My Finances' }).waitFor();
    assert.equal(await page.getByRole('button', { name: 'Refresh now', exact: true }).count(), 0);
    await page.getByText(/Last Akahu download:/).waitFor();
    await sharesies.click();
    await page.getByRole('heading', { name: 'Test Sharesies', exact: false }).waitFor();
    assert.equal(await balanceInput.count(), 0);
    const calls = await page.evaluate(() => fixture.calls);
    assert.ok(!calls.includes('fetch_akahu_balances') && !calls.includes('get_akahu_refresh_status'));
    assert.deepEqual(errors, []);
    console.log('PASS read-only iOS view shows synced freshness without calling Akahu commands');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
