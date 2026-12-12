import { useCallback, useState, type FormEvent } from "react";
import { Link, NavLink } from "react-router";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { useLiveData } from "../useLiveData";
import { useReadOnly } from "../sync";
import { buildAdaptiveBalanceAxis, formatAdaptiveAxisTick } from "../chartAxis";
import type { FinancialReport, ReportBalance, ReportSeriesPoint } from "../types";

const money = (value: number | null | undefined) => value == null ? "—" : new Intl.NumberFormat("en-NZ", { style: "currency", currency: "NZD" }).format(value);
const movement = (value: number | null | undefined) => value == null ? "—" : `${value > 0 ? "+" : ""}${money(value)}`;
const dateLabel = (value: string | null | undefined) => value ? new Date(`${value}T12:00:00`).toLocaleDateString("en-NZ", { day: "numeric", month: "short", year: "numeric" }) : "Not recorded";
const percent = (value: number | null) => value == null ? "—" : `${value.toFixed(1)}%`;
const localDate = (date: Date) => `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
const sections = [["summary", "Monthly Summary"], ["changes", "What Changed"], ["mortgages", "Mortgage Progress"], ["equity", "Home Equity"]] as const;
type Section = typeof sections[number][0];
type Period = "month" | "quarter" | "custom";

function periodDates(period: Period, month: string, today: string) {
  if (!/^\d{4}-(0[1-9]|1[0-2])$/.test(month)) return { start: "", end: "" };
  const [year, monthNumber] = month.split("-").map(Number);
  const firstMonth = period === "quarter" ? Math.floor((monthNumber - 1) / 3) * 3 : monthNumber - 1;
  return {
    start: localDate(new Date(year, firstMonth, 1)),
    end: [localDate(new Date(year, firstMonth + (period === "quarter" ? 3 : 1), 0)), today].sort()[0],
  };
}

function availableMonths(firstRecordedDate: string | null | undefined, selected: string, today: string) {
  const current = today.slice(0, 7);
  const first = [firstRecordedDate?.slice(0, 7) ?? current, selected].sort()[0];
  const [firstYear, firstMonth] = first.split("-").map(Number);
  const [year, month] = current.split("-").map(Number);
  const options = [];
  for (let index = year * 12 + month - 1; index >= firstYear * 12 + firstMonth - 1; index--) {
    const date = new Date(Math.floor(index / 12), index % 12, 1);
    options.push({ value: localDate(date).slice(0, 7), label: date.toLocaleDateString("en-NZ", { month: "long", year: "numeric" }) });
  }
  return options;
}

function Balance({ point, oldest = false }: { point: ReportBalance | null; oldest?: boolean }) {
  return <>{money(point?.balance)}<small>{point ? `${oldest ? "Oldest value" : "Recorded"} ${dateLabel(point.recorded_date)}` : "No saved value"}</small></>;
}

function Trend({ points, label, color = "#4f46e5" }: { points: ReportSeriesPoint[]; label: string; color?: string }) {
  const values = points.flatMap(point => point.value == null ? [] : [point.value]);
  const axis = buildAdaptiveBalanceAxis(values);
  if (!axis) return <p className="report-note">No complete history is available for this range.</p>;
  return <figure className="report-chart" aria-label={label}>
    <figcaption>{label}</figcaption>
    <ResponsiveContainer width="100%" height={230}>
      <LineChart data={points.map(point => ({ ...point, time: Date.parse(`${point.date}T12:00:00Z`) }))} margin={{ top: 12, right: 12, left: 8, bottom: 4 }} accessibilityLayer>
        <CartesianGrid strokeDasharray="3 3" vertical={false} />
        <XAxis dataKey="time" type="number" scale="time" domain={["dataMin", "dataMax"]} minTickGap={45} tickFormatter={value => new Date(value).toLocaleDateString("en-NZ", { day: "numeric", month: "short", timeZone: "UTC" })} tick={{ fontSize: 11 }} />
        <YAxis width={80} domain={axis.domain} ticks={axis.ticks} tickFormatter={value => formatAdaptiveAxisTick(value, axis.tickStep)} tick={{ fontSize: 11 }} />
        <Tooltip formatter={value => [money(typeof value === "number" ? value : null), label]} labelFormatter={value => new Date(Number(value)).toLocaleDateString("en-NZ", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" })} />
        <Line dataKey="value" type="stepAfter" stroke={color} strokeWidth={2.5} dot={values.length < 3} connectNulls={false} isAnimationActive={false} />
      </LineChart>
    </ResponsiveContainer>
  </figure>;
}

function ReportContent({ report, section, printAll }: { report: FinancialReport; section: Section; printAll: boolean }) {
  const show = (key: Section) => section === key || printAll;
  const missing = [...new Set([...report.opening.missing_accounts, ...report.closing.missing_accounts])];
  const noClosing = report.accounts.every(item => item.closing == null);
  return <>
    <div className="report-context">
      <strong>{dateLabel(report.start_date)} – {dateLabel(report.end_date)}</strong>
      <p>{report.include_ignored ? "All NZD accounts, including ignored accounts" : "Main accounts · saved historical totals"} · Retired history retained · NZD</p>
      <p>Opening: saved values on or before {dateLabel(report.opening_date)}. Closing: saved values on or before {dateLabel(report.end_date)}.</p>
      <p>Values carry forward between recordings. Generated {dateLabel(report.generated_date)}.</p>
    </div>
    {noClosing && <p className="status" role="status">No account balances were recorded on or before this closing date. Choose a later period.</p>}
    {missing.length > 0 && <p className="status report-warning">Some totals are unavailable because these accounts lack an opening or closing balance: {missing.join(", ")}. Missing values are not treated as zero.</p>}
    {show("summary") && <section className="report-section" aria-labelledby="summary-heading">
      <h2 id="summary-heading">Monthly Summary</h2>
      <div className="report-metrics">
        <div><span>Closing net worth</span><strong>{money(report.closing.net_worth?.balance)}</strong></div>
        <div><span>Change in selected period</span><strong>{movement(report.net_worth_change)}</strong></div>
        <div><span>Closing assets</span><strong>{money(report.closing.assets?.balance)}</strong></div>
        <div><span>Closing debt</span><strong>{money(report.closing.debt?.balance)}</strong></div>
      </div>
      <Trend points={report.net_worth_history} label="Net worth over time" />
      <div className="report-table-wrap"><table className="report-table">
        <caption>Opening and closing position</caption>
        <thead><tr><th scope="col">Measure</th><th scope="col">Opening</th><th scope="col">Closing</th></tr></thead>
        <tbody>{([['Net worth', 'net_worth'], ['Assets', 'assets'], ['Debt', 'debt']] as const).map(([label, key]) => <tr key={key}><th scope="row">{label}</th><td><Balance point={report.opening[key]} oldest={report.include_ignored} /></td><td><Balance point={report.closing[key]} oldest={report.include_ignored} /></td></tr>)}</tbody>
      </table></div>
      <div className="report-table-wrap"><table className="report-table">
        <caption>Month-by-month net worth</caption>
        <thead><tr><th scope="col">Period</th><th scope="col">Opening</th><th scope="col">Closing</th><th scope="col">Change</th></tr></thead>
        <tbody>{report.months.map(month => <tr key={month.start_date}><th scope="row">{dateLabel(month.start_date)}<small>to {dateLabel(month.end_date)}</small></th><td>{money(month.opening.net_worth?.balance)}</td><td>{money(month.closing.net_worth?.balance)}</td><td>{movement(month.change)}</td></tr>)}</tbody>
      </table></div>
      <p className="report-note">{report.include_ignored ? "All-account totals use today’s NZD account list throughout the period. A total is unavailable until every account has a saved value." : "Main-account totals use the snapshots saved at the time, including the inclusion settings then in effect. Assets, debt and net worth can have different recording dates."}</p>
    </section>}
    {show("changes") && <section className="report-section" aria-labelledby="changes-heading">
      <h2 id="changes-heading">What Changed</h2>
      <p className="report-note">Accounts ranked by absolute balance movement. Positive changes increase net worth, including a debt becoming less negative. These are balance changes, not investment returns or cash flows.</p>
      {report.accounts.length === 0 ? <p>No accounts in this scope.</p> : <div className="report-table-wrap"><table className="report-table">
        <caption>Account contributions using current inclusion settings</caption>
        <thead><tr><th scope="col">Account</th><th scope="col">Opening balance</th><th scope="col">Closing balance</th><th scope="col">Change</th></tr></thead>
        <tbody>{report.accounts.map(item => <tr key={item.account.id}>
          <th scope="row"><Link to={`/account/${encodeURIComponent(item.account.id)}`}>{item.account.name}</Link><small>{item.account.institution}{item.is_retired ? " · Retired" : ""}{item.account.is_ignored ? " · Ignored" : ""}</small></th>
          <td><Balance point={item.opening} /></td><td><Balance point={item.closing} /></td><td>{movement(item.change)}{item.change == null && <small>Incomplete history</small>}</td>
        </tr>)}</tbody>
        <tfoot><tr><th scope="row">Comparable account changes</th><td colSpan={2}>Accounts with both balances</td><td>{movement(report.comparable_change)}</td></tr>
          <tr><th scope="row">Reconciliation difference</th><td colSpan={2}>Saved totals / coverage / inclusion</td><td>{movement(report.reconciliation_difference)}</td></tr>
          <tr><th scope="row">Net worth change</th><td colSpan={2}></td><td>{movement(report.net_worth_change)}</td></tr></tfoot>
      </table></div>}
      <p className="report-note">A missing opening balance is unknown, not zero. The reconciliation difference accounts for movements that cannot be attributed using both endpoints and today’s account inclusion. Transfers between accounts can appear as offsetting changes.</p>
    </section>}
    {show("mortgages") && <section className="report-section" aria-labelledby="mortgages-heading">
      <h2 id="mortgages-heading">Mortgage Progress</h2>
      <p className="report-note">Linked liabilities and loan accounts in the selected scope. Debt reduction is the change in outstanding debt, not the total amount paid.</p>
      {report.mortgages.length === 0 ? <p>No mortgages or loan accounts in this scope.</p> : <>
        <Trend points={report.mortgage_history} label="Combined outstanding debt" color="#d97706" />
        <div className="report-table-wrap"><table className="report-table"><caption>Debt reduction by loan</caption>
          <thead><tr><th scope="col">Loan</th><th scope="col">Opening debt</th><th scope="col">Closing debt</th><th scope="col">Reduction</th></tr></thead>
          <tbody>{report.mortgages.map(item => <tr key={item.id}><th scope="row"><Link to={`/account/${encodeURIComponent(item.id)}`}>{item.name}</Link></th><td>{money(item.opening_debt)}</td><td>{money(item.closing_debt)}<small>Recorded {dateLabel(item.balance_date)}</small></td><td>{movement(item.reduction)}</td></tr>)}</tbody>
        </table></div>
        <h3>Payoff estimates</h3>
        <p className="report-note">Projected from the closing balances on {dateLabel(report.end_date)}, using repayment terms saved today. Rates and payments are assumed to continue unchanged, including after rate expiry. Historical repayment terms are not stored.</p>
        <div className="report-loans">{report.mortgages.map(item => <article className="report-loan" key={item.id}>
          <h4>{item.name}</h4><dl>
            <div><dt>Saved rate</dt><dd>{percent(item.interest_rate)}</dd></div>
            <div><dt>Repayment</dt><dd>{money(item.repayment_amount)}{item.repayment_frequency && item.repayment_frequency_unit ? ` every ${item.repayment_frequency} ${item.repayment_frequency === 1 ? item.repayment_frequency_unit.replace(/s$/, "") : item.repayment_frequency_unit}` : ""}</dd></div>
            <div><dt>Rate expiry</dt><dd>{item.is_floating ? "Floating (no expiry)" : dateLabel(item.rate_expiry)}</dd></div>
            <div><dt>Estimated payoff</dt><dd>{item.payoff_date ? dateLabel(item.payoff_date) : "Unavailable"}</dd></div>
          </dl>{item.payoff_status && <p className="report-note">{item.payoff_status}</p>}
        </article>)}</div>
      </>}
    </section>}
    {show("equity") && <section className="report-section" aria-labelledby="equity-heading">
      <h2 id="equity-heading">Home Equity</h2>
      <p className="report-note">Historical values use today’s asset-to-loan links. All linked debt is included, even if a loan is ignored or retired. Equity is already part of net worth and is not added again.</p>
      {report.equities.length === 0 ? <p>No property accounts or assets with linked loans in this scope. Link mortgages from the property’s account page.</p> : report.equities.map(item => <article key={item.id} className="report-property">
        <h3><Link to={`/account/${encodeURIComponent(item.id)}`}>{item.name}</Link></h3>
        <div className="report-metrics">
          <div><span>Closing equity</span><strong>{money(item.closing.equity)}</strong></div>
          <div><span>Equity change</span><strong>{movement(item.change)}</strong></div>
          <div><span>Owned equity</span><strong>{percent(item.closing.equity_percent)}</strong></div>
          <div><span>Loan-to-value</span><strong>{percent(item.closing.loan_to_value)}</strong></div>
        </div>
        <Trend points={item.history} label={`${item.name} equity over time`} color="#0f766e" />
        <div className="report-table-wrap"><table className="report-table"><caption>Equity calculation</caption>
          <thead><tr><th scope="col">Measure</th><th scope="col">Opening</th><th scope="col">Closing</th></tr></thead>
          <tbody><tr><th scope="row">Property valuation</th><td><Balance point={item.opening.valuation} /></td><td><Balance point={item.closing.valuation} /></td></tr>
            <tr><th scope="row">Linked debt</th><td>{money(item.opening.debt)}</td><td>{money(item.closing.debt)}</td></tr>
            <tr><th scope="row">Equity</th><td>{money(item.opening.equity)}</td><td>{money(item.closing.equity)}</td></tr></tbody>
        </table></div>
        <p className="report-note">The valuation is carried forward from its recorded date; this does not estimate today’s market value. Percentages require a positive valuation.</p>
        <ul className="report-linked">{item.liabilities.map(loan => <li key={loan.id}><Link to={`/account/${encodeURIComponent(loan.id)}`}>{loan.name}</Link>: {money(loan.balance)} · {dateLabel(loan.recorded_date)}{loan.is_ignored ? " · Ignored, included in equity" : ""}{loan.is_retired ? " · Retired" : ""}</li>)}</ul>
        {item.liabilities.length === 0 && <p className="report-note">No linked mortgages. Link any outstanding property debt on the account page to include it here.</p>}
      </article>)}
    </section>}
  </>;
}

export default function Reports() {
  const readOnly = useReadOnly();
  const today = localDate(new Date());
  const [period, setPeriod] = useState<Period>("month");
  const [month, setMonth] = useState(today.slice(0, 7));
  const initial = periodDates("month", today.slice(0, 7), today);
  const [start, setStart] = useState(initial.start);
  const [end, setEnd] = useState(initial.end);
  const [includeIgnored, setIncludeIgnored] = useState(false);
  const [query, setQuery] = useState({ startDate: initial.start, endDate: initial.end, includeIgnored: false });
  const [section, setSection] = useState<Section>("summary");
  const [printAll, setPrintAll] = useState(false);
  const [printError, setPrintError] = useState<string | null>(null);
  const [printing, setPrinting] = useState(false);
  const load = useCallback(() => invoke<FinancialReport>("get_financial_report", query), [query]);
  const { data, loading, error, refresh } = useLiveData(load);
  const months = availableMonths(data?.first_recorded_date, month, today);
  const dates = period === "custom" ? { start, end } : periodDates(period, month, today);
  const invalid = !dates.start || !dates.end || dates.start > dates.end || dates.end > today;
  const pending = dates.start !== query.startDate || dates.end !== query.endDate || includeIgnored !== query.includeIgnored;
  const apply = (event: FormEvent) => {
    event.preventDefault();
    if (!invalid) { setPrintAll(false); setQuery({ startDate: dates.start, endDate: dates.end, includeIgnored }); }
  };
  const print = async () => {
    setPrinting(true); setPrintError(null);
    try {
      // The preview is rendered before the native print dialog is requested.
      await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
      if (isTauri()) await invoke("print_financial_report"); else window.print();
    } catch (error) { setPrintError(`Could not open printing: ${error}`); }
    finally { setPrinting(false); }
  };
  return <div className="reports-page">
    <div className="header"><h1>Reports</h1><nav className="report-top-nav" aria-label="Main navigation"><NavLink to="/" end>Dashboard</NavLink><NavLink to="/reports">Reports</NavLink></nav></div>
    <p className="report-intro">Your wealth, the changes behind it, and progress towards owning your home.</p>
    <form className="report-controls" onSubmit={apply}>
      <label>Period<select aria-label="Period" value={period} onChange={event => { const next = event.target.value as Period; if (next === "custom") { setStart(dates.start); setEnd(dates.end); } setPeriod(next); }}><option value="month">Month</option><option value="quarter">Quarter</option><option value="custom">Custom dates</option></select></label>
      {period === "custom" ? <><label>From<input type="date" required max={today} value={start} onChange={event => setStart(event.target.value)} /></label><label>To<input type="date" required max={today} value={end} onChange={event => setEnd(event.target.value)} /></label></> : <label>{period === "quarter" ? "Quarter containing" : "Month"}<select aria-label={period === "quarter" ? "Quarter containing" : "Month"} value={month} onChange={event => setMonth(event.target.value)}>{months.map(option => <option key={option.value} value={option.value}>{option.label}</option>)}</select></label>}
      <label>Accounts<select aria-label="Accounts" value={includeIgnored ? "all" : "main"} onChange={event => setIncludeIgnored(event.target.value === "all")}><option value="main">Main accounts</option><option value="all">Include ignored accounts</option></select></label>
      <button className="btn btn-primary" disabled={invalid || loading}>Apply</button>
      {invalid && <p className="report-validation" role="alert">Choose a valid range ending on or before today.</p>}
      {pending && !invalid && <p className="report-validation" role="status">Press Apply to update the report.</p>}
    </form>
    <div className="report-toolbar">
      <nav className="report-tabs" aria-label="Report sections">{sections.map(([id, label]) => <button key={id} className={section === id && !printAll ? "active" : ""} aria-pressed={section === id && !printAll} onClick={() => { setSection(id); setPrintAll(false); }}>{label}</button>)}</nav>
      {!readOnly && <button className="btn btn-secondary" disabled={!data || loading} onClick={() => setPrintAll(value => !value)}>{printAll ? "Close print preview" : "Print preview"}</button>}
    </div>
    {printAll && <div className="report-print-actions"><p>Preview includes all four reports for the applied dates and scope.</p><button className="btn btn-primary" disabled={printing} onClick={() => void print()}>{printing ? "Opening print…" : "Print / Save as PDF"}</button></div>}
    {(error || printError) && <div className="status status-error" role="alert">{error || printError}{error && <button className="btn btn-secondary" onClick={() => void refresh()}>Retry</button>}</div>}
    {loading ? <div className="empty-state" role="status">Preparing reports…</div> : data && <ReportContent report={data} section={section} printAll={printAll} />}
  </div>;
}
