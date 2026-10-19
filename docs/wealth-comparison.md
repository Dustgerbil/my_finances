# NZ wealth comparison

Compact dashboard comparison of personal net worth against the 2024 NZ age profile. Age, balance selection, inclusion guidance and source/method details live in Settings.

## Sources and model (inspected 17 October 2026)

- Official median: Stats NZ Household net worth statistics, year ended June 2024, CSV table T7.01, asset W999, estimate E1. CSV monetary estimates are thousands of NZD; stored values are NZD.
  https://www.stats.govt.nz/information-releases/household-net-worth-statistics-year-ended-june-2024/
- Model: the live article's embedded script, DATA.networth_by_age_modelled and pctFromDeciles, credited to Shamubeel Eaqub (Simplicity).
  https://www.stuff.co.nz/money/361044425/are-you-top-10-nz-wealth-heres-how-you-compare-other-kiwis

The article embeds nine modelled thresholds per age group (10th through 90th percentile), not a live statistical API. Between adjacent thresholds, rank is linear. Below the first threshold it extrapolates using the first interval width, floored at 1. Above the ninth it adds 9 times the distance divided by the final interval width, capped at 99. This is not a smooth lognormal CDF and the article does not provide the upstream fitting code for its deciles. Reproduce the published lookup model rather than infer that fitting process.

All seven central deciles match the official medians. Article prose quotes a 35–44 top-10% threshold around $714k, but the actual calculator uses $728,700; implementation follows the inspected code. Observed live example: age 45–54 and $525,000 gives 66% (rounded).

Unlike the article's input parser (which strips minus signs), this app preserves signed values and returns no percentile for negative wealth. Median comparison still works. Model floors/ceilings are explicitly labelled; no exact tail rank is claimed. Empty, unavailable and non-finite values must never become zero.

## UI and privacy

Age group and balance basis are device-local preferences, stored in localStorage under wealth-comparison-v1. No DOB or age is inferred. Choose explicitly that Grand Total represents personal wealth, or enter a personal amount separately for mixed ownership. The separate amount is held in shared in-memory session state so it survives navigation between Settings and Dashboard, but clears on app reload or exit. Existing total calculations, ignored-account rules and stored balances are unchanged. No financial data is sent to Stats NZ or Stuff.

Age-group changes are manual. Benchmarks remain at 2024; there is no automatic inflation uplift or new-release fetch. Future updates must independently validate survey medians and model tables, retaining their distinct provenance.
