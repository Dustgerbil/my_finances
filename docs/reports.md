# Financial reports

Approved scope: Monthly Summary, What Changed, Mortgage Progress and Home Equity,
with month/quarter/custom dates, a shared account-scope control and a printable
view. Implement calculations in the existing Rust backend; no schema changes or
new dependencies. Add the read-only command to both desktop and iOS.

Month and Quarter containing use month-name dropdowns, newest first, from the
current month back to the earliest recorded NZD balance. Quarter containing still
selects the calendar quarter containing that month. Custom dates retain date
inputs; all filter controls and Apply share the same height.

## Calculation contract

- Opening means the latest saved value on or before the day before the selected
  start; closing means the latest on or before the selected end. Never use future
  observations. Show source dates and carry values forward without interpolation.
- Main-account summaries use saved virtual totals, preserving historical scope.
  All-account summaries instead sum real NZD accounts using today's account list;
  missing observations make totals unavailable, not zero. Retired accounts remain.
- Account changes require both endpoints. Compare their sum to the saved net-worth
  change and explicitly show any reconciliation difference (missing history or
  changed inclusion); never invent opening balances for newly observed accounts.
- Mortgage progress uses linked property loans and loan/mortgage account types,
  including paid-off loans. Debt is max(-balance, 0); reduction is opening minus
  closing debt. Projections use closing balances and currently saved repayment
  terms, keeping the existing payoff logic and its unavailable-estimate reasons.
- Equity uses current links at every date, including linked ignored/retired debt.
  Missing valuations or debt suppress equity. Non-positive valuations suppress
  percentages. Show valuation and debt dates and explain the current-link basis.
- Charts are read-only calculations, never persisted historical recomputations.
  Monthly rows cover the selected range, including partial first/last months.
- Printable output includes all four reports, dates, scope and caveats. Desktop
  printing uses the native Tauri webview print operation (including Save as PDF).

## Validation

Use in-memory backend tests for as-of selection, duplicate dates, missing history,
signed debt, retired/ignored accounts, reconciliation, partial months, linked
equity and zero valuations. Run the full Rust suite and frontend production build.
Use the existing shared Playwright runtime for UI checks (date controls, print,
empty/error states, responsiveness and background refresh); do not add a package.
Build and verify the signed macOS bundle. Installation is a separate operation.

## Verification (17 October 2026)

- Existing workspace work was checkpointed before implementation: `e007a56`.
- All 36 Rust tests passed, including nine reporting tests. Production TypeScript
  and Vite builds passed. No database migrations or dependencies were added.
- `scripts/test-reports.cjs` passed with a synthetic fixture serialized by Rust:
  all four views, account reconciliation, quarter/custom filters, invalid dates,
  scope selection, native print-command dispatch, a four-page A4 PDF, phone-width
  layouts, focus-safe refreshes, retained data on error, retry and empty history.
- The PDF was inspected visually and its text checked. Browser checks use mocked
  Tauri calls; they do not establish native print-dialog or on-device iOS behavior.
- Signed macOS packaging is verified separately from installed-app state. The
  reporting work does not replace `/Applications/My Finances.app`.

To run the browser checks, first generate the synthetic fixture:

```sh
REPORT_FIXTURE_PATH=/tmp/finance-report-fixture.json cargo test --manifest-path src-tauri/Cargo.toml reports_serialize_ui_fixture
```

Run `npm run dev`, then `node scripts/test-reports.cjs` with `NODE_PATH` pointing
at an existing Playwright installation and, if needed, `TEST_BROWSER` pointing
at its installed Chromium executable. The script also accepts `TEST_ORIGIN`
and `REPORT_FIXTURE_PATH`. It never needs access to a personal finance database.

## Production lazy-route regression (17 October 2026)

The first packaged Reports tab crashed before rendering with `t is not a
function`. Reproduced in both the installed macOS app and the compiled production
frontend. In the emitted Reports chunk, the chart tooltip's es-toolkit CommonJS
wrapper shadowed an imported factory (`var t = t()`; without minification,
`var require_get = require_get()`). Development-only checks did not exercise this
production chunk layout.

`vite.config.ts` now groups es-toolkit into a shared `chart-utils` chunk, keeping
its factories together while retaining minification and lazy routes. No library
upgrade or dependency was needed. The reporting browser suite now supports both
the dev server and a production preview, with a browser-native Tauri mock module.
The original production build fails the suite; the corrected production build
passes every reporting check.

For production regression coverage, run `npm run build` and
`npm run preview -- --host 127.0.0.1 --port 1422`, then run the same browser suite
with `TEST_ORIGIN=http://127.0.0.1:1422`. Always check the compiled version when
changing chart imports or bundling.

The corrected signed bundle was installed with a rollback copy and verified by
strict code-signature checks and a recursive installed/build comparison. Native
macOS UI verification then opened Monthly Summary, What Changed, Mortgage Progress
and Home Equity successfully using saved data. The app was left open on Monthly
Summary after confirming the previous error was gone.
