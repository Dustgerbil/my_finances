# Akahu refresh and source freshness

The approved change replaces the all-accounts freshness gate with immediate
cached downloads and a bounded native background refresh. A stale provider must
not delay displaying other balances or be described as an API timeout.

Implementation:

- Read and save available accounts first; then request a provider refresh when
  needed and outside the one-hour personal-app rest period.
- Run one refresh task per app process, surviving navigation. Publish progress
  through Tauri events and expose current status for returning screens.
- Poll account reads for up to two minutes in the background, saving partial
  progress. Bound connection setup to five seconds and each HTTP request to
  fifteen seconds, including the response body.
- Store source balance time, download time and provider status separately in
  `settings` under `akahu_freshness:<account id>`. Preserve daily upserts and
  inactive-account history. Never replace a known balance with missing data or
  an older source observation.
- Display source times on account cards/details, including unknown timestamps.
  Export freshness metadata to the read-only iOS snapshot. Download times must
  not be labelled as bank refresh times.
- Keep the existing protection for open forms, focus and scroll during updates.

Validation covers cached-first ordering, partial provider progress, request
timeouts, explicit API errors, duplicate refresh suppression, refresh cooldown,
daily idempotency, stale/missing/inactive data, and snapshot export. Run the full
Rust suite, frontend build, synthetic browser checks and signed macOS build.

Regression commands:

```sh
cargo test --manifest-path src-tauri/Cargo.toml
npm run build
# With Vite running and an existing Playwright runtime in NODE_PATH:
node scripts/test-akahu-refresh.cjs
node scripts/test-background-refresh.cjs
npm run build:macos
```

`TEST_BROWSER` can select an existing Chromium binary. Network tests use a local
HTTP fixture server, so the test process needs permission to bind loopback sockets.
Browser fixtures exercise status recovery after navigation, concurrent click
prevention, late status responses, partial balance updates and read-only mode.
They do not connect to real bank accounts or verify physical-device iCloud delivery.

Akahu documentation: [data refreshes](https://developers.akahu.nz/docs/data-refreshes)
and [personal apps](https://developers.akahu.nz/docs/personal-apps). Account reads
are cached, manual refreshes are asynchronous, and personal apps do not support
webhooks.
