# Virtual account history breakdown

Total, Assets Total and Liabilities Total offer a Balance / Breakdown toggle next
to the existing date-range controls. Balance retains the original line chart.
Breakdown stacks the accounts and linked asset groups as coloured areas, with positive balances
above zero, negative balances below zero, and the saved aggregate shown as a dashed
line. Account colours match between the three totals and across date ranges.

The backend returns `AccountHistory.composition` only for the three virtual
accounts. Linked assets form one area and one legend/tooltip entry under the primary
asset name, using combined provider history. Each underlying account contributes
once. Sign classification happens before grouping to preserve the subtotals. Retired accounts remain included;
currently ignored accounts are excluded, matching virtual-total inclusion.
At each stored aggregate date, the breakdown carries forward the latest balance
on or before that date (last row ID wins within a duplicate date). Assets use
`max(balance, 0)` and liabilities use `min(balance, 0)` at that historical date,
so an account can move between the two subtotals as its sign changes.

A group uses observed member balances before newer providers have their first
record, matching the combined asset chart. A member with no history at all makes
the group unavailable. A standalone missing observation stays null. Tooltips distinguish it from zero and identify
carried-forward source dates (the latest member observation for a linked group). Current inclusion settings cannot reconstruct past
inclusion changes, so the chart preserves the saved total and reports differences
from the available component balances. It never rewrites totals or stored history.
The existing read command supplies the data on desktop and read-only iOS; no new
commands, dependencies, settings or schema changes are required.

Validation:

- `cargo test --manifest-path src-tauri/Cargo.toml` covers historical sign changes,
  duplicate-day ordering, missing observations, retired/provider-linked accounts,
  excluded accounts, empty history, reconciliation, and absence of writes.
- Generate the synthetic browser fixture with
  `COMPOSITION_FIXTURE_PATH=/tmp/composition-fixture.json cargo test --manifest-path src-tauri/Cargo.toml composition_serialize_ui_fixture`.
- Run `npm run build`, then `npm run preview -- --host 127.0.0.1 --port 1424`.
  Run `node scripts/test-composition.cjs` with `NODE_PATH` and `TEST_BROWSER` pointing
  to the existing shared Playwright runtime and Chromium installation. The suite
  covers all three totals, tooltips, toggle/range state, background refresh/error,
  mobile layout, read-only mode, ordinary accounts, and empty history.
- Browser checks use synthetic data; they do not establish installed-app or
  physical iPhone delivery. Signed packaging and installation are separate steps.
