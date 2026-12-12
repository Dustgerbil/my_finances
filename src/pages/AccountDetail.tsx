import AccountFreshness from "../components/AccountFreshness";
import { useReadOnly } from "../sync";
import { useState, useEffect, useCallback } from "react";
import { useNavigate, useParams } from "react-router";
import { invoke } from "@tauri-apps/api/core";
import { useLiveData } from "../useLiveData";
import {
  LineChart,
  Line,
  XAxis,
  YAxis,
  CartesianGrid,
  ResponsiveContainer,
  type DotItemDotProps,
} from "recharts";
import type { AccountHistory, AccountChange, DeletedValue } from "../types";
import { formatAccountType } from "../format";
import {
  buildAdaptiveBalanceAxis,
  formatAdaptiveAxisTick,
} from "../chartAxis";
import BalanceDirection from "../components/BalanceDirection";
import RetirementToggle from "../components/RetirementToggle";
import LinkedAssets from "../components/LinkedAssets";
import AssetLiabilities from "../components/AssetLiabilities";
import CompositionChart from "../components/CompositionChart";

type ChartRange = "1m" | "6m" | "1y" | "all";

const chartRanges: { value: ChartRange; label: string; months: number | null }[] = [
  { value: "1m", label: "1M", months: 1 },
  { value: "6m", label: "6M", months: 6 },
  { value: "1y", label: "1Y", months: 12 },
  { value: "all", label: "All", months: null },
];

const formatShare = new Intl.NumberFormat("en-NZ", {
  style: "percent",
  maximumFractionDigits: 1,
});

function subtractMonths(dateString: string, months: number) {
  const date = new Date(`${dateString}T00:00:00`);
  const originalDay = date.getDate();
  date.setDate(1);
  date.setMonth(date.getMonth() - months);
  const lastDay = new Date(date.getFullYear(), date.getMonth() + 1, 0).getDate();
  date.setDate(Math.min(originalDay, lastDay));
  return [
    date.getFullYear(),
    String(date.getMonth() + 1).padStart(2, "0"),
    String(date.getDate()).padStart(2, "0"),
  ].join("-");
}

export default function AccountDetail() {
  const { id } = useParams<{ id: string }>();
  return <AccountDetailScreen key={id} id={id} />;
}

