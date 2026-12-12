// Generate fixture: COMPOSITION_FIXTURE_PATH=/tmp/composition-fixture.json cargo test --manifest-path src-tauri/Cargo.toml composition_serialize_ui_fixture
// Run against a production preview; use the existing shared Playwright runtime.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const origin = process.env.TEST_ORIGIN || 'http://127.0.0.1:1424';
const fixtures = JSON.parse(fs.readFileSync(process.env.COMPOSITION_FIXTURE_PATH || '/tmp/composition-fixture.json', 'utf8'));
(async () => {
  const browser = await chromium.launch({ headless: true, executablePath: process.env.TEST_BROWSER });
  try {
    const page = await browser.newPage({ viewport: { width: 1050, height: 1000 } });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.route('**/__test_tauri_mocks.js', route => route.fulfill({ contentType: 'text/javascript', body: fs.readFileSync(require.resolve('@tauri-apps/api/mocks').replace(/\.cjs$/, '.js'), 'utf8') }));
    await page.route(url => url.origin === origin && url.pathname === '/', async route => {
      const response = await route.fetch();
      const html = await response.text();
      const entry = /<script[^>]*type="module"[^>]*src="(\/(?:src\/main\.tsx|assets\/index[^"?]*\.js)(?:\?[^"\s]*)?)"[^>]*><\/script>/;
      assert.ok(entry.test(html));
      const entryPath = html.match(entry)[1];
      await route.fulfill({ response, body: html.replace(entry, `<script type="module">
        import { mockIPC } from '/__test_tauri_mocks.js';
        window.fixtures = ${JSON.stringify(fixtures)};
        window.reads = 0; window.failRead = false; window.empty = false;
        window.changed = () => window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'db-changed' });
        mockIPC(async (cmd, args) => {
          if (cmd === 'get_sync_status' || cmd === 'sync_mobile_snapshot') return { read_only: sessionStorage.readOnly === 'true', has_cache: true };
          if (cmd === 'get_account_changes') return [];
          if (cmd === 'get_account_history') {
            reads++;
            if (failRead) throw new Error('Synthetic read failure');
            const result = structuredClone(fixtures.find(f => f.account.id === args.accountId));
            if (empty) { result.values = []; if (result.composition) result.composition.points = []; }
            return result;
          }
          return null;
        }, { shouldMockEvents: true });
        await import('${entryPath}');
      </script>`) });
    });
    const open = id => page.goto(`${origin}/#/account/${id}`);
    const button = name => page.getByRole('button', { name, exact: true });
    const switchBreakdown = async () => { await button('Breakdown').click(); await page.locator('.composition-chart').waitFor(); };
    await open('__total__');
    await button('Balance').waitFor();
    assert.equal(await button('Balance').getAttribute('aria-pressed'), 'true');
    const current = await page.locator('.stat-current').innerText();
    await switchBreakdown();
    await button('All').click();
    assert.equal(await page.locator('.stat-current').innerText(), current);
    await page.locator('.recharts-area-area').first().waitFor();
    assert.ok(await page.locator('.recharts-area-area').count() >= 3);
    assert.match(await page.locator('.composition-legend').innerText(), /Savings/);
    assert.match(await page.locator('.composition-legend').innerText(), /New provider/);
    assert.doesNotMatch(await page.locator('.composition-legend').innerText(), /Retired provider/);
    assert.doesNotMatch(await page.locator('.composition-legend').innerText(), /Ignored account/);
    const fills = await page.locator('.recharts-area-area').evaluateAll(nodes => nodes.map(n => n.getAttribute('fill')));
    assert.equal(new Set(fills).size, fills.length, 'Every component has a different colour');
    assert.match(await page.locator('.composition-coverage').innerText(), /no saved value/);
    assert.match(await page.locator('.composition-coverage').innerText(), /differ from the saved total/);
    const chart = await page.locator('.composition-chart .recharts-wrapper').boundingBox();
    await page.mouse.move(chart.x + chart.width - 20, chart.y + chart.height / 2);
    await page.locator('.composition-tooltip').waitFor();
    assert.match(await page.locator('.composition-tooltip').innerText(), /Saved total/);
    assert.match(await page.locator('.composition-tooltip').innerText(), /New provider/);
    assert.doesNotMatch(await page.locator('.composition-tooltip').innerText(), /Retired provider/);
    assert.match(await page.locator('.composition-tooltip').innerText(), /No saved value/);
    await page.mouse.move(0, 0);
    await page.screenshot({ path: '/tmp/composition-total.png', fullPage: true });
    await button('1M').click();
    assert.equal(await button('Breakdown').getAttribute('aria-pressed'), 'true');
    assert.doesNotMatch(await page.locator('.recharts-xAxis').textContent(), /2025/);
    const before = await page.evaluate(() => reads);
    await page.evaluate(() => changed());
    await page.waitForFunction(count => reads > count, before);
    assert.equal(await button('Breakdown').getAttribute('aria-pressed'), 'true');
    assert.equal(await button('1M').getAttribute('aria-pressed'), 'true');
    await page.evaluate(() => { failRead = true; return changed(); });
    await page.getByRole('alert').filter({ hasText: 'Synthetic read failure' }).waitFor();
    assert.equal(await page.locator('.composition-chart').count(), 1);
    await page.evaluate(() => { failRead = false; return changed(); });
    await page.getByRole('alert').waitFor({ state: 'hidden' });
    await button('Balance').click();
    assert.equal(await page.locator('.composition-chart').count(), 0);
    assert.equal(await page.locator('.recharts-line').count(), 1);
    console.log('PASS total areas, colours, tooltip, date range, retained view on refresh/error, balance toggle');

    assert.equal(await page.getByRole('heading', { name: /by account type/ }).count(), 0);
    for (const id of ['__assets_total__', '__liabilities_total__']) {
      await open(id); await switchBreakdown(); await button('All').click();
      await page.locator('.recharts-area-area').first().waitFor();
      const breakdown = page.getByRole('region', {
        name: id === '__assets_total__' ? 'Assets by account type' : 'Debt by account type',
      });
      await breakdown.waitFor();
      if (id === '__assets_total__') {
        assert.match(await breakdown.getByRole('listitem').first().innerText(), /Savings\s+\$120\.00\s+57\.1%/);
        assert.equal(await breakdown.getByRole('listitem').count(), 3);
        await button('1M').click();
        assert.match(await breakdown.getByRole('listitem').first().innerText(), /57\.1%/);
      } else {
        assert.match(await breakdown.innerText(), /No outstanding debt to show/);
      }
      await page.screenshot({ path: `/tmp/composition-${id}.png`, fullPage: true });
      assert.equal(await page.locator('.composition-chart').count(), 1);
    }
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForFunction(() => document.documentElement.scrollWidth <= innerWidth + 1);
    await page.waitForFunction(() => document.querySelector('.composition-chart .recharts-wrapper').getBoundingClientRect().width < 390);
    await page.screenshot({ path: '/tmp/composition-mobile.png', fullPage: true });
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1), 'No horizontal overflow');
    await open('cash');
    await page.getByRole('heading', { name: 'Savings', exact: true }).waitFor();
    assert.equal(await button('Breakdown').count(), 0);
    await page.evaluate(() => { sessionStorage.readOnly = 'true'; });
    await open('__total__'); await switchBreakdown();
    assert.equal(await page.locator('.composition-chart').count(), 1);
    await page.evaluate(() => { empty = true; return changed(); });
    await page.getByText('No data points yet for this account.').waitFor();
    assert.deepEqual(errors, []);
    console.log('PASS asset/debt subtotals, mobile layout, ordinary accounts, read-only mode, empty history; no browser errors');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exit(1); });
