export interface Account {
  id: string;
  name: string;
  type: string;
  institution: string;
  currency: string;
  is_manual: boolean;
  is_ignored: boolean;
  interest_rate: number | null;
  repayment_amount: number | null;
  repayment_frequency: number | null;
  repayment_frequency_unit: "days" | "weeks" | "months" | null;
  is_floating: boolean;
  rate_expiry: string | null;
  initial_next_repayment_date: string | null;
}

export interface AccountValue {
  id: number;
  account_id: string;
  balance: number;
  recorded_date: string;
}

/** Return value of `delete_last_manual_value`: the row that was removed. */
export interface DeletedValue {
  balance: number;
  recorded_date: string;
}

export interface CombinedAssetSummary {
  freshness: AccountFreshness | null;
  account_count: number;
  latest_balance: number | null;
  previous_balance: number | null;
  latest_date: string | null;
  max_balance: number | null;
}

export interface AssetLinks {
  linked_assets: FinancingLiability[];
  available_assets: FinancingLiability[];
  primary_asset: FinancingLiability | null;
}

export interface AccountSummary {
  freshness: AccountFreshness | null;
  combined: CombinedAssetSummary | null;
  is_retired: boolean;
  account: Account;
  latest_balance: number | null;
  previous_balance: number | null;
  latest_date: string | null;
  max_balance: number | null;
}

export interface AccountHistory {
  freshness: AccountFreshness | null;
  composition: AccountComposition | null;
  account_type_breakdown: { account_type: string; amount: number; share: number }[] | null;
  combined_financing: AssetFinancing | null;
  asset_links: AssetLinks | null;
  asset_financing: AssetFinancing | null;
  is_retired: boolean;
  account: Account;
  values: AccountValue[];
  current_balance: number | null;
  previous_balance: number | null;
  min_balance: number | null;
  min_balance_date: string | null;
  max_balance: number | null;
  max_balance_date: string | null;
  next_repayment_date: string | null;
  estimated_repayment_date: string | null;
  repayment_estimate_status: string | null;
}

export interface AccountComposition {
  accounts: { id: string; name: string; colour_index: number }[];
  points: {
    recorded_date: string;
    balances: (number | null)[];
    source_dates: (string | null)[];
    positive_total: number;
    negative_total: number;
    difference: number;
  }[];
}

export interface AccountFreshness {
  source_updated_at: string | null;
  downloaded_at: string | null;
  status: string;
}

export interface AkahuRefreshStatus {
  revision: number;
  phase: "idle" | "downloading" | "refreshing" | "complete" | "warning" | "error";
  message: string;
}

export interface FinancingLiability {
  id: string;
  name: string;
  balance: number | null;
  recorded_date: string | null;
  is_retired: boolean;
  is_ignored: boolean;
}

export interface AssetFinancing {
  linked_liabilities: FinancingLiability[];
  available_liabilities: FinancingLiability[];
  total_debt: number | null;
  equity_amount: number | null;
  equity_percent: number | null;
}

export interface AccountChange {
  period: string;
  previous_balance: number | null;
  previous_date: string | null;
  change_amount: number | null;
  change_percent: number | null;
}

export interface BackupSettings {
  frequency: string; // "off" | "daily" | "weekly" | "monthly"
  last_backup_at: string | null; // ISO-8601 UTC, or null if never
  backup_dir: string; // resolved absolute path in use
  is_default_dir: boolean;
}

export interface DataHealth {
  db_path: string;
  is_icloud: boolean;
  integrity_status: string;
  last_fetch_at: string | null;
  last_backup_at: string | null;
  account_count: number;
  value_count: number;
  pending_conflict_copies: number;
}

export interface ReportBalance { balance: number; recorded_date: string }
export interface ReportTotals {
  assets: ReportBalance | null;
  debt: ReportBalance | null;
  net_worth: ReportBalance | null;
  missing_accounts: string[];
}
export interface ReportAccount {
  account: Account;
  is_retired: boolean;
  opening: ReportBalance | null;
  closing: ReportBalance | null;
  change: number | null;
}
export interface ReportSeriesPoint { date: string; value: number | null }
export interface ReportMortgage {
  id: string; name: string;
  opening_debt: number | null; closing_debt: number | null; reduction: number | null;
  balance_date: string | null; interest_rate: number | null;
  repayment_amount: number | null; repayment_frequency: number | null;
  repayment_frequency_unit: string | null; is_floating: boolean;
  rate_expiry: string | null;
  payoff_date: string | null; payoff_status: string | null;
}
export interface ReportEquityValue {
  valuation: ReportBalance | null; debt: number | null; equity: number | null;
  equity_percent: number | null; loan_to_value: number | null;
}
export interface FinancialReport {
  first_recorded_date: string | null;
  start_date: string; end_date: string; opening_date: string; generated_date: string;
  include_ignored: boolean;
  opening: ReportTotals; closing: ReportTotals;
  net_worth_change: number | null; comparable_change: number; reconciliation_difference: number | null;
  accounts: ReportAccount[];
  months: { start_date: string; end_date: string; opening: ReportTotals; closing: ReportTotals; change: number | null }[];
  net_worth_history: ReportSeriesPoint[];
  mortgages: ReportMortgage[];
  mortgage_history: ReportSeriesPoint[];
  equities: {
    id: string; name: string; opening: ReportEquityValue; closing: ReportEquityValue;
    change: number | null; liabilities: FinancingLiability[]; history: ReportSeriesPoint[];
  }[];
}

export interface DashboardData {
  accounts: AccountSummary[];
  changes: Record<string, AccountChange[]>;
  trend: ReportBalance[];
}
