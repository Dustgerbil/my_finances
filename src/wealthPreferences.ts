import { WEALTH_BANDS } from './wealthComparison';
const key = 'wealth-comparison-v1';
export function loadPreferences(): { age: string; basis: string } {
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? '{}');
    return {
      age: WEALTH_BANDS.some(b => b.age === saved.age) ? saved.age : '',
      basis: ['personal', 'manual'].includes(saved.basis) ? saved.basis : '',
    };
  } catch { return { age: '', basis: '' }; }
}

let personalAmount = '';
export const getPersonalAmount = () => personalAmount;
export const setPersonalAmount = (value: string) => { personalAmount = value; };
export function savePreferences(value: ReturnType<typeof loadPreferences>) {
  localStorage.setItem(key, JSON.stringify(value));
}
