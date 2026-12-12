import { memo, useMemo, useState } from "react";
import { Link } from "react-router";
import { Area, AreaChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import type { AccountSummary, DashboardData, ReportBalance } from "../types";
import { daysUntilRateExpiry } from "../rateExpiry";
import "./Overview.css";

const day = 86_400_000;
const money = new Intl.NumberFormat("en-NZ", { style: "currency", currency: "NZD" });
const date = new Intl.DateTimeFormat("en-NZ", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
const metrics = [
  ["__total__", "Net worth"],
  ["__assets_total__", "Assets"],
  ["__liabilities_total__", "Liabilities"],
];
const periods = { "30d": 30, "90d": 90, "360d": 360, all: 0 };

function attention(item: AccountSummary, today: Date) {
  if (item.is_retired || item.account.is_ignored || item.account.id.startsWith("__")) return;
  const { freshness, latest_balance, latest_date } = item.combined ?? item;
  if (latest_balance == null) return "No saved balance";
  if (freshness?.status === "INACTIVE") return "Connection inactive";
  if (freshness?.status === "BALANCE_UNAVAILABLE") return "Balance unavailable";
  if (item.account.is_manual && !freshness) {
    const age = daysUntilRateExpiry(latest_date, today);
    if (age != null && age <= -90) return "Manual value at least 90 days old";
    return;
  }
  const time = Date.parse(freshness?.source_updated_at ?? "");
  if (!Number.isFinite(time) || freshness?.status === "TIMESTAMP_UNAVAILABLE") return "Update time unknown";
  if (today.valueOf() - time >= day) return "Provider data at least a day old";
}

const Trend = memo(function Trend({ values, cutoff }: { values: ReportBalance[]; cutoff: number }) {
  const points = useMemo(() => values.map(v => ({ time: Date.parse(v.recorded_date), balance: v.balance }))
    .filter(v => Number.isFinite(v.time) && v.time >= cutoff), [values, cutoff]);
  if (points.length < 2) return <p className="trend-empty">Two saved totals are needed to show a trend for this period.</p>;
  const first = points[0], last = points[points.length - 1];
  return <div className="trend">
    <ResponsiveContainer width="100%" height={122}>
      <AreaChart data={points} margin={{ top: 8, bottom: 8, left: 4, right: 4 }}>
        <defs><linearGradient id="net-fill" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="var(--accent)" stopOpacity=".22"/>
          <stop offset="100%" stopColor="var(--accent)" stopOpacity=".01"/>
        </linearGradient></defs>
        <XAxis hide dataKey="time" type="number" domain={["dataMin", "dataMax"]} />
        <YAxis hide domain={["dataMin", "dataMax"]} />
        <Tooltip labelFormatter={value => date.format(Number(value))} formatter={value => money.format(Number(value))} />
        <Area type="linear" dataKey="balance" name="Net worth" stroke="var(--accent)" strokeWidth={2.5}
          fill="url(#net-fill)" baseValue="dataMin" dot={false} isAnimationActive={false} />
      </AreaChart>
    </ResponsiveContainer>
    <div className="trend-dates">
      <span>{date.format(first.time)} · {money.format(first.balance)}</span>
      <span>{date.format(last.time)} · {money.format(last.balance)}</span>
    </div>
  </div>;
});

export default function Overview({ data, hidden, today }: { data: DashboardData; hidden: boolean; today: Date }) {
  const [period, setPeriod] = useState<keyof typeof periods>("90d");
  const cutoff = period === "all" ? -Infinity
    : Date.UTC(today.getFullYear(), today.getMonth(), today.getDate()) - periods[period] * day;
  const alerts = data.accounts.flatMap(item => {
    const reason = attention(item, today);
    return reason ? [{ account: item.account, reason }] : [];
  });
  const hasTotals = data.accounts.some(a => a.account.id === "__total__" && a.latest_balance != null);
  return <>
    {hasTotals && !hidden && <section className="overview" aria-label="Wealth overview">
      <div className="overview-header">
        <h2>Net worth history</h2>
        <div role="group" aria-label="Change period">
          {(Object.keys(periods) as (keyof typeof periods)[]).map(key =>
            <button key={key} aria-pressed={key === period} onClick={() => setPeriod(key)}>
              {key === "all" ? "All" : key}
            </button>)}
        </div>
      </div>
      <div className="overview-metrics">
        {metrics.map(([id, name]) => {
          const value = data.accounts.find(item => item.account.id === id)?.latest_balance;
          const change = data.changes[id]?.find(item => item.period === period);
          const delta = change?.change_amount;
          return <Link key={id} to={"/account/" + id}>
            <span>{name}</span>
            <strong>{value == null ? "—" : money.format(value)}</strong>
            <small className={delta == null || !delta ? "" : delta > 0 ? "gain" : "loss"}>
              {delta == null ? "No comparison" : (delta > 0 ? "+" : "") + money.format(delta)}
              {delta != null && change?.previous_date && <span className="since"> since {date.format(Date.parse(change.previous_date))}</span>}
            </small>
          </Link>;
        })}
      </div>
      <Trend values={data.trend} cutoff={cutoff} />
    </section>}
    {alerts.length > 0 && <details className="attention">
      <summary>Needs attention · {alerts.length} {alerts.length === 1 ? "account" : "accounts"}</summary>
      {alerts.map(({ account, reason }) => <Link key={account.id} to={"/account/" + encodeURIComponent(account.id)}>
        <strong>{account.name}</strong><span>{reason}</span>
      </Link>)}
    </details>}
  </>;
}
