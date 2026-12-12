import {
  Area, CartesianGrid, ComposedChart, Line, ReferenceLine,
  ResponsiveContainer, Tooltip, XAxis, YAxis,
} from "recharts";
import type { AccountComposition, AccountValue } from "../types";
import { buildAdaptiveBalanceAxis, formatAdaptiveAxisTick } from "../chartAxis";

const currency = (value: number) => value.toLocaleString("en-NZ", {
  style: "currency", currency: "NZD",
});
const dateLabel = (date: string) => new Date(`${date}T00:00:00`).toLocaleDateString();

// The same account keeps its colour across totals, date ranges and refreshes.
function accountColour(index: number) {
  const palette = ["#2563eb", "#d97706", "#0d9488", "#9333ea", "#dc2626", "#65a30d", "#db2777", "#0891b2", "#64748b", "#a16207"];
  return palette[index] ?? `hsl(${(index * 137.508) % 360} 62% 42%)`;
}

export default function CompositionChart({ composition, values, cutoffDate }: {
  composition: AccountComposition;
  values: AccountValue[];
  cutoffDate: string | null;
}) {
  const totals = new Map(values.map(value => [value.recorded_date, value.balance]));
  const points = composition.points
    .filter(point => cutoffDate == null || point.recorded_date >= cutoffDate)
    .map(point => ({ ...point, balance: totals.get(point.recorded_date) ?? null }));
  const axis = buildAdaptiveBalanceAxis(points.flatMap(point => [
    0, point.positive_total, point.negative_total, ...(point.balance == null ? [] : [point.balance]),
  ]));
  const hasDifference = points.some(point => Math.abs(point.difference) >= 0.005);
  const hasMissing = points.some(point => point.balances.some(value => value == null));

  return <div className="composition-chart" aria-label="Account balance breakdown">
    <ResponsiveContainer width="100%" height={340}>
      <ComposedChart data={points} stackOffset="sign" margin={{ left: 12, right: 12 }}>
        <CartesianGrid strokeDasharray="3 3" stroke="var(--border)" />
        <XAxis dataKey="recorded_date" tickFormatter={dateLabel} tick={{ fontSize: 12 }} tickMargin={8} />
        <YAxis width={76} domain={axis?.domain} ticks={axis?.ticks} tick={{ fontSize: 12 }}
          tickFormatter={value => formatAdaptiveAxisTick(value, axis?.tickStep ?? 1000)} />
        <ReferenceLine y={0} stroke="var(--text-secondary)" />
        <Tooltip content={({ active, payload }) => {
          const point = payload?.[0]?.payload as typeof points[number] | undefined;
          if (!active || !point) return null;
          return <div className="composition-tooltip">
            <strong>{dateLabel(point.recorded_date)}</strong>
            {composition.accounts.map((account, index) => <div key={account.id} className="composition-tooltip-row">
              <span><i style={{ background: accountColour(account.colour_index) }} />{account.name}
                {point.source_dates[index] && point.source_dates[index] !== point.recorded_date &&
                  <small>As of {dateLabel(point.source_dates[index]!)}</small>}
              </span>
              <span>{point.balances[index] == null ? "No saved value" : currency(point.balances[index]!)}</span>
            </div>)}
            <div className="composition-tooltip-row composition-tooltip-total">
              <strong>Saved total</strong><strong>{point.balance == null ? "Unavailable" : currency(point.balance)}</strong>
            </div>
            {Math.abs(point.difference) >= 0.005 && <div className="composition-tooltip-row">
              <span>Difference from shown accounts</span><span>{currency(point.difference)}</span>
            </div>}
          </div>;
        }} />
        {composition.accounts.map((account, index) => <Area key={account.id}
          name={account.name} dataKey={`balances[${index}]`} type="stepAfter" stackId="accounts"
          stroke={accountColour(account.colour_index)} fill={accountColour(account.colour_index)} fillOpacity={0.7}
          connectNulls={false} isAnimationActive={false} />)}
        <Line name="Saved total" dataKey="balance" type="stepAfter" stroke="var(--text)"
          strokeWidth={2} strokeDasharray="5 3" dot={points.length === 1} isAnimationActive={false} />
      </ComposedChart>
    </ResponsiveContainer>
    <ul className="composition-legend" aria-label="Account colours">
      {composition.accounts.map(account => <li key={account.id}>
        <i style={{ background: accountColour(account.colour_index) }} />{account.name}
      </li>)}
      <li><i className="composition-total-key" />Saved total</li>
    </ul>
    <p className="calculation-note">Current included accounts, using the latest saved balance on or before each date. Liabilities appear below zero.</p>
    {(hasDifference || hasMissing) && <p className="calculation-note composition-coverage" role="status">
      {hasMissing && "Some accounts have no saved value for earlier dates; their areas start with their first recorded balance. "}
      {hasDifference && "Shown accounts differ from the saved total on some dates because of missing history or changes to account inclusion."}
    </p>}
  </div>;
}
