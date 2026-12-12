# Dashboard

The overview starts at 90 days. Selecting 30d, 90d, 360d or All updates both
the comparisons and the chart. Select a metric to open that account's history.
Liabilities are signed, so a movement from −$100 to −$80 displays as +$20.

The line connects saved net worth observations in the selected window.
Comparisons use the last saved observation on or before the cutoff and show
its date, which can precede the first plotted point. All compares to the
earliest saved day. Missing comparison values are unknown. No historical total
is rewritten. Movements include transfers and changes to account inclusion.

## Attention and privacy

- Expand **Needs attention** to open accounts with missing balances, unavailable
  or inactive connections, unknown update times, provider data at least 24 hours
  old, or manual values at least 90 calendar days old. These are review prompts.
  The individual cards retain their more sensitive provider freshness warnings.
  Ignored and retired cards stay out of the list. Existing rate expiry warnings
  remain visible separately.
- A failed automatic backup check or snapshot displays an alert on the Mac.
  **Retry backup** checks the schedule again and runs the backup if due.
- **Hide balances** stores a display preference locally. Dashboard amounts,
  chart labels, charts, changes, indicators and the wealth comparison are
  omitted. Other screens require explicitly revealing balances. Names, dates,
  institutions and account groupings stay visible. This setting does not
  encrypt data or restrict who can reveal it.

## Read path and verification

The desktop and read-only mobile handlers both expose `get_dashboard`.
One read transaction returns summaries, changes and saved net worth history.
An index on account ID, date and row ID supports latest and cutoff lookups.
Linked assets use the combined series once per group to preserve carry-forward
and closing zero semantics. Retired accounts remain in raw breakdowns.

Run `cargo test --locked` from src-tauri. For repeatable local timing run
`cargo test --lib dashboard_read_benchmark -- --ignored --nocapture`.
It compares full history reads and the dashboard batch with the same indexed
summary query, seven iterations each, 40 synthetic accounts and 1,825 daily
records each. It excludes startup, network, disk, IPC and rendering time.

Run `npm run dev -- --host 127.0.0.1` and `node scripts/test-dashboard.cjs`
with an existing Playwright installation in NODE_PATH. TEST_BROWSER can point
to a Chromium executable. The test uses synthetic IPC results.
