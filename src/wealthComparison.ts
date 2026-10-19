// Stats NZ 2024 table 7.01, W999/E1 (NZD); model deciles from Stuff's
// networth_by_age_modelled, inspected 2026-10-17. See docs/wealth-comparison.md.
export const WEALTH_BANDS = [
  { age: '15–24', median: 4000, deciles: [400,900,1600,2600,4000,6200,9900,17200,36900] },
  { age: '25–34', median: 47000, deciles: [7300,13800,21900,32500,47000,68000,100900,160300,304400] },
  { age: '35–44', median: 132000, deciles: [23900,43000,65600,94200,132000,185000,265600,405400,728700] },
  { age: '45–54', median: 314000, deciles: [67200,114100,167100,231500,314000,425800,589900,863900,1466200] },
  { age: '55–64', median: 488000, deciles: [123700,198100,278300,372000,488000,640100,855700,1202000,1925500] },
  { age: '65–74', median: 538000, deciles: [136500,218600,306900,410200,538000,705600,943100,1324300,2120800] },
  { age: '75+', median: 590000, deciles: [192600,282900,373200,472900,590000,736100,932800,1230600,1807100] },
] as const;
export type WealthBand = typeof WEALTH_BANDS[number];

// Reproduce the calculator's piecewise linear model, including tail clamps.
// Negative wealth is deliberately unavailable: the positive deciles cannot
// support a defensible ranking of debt-heavy individuals.
export function estimatedPercentile(band: WealthBand, wealth: number): number | null {
  if (!Number.isFinite(wealth) || wealth < 0) return null;
  const d = band.deciles;
  if (wealth <= d[0]) return Math.max(1, 10 - 10 * (d[0] - wealth) / Math.max(d[1] - d[0], 1));
  for (let i = 0; i < 8; i++) {
    if (wealth < d[i + 1]) return 10 * (i + 1) + 10 * (wealth - d[i]) / Math.max(d[i + 1] - d[i], 1);
  }
  return Math.min(99, 90 + 9 * (wealth - d[8]) / Math.max(d[8] - d[7], 1));
}