function AccountDetailScreen({ id }: { id: string | undefined }) {
  const readOnly = useReadOnly();
  const navigate = useNavigate();
  const [chartRange, setChartRange] = useState<ChartRange>("1y");
  const [showBreakdown, setShowBreakdown] = useState(false);
  const [hoveredChartIndex, setHoveredChartIndex] = useState<number | null>(null);

  // Optional repayment details for accounts whose current balance is negative.
  const [interestRate, setInterestRate] = useState("");
  const [repaymentAmount, setRepaymentAmount] = useState("");
  const [repaymentFrequency, setRepaymentFrequency] = useState("");
  const [repaymentFrequencyUnit, setRepaymentFrequencyUnit] = useState<
    "days" | "weeks" | "months"
  >("months");
  const [isFloating, setIsFloating] = useState(false);
  const [rateExpiry, setRateExpiry] = useState("");
  const [initialNextRepaymentDate, setInitialNextRepaymentDate] = useState("");
  const [editingRepayment, setEditingRepayment] = useState(false);
  const [savingRepayment, setSavingRepayment] = useState(false);
  const [repaymentStatus, setRepaymentStatus] = useState<{
    type: "success" | "error";
    message: string;
  } | null>(null);

  // Add value form state
  const [addValue, setAddValue] = useState("");
  const [adding, setAdding] = useState(false);
  const [addStatus, setAddStatus] = useState<{
    type: "success" | "error";
    message: string;
  } | null>(null);

  // Delete-last-value state: two-click confirm to avoid accidental deletes.
  const [deleting, setDeleting] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);

  const [showIndividual, setShowIndividual] = useState(false);
  const [editingAssets, setEditingAssets] = useState(false);
  const [editingLinks, setEditingLinks] = useState(false);
  const readHistory = useCallback(async () => {
    if (!id) throw new Error("Account not found");
    const decodedId = decodeURIComponent(id);
    const [history, changes] = await Promise.all([
      invoke<AccountHistory>("get_account_history", { accountId: decodedId }),
      invoke<AccountChange[]>("get_account_changes", { accountId: decodedId }),
    ]);
    if (!history.asset_links?.linked_assets.length) return { history, changes, individualHistory: history, individualChanges: changes };
    const [individualHistory, individualChanges] = await Promise.all([
      invoke<AccountHistory>("get_account_history", { accountId: decodedId, includeLinked: false }),
      invoke<AccountChange[]>("get_account_changes", { accountId: decodedId, includeLinked: false }),
    ]);
    return { history, changes, individualHistory, individualChanges };
  }, [id]);
  const { data: snapshot, loading, error, refresh: loadHistory } = useLiveData(
    readHistory,
    editingRepayment || savingRepayment || editingLinks || editingAssets || addValue !== "" || adding || deleting || confirmingDelete,
  );
  const data = (showIndividual ? snapshot?.individualHistory : snapshot?.history) ?? null;
  const ownData = snapshot?.individualHistory ?? null;
  const changes = (showIndividual ? snapshot?.individualChanges : snapshot?.changes) ?? [];

  const resetRepaymentDraft = useCallback(() => {
    if (!data) return;
    setInterestRate(data.account.interest_rate?.toString() ?? "");
    setRepaymentAmount(data.account.repayment_amount?.toString() ?? "");
    setRepaymentFrequency(data.account.repayment_frequency?.toString() ?? "");
    setRepaymentFrequencyUnit(data.account.repayment_frequency_unit ?? "months");
    setIsFloating(data.account.is_floating);
    setRateExpiry(data.account.rate_expiry ?? "");
    setInitialNextRepaymentDate(
      data.next_repayment_date ?? data.account.initial_next_repayment_date ?? "",
    );
  }, [data]);

  useEffect(() => {
    if (!editingRepayment) resetRepaymentDraft();
  }, [resetRepaymentDraft, editingRepayment]);

  const handleAddValue = async () => {
    if (!id || !addValue || adding || deleting) return;
    const balance = parseFloat(addValue);
    if (!Number.isFinite(balance)) {
      setAddStatus({ type: "error", message: "Please enter a valid number" });
      return;
    }

    setAdding(true);
    setAddStatus(null);
    try {
      await invoke("add_manual_account_value", {
        request: {
          account_id: decodeURIComponent(id),
          balance,
        },
      });
      setAddValue("");
      setAddStatus({ type: "success", message: "Value added" });
      await loadHistory();
    } catch (err) {
      setAddStatus({ type: "error", message: `Error: ${err}` });
    } finally {
      setAdding(false);
    }
  };

  const handleDeleteLastValue = async () => {
    if (!id) return;
    // Second click within the confirm window actually deletes.
    if (!confirmingDelete) {
      setConfirmingDelete(true);
      // Auto-reset the confirm state after a few seconds.
      setTimeout(() => setConfirmingDelete(false), 4000);
      return;
    }
    setConfirmingDelete(false);
    setDeleting(true);
    setAddStatus(null);
    try {
      const deleted = await invoke<DeletedValue | null>(
        "delete_last_manual_value",
        { accountId: decodeURIComponent(id) },
      );
      if (deleted) {
        setAddStatus({
          type: "success",
          message: `Deleted ${formatCurrency(deleted.balance)} from ${formatDate(
            deleted.recorded_date,
          )}`,
        });
      } else {
        setAddStatus({ type: "error", message: "No values to delete" });
      }
      await loadHistory();
    } catch (err) {
      setAddStatus({ type: "error", message: `Error: ${err}` });
    } finally {
      setDeleting(false);
    }
  };

  const handleSaveRepayment = async () => {
    if (!id) return;
    const parseOptionalNumber = (value: string, label: string) => {
      if (!value.trim()) return null;
      const number = Number(value);
      if (!Number.isFinite(number)) throw new Error(`${label} must be a valid number`);
      return number;
    };

    setSavingRepayment(true);
    setRepaymentStatus(null);
    try {
      const frequency = parseOptionalNumber(repaymentFrequency, "Frequency");
      if (frequency != null && !Number.isInteger(frequency)) {
        throw new Error("Frequency must be a whole number");
      }
      const displayedNextRepaymentDate =
        data?.next_repayment_date ?? data?.account.initial_next_repayment_date ?? "";
      const repaymentDateAnchor =
        initialNextRepaymentDate === displayedNextRepaymentDate
          ? data?.account.initial_next_repayment_date ?? null
          : initialNextRepaymentDate || null;
      await invoke("update_liability_repayment", {
        request: {
          account_id: decodeURIComponent(id),
          interest_rate: parseOptionalNumber(interestRate, "Interest rate"),
          repayment_amount: parseOptionalNumber(repaymentAmount, "Repayment amount"),
          repayment_frequency: frequency,
          repayment_frequency_unit: frequency == null ? null : repaymentFrequencyUnit,
          is_floating: isFloating,
          rate_expiry: isFloating ? null : rateExpiry || null,
          initial_next_repayment_date: repaymentDateAnchor,
        },
      });
      setRepaymentStatus({ type: "success", message: "Repayment details saved" });
      setEditingRepayment(false);
      await loadHistory();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setRepaymentStatus({ type: "error", message: `Error: ${message}` });
    } finally {
      setSavingRepayment(false);
    }
  };

  const handleCancelRepaymentEdit = () => {
    resetRepaymentDraft();
    setRepaymentStatus(null);
    setEditingRepayment(false);
  };

  const formatCurrency = (val: number | null | undefined) => {
    if (val == null) return "—";
    const abs = Math.abs(val);
    const prefix = val < 0 ? "-" : "";
    return `${prefix}$${abs.toLocaleString(undefined, {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    })}`;
  };

  const formatDate = (d: string) => {
    return new Date(d).toLocaleDateString();
  };

  if (loading) {
    return (
      <div>
        <button className="btn btn-back" onClick={() => navigate("/")}>
          ← Back
        </button>
        <div className="empty-state"><p>Loading...</p></div>
      </div>
    );
  }

  if (!data) {
    return (
      <div>
        <button className="btn btn-back" onClick={() => navigate("/")}>
          ← Back
        </button>
        <div className="empty-state">
          <p>{error || "Account not found"}</p>
        </div>
      </div>
    );
  }

  const latestRecordedDate = data.values.reduce(
    (latest, value) => value.recorded_date > latest ? value.recorded_date : latest,
    "",
  );
  const selectedRange = chartRanges.find((range) => range.value === chartRange)!;
  const cutoffDate = selectedRange.months != null && latestRecordedDate
    ? subtractMonths(latestRecordedDate, selectedRange.months)
    : null;
  const chartData = data.values
    .filter((value) => cutoffDate == null || value.recorded_date >= cutoffDate)
    .map((v) => ({
      date: v.recorded_date,
      balance: v.balance,
      label: formatDate(v.recorded_date),
    }));
  const adaptiveBalanceAxis = buildAdaptiveBalanceAxis(
    chartData.map((point) => point.balance),
  );
  const hoveredChartPoint = hoveredChartIndex != null
    ? chartData[hoveredChartIndex] ?? null
    : null;

  return (
    <div>
      <button className="btn btn-back" onClick={() => navigate("/")}>
        ← Back to Dashboard
      </button>

      <div className="header">
        <div>
          <h1>
            {data.account.name}
            {data.account.is_manual && (
              <span className="manual-badge">Manual</span>
            )}
          </h1>
          <p style={{ color: "var(--text-secondary)", fontSize: "0.9rem" }}>
            {data.account.institution}
            {data.account.type ? ` · ${formatAccountType(data.account.type)}` : ""}
          </p>
        </div>
      </div>

      {error && <div className="status status-error" role="alert">Failed to refresh account: {error}</div>}

      {!readOnly && !data.account.id.startsWith("__") && !data.account.is_ignored && (
        <div className="retirement-details">
          <RetirementToggle item={ownData ?? data} onChanged={loadHistory} />
          <p>Retired accounts appear on the Retired Accounts page. Their balances and history still count toward virtual-account progress.</p>
        </div>
      )}

      {!!data.asset_links?.linked_assets.length && (
        <section className="card asset-view-controls" aria-label="Asset view">
          <div className="repayment-details-header">
            <strong>{showIndividual ? "This asset only" : `Combined · ${data.asset_links.linked_assets.length + 1} accounts`}</strong>
            <button className="btn btn-secondary" aria-pressed={showIndividual} onClick={() => {
              setShowIndividual(value => !value); setHoveredChartIndex(null);
            }}>{showIndividual ? "Show combined assets" : "Show this asset only"}</button>
          </div>
          {showIndividual && <p className="calculation-note">Showing only this account’s balances and changes. The links are unchanged.</p>}
          {!showIndividual && data.values.length === 0 && <p role="status">Combined figures are unavailable because an account has no recorded values.</p>}
        </section>
      )}

      {data.values.length > 0 ? (
        <div className="chart-container">
          <div className="chart-header">
            <h3>Balance over time</h3>
            <div className="chart-controls">
            {data.composition && <div className="chart-range" role="group" aria-label="Chart view">
              {([{ breakdown: false, label: "Balance" }, { breakdown: true, label: "Breakdown" }]).map(({ breakdown, label }) => (
                <button key={String(label)} type="button"
                  className={showBreakdown === breakdown ? "active" : ""}
                  aria-pressed={showBreakdown === breakdown}
                  onClick={() => { setShowBreakdown(breakdown); setHoveredChartIndex(null); }}>
                  {label}
                </button>
              ))}
            </div>}
            <div className="chart-range" aria-label="Chart date range">
              {chartRanges.map((range) => (
                <button
                  key={range.value}
                  type="button"
                  className={chartRange === range.value ? "active" : ""}
                  aria-pressed={chartRange === range.value}
                  onClick={() => { setChartRange(range.value); setHoveredChartIndex(null); }}
                >
                  {range.label}
                </button>
              ))}
            </div>
            </div>
          </div>
          {showBreakdown && data.composition ? <CompositionChart
            composition={data.composition} values={data.values} cutoffDate={cutoffDate}
          /> : <>
          {hoveredChartPoint && (
            <div className="chart-hover-tooltip" role="status">
              <strong>{formatCurrency(hoveredChartPoint.balance)}</strong>
              <span>{hoveredChartPoint.label}</span>
            </div>
          )}
          <ResponsiveContainer width="100%" height={300}>
            <LineChart
              data={chartData}
              onMouseLeave={() => setHoveredChartIndex(null)}
            >
              <CartesianGrid strokeDasharray="3 3" stroke="#e5e7eb" />
              <XAxis
                dataKey="label"
                tick={{ fontSize: 12 }}
                tickMargin={8}
              />
              <YAxis
                domain={adaptiveBalanceAxis?.domain}
                ticks={adaptiveBalanceAxis?.ticks}
                tick={{ fontSize: 12 }}
                tickFormatter={(v) => {
                  if (adaptiveBalanceAxis) {
                    return formatAdaptiveAxisTick(v, adaptiveBalanceAxis.tickStep);
                  }
                  const abs = Math.abs(v);
                  const sign = v < 0 ? "-" : "";
                  return `${sign}$${(abs / 1000).toFixed(0)}k`;
                }}
                tickMargin={8}
              />
              <Line
                isAnimationActive={false}
                type="monotone"
                dataKey="balance"
                stroke="var(--accent)"
                strokeWidth={2}
                dot={(props: DotItemDotProps) => (
                  <g
                    onMouseEnter={() => setHoveredChartIndex(props.index)}
                    onMouseLeave={() => setHoveredChartIndex(null)}
                  >
                    <circle
                      cx={props.cx}
                      cy={props.cy}
                      r={10}
                      fill="transparent"
                    />
                    <circle
                      cx={props.cx}
                      cy={props.cy}
                      r={3}
                      fill="var(--accent)"
                    />
                  </g>
                )}
                activeDot={{ r: 5 }}
              />
            </LineChart>
          </ResponsiveContainer>
          </>}
        </div>
      ) : (
        <div className="empty-state">
          <p>No data points yet for this account.</p>
        </div>
      )}

      <div className="detail-stats">
        <div className="detail-stat">
          <div className="stat-label">Current Value</div>
          <div className="stat-value stat-current balance-with-direction">
            <span>{formatCurrency(data.current_balance)}</span>
            <BalanceDirection
              current={data.current_balance}
              previous={data.previous_balance}
            />
            {data.current_balance != null &&
              data.max_balance != null &&
              data.current_balance === data.max_balance && (
                <span className="alltime-high" role="img" aria-label="All-time high" title="All-time high">
                  ⭐
                </span>
              )}
          </div>
          {!data.account.id.startsWith("__") && (!data.account.is_manual || data.freshness) && <AccountFreshness freshness={data.freshness} combined={!showIndividual && !!data.asset_links?.linked_assets.length} showDownload />}
        </div>
        <div className="detail-stat">
          <div className="stat-label">Minimum</div>
          <div className="stat-value stat-min">
            {formatCurrency(data.min_balance)}
          </div>
          {data.min_balance_date && (
            <div className="stat-date">{formatDate(data.min_balance_date)}</div>
          )}
        </div>
        <div className="detail-stat">
          <div className="stat-label">Maximum</div>
          <div className="stat-value stat-max">
            {formatCurrency(data.max_balance)}
          </div>
          {data.max_balance_date && (
            <div className="stat-date">{formatDate(data.max_balance_date)}</div>
          )}
        </div>
      </div>

      {data.account_type_breakdown && (
        <section className="card account-type-breakdown" aria-labelledby="account-type-heading">
          <h3 id="account-type-heading">
            {data.account.id === "__assets_total__" ? "Assets by account type" : "Debt by account type"}
          </h3>
          {data.account_type_breakdown.length > 0 ? (
            <>
              <p className="calculation-note">Based on each account’s latest recorded balance.</p>
              <ul className="account-type-bars">
                {data.account_type_breakdown.map(({ account_type, amount, share }) => (
                  <li key={account_type}>
                    <div className="account-type-row">
                      <strong>{formatAccountType(account_type) || "Uncategorised"}</strong>
                      <span>{formatCurrency(amount)}</span>
                      <span className="account-type-share">
                        {share < 0.001 ? "<0.1%" : formatShare.format(share)}
                      </span>
                    </div>
                    <div className="account-type-track" aria-hidden="true">
                      <div style={{ width: `${share * 100}%` }} />
                    </div>
                  </li>
                ))}
              </ul>
            </>
          ) : (
            <p className="calculation-note">
              {data.account.id === "__assets_total__" ? "No asset balances to show." : "No outstanding debt to show."}
            </p>
          )}
        </section>
      )}

      {/* Historical changes */}
      {changes.length > 0 && (
        <div className="changes-section">
          <h3>Change over time</h3>
          <div className="changes-grid">
            {changes.map((ch) => {
              const label =
                ch.period === "30d"
                  ? "30 days"
                  : ch.period === "90d"
                  ? "90 days"
                  : ch.period === "180d"
                  ? "180 days"
                  : ch.period === "270d"
                  ? "270 days"
                  : ch.period === "360d"
                  ? "360 days"
                  : "All time";
              const isUp = ch.change_amount != null && ch.change_amount > 0;
              const isDown = ch.change_amount != null && ch.change_amount < 0;
              const cls = isUp ? "change-up" : isDown ? "change-down" : "";

              return (
                <div key={ch.period} className="change-item">
                  <div className="change-period">{label}</div>
                  {ch.change_amount != null ? (
                    <div className={`change-amount ${cls}`}>
                      {ch.change_amount > 0 ? "+" : ""}
                      {formatCurrency(ch.change_amount)}
                      {ch.change_percent != null && (
                        <span className="change-percent">
                          {" "}
                          ({ch.change_percent > 0 ? "+" : ""}
                          {ch.change_percent.toFixed(1)}%)
                        </span>
                      )}
                    </div>
                  ) : (
                    <div className="change-amount change-na">—</div>
                  )}
                  {ch.previous_date && (
                    <div className="change-date">
                      from {formatDate(ch.previous_date)}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}

      {(data.asset_financing || data.combined_financing) && (
        <AssetLiabilities
          key={data.account.id}
          assetId={data.account.id}
          financing={data.asset_financing ?? { linked_liabilities: [], available_liabilities: [], total_debt: null, equity_amount: null, equity_percent: null }}
          summary={data.combined_financing}
          readOnly={readOnly}
          onChanged={loadHistory}
          onEditingChange={setEditingLinks}
        />
      )}

      {ownData?.current_balance != null &&
        ownData.current_balance < 0 &&
        (data.account.id === "__liabilities_total__" ||
          !data.account.id.startsWith("__")) && (
          <div className="card liability-repayment-form">
            <div className="repayment-details-header">
              <h3>Repayment details</h3>
              {!readOnly && !editingRepayment && !data.account.id.startsWith("__") && (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    setRepaymentStatus(null);
                    setEditingRepayment(true);
                  }}
                >
                  Edit
                </button>
              )}
            </div>

            {!readOnly && editingRepayment && !data.account.id.startsWith("__") ? (
              <>
                <p>The estimate uses the interest rate, repayment amount, frequency and next payment date.</p>
                <div className="repayment-form-grid">
                  <div className="form-group">
                    <label htmlFor="interestRate">Annual interest rate (%)</label>
                    <input
                      id="interestRate"
                      type="number"
                      min="0"
                      step="0.01"
                      placeholder="e.g. 6.49"
                      value={interestRate}
                      onChange={(e) => setInterestRate(e.target.value)}
                    />
                  </div>
                  <div className="form-group">
                    <label htmlFor="repaymentAmount">Repayment amount</label>
                    <input
                      id="repaymentAmount"
                      type="number"
                      min="0"
                      step="0.01"
                      placeholder="0.00"
                      value={repaymentAmount}
                      onChange={(e) => setRepaymentAmount(e.target.value)}
                    />
                  </div>
                  <div className="form-group">
                    <label htmlFor="repaymentFrequency">Repayment frequency</label>
                    <div className="frequency-inputs">
                      <input
                        id="repaymentFrequency"
                        type="number"
                        min="1"
                        step="1"
                        placeholder="e.g. 2"
                        value={repaymentFrequency}
                        onChange={(e) => setRepaymentFrequency(e.target.value)}
                      />
                      <select
                        aria-label="Repayment frequency unit"
                        value={repaymentFrequencyUnit}
                        onChange={(e) =>
                          setRepaymentFrequencyUnit(
                            e.target.value as "days" | "weeks" | "months",
                          )
                        }
                      >
                        <option value="days">days</option>
                        <option value="weeks">weeks</option>
                        <option value="months">months</option>
                      </select>
                    </div>
                  </div>
                  <div className="form-group">
                    <label htmlFor="initialNextRepaymentDate">Next payment date</label>
                    <input
                      id="initialNextRepaymentDate"
                      type="date"
                      value={initialNextRepaymentDate}
                      onChange={(e) => setInitialNextRepaymentDate(e.target.value)}
                    />
                  </div>
                  <div className="form-group">
                    <label htmlFor="floatingRate">Floating rate</label>
                    <label className="toggle">
                      <input id="floatingRate" type="checkbox" checked={isFloating}
                        onChange={(e) => setIsFloating(e.target.checked)} />
                      <span className="slider" />
                    </label>
                  </div>
                  <div className="form-group">
                    <label htmlFor="rateExpiry">Rate expiry</label>
                    <input
                      id="rateExpiry"
                      type="date"
                      disabled={isFloating}
                      value={isFloating ? "" : rateExpiry}
                      onChange={(e) => setRateExpiry(e.target.value)}
                    />
                  </div>
                </div>
                <p className="calculation-note">
                  The initial date anchors the schedule. The displayed next repayment
                  automatically advances by the configured frequency as time passes.
                </p>
                <div className="repayment-actions">
                  <button
                    className="btn btn-primary"
                    onClick={handleSaveRepayment}
                    disabled={savingRepayment}
                  >
                    {savingRepayment ? "Saving..." : "Save repayment details"}
                  </button>
                  <button
                    type="button"
                    className="btn"
                    onClick={handleCancelRepaymentEdit}
                    disabled={savingRepayment}
                  >
                    Cancel
                  </button>
                  {repaymentStatus && (
                    <span className={`inline-status ${repaymentStatus.type}`}>
                      {repaymentStatus.message}
                    </span>
                  )}
                </div>
              </>
            ) : (
              <>
                <div className="repayment-readonly-grid">
                  {!data.account.id.startsWith("__") && (
                    <>
                      <div>
                        <span>Annual interest rate</span>
                        <strong>
                          {data.account.interest_rate != null
                            ? `${data.account.interest_rate}%`
                            : "—"}
                        </strong>
                      </div>
                      <div>
                        <span>Repayment amount</span>
                        <strong>{formatCurrency(data.account.repayment_amount)}</strong>
                      </div>
                      <div>
                        <span>Repayment frequency</span>
                        <strong>
                          {data.account.repayment_frequency != null &&
                          data.account.repayment_frequency_unit
                            ? `${data.account.repayment_frequency} ${data.account.repayment_frequency_unit}`
                            : "—"}
                        </strong>
                      </div>
                    </>
                  )}
                  <div>
                    <span>Next payment date</span>
                    <strong>
                      {data.next_repayment_date
                        ? formatDate(data.next_repayment_date)
                        : "—"}
                    </strong>
                  </div>
                  {!data.account.id.startsWith("__") && (
                    <div>
                      <span>Rate expiry</span>
                      <strong>
                        {data.account.is_floating ? "Floating (no expiry)" : data.account.rate_expiry
                          ? formatDate(data.account.rate_expiry)
                          : "—"}
                      </strong>
                    </div>
                  )}
                  <div>
                    <span>Estimated repayment date</span>
                    <strong>
                      {data.estimated_repayment_date
                        ? formatDate(data.estimated_repayment_date)
                        : "—"}
                    </strong>
                    {data.repayment_estimate_status && (
                      <div className="stat-date">{data.repayment_estimate_status}</div>
                    )}
                  </div>
                </div>
                {repaymentStatus && (
                  <span className={`inline-status ${repaymentStatus.type}`}>
                    {repaymentStatus.message}
                  </span>
                )}
              </>
            )}
            <p className="calculation-note">
              {data.account.id === "__liabilities_total__"
                ? "Derived from the included liability accounts. The combined payoff date is the latest individual estimate; each estimate assumes its current rate continues indefinitely and ignores rate expiry."
                : "The estimate assumes the current interest rate continues indefinitely; the rate expiry is not used in this calculation."}
            </p>
          </div>
        )}

      {data.asset_links && <LinkedAssets assetId={data.account.id} links={data.asset_links} readOnly={readOnly} onChanged={loadHistory} onEditingChange={setEditingAssets} />}

      {!readOnly && !data.account.id.startsWith("__") && (
        <div className="card add-value-form">
          <div className="form-group">
            <label htmlFor="addValue">Add today's balance for this account</label>
            <input
              id="addValue"
              type="number"
              step="0.01"
              placeholder="0.00"
              value={addValue}
              onChange={(e) => setAddValue(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleAddValue()}
            />
            {!data.account.is_manual && (
              <p className="calculation-note">A new API balance will take over automatically.</p>
            )}
          </div>
          <button
            className="btn btn-primary"
            onClick={handleAddValue}
            disabled={adding || deleting || !addValue}
          >
            {adding ? "Saving..." : "Save"}
          </button>
          {data.account.is_manual && (ownData?.values.length ?? 0) > 0 && (
            <button
              className="btn"
              onClick={handleDeleteLastValue}
              disabled={deleting || adding}
              style={{
                color: confirmingDelete ? "var(--danger)" : undefined,
                borderColor: confirmingDelete ? "var(--danger)" : undefined,
              }}
            >
              {deleting
                ? "Deleting..."
                : confirmingDelete
                ? "Click again to confirm"
                : "Delete last value"}
            </button>
          )}
          {addStatus && (
            <span
              style={{
                fontSize: "0.8rem",
                color:
                  addStatus.type === "success"
                    ? "var(--success)"
                    : "var(--danger)",
              }}
            >
              {addStatus.message}
            </span>
          )}
        </div>
      )}
    </div>
  );
}
