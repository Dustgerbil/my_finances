// With Vite running, use an existing Playwright runtime. No live data or bank access.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const origin = process.env.TEST_ORIGIN || 'http://127.0.0.1:1420';

(async () => {
  const browser = await chromium.launch({ executablePath: process.env.TEST_BROWSER });
  const page = await browser.newPage({ viewport: { width: 856, height: 730 } });
  page.setDefaultTimeout(7000);
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.route(origin + '/**', async route => {
    if (new URL(route.request().url()).pathname !== '/') return route.continue();
    const response = await route.fetch();
    await route.fulfill({ response, body: (await response.text()).replace(/<script type="module" src="\/src\/main\.tsx[^"]*"><\/script>/, `<script type="module">
      import { mockIPC } from '/node_modules/@tauri-apps/api/mocks.js';
      const mobile = location.search.includes('mobile');
      const day = n => new Date(Date.now() - n * 86400000).toLocaleDateString('sv-SE');
      const trend = Array.from({length: 100}, (_, i) => ({
        recorded_date: day(99-i), balance: 680000 + i*800 + Math.sin(i/2)*2100 + Math.cos(i/7)*3500
      }));
      const total = trend.at(-1).balance;
      const accounts = [
        ['__total__','Total',total],['__assets_total__','Assets',total+200000],
        ['__liabilities_total__','Liabilities',-200000],['cash','Savings',total+200000],
        ['loan','Home loan',-200000],['closed','Closed',0],['house','Rental',0]
      ].map(([id,name,latest_balance])=>({
        account:{id,name,is_manual:id==='house',institution:'Example Bank',type:'SAVINGS'},
        latest_balance,latest_date:day(id==='house'?100:0),is_retired:id==='closed',
        freshness:id==='house'?null:{source_updated_at:new Date(Date.now()-(id==='loan'?0:172800000)).toISOString(),status:'ACTIVE'}
      }));
      const changes = Object.fromEntries(accounts.map(a=>[a.account.id, [30,90].map(n=>({
        period:n+'d', previous_date:day(n), change_amount:a.account.id==='__liabilities_total__'?0:total-trend[99-n].balance
      }))]));
      window.calls=[];
      mockIPC(async cmd=>{
        calls.push(cmd);
        if(cmd==='get_sync_status'||cmd==='sync_mobile_snapshot') return {read_only:mobile,has_cache:true};
        if(cmd==='has_akahu_credentials') return true;
        if(cmd==='get_dashboard') return {accounts,changes,trend};
        if(cmd==='maybe_backup_on_launch' && calls.filter(c=>c===cmd).length===1) throw Error('Disk full');
        return null;
      },{shouldMockEvents:true});
      await import('/src/main.tsx');
    </script>`) });
  });
  try {
    await page.goto(origin);
    const metric = page.locator('.overview-metrics small').first();
    const old = await metric.innerText();
    await page.getByText(/Automatic backup failed.*Disk full/).waitFor();
    await page.getByText('Retry backup').click();
    await page.locator('.backup-alert').waitFor({ state: 'detached' });
    await page.locator('.trend .recharts-area-curve').waitFor();
    await page.screenshot({path:'/tmp/mf-dashboard.png'});
    await page.getByRole('button',{name:'30d',exact:true}).click();
    assert.notEqual(await metric.innerText(), old);
    await page.locator('.attention summary').click();
    assert.equal(await page.locator('.attention a').count(),2);
    assert.doesNotMatch(await page.locator('.attention').innerText(),/Closed/);
    assert.equal(await page.evaluate(()=>calls.includes('get_account_changes')),false);
    await page.getByText('Hide balances').click();
    await page.reload();
    await page.getByText('Show balances',{exact:true}).waitFor();
    await page.locator('.account-card').first().waitFor();
    assert.doesNotMatch(await page.locator('#root').innerHTML(),/\$|200,000|recharts|change-chip|alltime-high/);
    await page.getByText('Reports',{exact:true}).click();
    await page.getByText('Show balances and continue').waitFor();
    await page.getByText('Back to dashboard').click();
    await page.getByText('Show balances',{exact:true}).click();
    await page.setViewportSize({width:375,height:812});
    await page.goto(origin+'/?mobile');
    await page.locator('.trend .recharts-area-curve').waitFor();
    await page.screenshot({path:'/tmp/mf-mobile.png'});
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth > innerWidth),false);
    assert.equal(await page.evaluate(()=>calls.includes('maybe_backup_on_launch')),false);
    assert.deepEqual(errors,[]);
    console.log('PASS dashboard trends, attention, privacy, navigation guard, retry, read-only mobile layout');
  } finally { await browser.close(); }
})().catch(e=>{console.error(e);process.exitCode=1});
