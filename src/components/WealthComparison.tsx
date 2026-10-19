import { useState } from 'react';
import { Link } from 'react-router';
import { loadPreferences, getPersonalAmount } from '../wealthPreferences';
import { WEALTH_BANDS, estimatedPercentile } from '../wealthComparison';
import './WealthComparison.css';

const money = (value: number) => new Intl.NumberFormat('en-NZ', {
  style: 'currency', currency: 'NZD', maximumFractionDigits: 0,
}).format(value);

export default function WealthComparison({ total }: { total: number | null | undefined }) {
  const [preferences] = useState(loadPreferences);
  const manual = getPersonalAmount();
  const band = WEALTH_BANDS.find(b => b.age === preferences.age);
  const input = preferences.basis === 'personal' ? total
    : preferences.basis === 'manual' && manual.trim() !== '' ? Number(manual) : null;
  const wealth = input != null && Number.isFinite(input) ? input : null;
  const percentile = band && wealth != null ? estimatedPercentile(band, wealth) : null;
  const percentileText = percentile == null ? 'Unavailable'
    : percentile <= 1 ? '1% model floor' : percentile >= 99 ? '99% model ceiling'
    : `About ${Math.max(1, Math.min(99, Math.round(percentile)))}%`;
  return <section className="wealth-comparison" aria-labelledby="wealth-title">
    <div className="wealth-heading"><h2 id="wealth-title">NZ wealth comparison</h2>
      <Link to="/settings#wealth-comparison">Settings</Link></div>
    <p className="wealth-caption">{band ? `Ages ${band.age} · ` : ''}2024 benchmark · Individual · NZD</p>
    {!band && <p className="wealth-caption">Choose your age group and comparison balance in Settings.</p>}
    {band && <div className="wealth-results">
      <div><span>Official median · ages {band.age}</span><strong>{money(band.median)}</strong>
        </div>
      <div><span>Your comparison balance</span><strong>{wealth == null ? 'Choose a balance' : money(wealth)}</strong>
        {wealth != null && <small>{money(Math.abs(wealth - band.median))} {wealth >= band.median ? 'above' : 'below'} the median</small>}</div>
      <div><span>Estimated percentile · modelled</span><strong>{percentileText}</strong>
        <small>{wealth == null ? 'Set your balance in Settings.' : wealth < 0
          ? 'This model does not rank negative net worth.'
          : percentile != null && (percentile <= 1 || percentile >= 99)
            ? 'Beyond this limit, the model cannot distinguish ranks.'
            : `Estimated share with less wealth.`}</small></div>
    </div>}
  </section>;
}
