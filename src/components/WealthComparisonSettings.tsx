import { useState } from 'react';
import { WEALTH_BANDS } from '../wealthComparison';
import { loadPreferences, savePreferences, getPersonalAmount, setPersonalAmount } from '../wealthPreferences';
import './WealthComparison.css';

export default function WealthComparisonSettings() {
  const [preferences, setPreferences] = useState(loadPreferences);
  const [manual, setManual] = useState(getPersonalAmount);
  const [saveError, setSaveError] = useState(false);
  function change(field: 'age' | 'basis', value: string) {
    const next = { ...preferences, [field]: value };
    try { savePreferences(next); setPreferences(next); setSaveError(false); }
    catch { setSaveError(true); }
  }
  function updateManual(value: string) { setManual(value); setPersonalAmount(value); }
  return <section id="wealth-comparison" className="card wealth-settings" aria-labelledby="wealth-settings-title">
    <h2 id="wealth-settings-title">Wealth comparison</h2>
    <p>Choose how your dashboard compares your personal wealth with New Zealanders in your age group.</p>
    <div className="wealth-controls">
      <label>Age group<select value={preferences.age} onChange={e => change('age', e.target.value)}>
        <option value="">Choose your age group</option>
        {WEALTH_BANDS.map(b => <option key={b.age} value={b.age}>{b.age}</option>)}
      </select></label>
      <label>Comparison balance<select value={preferences.basis} onChange={e => change('basis', e.target.value)}>
        <option value="">Choose a personal balance</option>
        <option value="personal">Grand Total represents my personal wealth</option>
        <option value="manual">Enter my personal share separately</option>
      </select></label>
      {preferences.basis === 'manual' && <label>Personal net worth (NZD)<input type="number" step="any"
        value={manual} onChange={e => updateManual(e.target.value)} placeholder="Assets minus debts" /></label>}
    </div>
    <p className="wealth-note">Include your share of property, KiwiSaver, savings and investments, less your debts.
      Use a separate personal amount if Grand Total includes other people’s wealth. Ignored accounts are excluded from Grand Total.</p>
    {saveError && <p role="status">Preferences could not be saved. Your previous settings are still in use.</p>}
    <details><summary>Sources and how to read this comparison</summary>
      <p>The median is from <a href="https://www.stats.govt.nz/information-releases/household-net-worth-statistics-year-ended-june-2024/" target="_blank" rel="noreferrer">Stats NZ, table 7.01</a>.
        Percentiles use the modelled age deciles in <a href="https://www.stuff.co.nz/money/361044425/are-you-top-10-nz-wealth-heres-how-you-compare-other-kiwis" target="_blank" rel="noreferrer">Shamubeel Eaqub’s Stuff calculator</a>, inspected 17 October 2026.
        They are estimates, not official Stats NZ percentile thresholds.</p>
      <p>The model interpolates between deciles and extrapolates outside the 10th–90th percentiles, with limits of 1% and 99%.
        The benchmark is fixed to 2024 and is not adjusted for subsequent price changes. Age groups must be updated manually.
        Calculations stay on this device. Age and balance choice are remembered on this device only; a separately entered amount lasts until the app is reloaded or closed.</p>
    </details>
  </section>;
}
