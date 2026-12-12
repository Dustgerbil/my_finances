use chrono::{DateTime, Datelike, Duration, Local, Months, NaiveDate, Utc};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
#[cfg(not(target_os = "ios"))]
use notify::Watcher;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};
#[cfg(not(target_os = "ios"))]
use tauri_plugin_opener::OpenerExt;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// State held by the Tauri app for the lifetime of the process.
///
/// The database is opened and closed per-operation rather than kept open
/// persistently. A held-open file handle blocks the iCloud daemon from
/// swapping in remote updates to the synced DB file, so each command opens a
/// short-lived `Connection`, does its work, and drops it. The `local_lock`
/// serializes same-machine access so only one connection is open at a time on
/// this machine (SQLite file locks are local-filesystem only and do not cross
/// machines — see Phase 2 for the cross-machine lease).
struct AppState {
    db_path: PathBuf,
    local_lock: Mutex<()>,
    /// Filesystem watcher on the DB path. Kept in state so it lives for the
    /// app's lifetime; dropping it would stop watching for remote iCloud
    /// updates.
    #[cfg(not(target_os = "ios"))]
    watcher: Mutex<notify::RecommendedWatcher>,
}

// ---------------------------------------------------------------------------
// Data models
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Account {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub account_type: String,
    pub institution: String,
    pub currency: String,
    pub is_manual: bool,
    pub is_ignored: bool,
    pub interest_rate: Option<f64>,
    pub repayment_amount: Option<f64>,
    pub repayment_frequency: Option<u32>,
    pub repayment_frequency_unit: Option<String>,
    #[serde(default)]
    pub is_floating: bool,
    pub rate_expiry: Option<String>,
    pub initial_next_repayment_date: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountValue {
    pub id: i64,
    pub account_id: String,
    pub balance: f64,
    pub recorded_date: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CombinedAssetSummary {
    pub freshness: Option<AccountFreshness>,
    pub account_count: usize,
    pub latest_balance: Option<f64>,
    pub previous_balance: Option<f64>,
    pub latest_date: Option<String>,
    pub max_balance: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssetLinks {
    pub linked_assets: Vec<FinancingLiability>,
    pub available_assets: Vec<FinancingLiability>,
    pub primary_asset: Option<FinancingLiability>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountSummary {
    pub freshness: Option<AccountFreshness>,
    pub combined: Option<CombinedAssetSummary>,
    pub is_retired: bool,
    pub account: Account,
    pub latest_balance: Option<f64>,
    pub previous_balance: Option<f64>,
    pub latest_date: Option<String>,
    pub max_balance: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountHistory {
    pub freshness: Option<AccountFreshness>,
    pub composition: Option<AccountComposition>,
    pub account_type_breakdown: Option<Vec<AccountTypeShare>>,
    pub combined_financing: Option<AssetFinancing>,
    pub asset_links: Option<AssetLinks>,
    pub asset_financing: Option<AssetFinancing>,
    pub is_retired: bool,
    pub account: Account,
    pub values: Vec<AccountValue>,
    pub current_balance: Option<f64>,
    pub previous_balance: Option<f64>,
    pub min_balance: Option<f64>,
    pub min_balance_date: Option<String>,
    pub max_balance: Option<f64>,
    pub max_balance_date: Option<String>,
    pub next_repayment_date: Option<String>,
    pub estimated_repayment_date: Option<String>,
    pub repayment_estimate_status: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountTypeShare {
    pub account_type: String,
    pub amount: f64,
    pub share: f64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CompositionAccount {
    pub id: String,
    pub name: String,
    pub colour_index: usize,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CompositionPoint {
    pub recorded_date: String,
    pub balances: Vec<Option<f64>>,
    pub source_dates: Vec<Option<String>>,
    pub positive_total: f64,
    pub negative_total: f64,
    pub difference: f64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountComposition {
    pub accounts: Vec<CompositionAccount>,
    pub points: Vec<CompositionPoint>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct FinancingLiability {
    pub id: String,
    pub name: String,
    pub balance: Option<f64>,
    pub recorded_date: Option<String>,
    pub is_retired: bool,
    pub is_ignored: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AssetFinancing {
    pub linked_liabilities: Vec<FinancingLiability>,
    pub available_liabilities: Vec<FinancingLiability>,
    pub total_debt: Option<f64>,
    pub equity_amount: Option<f64>,
    pub equity_percent: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct AddManualAccountRequest {
    pub name: String,
    pub account_type: String,
    pub institution: String,
}

#[derive(Debug, Deserialize)]
pub struct AddManualValueRequest {
    pub account_id: String,
    pub balance: f64,
}

#[derive(Debug, Deserialize)]
pub struct UpdateLiabilityRepaymentRequest {
    pub account_id: String,
    pub interest_rate: Option<f64>,
    pub repayment_amount: Option<f64>,
    pub repayment_frequency: Option<u32>,
    pub repayment_frequency_unit: Option<String>,
    #[serde(default)]
    pub is_floating: bool,
    pub rate_expiry: Option<String>,
    pub initial_next_repayment_date: Option<String>,
}

type RepaymentDateCalculation = (Option<String>, Option<String>, Option<String>);

/// Return value for `delete_last_manual_value`: describes the row that was
/// removed, so the UI can confirm what was undone.
#[derive(Debug, Serialize)]
pub struct DeletedValue {
    pub balance: f64,
    pub recorded_date: String,
}

#[derive(Debug, Serialize, Clone)]
pub struct AccountChange {
    pub period: String,
    pub previous_balance: Option<f64>,
    pub previous_date: Option<String>,
    pub change_amount: Option<f64>,
    pub change_percent: Option<f64>,
}

// ---------------------------------------------------------------------------
// Database setup
// ---------------------------------------------------------------------------

fn init_db(conn: &Connection) {
    conn.execute_batch(
        "
        -- Pin DELETE journal mode. WAL would create -wal/-shm sidecars
        -- that sync independently across iCloud and corrupt the DB. This is
        -- a guardrail — we are already on delete mode, but set it explicitly
        -- so a re-open on a fresh machine or a future change can't flip it.
        PRAGMA journal_mode=DELETE;
        PRAGMA synchronous=NORMAL;
        PRAGMA locking_mode=NORMAL;

        CREATE TABLE IF NOT EXISTS accounts (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            type TEXT NOT NULL DEFAULT '',
            institution TEXT NOT NULL DEFAULT '',
            currency TEXT NOT NULL DEFAULT 'NZD',
            is_manual INTEGER NOT NULL DEFAULT 0,
            is_ignored INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS account_values (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id TEXT NOT NULL,
            balance REAL NOT NULL,
            recorded_date TEXT NOT NULL,
            FOREIGN KEY (account_id) REFERENCES accounts(id)
        );

        CREATE TABLE IF NOT EXISTS fetch_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            fetched_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_account_values_account_id
            ON account_values(account_id);

        CREATE INDEX IF NOT EXISTS idx_values_account_date_id
            ON account_values(account_id, recorded_date DESC, id DESC);

        CREATE INDEX IF NOT EXISTS idx_account_values_date
            ON account_values(recorded_date);
        ",
    )
    .expect("Failed to initialize database");

    // Additive migration for liability repayment details. SQLite's
    // CREATE TABLE IF NOT EXISTS does not add columns to an existing DB, so
    // each nullable column is introduced independently and safely on launch.
    for (column, definition) in [
        ("interest_rate", "REAL"),
        ("repayment_amount", "REAL"),
        ("repayment_frequency", "INTEGER"),
        ("repayment_frequency_unit", "TEXT"),
        ("rate_expiry", "TEXT"),
        ("initial_next_repayment_date", "TEXT"),
    ] {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('accounts') WHERE name = ?1)",
                rusqlite::params![column],
                |row| row.get(0),
            )
            .expect("Failed to inspect accounts schema");
        if !exists {
            conn.execute(
                &format!("ALTER TABLE accounts ADD COLUMN {} {}", column, definition),
                [],
            )
            .expect("Failed to migrate liability repayment fields");
        }
    }
}

fn add_repayment_intervals(
    anchor: NaiveDate,
    frequency: u32,
    unit: &str,
    intervals: u64,
) -> Option<NaiveDate> {
    match unit {
        "days" | "weeks" => {
            let unit_days = if unit == "weeks" { 7_i64 } else { 1_i64 };
            let days = i64::from(frequency)
                .checked_mul(unit_days)?
                .checked_mul(i64::try_from(intervals).ok()?)?;
            anchor.checked_add_signed(Duration::days(days))
        }
        "months" => {
            let months = u64::from(frequency).checked_mul(intervals)?;
            anchor.checked_add_months(Months::new(u32::try_from(months).ok()?))
        }
        _ => None,
    }
}

/// Advance the user-entered first repayment date to the first scheduled date
/// on or after `today`. Each result is calculated from the original anchor so
/// short months do not permanently shift a month-end schedule.
fn current_next_repayment_date(
    anchor: NaiveDate,
    frequency: u32,
    unit: &str,
    today: NaiveDate,
) -> Option<NaiveDate> {
    if frequency == 0 || anchor >= today {
        return (frequency > 0).then_some(anchor);
    }

    let intervals = match unit {
        "days" | "weeks" => {
            let step_days = i64::from(frequency) * if unit == "weeks" { 7 } else { 1 };
            let elapsed_days = (today - anchor).num_days();
            u64::try_from((elapsed_days + step_days - 1) / step_days).ok()?
        }
        "months" => {
            let elapsed_months = i64::from(today.year() - anchor.year()) * 12
                + i64::from(today.month())
                - i64::from(anchor.month());
            let mut intervals = u64::try_from(elapsed_months.max(0)).ok()? / u64::from(frequency);
            if add_repayment_intervals(anchor, frequency, unit, intervals)? < today {
                intervals += 1;
            }
            intervals
        }
        _ => return None,
    };

    add_repayment_intervals(anchor, frequency, unit, intervals)
}

fn calculate_repayment_dates(
    account: &Account,
    current_balance: Option<f64>,
    today: NaiveDate,
) -> RepaymentDateCalculation {
    let Some(balance) = current_balance.filter(|balance| *balance < 0.0) else {
        return (None, None, None);
    };

    let anchor = account
        .initial_next_repayment_date
        .as_deref()
        .and_then(|date| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok());
    let next_date = match (
        anchor,
        account.repayment_frequency,
        account.repayment_frequency_unit.as_deref(),
    ) {
        (Some(anchor), Some(frequency), Some(unit)) => {
            current_next_repayment_date(anchor, frequency, unit, today)
        }
        _ => None,
    };
    let next_date_string = next_date.map(|date| date.format("%Y-%m-%d").to_string());

    let (Some(annual_rate_percent), Some(payment), Some(frequency), Some(unit), Some(next_date)) = (
        account.interest_rate,
        account.repayment_amount,
        account.repayment_frequency,
        account.repayment_frequency_unit.as_deref(),
        next_date,
    ) else {
        return (
            next_date_string,
            None,
            Some(
                "Add the interest rate, repayment amount, frequency and initial next repayment date to estimate repayment."
                    .to_string(),
            ),
        );
    };

    let annual_rate = annual_rate_percent / 100.0;
    if !annual_rate.is_finite() || annual_rate < 0.0 || !payment.is_finite() || payment <= 0.0 {
        return (
            next_date_string,
            None,
            Some("The repayment values must be positive valid numbers.".into()),
        );
    }
    let period_rate = match unit {
        "days" => annual_rate * f64::from(frequency) / 365.0,
        "weeks" => annual_rate * f64::from(frequency) * 7.0 / 365.0,
        "months" => annual_rate * f64::from(frequency) / 12.0,
        _ => {
            return (
                next_date_string,
                None,
                Some("Invalid repayment frequency unit.".into()),
            )
        }
    };
    let principal = balance.abs();
    let payment_count = if period_rate == 0.0 {
        (principal / payment).ceil()
    } else {
        let first_period_interest = principal * period_rate;
        if payment <= first_period_interest {
            return (
                next_date_string,
                None,
                Some("The repayment does not cover the interest charged each period.".into()),
            );
        }
        (-(1.0 - period_rate * principal / payment).ln() / period_rate.ln_1p()).ceil()
    };

    if !payment_count.is_finite() || payment_count < 1.0 || payment_count > f64::from(u32::MAX) {
        return (
            next_date_string,
            None,
            Some("The repayment date could not be estimated from these values.".into()),
        );
    }
    let payoff_date = add_repayment_intervals(next_date, frequency, unit, payment_count as u64 - 1);
    match payoff_date {
        Some(date) => (
            next_date_string,
            Some(date.format("%Y-%m-%d").to_string()),
            None,
        ),
        None => (
            next_date_string,
            None,
            Some("The estimated repayment date is outside the supported date range.".into()),
        ),
    }
}

fn calculate_liabilities_total_repayment_dates(
    conn: &Connection,
    today: NaiveDate,
) -> Result<RepaymentDateCalculation, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.name, a.type, a.institution, a.currency, a.is_manual, a.is_ignored,
                a.interest_rate, a.repayment_amount, a.repayment_frequency,
                a.repayment_frequency_unit, a.rate_expiry, a.initial_next_repayment_date,
                av.balance,
                EXISTS(SELECT 1 FROM settings WHERE key = 'floating_rate:' || a.id AND value = 'true')
         FROM accounts a
         JOIN (
             SELECT account_id, balance
             FROM (
                 SELECT account_id, balance,
                        ROW_NUMBER() OVER (
                            PARTITION BY account_id
                            ORDER BY recorded_date DESC, id DESC
                        ) AS rn
                 FROM account_values
             )
             WHERE rn = 1
         ) av ON av.account_id = a.id
         WHERE a.is_ignored = 0
           AND a.id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
           AND av.balance < 0
         ORDER BY a.name",
    )?;

    let liabilities = stmt
        .query_map([], |row| {
            Ok((
                Account {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    account_type: row.get(2)?,
                    institution: row.get(3)?,
                    currency: row.get(4)?,
                    is_manual: row.get::<_, i32>(5)? != 0,
                    is_ignored: row.get::<_, i32>(6)? != 0,
                    interest_rate: row.get(7)?,
                    repayment_amount: row.get(8)?,
                    repayment_frequency: row.get(9)?,
                    repayment_frequency_unit: row.get(10)?,
                    is_floating: row.get(14)?,
                    rate_expiry: row.get(11)?,
                    initial_next_repayment_date: row.get(12)?,
                },
                row.get::<_, f64>(13)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    if liabilities.is_empty() {
        return Ok((None, None, None));
    }

    let mut next_dates = Vec::new();
    let mut payoff_dates = Vec::new();
    let mut incomplete_accounts = Vec::new();
    for (account, balance) in liabilities {
        let (next_date, payoff_date, _) = calculate_repayment_dates(&account, Some(balance), today);
        if let Some(next_date) = next_date {
            next_dates.push(next_date);
        }
        if let Some(payoff_date) = payoff_date {
            payoff_dates.push(payoff_date);
        } else {
            incomplete_accounts.push(account.name);
        }
    }

    let next_date = next_dates.into_iter().min();
    if incomplete_accounts.is_empty() {
        Ok((next_date, payoff_dates.into_iter().max(), None))
    } else {
        Ok((
            next_date,
            None,
            Some(format!(
                "Complete valid repayment details for: {}.",
                incomplete_accounts.join(", ")
            )),
        ))
    }
}

// ---------------------------------------------------------------------------
// iCloud-synced DB path resolution, conflict reconciliation, open helpers
// ---------------------------------------------------------------------------

/// Resolve where the SQLite DB lives.
///
/// Prefers iCloud Drive (CloudDocs) so the same dataset is available on every
/// Mac signed into the same iCloud account:
///   ~/Library/Mobile Documents/com~apple~CloudDocs/my_finances/my_finances.db
///
/// Falls back to the legacy local path when iCloud Drive isn't available
/// (not signed in, no CloudDocs dir, or the iCloud daemon hasn't created it):
///   ~/Library/Application Support/my_finances.db
///
/// This is the single place the iCloud decision lives; upgrading to the app's
/// private ubiquity container (entitlement-gated) is a one-function change.
fn resolve_db_path() -> PathBuf {
    // Detect iCloud Drive (CloudDocs) presence. We check the CloudDocs *root*,
    // not the `my_finances` subfolder — the subfolder is created by us (below)
    // or by `migrate_legacy_into_icloud`, so checking for it would be a
    // chicken-and-egg bug: it would never exist on first run, the app would
    // fall back to the local path, and migration (which creates it) would
    // never be invoked with an iCloud path.
    if let Some(home) = dirs_next::home_dir() {
        let icloud_root = home
            .join("Library")
            .join("Mobile Documents")
            .join("com~apple~CloudDocs");
        if icloud_root.is_dir() {
            let icloud_dir = icloud_root.join("my_finances");
            // Ensure the app subfolder exists so the live DB and conflict
            // copies have somewhere to live.
            std::fs::create_dir_all(&icloud_dir).ok();
            return icloud_dir.join("my_finances.db");
        }
    }

    // Fallback: legacy local Application Support path (used when iCloud Drive
    // is not signed in or the CloudDocs folder is absent).
    let db_dir = dirs_next::data_dir().unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&db_dir).ok();
    db_dir.join("my_finances.db")
}

/// Legacy local DB path (used only for one-time migration into iCloud).
fn legacy_local_db_path() -> PathBuf {
    let db_dir = dirs_next::data_dir().unwrap_or_else(|| PathBuf::from("."));
    db_dir.join("my_finances.db")
}

/// Detect iCloud conflict copies next to the live DB and **row-level union-merge**
/// them into the live DB, then archive the conflict copy into `conflicts/`.
///
/// When two offline machines both write and reconnect (or two online machines
/// race past the iCloud sync window), iCloud produces conflict copies named
/// like `my_finances (stuartg's Mac 2).db`. Phase 1 resolved these lossily
/// (newest-mtime-wins, loser archived). Phase 2A merges losslessly: every row
/// present in either DB is preserved in the live DB. On collisions the live
/// row wins; the conflict copy is archived whole to `conflicts/` so no data is
/// ever thrown away.
///
/// This runs on a read-write connection (it writes), so it is called from
/// `open_db_rw` only — never from the read path. Reads may be momentarily stale
/// until the next write or startup triggers a merge; that is acceptable.
fn merge_conflict_copies(conn: &Connection, live_path: &std::path::Path) {
    let dir = match live_path.parent() {
        Some(d) => d,
        None => return,
    };
    let live_name = match live_path.file_name().and_then(|s| s.to_str()) {
        Some(n) => n.to_string(),
        None => return,
    };
    // Match files that start with the live stem and end with .db but are not
    // the live file itself (iCloud names conflicts `my_finances (…).db`).
    let stem = live_name.trim_end_matches(".db");

    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    let conflicts_dir = dir.join("conflicts");

    for entry in entries.flatten() {
        let name = match entry.file_name().to_str() {
            Some(n) => n.to_string(),
            None => continue,
        };
        if !name.ends_with(".db") || name == live_name || !name.starts_with(stem) {
            continue;
        }
        let conflict_path = entry.path();

        // Union-merge this conflict copy into the live DB. Only archive on
        // success: if the merge failed, leave the file in place so the next
        // write retries. Archiving unmerged data would lose it.
        if let Err(e) = merge_one_conflict(conn, &conflict_path) {
            eprintln!(
                "[my_finances] Failed to merge conflict '{}': {}. Leaving it in place; will retry next write.",
                name, e
            );
            continue;
        }
        eprintln!(
            "[my_finances] Merged iCloud conflict '{}' into live DB (lossless union).",
            name
        );

        std::fs::create_dir_all(&conflicts_dir).ok();
        let ts = chrono::Local::now().format("%Y%m%dT%H%M%S").to_string();
        let mut archive_name = format!("{}-{}.db", stem, ts);
        let mut archive_path = conflicts_dir.join(&archive_name);
        // Disambiguate if multiple conflicts archive within the same second.
        let mut suffix = 2;
        while archive_path.exists() {
            archive_name = format!("{}-{}-{}.db", stem, ts, suffix);
            archive_path = conflicts_dir.join(&archive_name);
            suffix += 1;
        }
        if let Err(e) = std::fs::rename(&conflict_path, &archive_path) {
            eprintln!(
                "[my_finances] Could not archive conflict '{}' to conflicts/{}: {}",
                name, archive_name, e
            );
        }
    }
}

/// Union one conflict copy into the live connection via `ATTACH`. Every table
/// is merged by its natural key; on key collision the live row is kept. The
/// caller archives the conflict file afterward.
///
/// Note on virtual totals: `__total__`/`__assets_total__`/`__liabilities_total__`
/// rows live in `account_values` and are unioned like every other row (live's
/// value for a given date wins on collision; conflict's is added where live has
/// none). We deliberately do NOT recompute historical totals here: `recompute_total`
/// derives the total from each account's *latest* balance across all dates,
/// not a date-specific balance, so recomputing a historical date would
/// store today's total under that past date and corrupt the graph. Today's total
/// is recomputed fresh by the normal fetch/toggle/manual write paths that call
/// this merge via `open_db_rw`.
fn merge_one_conflict(
    conn: &Connection,
    conflict_path: &std::path::Path,
) -> Result<(), rusqlite::Error> {
    let path_str = conflict_path.to_str().unwrap_or("");
    // Safety: if a previous iteration failed after ATTACH but before DETACH,
    // `other` would still be attached and our ATTACH below would error. Detach
    // first (ignore the error when nothing is attached).
    let _ = conn.execute("DETACH DATABASE other", []);
    conn.execute("ATTACH DATABASE ?1 AS other", rusqlite::params![path_str])?;

    // accounts: union by id, keep live on collision. Conflict copies made by
    // an older app version do not have the repayment columns, so inspect the
    // attached schema before selecting them.
    let other_account_columns = {
        let mut stmt = conn.prepare("PRAGMA other.table_info(accounts)")?;
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        columns
    };
    let has_repayment_columns = [
        "interest_rate",
        "repayment_amount",
        "repayment_frequency",
        "repayment_frequency_unit",
        "rate_expiry",
        "initial_next_repayment_date",
    ]
    .iter()
    .all(|column| other_account_columns.iter().any(|other| other == column));
    // An existing fixed expiry takes precedence over an incoming floating flag.
    conn.execute(
        "INSERT OR IGNORE INTO settings SELECT key, value FROM other.settings AS incoming
         WHERE key GLOB 'floating_rate:*' AND NOT EXISTS (
             SELECT 1 FROM accounts WHERE incoming.key = 'floating_rate:' || id AND rate_expiry IS NOT NULL)",
        [],
    )?;
    if has_repayment_columns {
        conn.execute(
            "INSERT OR IGNORE INTO accounts
               (id, name, type, institution, currency, is_manual, is_ignored,
                interest_rate, repayment_amount, repayment_frequency,
                repayment_frequency_unit, rate_expiry, initial_next_repayment_date)
             SELECT id, name, type, institution, currency, is_manual, is_ignored,
                    interest_rate, repayment_amount, repayment_frequency,
                    repayment_frequency_unit, rate_expiry, initial_next_repayment_date
             FROM other.accounts",
            [],
        )?;
        // A conflict copy may contain repayment details for an account that
        // already exists in the live DB. Fill only live nulls so those details
        // are not lost while preserving the established keep-live rule when
        // both copies contain a value.
        conn.execute(
            "UPDATE accounts AS live SET
                interest_rate = COALESCE(interest_rate, (
                    SELECT interest_rate FROM other.accounts WHERE id = live.id)),
                repayment_amount = COALESCE(repayment_amount, (
                    SELECT repayment_amount FROM other.accounts WHERE id = live.id)),
                repayment_frequency = COALESCE(repayment_frequency, (
                    SELECT repayment_frequency FROM other.accounts WHERE id = live.id)),
                repayment_frequency_unit = COALESCE(repayment_frequency_unit, (
                    SELECT repayment_frequency_unit FROM other.accounts WHERE id = live.id)),
                rate_expiry = COALESCE(rate_expiry, (
                    SELECT rate_expiry FROM other.accounts WHERE id = live.id)),
                initial_next_repayment_date = COALESCE(initial_next_repayment_date, (
                    SELECT initial_next_repayment_date FROM other.accounts WHERE id = live.id))
             WHERE EXISTS (SELECT 1 FROM other.accounts WHERE id = live.id)",
            [],
        )?;
    } else {
        conn.execute(
            "INSERT OR IGNORE INTO accounts
               (id, name, type, institution, currency, is_manual, is_ignored)
             SELECT id, name, type, institution, currency, is_manual, is_ignored
             FROM other.accounts",
            [],
        )?;
    }

    // account_values: union by (account_id, recorded_date). On collision keep
    // live. Same-day real-account values come from the same Akahu source so are
    // identical; virtual totals are preserved per-date as described above.
    conn.execute(
        "INSERT INTO account_values (account_id, balance, recorded_date)
           SELECT av.account_id, av.balance, av.recorded_date
           FROM other.account_values av
           WHERE NOT EXISTS (
             SELECT 1 FROM account_values lv
             WHERE lv.account_id = av.account_id AND lv.recorded_date = av.recorded_date
           )",
        [],
    )?;

    // fetch_log: union by fetched_at.
    conn.execute(
        "INSERT INTO fetch_log (fetched_at)
           SELECT fetched_at FROM other.fetch_log fl
           WHERE NOT EXISTS (SELECT 1 FROM fetch_log WHERE fetched_at = fl.fetched_at)",
        [],
    )?;

    // settings: union by key, keep live on collision.
    conn.execute(
        "INSERT OR IGNORE INTO settings SELECT key, value FROM other.settings WHERE key NOT GLOB 'floating_rate:*'",
        [],
    )?;

    conn.execute(
        "UPDATE accounts SET rate_expiry = NULL WHERE rate_expiry IS NOT NULL AND EXISTS
         (SELECT 1 FROM settings WHERE key = 'floating_rate:' || accounts.id AND value = 'true')",
        [],
    )?;
    conn.execute("DETACH DATABASE other", [])?;
    Ok(())
}

/// Open the DB read-write, ensuring schema and virtual totals exist, and
/// merging any iCloud conflict copies into the live DB. Opens a fresh
/// connection each call — callers must drop it to release the file handle so
/// iCloud can sync.
fn open_db_rw(path: &std::path::Path) -> Result<Connection, String> {
    if cfg!(target_os = "ios") {
        return Err("This iPhone app is read-only".into());
    }
    let conn = Connection::open(path).map_err(|e| format!("Failed to open database: {}", e))?;
    init_db(&conn);
    // Merge runs on the open RW connection (it writes). Skipped if no conflicts
    // are present (cheap read_dir scan).
    merge_conflict_copies(&conn, path);
    seed_total_if_missing(&conn);
    Ok(conn)
}

/// Open the DB read-only for pure-read commands. Does not create schema and
/// does NOT merge (the merge writes; reads must not). A read may be momentarily
/// stale if a conflict just appeared and no write/startup has merged yet —
/// acceptable, the next write or launch reconciles.
fn open_db_ro(path: &std::path::Path) -> Result<Connection, String> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(path, flags)
        .map_err(|e| format!("Failed to open database read-only: {}", e))
}

/// Acquire the same-machine lock and hand a fresh read-write connection to a
/// closure. The lock + connection are released when the closure returns.
fn with_db_rw<T, F>(state: &AppState, f: F) -> Result<T, String>
where
    F: FnOnce(&Connection) -> Result<T, String>,
{
    let _guard = state.local_lock.lock().map_err(|e| e.to_string())?;
    let conn = open_db_rw(&state.db_path)?;
    f(&conn)
}

/// Acquire the same-machine lock and hand a fresh read-only connection to a
/// closure. The lock + connection are released when the closure returns.
fn with_db_ro<T, F>(state: &AppState, f: F) -> Result<T, String>
where
    F: FnOnce(&Connection) -> Result<T, String>,
{
    let _guard = state.local_lock.lock().map_err(|e| e.to_string())?;
    let conn = open_db_ro(&state.db_path)?;
    f(&conn)
}

/// One-time migration: copy the legacy local DB into iCloud on first launch
/// after this change ships. Leaves the old file in place as a backup.
///
/// Guarded by a `migrated_to_icloud` row in the `settings` table so it only
/// runs once per iCloud account (the marker syncs with the DB).
fn migrate_legacy_into_icloud(icloud_path: &std::path::Path) {
    if icloud_path.exists() {
        // iCloud copy already present (another machine migrated, or already done).
        return;
    }
    let legacy = legacy_local_db_path();
    if !legacy.exists() {
        return;
    }
    // iCloud chosen but no iCloud copy yet and a legacy local DB exists -> copy.
    if let Some(parent) = icloud_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::copy(&legacy, icloud_path) {
        Ok(_) => {
            // Mark migrated on the new copy so this never re-runs/clobbers.
            if let Ok(conn) = Connection::open(icloud_path) {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('migrated_to_icloud', 'true')",
                    [],
                );
            }
            eprintln!(
                "[my_finances] Migrated legacy DB from {} into iCloud at {} (old file kept as backup)",
                legacy.display(),
                icloud_path.display()
            );
        }
        Err(e) => {
            eprintln!(
                "[my_finances] Migration copy failed ({} -> {}): {}. Falling back; will retry next launch.",
                legacy.display(),
                icloud_path.display(),
                e
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Akahu API helpers
// ---------------------------------------------------------------------------

const KEYRING_SERVICE: &str = "my-finances-akahu";

fn get_akahu_headers() -> Result<(String, String), String> {
    // Try macOS keychain first
    let kr =
        keyring_core::Entry::new(KEYRING_SERVICE, "akahu_app_id").map_err(|e| e.to_string())?;
    let app_id = kr.get_password().ok();
    let kr =
        keyring_core::Entry::new(KEYRING_SERVICE, "akahu_user_token").map_err(|e| e.to_string())?;
    let user_token = kr.get_password().ok();

    match (app_id, user_token) {
        (Some(id), Some(token)) => Ok((id, token)),
        _ => {
            // Fall back to env vars
            let id = std::env::var("AKAHU_APP_ID").map_err(|_| {
                "Akahu credentials not found. Go to Settings to add them.".to_string()
            })?;
            let token = std::env::var("AKAHU_USER_TOKEN").map_err(|_| {
                "Akahu credentials not found. Go to Settings to add them.".to_string()
            })?;
            Ok((id, token))
        }
    }
}

#[derive(Debug, Deserialize)]
struct AkahuApiResponse<T> {
    success: bool,
    items: Option<Vec<T>>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AkahuAccount {
    #[serde(rename = "_id")]
    id: String,
    name: String,
    #[serde(rename = "type")]
    account_type: Option<String>,
    status: Option<String>,
    connection: Option<AkahuConnection>,
    balance: Option<AkahuBalance>,
    refreshed: Option<AkahuRefreshed>,
}

#[derive(Debug, Deserialize)]
struct AkahuConnection {
    institution: Option<AkahuInstitution>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AkahuInstitution {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AkahuBalance {
    current: Option<f64>,
    currency: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AkahuRefreshed {
    balance: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountFreshness {
    pub source_updated_at: Option<String>,
    pub downloaded_at: Option<String>,
    pub status: String,
}

#[derive(Debug, Serialize, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum AkahuRefreshPhase {
    #[default]
    Idle,
    Downloading,
    Refreshing,
    Complete,
    Warning,
    Error,
}

#[derive(Debug, Serialize, Clone, Default)]
struct AkahuRefreshStatus {
    revision: u64,
    phase: AkahuRefreshPhase,
    message: String,
}

#[derive(Default)]
struct AkahuRefreshState {
    operation: Arc<tokio::sync::Mutex<()>>,
    status: Mutex<AkahuRefreshStatus>,
}

struct AkahuClient {
    http: reqwest::Client,
    base_url: String,
    app_id: String,
    user_token: String,
}

impl AkahuClient {
    fn new(app_id: String, user_token: String) -> Result<Self, String> {
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(|e| e.to_string())?,
            base_url: "https://api.akahu.io/v1".into(),
            app_id,
            user_token,
        })
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<AkahuApiResponse<T>, String> {
        let response = self
            .http
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(&self.user_token)
            .header("X-Akahu-Id", &self.app_id)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(akahu_http_error)?;
        let status = response.status();
        // The reqwest total timeout also bounds reading the response body.
        let body = response.text().await.map_err(akahu_http_error)?;
        if !status.is_success() {
            return Err(format!(
                "Akahu returned HTTP {} for {path}",
                status.as_u16()
            ));
        }
        let data: AkahuApiResponse<T> = serde_json::from_str(&body)
            .map_err(|_| format!("Akahu returned an invalid response for {path}"))?;
        if !data.success {
            return Err(format!(
                "Akahu: {}",
                data.message.unwrap_or_else(|| "request failed".into())
            ));
        }
        Ok(data)
    }

    async fn accounts(&self) -> Result<Vec<AkahuAccount>, String> {
        self.request(reqwest::Method::GET, "/accounts")
            .await?
            .items
            .ok_or_else(|| "Akahu accounts response did not contain an accounts list".into())
    }

    async fn refresh(&self) -> Result<(), String> {
        self.request::<serde_json::Value>(reqwest::Method::POST, "/refresh")
            .await?;
        // This is an asynchronous acknowledgement, not proof that balances changed.
        Ok(())
    }
}

fn akahu_http_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Akahu request timed out".into()
    } else {
        "Could not connect to Akahu. Check your connection and try again.".into()
    }
}

const MAX_ACCEPTABLE_BALANCE_AGE_MINUTES: i64 = 65;

struct AkahuRefreshPolicy {
    poll_for: std::time::Duration,
    poll_interval: std::time::Duration,
}

impl Default for AkahuRefreshPolicy {
    fn default() -> Self {
        Self {
            poll_for: std::time::Duration::from_secs(120),
            poll_interval: std::time::Duration::from_secs(10),
        }
    }
}

fn akahu_download_summary(accounts: &[AkahuAccount]) -> (AkahuRefreshPhase, String) {
    let count = accounts
        .iter()
        .filter(|a| {
            is_nzd_account(a)
                && is_refreshable_account(a)
                && a.balance
                    .as_ref()
                    .and_then(|b| b.current)
                    .is_some_and(f64::is_finite)
        })
        .count();
    let older = balance_freshness_issues(
        accounts,
        Utc::now(),
        Duration::minutes(MAX_ACCEPTABLE_BALANCE_AGE_MINUTES),
    )
    .len();
    let unavailable = accounts
        .iter()
        .filter(|a| {
            is_nzd_account(a)
                && is_refreshable_account(a)
                && !a
                    .balance
                    .as_ref()
                    .and_then(|b| b.current)
                    .is_some_and(f64::is_finite)
        })
        .count();
    let mut message = format!("Downloaded {count} NZD account balances.");
    if older > 0 {
        message.push_str(&format!(
            " {older} still have older or unknown source times; available balances are shown."
        ));
    }
    if unavailable > 0 {
        message.push_str(&format!(
            " {unavailable} balances are unavailable; saved values were kept."
        ));
    }
    (
        if older + unavailable > 0 {
            AkahuRefreshPhase::Warning
        } else {
            AkahuRefreshPhase::Complete
        },
        message,
    )
}

// Callbacks keep network orchestration independent of Tauri and SQLite. Every
// successful read is saved before any further network wait, even if one provider
// stays stale. The same path is exercised by local HTTP regression tests.
async fn run_akahu_refresh(
    client: &AkahuClient,
    policy: AkahuRefreshPolicy,
    mut save: impl FnMut(&[AkahuAccount]) -> Result<(), String>,
    mut reserve_refresh: impl FnMut() -> Result<bool, String>,
    mut progress: impl FnMut(String),
) -> Result<(AkahuRefreshPhase, String), String> {
    let mut accounts = client.accounts().await?;
    save(&accounts)?;
    if balance_freshness_issues(&accounts, Utc::now(), Duration::minutes(60)).is_empty() {
        return Ok(akahu_download_summary(&accounts));
    }
    if !reserve_refresh()? {
        let (phase, mut message) = akahu_download_summary(&accounts);
        message.push_str(" Provider refreshes are limited to once an hour.");
        return Ok((phase, message));
    }
    progress("Available balances loaded. Checking for provider updates in the background…".into());
    client.refresh().await.map_err(|e| {
        format!("Available balances were saved, but the provider refresh failed: {e}")
    })?;
    let deadline = tokio::time::Instant::now() + policy.poll_for;
    loop {
        if tokio::time::Instant::now() + policy.poll_interval >= deadline {
            break;
        }
        tokio::time::sleep(policy.poll_interval).await;
        let response = tokio::time::timeout_at(deadline, client.accounts()).await;
        accounts = match response {
            Ok(Ok(accounts)) => accounts,
            Ok(Err(error)) => {
                return Err(format!(
                    "Available balances were saved, but checking for updates failed: {error}"
                ))
            }
            Err(_) => break,
        };
        save(&accounts)?;
        if balance_freshness_issues(
            &accounts,
            Utc::now(),
            Duration::minutes(MAX_ACCEPTABLE_BALANCE_AGE_MINUTES),
        )
        .is_empty()
        {
            break;
        }
    }
    Ok(akahu_download_summary(&accounts))
}

fn is_nzd_account(account: &AkahuAccount) -> bool {
    account
        .balance
        .as_ref()
        .and_then(|balance| balance.currency.as_deref())
        .unwrap_or("NZD")
        == "NZD"
}

fn is_refreshable_account(account: &AkahuAccount) -> bool {
    account.status.as_deref() != Some("INACTIVE")
}

fn balance_freshness_issues(
    accounts: &[AkahuAccount],
    now: DateTime<Utc>,
    maximum_age: Duration,
) -> Vec<String> {
    accounts
        .iter()
        .filter(|account| is_nzd_account(account) && is_refreshable_account(account))
        .filter_map(|account| {
            let timestamp = match account
                .refreshed
                .as_ref()
                .and_then(|refreshed| refreshed.balance.as_deref())
            {
                Some(timestamp) => timestamp,
                None => {
                    return Some(format!("{} (no balance refresh time)", account.name));
                }
            };

            let refreshed_at = match DateTime::parse_from_rfc3339(timestamp) {
                Ok(timestamp) => timestamp.with_timezone(&Utc),
                Err(_) => {
                    return Some(format!("{} (invalid balance refresh time)", account.name));
                }
            };

            if now.signed_duration_since(refreshed_at) > maximum_age {
                Some(format!("{} (last refreshed {})", account.name, timestamp))
            } else {
                None
            }
        })
        .collect()
}

fn previous_stored_balance(values: &[AccountValue]) -> Option<f64> {
    values.iter().rev().nth(1).map(|value| value.balance)
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

fn account_freshness(db: &Connection, id: &str) -> Result<Option<AccountFreshness>, String> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [format!("akahu_freshness:{id}")],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    value
        .map(|value| serde_json::from_str(&value).map_err(|e| e.to_string()))
        .transpose()
}

fn save_account_freshness(
    db: &Connection,
    id: &str,
    freshness: &AccountFreshness,
) -> Result<(), String> {
    db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        rusqlite::params![
            format!("akahu_freshness:{id}"),
            serde_json::to_string(freshness).map_err(|e| e.to_string())?
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn reserve_akahu_refresh(db: &Connection, now: DateTime<Utc>) -> Result<bool, String> {
    let previous: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key = 'akahu_last_refresh_attempt'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if previous
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .is_some_and(|previous| now.signed_duration_since(previous) < Duration::hours(1))
    {
        return Ok(false);
    }
    // Reserve before POST: a timed-out request may already have reached Akahu.
    db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('akahu_last_refresh_attempt', ?1)",
        [now.to_rfc3339()],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

fn persist_akahu_accounts(
    db: &Connection,
    accounts: &[AkahuAccount],
    now: DateTime<Utc>,
) -> Result<usize, String> {
    let today = now.with_timezone(&Local).format("%Y-%m-%d").to_string();
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut saved = 0;
    for account in accounts.iter().filter(|a| is_nzd_account(a)) {
        let previous = account_freshness(&tx, &account.id)?;
        let balance = account
            .balance
            .as_ref()
            .and_then(|b| b.current)
            .filter(|b| b.is_finite());
        if !is_refreshable_account(account) || balance.is_none() {
            let mut freshness = previous.unwrap_or(AccountFreshness {
                source_updated_at: None,
                downloaded_at: None,
                status: String::new(),
            });
            freshness.status = if is_refreshable_account(account) {
                "BALANCE_UNAVAILABLE"
            } else {
                "INACTIVE"
            }
            .into();
            save_account_freshness(&tx, &account.id, &freshness)?;
            continue;
        }
        let source = account
            .refreshed
            .as_ref()
            .and_then(|r| r.balance.as_ref())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let previous_source = previous
            .as_ref()
            .and_then(|f| f.source_updated_at.as_ref())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        if previous_source.is_some() && source < previous_source {
            // Keep the matching value and source time together when a late
            // response is older, or when a previously known time goes missing.
            if source.is_none() {
                let mut freshness = previous.unwrap();
                freshness.status = "TIMESTAMP_UNAVAILABLE".into();
                save_account_freshness(&tx, &account.id, &freshness)?;
            }
            continue;
        }
        let balance = balance.unwrap();
        let manual_key = format!("akahu_manual_balance:{}", account.id);
        let manual_baseline: Option<String> = tx
            .query_row(
                "SELECT value FROM settings WHERE key = ?1 AND value != ''",
                [&manual_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(baseline) = manual_baseline {
            let has_new_balance = if previous_source.is_some() {
                source > previous_source
            } else {
                // Older databases and some providers have no source timestamp.
                // Compare against the balance from before the first manual entry.
                let previous_balance: Option<f64> =
                    serde_json::from_str(&baseline).map_err(|e| e.to_string())?;
                previous_balance != Some(balance)
            };
            if !has_new_balance {
                continue;
            }
            // Keep an explicit cleared value so a conflict-copy merge cannot
            // reintroduce an older pending override when the live key is absent.
            tx.execute(
                "UPDATE settings SET value = '' WHERE key = ?1",
                [&manual_key],
            )
            .map_err(|e| e.to_string())?;
        }
        let institution = account
            .connection
            .as_ref()
            .and_then(|c| c.institution.as_ref())
            .and_then(|i| i.name.as_deref())
            .or_else(|| account.connection.as_ref().and_then(|c| c.name.as_deref()))
            .unwrap_or("Unknown");
        tx.execute("INSERT INTO accounts (id,name,type,institution,currency,is_manual,is_ignored)
            VALUES (?1,?2,?3,?4,'NZD',0,0) ON CONFLICT(id) DO UPDATE SET name=excluded.name,type=excluded.type,institution=excluded.institution",
            rusqlite::params![account.id, account.name, account.account_type.as_deref().unwrap_or("Unknown"), institution]).map_err(|e| e.to_string())?;
        upsert_daily_account_value(&tx, &account.id, balance, &today).map_err(|e| e.to_string())?;
        save_account_freshness(
            &tx,
            &account.id,
            &AccountFreshness {
                source_updated_at: source.map(|d| d.to_rfc3339()),
                downloaded_at: Some(now.to_rfc3339()),
                status: account.status.clone().unwrap_or_else(|| "UNKNOWN".into()),
            },
        )?;
        saved += 1;
    }
    if saved > 0 {
        recompute_total(&tx, &today).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM fetch_log WHERE fetched_at = ?1", [&today])
            .map_err(|e| e.to_string())?;
        tx.execute("INSERT INTO fetch_log (fetched_at) VALUES (?1)", [&today])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES ('last_fetch_at',?1)",
            [now.to_rfc3339()],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(saved)
}

fn set_akahu_refresh_status(
    app: &tauri::AppHandle,
    phase: AkahuRefreshPhase,
    message: String,
) -> AkahuRefreshStatus {
    let state = app.state::<AkahuRefreshState>();
    let mut status = state.status.lock().unwrap();
    status.revision += 1;
    status.phase = phase;
    status.message = message;
    let result = status.clone();
    let _ = app.emit("akahu-refresh-status", &result);
    result
}

#[tauri::command]
fn get_akahu_refresh_status(state: State<'_, AkahuRefreshState>) -> AkahuRefreshStatus {
    state.status.lock().unwrap().clone()
}

#[tauri::command]
async fn fetch_akahu_balances(
    app: tauri::AppHandle,
    force: bool,
) -> Result<AkahuRefreshStatus, String> {
    let refresh = app.state::<AkahuRefreshState>();
    let Ok(guard) = refresh.operation.clone().try_lock_owned() else {
        return Ok(refresh.status.lock().unwrap().clone());
    };
    let state = app.state::<AppState>();
    if !force
        && with_db_ro(&state, |db| {
            db.query_row(
                "SELECT COUNT(*) > 0 FROM fetch_log WHERE fetched_at = ?1",
                [Local::now().format("%Y-%m-%d").to_string()],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())
        })?
    {
        return Ok(refresh.status.lock().unwrap().clone());
    }
    let (app_id, user_token) = get_akahu_headers()?;
    let client = AkahuClient::new(app_id, user_token)?;
    let initial = set_akahu_refresh_status(
        &app,
        AkahuRefreshPhase::Downloading,
        "Downloading available balances…".into(),
    );
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let result = run_akahu_refresh(
            &client,
            AkahuRefreshPolicy::default(),
            |accounts| {
                with_db_rw(&app.state::<AppState>(), |db| {
                    persist_akahu_accounts(db, accounts, Utc::now())
                })?;
                let _ = app.emit("db-changed", ());
                Ok(())
            },
            || {
                with_db_rw(&app.state::<AppState>(), |db| {
                    reserve_akahu_refresh(db, Utc::now())
                })
            },
            |message| {
                set_akahu_refresh_status(&app, AkahuRefreshPhase::Refreshing, message);
            },
        )
        .await;
        match result {
            Ok((phase, message)) => {
                set_akahu_refresh_status(&app, phase, message);
            }
            Err(error) => {
                set_akahu_refresh_status(&app, AkahuRefreshPhase::Error, error);
            }
        }
    });
    Ok(initial)
}

fn query_accounts_summary(
    db: &Connection,
    ignored_only: bool,
) -> Result<Vec<AccountSummary>, String> {
    let visibility_filter = if ignored_only {
        "a.is_ignored = 1
         AND a.id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')"
    } else {
        "a.is_ignored = 0"
    };
    let query = format!(
        "SELECT a.id, a.name, a.type, a.institution, a.currency, a.is_manual, a.is_ignored,
                        a.interest_rate, a.repayment_amount, a.repayment_frequency,
                        a.repayment_frequency_unit, a.rate_expiry, a.initial_next_repayment_date,
                        av.balance, av.recorded_date,
                        (SELECT MAX(balance) FROM account_values WHERE account_id = a.id) AS max_balance,
                        (SELECT balance FROM account_values
                         WHERE account_id = a.id
                         ORDER BY recorded_date DESC, id DESC
                         LIMIT 1 OFFSET 1) AS previous_balance,
                        EXISTS(SELECT 1 FROM settings WHERE key = 'retired_account:' || a.id AND value = 'true'),
                        EXISTS(SELECT 1 FROM settings WHERE key = 'floating_rate:' || a.id AND value = 'true')
                 FROM accounts a
                 LEFT JOIN account_values av ON av.id = (
                     SELECT id FROM account_values WHERE account_id = a.id
                     ORDER BY recorded_date DESC, id DESC LIMIT 1
                 )
                 WHERE {visibility_filter}
                 ORDER BY CASE WHEN a.id = '__total__' THEN 0
                               WHEN a.id = '__assets_total__' THEN 1
                               WHEN a.id = '__liabilities_total__' THEN 2
                               ELSE 3 END,
                          a.institution, a.name"
    );
    let mut stmt = db.prepare(&query).map_err(|e| e.to_string())?;

    let mut summaries = stmt
        .query_map([], |row| {
            Ok(AccountSummary {
                freshness: None,
                combined: None,
                account: Account {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    account_type: row.get(2)?,
                    institution: row.get(3)?,
                    currency: row.get(4)?,
                    is_manual: row.get::<_, i32>(5)? != 0,
                    is_ignored: row.get::<_, i32>(6)? != 0,
                    interest_rate: row.get(7)?,
                    repayment_amount: row.get(8)?,
                    repayment_frequency: row.get(9)?,
                    repayment_frequency_unit: row.get(10)?,
                    is_floating: row.get(18)?,
                    rate_expiry: row.get(11)?,
                    initial_next_repayment_date: row.get(12)?,
                },
                latest_balance: row.get(13)?,
                latest_date: row.get(14)?,
                max_balance: row.get(15)?,
                previous_balance: row.get(16)?,
                is_retired: row.get(17)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    for item in &mut summaries {
        item.freshness = account_freshness(db, &item.account.id)?;
    }
    Ok(summaries)
}

#[tauri::command]
fn get_accounts_summary(state: State<'_, AppState>) -> Result<Vec<AccountSummary>, String> {
    with_db_ro(&state, |db| query_display_summaries(db, false))
}

#[tauri::command]
fn get_other_accounts_summary(state: State<'_, AppState>) -> Result<Vec<AccountSummary>, String> {
    with_db_ro(&state, |db| query_display_summaries(db, true))
}

// ---------------------------------------------------------------------------
// Read-only financial reports. Historical totals are never rewritten.
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Clone)]
struct ReportBalance {
    balance: f64,
    recorded_date: String,
}

#[derive(Debug, Serialize, Clone)]
struct ReportTotals {
    assets: Option<ReportBalance>,
    debt: Option<ReportBalance>,
    net_worth: Option<ReportBalance>,
    missing_accounts: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ReportAccount {
    account: Account,
    is_retired: bool,
    opening: Option<ReportBalance>,
    closing: Option<ReportBalance>,
    change: Option<f64>,
}

#[derive(Debug, Serialize)]
struct ReportMortgage {
    id: String,
    name: String,
    opening_debt: Option<f64>,
    closing_debt: Option<f64>,
    reduction: Option<f64>,
    balance_date: Option<String>,
    interest_rate: Option<f64>,
    repayment_amount: Option<f64>,
    repayment_frequency: Option<u32>,
    repayment_frequency_unit: Option<String>,
    is_floating: bool,
    rate_expiry: Option<String>,
    payoff_date: Option<String>,
    payoff_status: Option<String>,
}

#[derive(Debug, Serialize)]
struct ReportEquityValue {
    valuation: Option<ReportBalance>,
    debt: Option<f64>,
    equity: Option<f64>,
    equity_percent: Option<f64>,
    loan_to_value: Option<f64>,
}

#[derive(Debug, Serialize)]
struct ReportEquity {
    id: String,
    name: String,
    opening: ReportEquityValue,
    closing: ReportEquityValue,
    change: Option<f64>,
    liabilities: Vec<FinancingLiability>,
    history: Vec<ReportSeriesPoint>,
}

#[derive(Debug, Serialize)]
struct ReportSeriesPoint {
    date: String,
    value: Option<f64>,
}

#[derive(Debug, Serialize)]
struct ReportMonth {
    start_date: String,
    end_date: String,
    opening: ReportTotals,
    closing: ReportTotals,
    change: Option<f64>,
}

#[derive(Debug, Serialize)]
struct FinancialReport {
    first_recorded_date: Option<String>,
    start_date: String,
    end_date: String,
    opening_date: String,
    generated_date: String,
    include_ignored: bool,
    opening: ReportTotals,
    closing: ReportTotals,
    net_worth_change: Option<f64>,
    comparable_change: f64,
    reconciliation_difference: Option<f64>,
    accounts: Vec<ReportAccount>,
    months: Vec<ReportMonth>,
    net_worth_history: Vec<ReportSeriesPoint>,
    mortgages: Vec<ReportMortgage>,
    mortgage_history: Vec<ReportSeriesPoint>,
    equities: Vec<ReportEquity>,
}

type ReportHistory = std::collections::HashMap<String, Vec<ReportBalance>>;

fn report_as_of(history: &ReportHistory, id: &str, date: &str) -> Option<ReportBalance> {
    history
        .get(id)?
        .iter()
        .rev()
        .find(|value| value.recorded_date.as_str() <= date)
        .cloned()
}

fn report_difference(opening: Option<f64>, closing: Option<f64>) -> Option<f64> {
    opening.zip(closing).map(|(a, b)| b - a)
}

fn report_totals(
    history: &ReportHistory,
    accounts: &[AccountSummary],
    date: &str,
    include_ignored: bool,
) -> ReportTotals {
    if !include_ignored {
        return ReportTotals {
            assets: report_as_of(history, "__assets_total__", date),
            debt: report_as_of(history, "__liabilities_total__", date).map(|mut point| {
                point.balance = point.balance.abs();
                point
            }),
            net_worth: report_as_of(history, "__total__", date),
            missing_accounts: vec![],
        };
    }
    let mut missing_accounts = vec![];
    let mut assets = 0.0;
    let mut debt = 0.0;
    let mut oldest: Option<String> = None;
    for item in accounts {
        match report_as_of(history, &item.account.id, date) {
            Some(point) => {
                assets += point.balance.max(0.0);
                debt += (-point.balance).max(0.0);
                if oldest.as_ref().is_none_or(|d| point.recorded_date < *d) {
                    oldest = Some(point.recorded_date);
                }
            }
            None => missing_accounts.push(item.account.name.clone()),
        }
    }
    let complete = !accounts.is_empty() && missing_accounts.is_empty();
    let point = |balance| {
        complete.then(|| ReportBalance {
            balance,
            recorded_date: oldest.clone().unwrap_or_else(|| date.to_string()),
        })
    };
    ReportTotals {
        assets: point(assets),
        debt: point(debt),
        net_worth: point(assets - debt),
        missing_accounts,
    }
}

fn report_equity_value(
    history: &ReportHistory,
    asset_id: &str,
    liability_ids: &[String],
    date: &str,
) -> ReportEquityValue {
    let valuation = report_as_of(history, asset_id, date);
    let debt = liability_ids.iter().try_fold(0.0, |total, id| {
        report_as_of(history, id, date).map(|point| total + (-point.balance).max(0.0))
    });
    let equity = valuation
        .as_ref()
        .zip(debt)
        .map(|(value, debt)| value.balance - debt);
    let positive_value = valuation.as_ref().filter(|value| value.balance > 0.0);
    ReportEquityValue {
        equity_percent: positive_value
            .zip(equity)
            .map(|(value, equity)| equity / value.balance * 100.0),
        loan_to_value: positive_value
            .zip(debt)
            .map(|(value, debt)| debt / value.balance * 100.0),
        valuation,
        debt,
        equity,
    }
}

fn query_financial_report(
    db: &Connection,
    start_date: &str,
    end_date: &str,
    include_ignored: bool,
    today: NaiveDate,
) -> Result<FinancialReport, String> {
    let parse = |date: &str| {
        NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .ok()
            .filter(|value| value.format("%Y-%m-%d").to_string() == date)
    };
    let start = parse(start_date).ok_or("Choose a valid start date.")?;
    let end = parse(end_date).ok_or("Choose a valid end date.")?;
    if start > end {
        return Err("The start date must be on or before the end date.".into());
    }
    if end > today {
        return Err("Reports can only include dates up to today.".into());
    }
    if (end - start).num_days() > 366 * 100 {
        return Err("Choose a date range of 100 years or less.".into());
    }
    let opening_date = start
        .pred_opt()
        .ok_or("The start date is out of range.")?
        .format("%Y-%m-%d")
        .to_string();
    // One consistent SQLite read transaction also protects against external writers.
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut all_accounts = query_accounts_summary(&tx, false)?;
    all_accounts.extend(query_accounts_summary(&tx, true)?);
    all_accounts
        .retain(|item| !item.account.id.starts_with("__") && item.account.currency == "NZD");
    let accounts: Vec<_> = all_accounts
        .iter()
        .filter(|item| include_ignored || !item.account.is_ignored)
        .cloned()
        .collect();
    // Picker choices cover saved history, independently of the selected report range.
    let first_recorded_date: Option<String> = tx.query_row(
        "SELECT MIN(v.recorded_date) FROM account_values v JOIN accounts a ON a.id = v.account_id WHERE a.currency = 'NZD' AND v.recorded_date <= ?1",
        [today.to_string()], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    let links = liability_asset_links(&tx)?;
    let mut history = ReportHistory::new();
    let mut dates = std::collections::BTreeSet::from([opening_date.clone(), end_date.to_string()]);
    {
        let mut stmt = tx.prepare("SELECT account_id, balance, recorded_date FROM account_values WHERE recorded_date <= ?1 ORDER BY recorded_date, id").map_err(|e| e.to_string())?;
        let values = stmt
            .query_map([end_date], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    ReportBalance {
                        balance: row.get(1)?,
                        recorded_date: row.get(2)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        for value in values {
            let (id, point) = value.map_err(|e| e.to_string())?;
            if !point.balance.is_finite() {
                return Err("A saved balance is invalid; correct it before reporting.".into());
            }
            if point.recorded_date.as_str() >= start_date {
                dates.insert(point.recorded_date.clone());
            }
            history.entry(id).or_default().push(point);
        }
    }
    let totals = |date: &str| report_totals(&history, &accounts, date, include_ignored);
    let opening = totals(&opening_date);
    let closing = totals(end_date);
    let change = |a: &ReportTotals, b: &ReportTotals| {
        report_difference(
            a.net_worth.as_ref().map(|v| v.balance),
            b.net_worth.as_ref().map(|v| v.balance),
        )
    };
    let net_worth_change = change(&opening, &closing);
    let mut report_accounts: Vec<_> = accounts
        .iter()
        .map(|item| {
            let opening = report_as_of(&history, &item.account.id, &opening_date);
            let closing = report_as_of(&history, &item.account.id, end_date);
            ReportAccount {
                change: report_difference(
                    opening.as_ref().map(|v| v.balance),
                    closing.as_ref().map(|v| v.balance),
                ),
                account: item.account.clone(),
                is_retired: item.is_retired,
                opening,
                closing,
            }
        })
        .collect();
    report_accounts.sort_by(|a, b| {
        b.change
            .map(f64::abs)
            .unwrap_or(-1.0)
            .total_cmp(&a.change.map(f64::abs).unwrap_or(-1.0))
            .then(a.account.name.cmp(&b.account.name))
    });
    let comparable_change: f64 = report_accounts.iter().filter_map(|item| item.change).sum();
    let mut months = vec![];
    let mut month_start = start;
    loop {
        let next_month = month_start
            .with_day(1)
            .and_then(|d| d.checked_add_months(Months::new(1)))
            .ok_or("Date range out of bounds.")?;
        let month_end = next_month.pred_opt().unwrap().min(end);
        let row_opening = totals(
            &month_start
                .pred_opt()
                .unwrap()
                .format("%Y-%m-%d")
                .to_string(),
        );
        let row_closing = totals(&month_end.format("%Y-%m-%d").to_string());
        months.push(ReportMonth {
            start_date: month_start.to_string(),
            end_date: month_end.to_string(),
            change: change(&row_opening, &row_closing),
            opening: row_opening,
            closing: row_closing,
        });
        if month_end == end {
            break;
        }
        month_start = next_month;
    }
    let mortgage_accounts: Vec<_> = accounts
        .iter()
        .filter(|item| {
            let kind = item.account.account_type.to_ascii_lowercase();
            kind == "loan" || kind.contains("mortgage") || links.contains_key(&item.account.id)
        })
        .collect();
    let mortgages = mortgage_accounts
        .iter()
        .map(|item| {
            let a = &item.account;
            let opening_debt =
                report_as_of(&history, &a.id, &opening_date).map(|v| (-v.balance).max(0.0));
            let close = report_as_of(&history, &a.id, end_date);
            let closing_debt = close.as_ref().map(|v| (-v.balance).max(0.0));
            let (_, payoff_date, mut payoff_status) =
                calculate_repayment_dates(a, close.as_ref().map(|v| v.balance), end);
            if close.is_none() {
                payoff_status = Some("No closing balance recorded.".into());
            } else if closing_debt == Some(0.0) {
                payoff_status = Some("No outstanding debt at the closing date.".into());
            }
            ReportMortgage {
                id: a.id.clone(),
                name: a.name.clone(),
                opening_debt,
                closing_debt,
                reduction: opening_debt.zip(closing_debt).map(|(a, b)| a - b),
                balance_date: close.map(|v| v.recorded_date),
                interest_rate: a.interest_rate,
                repayment_amount: a.repayment_amount,
                repayment_frequency: a.repayment_frequency,
                repayment_frequency_unit: a.repayment_frequency_unit.clone(),
                is_floating: a.is_floating,
                rate_expiry: a.rate_expiry.clone(),
                payoff_date,
                payoff_status,
            }
        })
        .collect();
    let mortgage_history = dates
        .iter()
        .map(|date| ReportSeriesPoint {
            date: date.clone(),
            value: if mortgage_accounts.is_empty() {
                None
            } else {
                mortgage_accounts.iter().try_fold(0.0, |sum, item| {
                    report_as_of(&history, &item.account.id, date)
                        .map(|v| sum + (-v.balance).max(0.0))
                })
            },
        })
        .collect();
    let equities = accounts
        .iter()
        .filter(|item| {
            links.values().any(|id| id == &item.account.id)
                || item.account.account_type.eq_ignore_ascii_case("property")
        })
        .map(|item| {
            let id = &item.account.id;
            let mut liability_ids: Vec<_> = links
                .iter()
                .filter(|(_, owner)| *owner == id)
                .map(|(id, _)| id.clone())
                .collect();
            liability_ids.sort();
            let opening = report_equity_value(&history, id, &liability_ids, &opening_date);
            let closing = report_equity_value(&history, id, &liability_ids, end_date);
            let liabilities = liability_ids
                .iter()
                .map(|loan_id| {
                    let account = all_accounts.iter().find(|a| &a.account.id == loan_id);
                    let point = report_as_of(&history, loan_id, end_date);
                    FinancingLiability {
                        id: loan_id.clone(),
                        name: account
                            .map(|a| a.account.name.clone())
                            .unwrap_or_else(|| "Missing linked account".into()),
                        balance: point.as_ref().map(|v| v.balance),
                        recorded_date: point.map(|v| v.recorded_date),
                        is_retired: account.is_some_and(|a| a.is_retired),
                        is_ignored: account.is_some_and(|a| a.account.is_ignored),
                    }
                })
                .collect();
            ReportEquity {
                id: id.clone(),
                name: item.account.name.clone(),
                change: report_difference(opening.equity, closing.equity),
                opening,
                closing,
                liabilities,
                history: dates
                    .iter()
                    .map(|date| ReportSeriesPoint {
                        date: date.clone(),
                        value: report_equity_value(&history, id, &liability_ids, date).equity,
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(FinancialReport {
        first_recorded_date,
        start_date: start_date.into(),
        end_date: end_date.into(),
        opening_date,
        generated_date: today.to_string(),
        include_ignored,
        net_worth_history: dates
            .iter()
            .map(|date| ReportSeriesPoint {
                date: date.clone(),
                value: totals(date).net_worth.map(|v| v.balance),
            })
            .collect(),
        opening,
        closing,
        net_worth_change,
        comparable_change,
        reconciliation_difference: net_worth_change.map(|change| change - comparable_change),
        accounts: report_accounts,
        months,
        mortgages,
        mortgage_history,
        equities,
    })
}

#[tauri::command]
fn get_financial_report(
    state: State<'_, AppState>,
    start_date: String,
    end_date: String,
    include_ignored: bool,
) -> Result<FinancialReport, String> {
    with_db_ro(&state, |db| {
        query_financial_report(
            db,
            &start_date,
            &end_date,
            include_ignored,
            Local::now().date_naive(),
        )
    })
}

#[cfg(not(target_os = "ios"))]
#[tauri::command]
fn print_financial_report(window: tauri::WebviewWindow) -> Result<(), String> {
    window.print().map_err(|e| e.to_string())
}

// Retirement is a visibility preference, independent of balance history and totals.
fn set_account_retired_in_db(
    db: &Connection,
    account_id: &str,
    retired: bool,
) -> Result<(), String> {
    if account_id.starts_with("__") {
        return Err("Cannot retire virtual accounts".to_string());
    }
    let ignored: bool = db
        .query_row(
            "SELECT is_ignored != 0 FROM accounts WHERE id = ?1",
            [account_id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if ignored {
        return Err("Include this account on the home screen before retiring it".to_string());
    }
    db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        rusqlite::params![
            format!("retired_account:{account_id}"),
            if retired { "true" } else { "false" }
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn set_account_retired(
    state: State<'_, AppState>,
    account_id: String,
    retired: bool,
) -> Result<(), String> {
    with_db_rw(&state, |db| {
        set_account_retired_in_db(db, &account_id, retired)
    })
}

// Asset links are a single-level group: one primary account and its provider accounts.
// Raw summaries remain the source for totals, reports, debt and account editing.
fn asset_parent_links(
    db: &Connection,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut stmt = db.prepare("SELECT substr(key, 14), value FROM settings WHERE key GLOB 'asset_parent:*' AND value != ''")
        .map_err(|e| e.to_string())?;
    let links = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(links)
}

fn asset_member_ids(db: &Connection, asset_id: &str) -> Result<Vec<String>, String> {
    let mut ids = vec![asset_id.to_string()];
    if !asset_id.starts_with("__") {
        ids.extend(
            asset_parent_links(db)?
                .into_iter()
                .filter(|(child, parent)| {
                    parent == asset_id && child != asset_id && !child.starts_with("__")
                })
                .map(|(child, _)| child),
        );
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}

fn query_asset_links(db: &Connection, asset_id: &str) -> Result<Option<AssetLinks>, String> {
    if asset_id.starts_with("__") {
        return Ok(None);
    }
    let links = asset_parent_links(db)?;
    let debts = liability_asset_links(db)?;
    let mut accounts = query_accounts_summary(db, false)?;
    accounts.extend(query_accounts_summary(db, true)?);
    let asset = accounts
        .iter()
        .find(|a| a.account.id == asset_id)
        .ok_or("Asset not found")?;
    let eligible = asset.account.currency == "NZD"
        && !debts.contains_key(asset_id)
        && asset
            .latest_balance
            .is_some_and(|b| b.is_finite() && b >= 0.0);
    let has_links = links.contains_key(asset_id) || links.values().any(|id| id == asset_id);
    if !eligible && !has_links {
        return Ok(None);
    }
    let mut result = AssetLinks {
        linked_assets: vec![],
        available_assets: vec![],
        primary_asset: None,
    };
    for item in accounts {
        let id = &item.account.id;
        if id == asset_id || id.starts_with("__") {
            continue;
        }
        let linked = links.get(id).is_some_and(|parent| parent == asset_id);
        let primary = links.get(asset_id).is_some_and(|parent| parent == id);
        let available = eligible
            && !links.contains_key(asset_id)
            && !links.contains_key(id)
            && !links.values().any(|parent| parent == id)
            && !debts.contains_key(id)
            && item.account.currency == "NZD"
            && item
                .latest_balance
                .is_some_and(|b| b.is_finite() && b >= 0.0);
        let choice = FinancingLiability {
            id: item.account.id,
            name: item.account.name,
            balance: item.latest_balance,
            recorded_date: item.latest_date,
            is_retired: item.is_retired,
            is_ignored: item.account.is_ignored,
        };
        if linked {
            result.linked_assets.push(choice);
        } else if primary {
            result.primary_asset = Some(choice);
        } else if available {
            result.available_assets.push(choice);
        }
    }
    Ok(Some(result))
}

fn set_linked_assets_in_db(
    db: &Connection,
    asset_id: &str,
    linked_asset_ids: &[String],
) -> Result<(), String> {
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let options = query_asset_links(&tx, asset_id)?
        .ok_or("Choose a real NZD asset with a non-negative recorded value")?;
    if options.primary_asset.is_some() {
        return Err(
            "This account is already linked to a primary asset. Edit its links there.".into(),
        );
    }
    let mut unique = std::collections::HashSet::new();
    for id in linked_asset_ids {
        if !unique.insert(id) {
            return Err("An asset can only be selected once".into());
        }
        if !options
            .linked_assets
            .iter()
            .chain(&options.available_assets)
            .any(|item| &item.id == id)
        {
            return Err(
                "A selected asset is unavailable or already linked. Reload and try again.".into(),
            );
        }
    }
    tx.execute(
        "UPDATE settings SET value = '' WHERE key GLOB 'asset_parent:*' AND value = ?1",
        [asset_id],
    )
    .map_err(|e| e.to_string())?;
    for id in linked_asset_ids {
        tx.execute(
            "INSERT OR REPLACE INTO settings(key, value) VALUES (?1, ?2)",
            rusqlite::params![format!("asset_parent:{id}"), asset_id],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_linked_assets(
    state: State<'_, AppState>,
    asset_id: String,
    linked_asset_ids: Vec<String>,
) -> Result<(), String> {
    with_db_rw(&state, |db| {
        set_linked_assets_in_db(db, &asset_id, &linked_asset_ids)
    })
}

fn query_account_values(
    db: &Connection,
    account_id: &str,
    include_linked: bool,
) -> Result<Vec<AccountValue>, String> {
    let ids = if include_linked {
        asset_member_ids(db, account_id)?
    } else {
        vec![account_id.to_string()]
    };
    let combined = ids.len() > 1;
    let mut events = std::collections::BTreeMap::<String, Vec<(String, AccountValue)>>::new();
    for id in &ids {
        let mut stmt = db.prepare("SELECT id, account_id, balance, recorded_date FROM account_values WHERE account_id = ?1 ORDER BY recorded_date, id")
            .map_err(|e| e.to_string())?;
        let values = stmt
            .query_map([id], |row| {
                Ok(AccountValue {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    balance: row.get(2)?,
                    recorded_date: row.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        // A missing member is unknown, not a zero balance.
        if combined && values.is_empty() {
            return Ok(vec![]);
        }
        for value in values {
            events
                .entry(value.recorded_date.clone())
                .or_default()
                .push((id.clone(), value));
        }
    }
    let mut balances = std::collections::BTreeMap::new();
    let mut result = Vec::new();
    for (date, values) in events {
        let mut row_id = 0;
        for (id, value) in values {
            row_id = value.id;
            balances.insert(id, value.balance);
        }
        // Before a provider's first observation it contributes zero; afterwards
        // carry its latest recorded value, including an explicit closing zero.
        let balance: f64 = balances.values().sum();
        if !balance.is_finite() {
            return Err("Account history contains a non-finite balance".into());
        }
        result.push(AccountValue {
            id: row_id,
            account_id: account_id.into(),
            balance,
            recorded_date: date,
        });
    }
    Ok(result)
}

fn query_display_summaries(
    db: &Connection,
    ignored_only: bool,
) -> Result<Vec<AccountSummary>, String> {
    let mut summaries = query_accounts_summary(db, ignored_only)?;
    let links = asset_parent_links(db)?;
    for item in &mut summaries {
        if links.values().any(|parent| parent == &item.account.id) {
            populate_combined_summary(db, item)?;
        }
    }
    Ok(summaries)
}

// Reuse the linked history for both the summary and change chips.
fn populate_combined_summary(
    db: &Connection,
    item: &mut AccountSummary,
) -> Result<Option<Vec<AccountValue>>, String> {
    let ids = asset_member_ids(db, &item.account.id)?;
    if ids.len() < 2 {
        return Ok(None);
    }
    let values = query_account_values(db, &item.account.id, true)?;
    item.combined = Some(CombinedAssetSummary {
        freshness: account_group_freshness(db, &ids)?,
        account_count: ids.len(),
        latest_balance: values.last().map(|v| v.balance),
        previous_balance: previous_stored_balance(&values),
        latest_date: values.last().map(|v| v.recorded_date.clone()),
        max_balance: values.iter().map(|v| v.balance).reduce(f64::max),
    });
    Ok(Some(values))
}

#[derive(Serialize)]
struct DashboardData {
    accounts: Vec<AccountSummary>,
    changes: std::collections::BTreeMap<String, Vec<AccountChange>>,
    trend: Vec<ReportBalance>,
}

fn query_dashboard(db: &Connection, today: NaiveDate) -> Result<DashboardData, String> {
    let mut accounts = query_accounts_summary(db, false)?;
    let links = asset_parent_links(db)?;
    let mut changes = std::collections::BTreeMap::new();
    let mut trend = Vec::new();
    let mut lookup = db
        .prepare(
            "SELECT balance, recorded_date FROM account_values
         WHERE account_id = ?1 AND recorded_date <= ?2
         ORDER BY recorded_date DESC, id DESC LIMIT 1",
        )
        .map_err(|e| e.to_string())?;
    let mut earliest = db
        .prepare("SELECT MIN(recorded_date) FROM account_values WHERE account_id = ?1")
        .map_err(|e| e.to_string())?;
    for item in &mut accounts {
        if item.is_retired {
            continue;
        }
        let combined = if links.values().any(|parent| parent == &item.account.id) {
            populate_combined_summary(db, item)?
        } else {
            None
        };
        let id = &item.account.id;
        let periods = if let Some(values) = combined {
            changes_from_values(&values, today)
        } else if id == "__total__" {
            // Use the saved net worth series, never today's membership applied backwards.
            let values = query_account_values(db, id, false)?;
            let periods = changes_from_values(&values, today);
            trend = values
                .into_iter()
                .map(|v| ReportBalance {
                    balance: v.balance,
                    recorded_date: v.recorded_date,
                })
                .collect();
            periods
        } else {
            let first: Option<String> = earliest
                .query_row([id], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            calculate_changes(item.latest_balance, today, |cutoff| {
                let Some(date) = cutoff.or_else(|| first.clone()) else {
                    return Ok(None);
                };
                lookup
                    .query_row([id, &date], |r| {
                        Ok(ReportBalance {
                            balance: r.get(0)?,
                            recorded_date: r.get(1)?,
                        })
                    })
                    .optional()
                    .map_err(|e| e.to_string())
            })?
        };
        changes.insert(id.clone(), periods);
    }
    Ok(DashboardData {
        accounts,
        changes,
        trend,
    })
}

#[tauri::command(async)]
fn get_dashboard(state: State<'_, AppState>) -> Result<DashboardData, String> {
    with_db_ro(&state, |db| {
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        let result = query_dashboard(&tx, Local::now().date_naive())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(result)
    })
}

fn account_group_freshness(
    db: &Connection,
    ids: &[String],
) -> Result<Option<AccountFreshness>, String> {
    let mut sources = Vec::new();
    for id in ids {
        let manual: bool = db
            .query_row(
                "SELECT is_manual != 0 FROM accounts WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !manual && !id.starts_with("__") {
            sources.push(account_freshness(db, id)?.unwrap_or(AccountFreshness {
                source_updated_at: None,
                downloaded_at: None,
                status: "UNKNOWN".into(),
            }));
        }
    }
    if sources.is_empty() {
        return Ok(None);
    }
    Ok(Some(AccountFreshness {
        // Option ordering intentionally keeps unknown times visible rather than
        // claiming the group is as fresh as its known members.
        source_updated_at: sources
            .iter()
            .map(|s| s.source_updated_at.clone())
            .min()
            .flatten(),
        downloaded_at: sources
            .iter()
            .map(|s| s.downloaded_at.clone())
            .min()
            .flatten(),
        status: sources
            .iter()
            .find(|s| s.status != "ACTIVE")
            .map(|s| s.status.clone())
            .unwrap_or_else(|| "ACTIVE".into()),
    }))
}

// Each liability has one assignment. Empty values are unlink tombstones so a
// keep-live settings merge cannot resurrect a removed link from a conflict copy.
fn liability_asset_links(
    db: &Connection,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut stmt = db.prepare("SELECT substr(key, 17), value FROM settings WHERE key GLOB 'liability_asset:*' AND value != ''")
        .map_err(|e| e.to_string())?;
    let links = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(links)
}

fn query_asset_financing(
    db: &Connection,
    asset_id: &str,
    asset_balance: Option<f64>,
) -> Result<Option<AssetFinancing>, String> {
    if asset_id.starts_with("__") {
        return Ok(None);
    }
    let links = liability_asset_links(db)?;
    let has_links = links.values().any(|id| id == asset_id);
    // Keep existing links accessible even if a valuation is deleted or goes negative.
    if !has_links && !asset_balance.is_some_and(|v| v.is_finite() && v >= 0.0) {
        return Ok(None);
    }
    if links.contains_key(asset_id) {
        return Ok(None);
    }
    let mut accounts = query_accounts_summary(db, false)?;
    accounts.extend(query_accounts_summary(db, true)?);
    let mut linked_liabilities = Vec::new();
    let mut available_liabilities = Vec::new();
    for item in accounts {
        let id = &item.account.id;
        if id == asset_id || id.starts_with("__") {
            continue;
        }
        let linked = links.get(id).is_some_and(|owner| owner == asset_id);
        let available = asset_balance.is_some_and(|v| v.is_finite() && v >= 0.0)
            && !links.contains_key(id)
            && !links.values().any(|owner| owner == id)
            && item
                .latest_balance
                .is_some_and(|v| v.is_finite() && v < 0.0)
            && item.account.currency == "NZD";
        if linked || available {
            let liability = FinancingLiability {
                id: item.account.id,
                name: item.account.name,
                balance: item.latest_balance,
                recorded_date: item.latest_date,
                is_retired: item.is_retired,
                is_ignored: item.account.is_ignored,
            };
            if linked {
                linked_liabilities.push(liability);
            } else {
                available_liabilities.push(liability);
            }
        }
    }
    linked_liabilities.sort_by(|a, b| a.name.cmp(&b.name));
    available_liabilities.sort_by(|a, b| a.name.cmp(&b.name));
    let expected_count = links.values().filter(|id| id.as_str() == asset_id).count();
    let total_debt = if linked_liabilities.is_empty() || linked_liabilities.len() != expected_count
    {
        None
    } else {
        linked_liabilities.iter().try_fold(0.0_f64, |total, item| {
            item.balance.filter(|v| v.is_finite()).and_then(|v| {
                let sum = total + (-v).max(0.0);
                sum.is_finite().then_some(sum)
            })
        })
    };
    let equity_amount = asset_balance
        .zip(total_debt)
        .map(|(value, debt)| value - debt)
        .filter(|v| v.is_finite());
    let equity_percent = asset_balance
        .filter(|v| *v > 0.0)
        .zip(equity_amount)
        .map(|(value, equity)| equity / value * 100.0)
        .filter(|v| v.is_finite());
    Ok(Some(AssetFinancing {
        linked_liabilities,
        available_liabilities,
        total_debt,
        equity_amount,
        equity_percent,
    }))
}

fn query_combined_financing(
    db: &Connection,
    account_id: &str,
    balance: Option<f64>,
) -> Result<Option<AssetFinancing>, String> {
    let ids = asset_member_ids(db, account_id)?;
    if ids.len() < 2 {
        return Ok(None);
    }
    let expected_count = liability_asset_links(db)?
        .values()
        .filter(|owner| ids.contains(owner))
        .count();
    let mut linked_liabilities = Vec::new();
    for id in ids {
        let own_balance = query_account_values(db, &id, false)?
            .last()
            .map(|v| v.balance);
        if let Some(financing) = query_asset_financing(db, &id, own_balance)? {
            linked_liabilities.extend(financing.linked_liabilities);
        }
    }
    if expected_count == 0 {
        return Ok(None);
    }
    linked_liabilities.sort_by(|a, b| a.id.cmp(&b.id));
    linked_liabilities.dedup_by(|a, b| a.id == b.id);
    let total_debt = if linked_liabilities.len() != expected_count {
        None
    } else {
        linked_liabilities.iter().try_fold(0.0_f64, |sum, item| {
            item.balance.filter(|v| v.is_finite()).and_then(|v| {
                let next = sum + (-v).max(0.0);
                next.is_finite().then_some(next)
            })
        })
    };
    let equity_amount = balance
        .zip(total_debt)
        .map(|(value, debt)| value - debt)
        .filter(|v| v.is_finite());
    let equity_percent = balance
        .filter(|v| *v > 0.0)
        .zip(equity_amount)
        .map(|(value, equity)| equity / value * 100.0)
        .filter(|v| v.is_finite());
    Ok(Some(AssetFinancing {
        linked_liabilities,
        available_liabilities: vec![],
        total_debt,
        equity_amount,
        equity_percent,
    }))
}

fn set_asset_liabilities_in_db(
    db: &Connection,
    asset_id: &str,
    liability_ids: &[String],
) -> Result<(), String> {
    // Validate and replace as one transaction: a bad selection cannot partly unlink an asset.
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let (currency, balance): (String, Option<f64>) = tx.query_row(
        "SELECT currency, (SELECT balance FROM account_values WHERE account_id = accounts.id ORDER BY recorded_date DESC, id DESC LIMIT 1) FROM accounts WHERE id = ?1",
        [asset_id], |row| Ok((row.get(0)?, row.get(1)?)),
    ).map_err(|e| format!("Asset not found: {e}"))?;
    if currency != "NZD" {
        return Err("Only NZD assets can have linked liabilities".into());
    }
    let financing = query_asset_financing(&tx, asset_id, balance)?
        .ok_or("Choose a real asset with a non-negative recorded value")?;
    let mut unique = std::collections::HashSet::new();
    for id in liability_ids {
        if !unique.insert(id) {
            return Err("A liability can only be selected once".into());
        }
        let retained = financing
            .linked_liabilities
            .iter()
            .any(|item| &item.id == id);
        let available = balance.is_some_and(|v| v.is_finite() && v >= 0.0)
            && financing
                .available_liabilities
                .iter()
                .any(|item| &item.id == id);
        if !retained && !available {
            return Err("A selected liability is unavailable or already linked to another asset. Reload and try again.".into());
        }
    }
    tx.execute(
        "UPDATE settings SET value = '' WHERE key GLOB 'liability_asset:*' AND value = ?1",
        [asset_id],
    )
    .map_err(|e| e.to_string())?;
    for id in liability_ids {
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            rusqlite::params![format!("liability_asset:{id}"), asset_id],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_asset_liabilities(
    state: State<'_, AppState>,
    asset_id: String,
    liability_ids: Vec<String>,
) -> Result<(), String> {
    with_db_rw(&state, |db| {
        set_asset_liabilities_in_db(db, &asset_id, &liability_ids)
    })
}

#[tauri::command]
fn get_account_history(
    state: State<'_, AppState>,
    account_id: String,
    include_linked: Option<bool>,
) -> Result<AccountHistory, String> {
    with_db_ro(&state, |db| {
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        query_account_history(&tx, &account_id, include_linked.unwrap_or(true))
    })
}

fn query_account_type_breakdown(
    db: &Connection,
    account_id: &str,
) -> Result<Option<Vec<AccountTypeShare>>, rusqlite::Error> {
    let sign = match account_id {
        "__assets_total__" => 1.0,
        "__liabilities_total__" => -1.0,
        _ => return Ok(None),
    };
    let mut stmt = db.prepare(
        "SELECT a.type, v.balance
         FROM accounts a
         JOIN account_values v ON v.id = (
             SELECT id FROM account_values
             WHERE account_id = a.id
             ORDER BY recorded_date DESC, id DESC LIMIT 1
         )
         WHERE a.is_ignored = 0
           AND a.id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
           AND v.balance * ?1 > 0
         ORDER BY a.id",
    )?;
    // Use each underlying account's own type, including linked and retired accounts.
    let mut amounts = std::collections::BTreeMap::<String, f64>::new();
    for row in stmt.query_map([sign], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
    })? {
        let (account_type, balance) = row?;
        *amounts
            .entry(account_type.trim().to_lowercase())
            .or_default() += balance.abs();
    }
    let total: f64 = amounts.values().sum();
    let mut breakdown: Vec<_> = amounts
        .into_iter()
        .map(|(account_type, amount)| AccountTypeShare {
            account_type,
            amount,
            share: amount / total,
        })
        .collect();
    breakdown.sort_by(|a, b| b.amount.total_cmp(&a.amount));
    Ok(Some(breakdown))
}

// Reconstruct only the display breakdown, never stored historical totals. Current
// inclusion settings are all we have; expose the difference from each saved total.
fn query_account_composition(
    db: &Connection,
    account_id: &str,
    totals: &[AccountValue],
) -> Result<Option<AccountComposition>, String> {
    if !matches!(
        account_id,
        "__total__" | "__assets_total__" | "__liabilities_total__"
    ) {
        return Ok(None);
    }
    let mut stmt = db
        .prepare(
            "SELECT id, name FROM accounts WHERE is_ignored = 0
         AND id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
         ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let candidates = stmt
        .query_map([], |row| {
            Ok(CompositionAccount {
                id: row.get(0)?,
                name: row.get(1)?,
                colour_index: 0,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let links = asset_parent_links(db)?;
    let included: std::collections::HashMap<_, _> = candidates
        .iter()
        .enumerate()
        .map(|(index, account)| (account.id.clone(), (index, account.clone())))
        .collect();
    let mut groups = std::collections::BTreeMap::<String, Vec<Vec<AccountValue>>>::new();
    for account in &candidates {
        // Only group into an included primary. Ignored members stay excluded;
        // an included child of an ignored primary still contributes on its own.
        let primary = links
            .get(&account.id)
            .filter(|id| included.contains_key(*id))
            .unwrap_or(&account.id);
        groups
            .entry(primary.clone())
            .or_default()
            .push(query_account_values(db, &account.id, false)?);
    }
    let mut accounts = Vec::new();
    let mut histories = Vec::new();
    for (primary, members) in groups {
        let relevant = members.iter().any(|history| {
            history.is_empty()
                || history.iter().any(|value| match account_id {
                    "__assets_total__" => value.balance > 0.0,
                    "__liabilities_total__" => value.balance < 0.0,
                    _ => true,
                })
        });
        if relevant {
            let (colour_index, mut account) = included[&primary].clone();
            account.colour_index = colour_index;
            accounts.push(account);
            histories.push(members);
        }
    }
    let mut cursors: Vec<Vec<usize>> = histories
        .iter()
        .map(|members| vec![0; members.len()])
        .collect();
    let mut points = Vec::with_capacity(totals.len());
    for total in totals {
        let mut balances = Vec::with_capacity(accounts.len());
        let mut source_dates = Vec::with_capacity(accounts.len());
        let mut positive_total = 0.0;
        let mut negative_total = 0.0;
        for (index, members) in histories.iter().enumerate() {
            let mut source_date: Option<String> = None;
            let mut sum = 0.0;
            for (member_index, history) in members.iter().enumerate() {
                let cursor = &mut cursors[index][member_index];
                while *cursor < history.len()
                    && history[*cursor].recorded_date <= total.recorded_date
                {
                    *cursor += 1;
                }
                if let Some(source) = cursor.checked_sub(1).map(|i| &history[i]) {
                    // Classify each underlying balance before grouping so a
                    // historical overdraft cannot cancel an asset subtotal.
                    sum += match account_id {
                        "__assets_total__" => source.balance.max(0.0),
                        "__liabilities_total__" => source.balance.min(0.0),
                        _ => source.balance,
                    };
                    if source_date
                        .as_ref()
                        .is_none_or(|date| date < &source.recorded_date)
                    {
                        source_date = Some(source.recorded_date.clone());
                    }
                }
            }
            // Match linked-history semantics: a member with no history at all
            // makes the group unknown; before a member's first observation,
            // use the other observed members, retaining explicit closing zeros.
            let balance = if members.iter().any(|history| history.is_empty()) {
                source_date = None;
                None
            } else {
                source_date.as_ref().map(|_| sum)
            };
            if let Some(value) = balance {
                positive_total += value.max(0.0);
                negative_total += value.min(0.0);
            }
            balances.push(balance);
            source_dates.push(source_date);
        }
        points.push(CompositionPoint {
            recorded_date: total.recorded_date.clone(),
            balances,
            source_dates,
            positive_total,
            negative_total,
            difference: total.balance - (positive_total + negative_total),
        });
    }
    Ok(Some(AccountComposition { accounts, points }))
}

fn query_account_history(
    db: &Connection,
    account_id: &str,
    include_linked: bool,
) -> Result<AccountHistory, String> {
    // Get account info
    let account = db
        .query_row(
            "SELECT id, name, type, institution, currency, is_manual, is_ignored,
                        interest_rate, repayment_amount, repayment_frequency,
                        repayment_frequency_unit, rate_expiry, initial_next_repayment_date,
                        EXISTS(SELECT 1 FROM settings WHERE key = 'floating_rate:' || a.id AND value = 'true')
                 FROM accounts a WHERE id = ?1",
            rusqlite::params![account_id],
            |row| {
                Ok(Account {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    account_type: row.get(2)?,
                    institution: row.get(3)?,
                    currency: row.get(4)?,
                    is_manual: row.get::<_, i32>(5)? != 0,
                    is_ignored: row.get::<_, i32>(6)? != 0,
                    interest_rate: row.get(7)?,
                    repayment_amount: row.get(8)?,
                    repayment_frequency: row.get(9)?,
                    repayment_frequency_unit: row.get(10)?,
                    is_floating: row.get(13)?,
                    rate_expiry: row.get(11)?,
                    initial_next_repayment_date: row.get(12)?,
                })
            },
        )
        .map_err(|e| format!("Account not found: {}", e))?;

    let values = query_account_values(db, account_id, include_linked)?;
    let own_balance = query_account_values(db, account_id, false)?
        .last()
        .map(|v| v.balance);
    let current_balance = values.last().map(|v| v.balance);
    let previous_balance = previous_stored_balance(&values);
    let min_balance = values
        .iter()
        .map(|v| v.balance)
        .fold(f64::INFINITY, f64::min);
    let max_balance = values
        .iter()
        .map(|v| v.balance)
        .fold(f64::NEG_INFINITY, f64::max);

    // Date the min/max value last occurred. `values` is ordered ASC by
    // date, so iterating and keeping the last match gives the most recent
    // date on which that extreme balance was recorded (ties included).
    let min_balance_date = if min_balance.is_finite() {
        values
            .iter()
            .rev()
            .find(|v| v.balance == min_balance)
            .map(|v| v.recorded_date.clone())
    } else {
        None
    };
    let max_balance_date = if max_balance.is_finite() {
        values
            .iter()
            .rev()
            .find(|v| v.balance == max_balance)
            .map(|v| v.recorded_date.clone())
    } else {
        None
    };

    let (next_repayment_date, estimated_repayment_date, repayment_estimate_status) =
        if account.id == "__liabilities_total__" {
            calculate_liabilities_total_repayment_dates(db, Local::now().date_naive())
                .map_err(|e| e.to_string())?
        } else {
            calculate_repayment_dates(&account, own_balance, Local::now().date_naive())
        };

    let is_retired = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1 AND value = 'true')",
            [format!("retired_account:{}", account.id)],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;

    let asset_financing = query_asset_financing(db, &account.id, own_balance)?;
    Ok(AccountHistory {
        freshness: if include_linked {
            account_group_freshness(db, &asset_member_ids(db, account_id)?)?
        } else {
            account_freshness(db, account_id)?
        },
        composition: query_account_composition(db, account_id, &values)?,
        account_type_breakdown: query_account_type_breakdown(db, account_id)
            .map_err(|e| e.to_string())?,
        combined_financing: if include_linked {
            query_combined_financing(db, account_id, current_balance)?
        } else {
            None
        },
        asset_links: query_asset_links(db, account_id)?,
        asset_financing,
        is_retired,
        account,
        values,
        current_balance,
        previous_balance,
        min_balance: if min_balance.is_finite() {
            Some(min_balance)
        } else {
            None
        },
        min_balance_date,
        max_balance: if max_balance.is_finite() {
            Some(max_balance)
        } else {
            None
        },
        max_balance_date,
        next_repayment_date,
        estimated_repayment_date,
        repayment_estimate_status,
    })
}

#[tauri::command]
fn get_all_accounts_config(state: State<'_, AppState>) -> Result<Vec<Account>, String> {
    with_db_ro(&state, |db| {
        let mut stmt = db
            .prepare(
                "SELECT id, name, type, institution, currency, is_manual, is_ignored,
                        interest_rate, repayment_amount, repayment_frequency,
                        repayment_frequency_unit, rate_expiry, initial_next_repayment_date,
                        EXISTS(SELECT 1 FROM settings WHERE key = 'floating_rate:' || a.id AND value = 'true')
                 FROM accounts a
                 WHERE id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
                 ORDER BY is_manual, institution, name",
            )
            .map_err(|e| e.to_string())?;

        let accounts = stmt
            .query_map([], |row| {
                Ok(Account {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    account_type: row.get(2)?,
                    institution: row.get(3)?,
                    currency: row.get(4)?,
                    is_manual: row.get::<_, i32>(5)? != 0,
                    is_ignored: row.get::<_, i32>(6)? != 0,
                    interest_rate: row.get(7)?,
                    repayment_amount: row.get(8)?,
                    repayment_frequency: row.get(9)?,
                    repayment_frequency_unit: row.get(10)?,
                    is_floating: row.get(13)?,
                    rate_expiry: row.get(11)?,
                    initial_next_repayment_date: row.get(12)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        Ok(accounts)
    })
}

#[tauri::command]
fn toggle_ignore_account(state: State<'_, AppState>, account_id: String) -> Result<bool, String> {
    if account_id.starts_with("__") {
        return Err("Cannot ignore virtual accounts".to_string());
    }

    let today = Local::now().format("%Y-%m-%d").to_string();
    let new_value = with_db_rw(&state, |db| {
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        let retired: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1 AND value = 'true')",
                [format!("retired_account:{account_id}")],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if retired {
            return Err("Restore this retired account before excluding it from totals".to_string());
        }
        // Toggle the is_ignored flag
        tx.execute(
            "UPDATE accounts SET is_ignored = CASE WHEN is_ignored = 0 THEN 1 ELSE 0 END
             WHERE id = ?1",
            rusqlite::params![account_id],
        )
        .map_err(|e| e.to_string())?;

        // Return the new value
        let new_value: bool = tx
            .query_row(
                "SELECT is_ignored != 0 FROM accounts WHERE id = ?1",
                rusqlite::params![account_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;

        // Recalculate the virtual total
        recompute_total(&tx, &today).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;

        Ok(new_value)
    })?;

    Ok(new_value)
}

#[tauri::command]
fn add_manual_account(
    state: State<'_, AppState>,
    request: AddManualAccountRequest,
) -> Result<Account, String> {
    let account = with_db_rw(&state, |db| {
        // Generate a unique ID for the manual account
        let id = format!("manual_{}", uuid::Uuid::new_v4());

        db.execute(
            "INSERT INTO accounts (id, name, type, institution, currency, is_manual, is_ignored)
             VALUES (?1, ?2, ?3, ?4, 'NZD', 1, 0)",
            rusqlite::params![id, request.name, request.account_type, request.institution],
        )
        .map_err(|e| e.to_string())?;

        Ok(Account {
            id,
            name: request.name,
            account_type: request.account_type,
            institution: request.institution,
            currency: "NZD".to_string(),
            is_manual: true,
            is_ignored: false,
            interest_rate: None,
            repayment_amount: None,
            repayment_frequency: None,
            repayment_frequency_unit: None,
            is_floating: false,
            rate_expiry: None,
            initial_next_repayment_date: None,
        })
    })?;

    Ok(account)
}

#[tauri::command]
fn update_liability_repayment(
    state: State<'_, AppState>,
    request: UpdateLiabilityRepaymentRequest,
) -> Result<(), String> {
    with_db_rw(&state, |db| save_liability_repayment(db, request))
}

fn save_liability_repayment(
    db: &Connection,
    mut request: UpdateLiabilityRepaymentRequest,
) -> Result<(), String> {
    if request.account_id.starts_with("__") {
        return Err("Repayment details cannot be set on a total account".to_string());
    }
    if let Some(rate) = request.interest_rate {
        if !rate.is_finite() || rate < 0.0 {
            return Err("Interest rate must be zero or greater".to_string());
        }
    }
    if let Some(amount) = request.repayment_amount {
        if !amount.is_finite() || amount <= 0.0 {
            return Err("Repayment amount must be greater than zero".to_string());
        }
    }
    if matches!(request.repayment_frequency, Some(0)) {
        return Err("Repayment frequency must be greater than zero".to_string());
    }
    match (
        request.repayment_frequency,
        request.repayment_frequency_unit.as_deref(),
    ) {
        (Some(_), Some("days" | "weeks" | "months")) | (None, None) => {}
        (Some(_), _) => return Err("Choose days, weeks or months for the frequency".to_string()),
        (None, Some(_)) => return Err("Enter a repayment frequency".to_string()),
    }
    if request.is_floating {
        request.rate_expiry = None;
    }
    for (label, value) in [
        ("Rate expiry", request.rate_expiry.as_deref()),
        (
            "Initial next repayment date",
            request.initial_next_repayment_date.as_deref(),
        ),
    ] {
        if let Some(value) = value {
            let parsed = NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .map_err(|_| format!("{} must be a valid date", label))?;
            if parsed.format("%Y-%m-%d").to_string() != value {
                return Err(format!("{} must use YYYY-MM-DD format", label));
            }
        }
    }

    let current_balance: Option<f64> = db
        .query_row(
            "SELECT (
                SELECT balance FROM account_values
                WHERE account_id = a.id
                ORDER BY recorded_date DESC, id DESC LIMIT 1
             )
             FROM accounts a WHERE a.id = ?1",
            rusqlite::params![request.account_id],
            |row| row.get(0),
        )
        .map_err(|e| format!("Account not found: {}", e))?;
    if !matches!(current_balance, Some(balance) if balance < 0.0) {
        return Err("Repayment details can only be set for a liability account".to_string());
    }

    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE accounts SET
            interest_rate = ?2,
            repayment_amount = ?3,
            repayment_frequency = ?4,
            repayment_frequency_unit = ?5,
            rate_expiry = ?6,
            initial_next_repayment_date = ?7
         WHERE id = ?1",
        rusqlite::params![
            request.account_id,
            request.interest_rate,
            request.repayment_amount,
            request.repayment_frequency,
            request.repayment_frequency_unit,
            request.rate_expiry,
            request.initial_next_repayment_date,
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT OR REPLACE INTO settings(key, value) VALUES (?1, ?2)",
        rusqlite::params![
            format!("floating_rate:{}", request.account_id),
            request.is_floating.to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

#[tauri::command]
fn add_manual_account_value(
    state: State<'_, AppState>,
    request: AddManualValueRequest,
) -> Result<(), String> {
    let today = Local::now().format("%Y-%m-%d").to_string();
    with_db_rw(&state, |db| {
        save_manual_balance(db, &request.account_id, request.balance, &today)
    })
}

fn save_manual_balance(
    db: &Connection,
    account_id: &str,
    balance: f64,
    today: &str,
) -> Result<(), String> {
    if account_id.starts_with("__") {
        return Err("Cannot add a balance to a virtual account".into());
    }
    if !balance.is_finite() {
        return Err("Enter a valid balance".into());
    }

    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let is_manual: bool = tx
        .query_row(
            "SELECT is_manual != 0 FROM accounts WHERE id = ?1",
            [account_id],
            |row| row.get(0),
        )
        .map_err(|e| format!("Account not found: {e}"))?;

    if !is_manual {
        let previous_balance: Option<f64> = tx
            .query_row(
                "SELECT balance FROM account_values WHERE account_id = ?1
                 ORDER BY recorded_date DESC, id DESC LIMIT 1",
                [account_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE settings.value = ''",
            rusqlite::params![
                format!("akahu_manual_balance:{account_id}"),
                serde_json::to_string(&previous_balance).map_err(|e| e.to_string())?
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    upsert_daily_account_value(&tx, account_id, balance, today).map_err(|e| e.to_string())?;
    recompute_total(&tx, today).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Delete the most-recently-added value row for a manual account (the row with
/// the highest `id` for that account — i.e. the last one the user entered).
/// Used to undo a typo. Recomputes virtual totals afterwards so cards/graphs
/// reflect the deletion. Returns the deleted row so the UI can confirm what
/// was removed, or `None` if the account had no values to delete.
#[tauri::command]
fn delete_last_manual_value(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Option<DeletedValue>, String> {
    let today = Local::now().format("%Y-%m-%d").to_string();
    with_db_rw(&state, |db| {
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        // Verify it's a manual account.
        let is_manual: bool = tx
            .query_row(
                "SELECT is_manual != 0 FROM accounts WHERE id = ?1",
                rusqlite::params![account_id],
                |row| row.get(0),
            )
            .map_err(|e| format!("Account not found: {}", e))?;

        if !is_manual {
            return Err("Can only delete values from manual accounts".to_string());
        }

        // Find the most-recently-inserted row (MAX(id)) for this account.
        let row: Option<(i64, f64, String)> = tx
            .query_row(
                "SELECT id, balance, recorded_date
                 FROM account_values
                 WHERE account_id = ?1
                 ORDER BY id DESC
                 LIMIT 1",
                rusqlite::params![account_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok();

        let Some((row_id, balance, recorded_date)) = row else {
            return Ok(None); // nothing to delete
        };

        tx.execute(
            "DELETE FROM account_values WHERE id = ?1",
            rusqlite::params![row_id],
        )
        .map_err(|e| e.to_string())?;

        // Recalculate the virtual total so cards/graphs reflect the deletion.
        recompute_total(&tx, &today).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;

        Ok(Some(DeletedValue {
            balance,
            recorded_date,
        }))
    })
}

fn changes_from_values(values: &[AccountValue], today: NaiveDate) -> Vec<AccountChange> {
    calculate_changes(values.last().map(|v| v.balance), today, |cutoff| {
        let value = match cutoff {
            Some(date) => values.iter().rev().find(|v| v.recorded_date <= date),
            None => values.first(),
        };
        Ok(value.map(|v| ReportBalance {
            balance: v.balance,
            recorded_date: v.recorded_date.clone(),
        }))
    })
    .expect("in-memory lookup is infallible")
}

fn calculate_changes(
    current: Option<f64>,
    today: NaiveDate,
    mut lookup: impl FnMut(Option<String>) -> Result<Option<ReportBalance>, String>,
) -> Result<Vec<AccountChange>, String> {
    [
        ("30d", Some(30)),
        ("90d", Some(90)),
        ("180d", Some(180)),
        ("270d", Some(270)),
        ("360d", Some(360)),
        ("all", None),
    ]
    .into_iter()
    .map(|(period, days)| {
        let previous = match days {
            None => lookup(None)?,
            Some(days) => match today.checked_sub_signed(Duration::days(days)) {
                Some(date) => lookup(Some(date.to_string()))?,
                None => None,
            },
        };
        let previous_balance = previous.as_ref().map(|v| v.balance);
        let amount = current.zip(previous_balance).map(|(cur, prev)| cur - prev);
        Ok(AccountChange {
            period: period.into(),
            previous_balance,
            previous_date: previous.map(|v| v.recorded_date),
            change_amount: amount,
            change_percent: amount
                .zip(previous_balance)
                .and_then(|(amount, prev)| (prev != 0.0).then(|| amount / prev.abs() * 100.0)),
        })
    })
    .collect()
}

#[tauri::command]
fn get_account_changes(
    state: State<'_, AppState>,
    account_id: String,
    include_linked: Option<bool>,
) -> Result<Vec<AccountChange>, String> {
    with_db_ro(&state, |db| {
        Ok(changes_from_values(
            &query_account_values(db, &account_id, include_linked.unwrap_or(true))?,
            Local::now().date_naive(),
        ))
    })
}

// ---------------------------------------------------------------------------
// Keychain credential commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn has_akahu_credentials() -> Result<bool, String> {
    let kr =
        keyring_core::Entry::new(KEYRING_SERVICE, "akahu_app_id").map_err(|e| e.to_string())?;
    let has_app_id = kr.get_password().is_ok();
    let kr =
        keyring_core::Entry::new(KEYRING_SERVICE, "akahu_user_token").map_err(|e| e.to_string())?;
    let has_token = kr.get_password().is_ok();
    Ok(has_app_id && has_token)
}

#[tauri::command]
fn save_akahu_credentials(app_id: String, user_token: String) -> Result<(), String> {
    let kr =
        keyring_core::Entry::new(KEYRING_SERVICE, "akahu_app_id").map_err(|e| e.to_string())?;
    kr.set_password(&app_id)
        .map_err(|e| format!("Failed to save App ID: {}", e))?;
    let kr =
        keyring_core::Entry::new(KEYRING_SERVICE, "akahu_user_token").map_err(|e| e.to_string())?;
    kr.set_password(&user_token)
        .map_err(|e| format!("Failed to save User Token: {}", e))?;
    Ok(())
}

#[tauri::command]
fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[tauri::command]
fn get_autofetch_setting(state: State<'_, AppState>) -> Result<bool, String> {
    with_db_ro(&state, |db| {
        let value: String = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'autofetch'",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "false".to_string());
        Ok(value == "true")
    })
}

#[tauri::command]
fn set_autofetch_setting(state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    with_db_rw(&state, |db| {
        db.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('autofetch', ?1)",
            rusqlite::params![if enabled { "true" } else { "false" }],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Backups (sub-phase 1)
// ---------------------------------------------------------------------------
//
// Backups are point-in-time snapshots of the whole database, produced via
// `VACUUM INTO` (a clean, compacted copy) and then gzipped to `.db.gz`.
// They are stored LOCALLY (Application Support by default), deliberately NOT
// in iCloud alongside the live DB — a backup's job is to survive data loss,
// which means living on a different failure-domain than the primary. They are
// per-machine and not synced. Retention is "keep last N" where N depends on
// the configured frequency.

const BACKUP_PREFIX: &str = "my_finances-";
const BACKUP_SUFFIX: &str = ".db.gz";

/// Settings surfaced to the frontend.
#[derive(Debug, Serialize, Deserialize, Clone)]
struct BackupSettings {
    frequency: String,              // "off" | "daily" | "weekly" | "monthly"
    last_backup_at: Option<String>, // ISO-8601 UTC, or None if never
    backup_dir: String,             // resolved absolute path actually in use
    is_default_dir: bool,           // true when no custom dir set (backup_dir is the default)
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct DataHealth {
    db_path: String,
    is_icloud: bool,
    integrity_status: String,
    last_fetch_at: Option<String>,
    last_backup_at: Option<String>,
    account_count: i64,
    value_count: i64,
    pending_conflict_copies: usize,
}

/// Resolve the backups directory. Honors a `backup_dir` setting if present and
/// usable; otherwise falls back to the default `<app_support>/backups/`.
/// Always returns a path (the default) even if the custom dir is invalid —
/// callers that need it usable should `create_dir_all` before writing.
fn resolve_backups_dir(state: &AppState) -> PathBuf {
    // Try the custom setting first.
    if let Ok(custom) = with_db_ro(state, |db| {
        let v: Option<String> = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'backup_dir'",
                [],
                |row| row.get(0),
            )
            .ok();
        Ok(v)
    }) {
        if let Some(p) = custom {
            let pb = PathBuf::from(&p);
            if pb.is_absolute() {
                return pb;
            }
        }
    }
    // Default: <app support>/my_finances/backups/
    let dir = dirs_next::data_dir().unwrap_or_else(|| PathBuf::from("."));
    dir.join("my_finances").join("backups")
}

/// Number of backups to retain for a given frequency.
fn backup_keep_count(frequency: &str) -> usize {
    match frequency {
        "daily" => 30,
        "weekly" => 12,
        "monthly" => 24,
        _ => 0, // "off" — don't prune
    }
}

/// Seconds between backups for a given frequency.
fn backup_interval_secs(frequency: &str) -> Option<i64> {
    match frequency {
        "daily" => Some(86_400),
        "weekly" => Some(604_800),
        "monthly" => Some(2_592_000), // 30 days
        _ => None,                    // "off"
    }
}

/// Snapshot the live DB to `target` via `VACUUM INTO` (clean, compacted copy).
/// Opens the source read-only; VACUUM INTO does not mutate the source.
fn snapshot_db(live_path: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(live_path, flags)
        .map_err(|e| format!("Failed to open DB for snapshot: {}", e))?;
    let target_str = target
        .to_str()
        .ok_or_else(|| "Backup temp path is not valid UTF-8".to_string())?;
    conn.execute_batch(&format!("VACUUM INTO '{}';", target_str.replace('"', "")))
        .map_err(|e| format!("VACUUM INTO failed: {}", e))?;
    Ok(())
}

/// Gzip a source file into `target` (a `.db.gz`), then delete the source.
fn gzip_file(src: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    let input = fs::read(src).map_err(|e| format!("Failed to read snapshot: {}", e))?;
    let out =
        fs::File::create(target).map_err(|e| format!("Failed to create backup file: {}", e))?;
    let mut enc = GzEncoder::new(out, Compression::default());
    enc.write_all(&input)
        .map_err(|e| format!("Failed to compress backup: {}", e))?;
    enc.finish()
        .map_err(|e| format!("Failed to finalize backup: {}", e))?;
    let _ = fs::remove_file(src);
    Ok(())
}

/// Delete the oldest backups beyond the keep-count for `frequency`.
/// Only touches files matching `my_finances-*.db.gz`. Never deletes anything
/// when frequency is "off".
fn prune_backups(dir: &std::path::Path, frequency: &str) {
    let keep = backup_keep_count(frequency);
    if keep == 0 {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    // Collect (path, mtime) for files matching our backup naming.
    let mut found: Vec<(PathBuf, std::time::SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let name = match entry.file_name().to_str() {
            Some(n) => n.to_string(),
            None => continue,
        };
        if !name.starts_with(BACKUP_PREFIX) || !name.ends_with(BACKUP_SUFFIX) {
            continue;
        }
        let mtime = match entry.metadata().and_then(|m| m.modified()) {
            Ok(t) => t,
            Err(_) => continue,
        };
        found.push((entry.path(), mtime));
    }
    // Newest first by mtime.
    found.sort_by(|a, b| b.1.cmp(&a.1));
    for (path, _) in found.into_iter().skip(keep) {
        let _ = fs::remove_file(&path);
    }
}

fn count_conflict_copies(live_path: &std::path::Path) -> usize {
    let Some(dir) = live_path.parent() else {
        return 0;
    };
    let Some(live_name) = live_path.file_name().and_then(|name| name.to_str()) else {
        return 0;
    };
    let stem = live_name.trim_end_matches(".db");
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry.file_name().to_str().is_some_and(|name| {
                        name != live_name && name.starts_with(stem) && name.ends_with(".db")
                    })
                })
                .count()
        })
        .unwrap_or(0)
}

fn validate_restored_db(path: &std::path::Path) -> Result<(), String> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("Restored file is not a readable SQLite database: {}", e))?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| format!("Could not validate restored database: {}", e))?;
    if integrity != "ok" {
        return Err(format!(
            "Restored database failed integrity check: {}",
            integrity
        ));
    }
    for table in ["accounts", "account_values", "fetch_log", "settings"] {
        let exists: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                rusqlite::params![table],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !exists {
            return Err(format!(
                "Restored database is missing required table '{}'",
                table
            ));
        }
    }
    Ok(())
}

/// Core backup routine. Snapshots the live DB, gzips it into the backups dir,
/// records `last_backup_at`, and prunes. Used by both `do_backup_now` (forced)
/// and `maybe_backup_on_launch` (interval-gated).
///
/// The DB is opened read-only for the snapshot (no lock contention with a
/// simultaneous fetch); `local_lock` is taken only briefly to read/write the
/// `last_backup_at` setting so the file copy+gzip don't block reads.
fn run_backup(state: &AppState) -> Result<String, String> {
    let dir = resolve_backups_dir(state);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create backups dir: {}", e))?;

    let ts = Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let temp_db = dir.join(format!("{}{}.tmp", BACKUP_PREFIX, ts));
    let gz_path = dir.join(format!("{}{}{}", BACKUP_PREFIX, ts, BACKUP_SUFFIX));

    // Snapshot the live DB (read-only open of the source).
    snapshot_db(&state.db_path, &temp_db)?;
    // Compress and remove the temp.
    gzip_file(&temp_db, &gz_path)?;

    // Read frequency for pruning.
    let frequency = with_db_ro(state, |db| {
        let v: String = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'backup_frequency'",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "off".to_string());
        Ok(v)
    })?;
    prune_backups(&dir, &frequency);

    // Record last_backup_at (UTC ISO-8601).
    let now_iso = Utc::now().to_rfc3339();
    with_db_rw(state, |db| {
        db.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('last_backup_at', ?1)",
            rusqlite::params![now_iso],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })?;

    let name = gz_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    eprintln!("[my_finances] Backup written: {}", name);
    Ok(name)
}

#[tauri::command]
fn get_backup_settings(state: State<'_, AppState>) -> Result<BackupSettings, String> {
    let (frequency, last_backup_at, custom_dir) = with_db_ro(&state, |db| {
        let frequency: String = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'backup_frequency'",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| "off".to_string());
        let last_backup_at: Option<String> = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'last_backup_at'",
                [],
                |row| row.get(0),
            )
            .ok();
        let custom_dir: Option<String> = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'backup_dir'",
                [],
                |row| row.get(0),
            )
            .ok();
        Ok((frequency, last_backup_at, custom_dir))
    })?;

    let (backup_dir, is_default_dir) = match custom_dir {
        Some(p) => {
            let pb = PathBuf::from(&p);
            if pb.is_absolute() {
                (p, false)
            } else {
                (
                    resolve_backups_dir(&state).to_string_lossy().to_string(),
                    true,
                )
            }
        }
        None => (
            resolve_backups_dir(&state).to_string_lossy().to_string(),
            true,
        ),
    };

    Ok(BackupSettings {
        frequency,
        last_backup_at,
        backup_dir,
        is_default_dir,
    })
}

#[tauri::command]
fn get_data_health(state: State<'_, AppState>) -> Result<DataHealth, String> {
    let (integrity_status, last_fetch_at, last_backup_at, account_count, value_count) =
        with_db_ro(&state, |db| {
            let integrity_status: String = db
                .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            let last_fetch_at = get_last_fetch_at(db).map_err(|e| e.to_string())?;
            let last_backup_at = db
                .query_row(
                    "SELECT value FROM settings WHERE key = 'last_backup_at'",
                    [],
                    |row| row.get(0),
                )
                .ok();
            let account_count = db
                .query_row(
                    "SELECT COUNT(*) FROM accounts
                     WHERE id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let value_count = db
                .query_row("SELECT COUNT(*) FROM account_values", [], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            Ok((
                integrity_status,
                last_fetch_at,
                last_backup_at,
                account_count,
                value_count,
            ))
        })?;

    let path_string = state.db_path.to_string_lossy().to_string();
    Ok(DataHealth {
        db_path: path_string.clone(),
        is_icloud: path_string.contains("/Mobile Documents/com~apple~CloudDocs/"),
        integrity_status,
        last_fetch_at,
        last_backup_at,
        account_count,
        value_count,
        pending_conflict_copies: count_conflict_copies(&state.db_path),
    })
}

/// Return the precise fetch timestamp when available. Databases created before
/// `last_fetch_at` was introduced fall back to the latest date-only fetch log.
fn get_last_fetch_at(conn: &Connection) -> Result<Option<String>, rusqlite::Error> {
    let latest_date: Option<String> =
        conn.query_row("SELECT MAX(fetched_at) FROM fetch_log", [], |row| {
            row.get(0)
        })?;
    let precise: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'last_fetch_at'",
            [],
            |row| row.get(0),
        )
        .ok();

    if let Some(value) = precise {
        let precise_local_date = chrono::DateTime::parse_from_rfc3339(&value)
            .ok()
            .map(|date| date.with_timezone(&Local).format("%Y-%m-%d").to_string());
        if latest_date.is_none() || precise_local_date == latest_date {
            return Ok(Some(value));
        }
    }
    Ok(latest_date)
}

#[tauri::command]
fn set_backup_frequency(state: State<'_, AppState>, frequency: String) -> Result<(), String> {
    let f = match frequency.as_str() {
        "off" | "daily" | "weekly" | "monthly" => frequency,
        _ => return Err(format!("Invalid backup frequency: {}", frequency)),
    };
    with_db_rw(&state, |db| {
        db.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_frequency', ?1)",
            rusqlite::params![f],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

#[tauri::command]
fn do_backup_now(state: State<'_, AppState>) -> Result<String, String> {
    run_backup(&state)
}

#[tauri::command]
fn restore_backup(state: State<'_, AppState>, backup_path: String) -> Result<String, String> {
    let source = PathBuf::from(&backup_path);
    if !source.is_file() || !backup_path.ends_with(".db.gz") {
        return Err("Select a valid .db.gz backup file".to_string());
    }

    // Take a recoverable snapshot before touching the live database.
    let safety_backup = run_backup(&state)?;
    let _guard = state.local_lock.lock().map_err(|e| e.to_string())?;
    let parent = state
        .db_path
        .parent()
        .ok_or_else(|| "Database path has no parent".to_string())?;
    let stamp = Utc::now().format("%Y%m%d-%H%M%S-%f").to_string();
    let restored_temp = parent.join(format!("my_finances-restore-{}.tmp", stamp));
    let previous_live = parent.join(format!("my_finances-before-restore-{}.db", stamp));

    let unpack_result = (|| -> Result<(), String> {
        let input = fs::File::open(&source).map_err(|e| format!("Failed to open backup: {}", e))?;
        let mut decoder = GzDecoder::new(input);
        let mut output = fs::File::create(&restored_temp)
            .map_err(|e| format!("Failed to prepare restored database: {}", e))?;
        std::io::copy(&mut decoder, &mut output)
            .map_err(|e| format!("Backup is not a valid gzip archive: {}", e))?;
        output
            .sync_all()
            .map_err(|e| format!("Failed to save restored database: {}", e))?;
        validate_restored_db(&restored_temp)
    })();
    if let Err(error) = unpack_result {
        let _ = fs::remove_file(&restored_temp);
        return Err(error);
    }

    fs::rename(&state.db_path, &previous_live)
        .map_err(|e| format!("Failed to preserve current database: {}", e))?;
    if let Err(error) = fs::rename(&restored_temp, &state.db_path) {
        let _ = fs::rename(&previous_live, &state.db_path);
        let _ = fs::remove_file(&restored_temp);
        return Err(format!("Failed to install restored database: {}", error));
    }

    let finalize_result = (|| -> Result<(), String> {
        let conn = Connection::open(&state.db_path)
            .map_err(|e| format!("Failed to open restored database: {}", e))?;
        conn.execute_batch("PRAGMA journal_mode=DELETE;")
            .map_err(|e| format!("Failed to configure restored database: {}", e))?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('last_backup_at', ?1)",
            rusqlite::params![Utc::now().to_rfc3339()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(error) = finalize_result {
        let _ = fs::remove_file(&state.db_path);
        let _ = fs::rename(&previous_live, &state.db_path);
        return Err(format!("Restore was rolled back: {}", error));
    }
    let _ = fs::remove_file(&previous_live);
    Ok(safety_backup)
}

/// On-launch check: if a frequency is set and enough time has elapsed since
/// the last backup (or there has never been one), run a backup. No-ops when
/// frequency is "off" or not yet due. Called from the frontend on first load,
/// mirroring the autofetch pattern.
#[tauri::command]
fn maybe_backup_on_launch(state: State<'_, AppState>) -> Result<bool, String> {
    let (frequency, last_iso): (String, Option<String>) = with_db_ro(&state, |db| {
        db.query_row(
            "SELECT COALESCE((SELECT value FROM settings WHERE key='backup_frequency'), 'off'),
                    (SELECT value FROM settings WHERE key='last_backup_at')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())
    })?;
    let Some(interval) = backup_interval_secs(&frequency) else {
        return Ok(false);
    };

    let due = match last_iso {
        None => true, // never backed up -> due immediately
        Some(s) => match chrono::DateTime::parse_from_rfc3339(&s) {
            Ok(t) => (Utc::now() - t.with_timezone(&Utc)).num_seconds() >= interval,
            Err(_) => true, // unparseable timestamp -> treat as due
        },
    };

    if !due {
        return Ok(false);
    }
    run_backup(&state)?;
    Ok(true)
}

/// Open the backups folder in Finder using the already-present opener plugin.
#[cfg(not(target_os = "ios"))]
#[tauri::command]
fn open_backups_folder(state: State<'_, AppState>, app: tauri::AppHandle) -> Result<(), String> {
    let dir = resolve_backups_dir(&state);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create backups dir: {}", e))?;
    app.opener()
        .open_path(dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| format!("Failed to open folder: {}", e))
}

fn recompute_total(conn: &Connection, today: &str) -> Result<(), rusqlite::Error> {
    // Ensure all virtual total account rows exist
    for (id, name) in [
        ("__total__", "Total"),
        ("__assets_total__", "Assets Total"),
        ("__liabilities_total__", "Liabilities Total"),
    ] {
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, name, type, institution, currency, is_manual, is_ignored)
             VALUES (?1, ?2, '', '', 'NZD', 0, 0)",
            rusqlite::params![id, name],
        )?;
    }

    // Overall total (all non-ignored)
    let total: f64 = conn.query_row(
        "SELECT COALESCE(SUM(balance), 0)
         FROM (
             SELECT balance, account_id
             FROM (
                 SELECT balance, account_id,
                        ROW_NUMBER() OVER (
                            PARTITION BY account_id
                            ORDER BY recorded_date DESC, id DESC
                        ) AS rn
                 FROM account_values
             )
             WHERE rn = 1
               AND account_id IN (
                   SELECT id FROM accounts WHERE is_ignored = 0 AND id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
               )
         )",
        [],
        |row| row.get(0),
    )?;
    upsert_daily_total(conn, "__total__", total, today)?;

    // Assets total (non-ignored accounts with balance >= 0)
    let assets: f64 = conn.query_row(
        "SELECT COALESCE(SUM(balance), 0)
         FROM (
             SELECT balance, account_id
             FROM (
                 SELECT balance, account_id,
                        ROW_NUMBER() OVER (
                            PARTITION BY account_id
                            ORDER BY recorded_date DESC, id DESC
                        ) AS rn
                 FROM account_values
             )
             WHERE rn = 1
               AND account_id IN (
                   SELECT id FROM accounts WHERE is_ignored = 0 AND id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
               )
               AND balance >= 0
         )",
        [],
        |row| row.get(0),
    )?;
    upsert_daily_total(conn, "__assets_total__", assets, today)?;

    // Liabilities total (non-ignored accounts with balance < 0)
    let liabilities: f64 = conn.query_row(
        "SELECT COALESCE(SUM(balance), 0)
         FROM (
             SELECT balance, account_id
             FROM (
                 SELECT balance, account_id,
                        ROW_NUMBER() OVER (
                            PARTITION BY account_id
                            ORDER BY recorded_date DESC, id DESC
                        ) AS rn
                 FROM account_values
             )
             WHERE rn = 1
               AND account_id IN (
                   SELECT id FROM accounts WHERE is_ignored = 0 AND id NOT IN ('__total__', '__assets_total__', '__liabilities_total__')
               )
               AND balance < 0
         )",
        [],
        |row| row.get(0),
    )?;
    upsert_daily_total(conn, "__liabilities_total__", liabilities, today)?;

    Ok(())
}

/// Insert (or replace) the single value row for a virtual total account on a
/// given day. This keeps one value per day so the history graph stays clean
/// even when `recompute_total` is invoked multiple times in a day (fetch,
/// toggle-ignore, manual value add, startup seed).
fn upsert_daily_total(
    conn: &Connection,
    account_id: &str,
    balance: f64,
    today: &str,
) -> Result<(), rusqlite::Error> {
    upsert_daily_account_value(conn, account_id, balance, today)
}

/// Store exactly one value for an account on a given day. This is shared by
/// fetched, manual, and virtual accounts so every write path has identical
/// idempotency semantics.
fn upsert_daily_account_value(
    conn: &Connection,
    account_id: &str,
    balance: f64,
    recorded_date: &str,
) -> Result<(), rusqlite::Error> {
    conn.execute(
        "DELETE FROM account_values WHERE account_id = ?1 AND recorded_date = ?2",
        rusqlite::params![account_id, recorded_date],
    )?;
    conn.execute(
        "INSERT INTO account_values (account_id, balance, recorded_date)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![account_id, balance, recorded_date],
    )?;
    Ok(())
}

fn seed_total_if_missing(conn: &Connection) {
    let today = Local::now().format("%Y-%m-%d").to_string();

    // Check if all three virtual accounts have at least one value; recompute if any are missing
    let all_have_values: bool = conn
        .query_row(
            "SELECT (
                (SELECT COUNT(*) FROM account_values WHERE account_id = '__total__') > 0
                AND (SELECT COUNT(*) FROM account_values WHERE account_id = '__assets_total__') > 0
                AND (SELECT COUNT(*) FROM account_values WHERE account_id = '__liabilities_total__') > 0
            )",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);

    if all_have_values {
        return;
    }

    recompute_total(conn, &today).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn akahu_test_server(
        replies: Vec<(&'static str, u16, String, std::time::Duration)>,
        saved: Arc<std::sync::atomic::AtomicUsize>,
    ) -> (AkahuClient, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = AkahuClient::new("test-app".into(), "test-token".into()).unwrap();
        client.base_url = format!("http://{}", listener.local_addr().unwrap());
        client.http = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_millis(100))
            .build()
            .unwrap();
        let server = tokio::spawn(async move {
            for (expected, status, body, delay) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut bytes = [0; 1024];
                    let count = socket.read(&mut bytes).await.unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&bytes[..count]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                assert!(String::from_utf8_lossy(&request).starts_with(expected));
                if expected.starts_with("POST") {
                    assert!(
                        saved.load(std::sync::atomic::Ordering::SeqCst) > 0,
                        "cached balances must be saved before requesting provider updates"
                    );
                }
                // Send headers first so the timeout test also covers a stalled body.
                socket.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
                tokio::time::sleep(delay).await;
                let _ = socket.write_all(body.as_bytes()).await;
            }
        });
        (client, server)
    }

    fn akahu_response(bank_value: f64, bank_time: &str, sharesies_time: &str) -> String {
        serde_json::json!({"success":true,"items":[
            {"_id":"bank","name":"Bank","status":"ACTIVE","balance":{"current":bank_value,"currency":"NZD"},"refreshed":{"balance":bank_time}},
            {"_id":"sharesies","name":"Sharesies","status":"ACTIVE","balance":{"current":100,"currency":"NZD"},"refreshed":{"balance":sharesies_time}}
        ]}).to_string()
    }

    #[tokio::test]
    async fn akahu_pipeline_saves_cache_before_refresh_and_partial_updates() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let saved = Arc::new(AtomicUsize::new(0));
        let old = (Utc::now() - Duration::days(1)).to_rfc3339();
        let recent = Utc::now().to_rfc3339();
        let no_delay = std::time::Duration::ZERO;
        let (client, server) = akahu_test_server(
            vec![
                (
                    "GET /accounts ",
                    200,
                    akahu_response(100.0, &old, &old),
                    no_delay,
                ),
                (
                    "POST /refresh ",
                    200,
                    r#"{"success":true}"#.into(),
                    no_delay,
                ),
                (
                    "GET /accounts ",
                    200,
                    akahu_response(200.0, &recent, &old),
                    no_delay,
                ),
                (
                    "GET /accounts ",
                    200,
                    akahu_response(200.0, &recent, &recent),
                    no_delay,
                ),
            ],
            saved.clone(),
        )
        .await;
        let db = test_db();
        let mut observed = Vec::new();
        let (phase, _) = run_akahu_refresh(
            &client,
            AkahuRefreshPolicy {
                poll_for: std::time::Duration::from_secs(2),
                poll_interval: std::time::Duration::from_millis(1),
            },
            |accounts| {
                persist_akahu_accounts(&db, accounts, Utc::now())?;
                observed.push((
                    accounts[0].balance.as_ref().unwrap().current,
                    balance_freshness_issues(accounts, Utc::now(), Duration::minutes(65)).len(),
                ));
                saved.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            || Ok(true),
            |_| {},
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(phase, AkahuRefreshPhase::Complete);
        assert_eq!(
            observed,
            vec![(Some(100.0), 2), (Some(200.0), 1), (Some(200.0), 0)]
        );
        let count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM account_values WHERE account_id = 'bank'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn akahu_pipeline_surfaces_api_error_after_saving_cache() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let saved = Arc::new(AtomicUsize::new(0));
        let old = (Utc::now() - Duration::days(1)).to_rfc3339();
        let (client, server) = akahu_test_server(
            vec![
                (
                    "GET /accounts ",
                    200,
                    akahu_response(100.0, &old, &old),
                    std::time::Duration::ZERO,
                ),
                (
                    "POST /refresh ",
                    403,
                    r#"{"success":false}"#.into(),
                    std::time::Duration::ZERO,
                ),
            ],
            saved.clone(),
        )
        .await;
        let error = run_akahu_refresh(
            &client,
            AkahuRefreshPolicy::default(),
            |_| {
                saved.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            || Ok(true),
            |_| {},
        )
        .await
        .unwrap_err();
        server.await.unwrap();
        assert_eq!(saved.load(Ordering::SeqCst), 1);
        assert!(error.contains("Available balances were saved") && error.contains("HTTP 403"));
    }

    #[tokio::test]
    async fn akahu_http_timeout_bounds_a_stalled_response_body() {
        let (client, server) = akahu_test_server(
            vec![(
                "GET /accounts ",
                200,
                r#"{"success":true,"items":[]}"#.into(),
                std::time::Duration::from_secs(1),
            )],
            Arc::default(),
        )
        .await;
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), client.accounts())
            .await
            .unwrap();
        assert_eq!(result.unwrap_err(), "Akahu request timed out");
        server.abort();
    }

    #[tokio::test]
    async fn akahu_background_deadline_reports_older_balances_without_a_timeout_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let saved = Arc::new(AtomicUsize::new(0));
        let old = (Utc::now() - Duration::days(1)).to_rfc3339();
        let (client, server) = akahu_test_server(
            vec![
                (
                    "GET /accounts ",
                    200,
                    akahu_response(100.0, &old, &old),
                    std::time::Duration::ZERO,
                ),
                (
                    "POST /refresh ",
                    200,
                    r#"{"success":true}"#.into(),
                    std::time::Duration::ZERO,
                ),
            ],
            saved.clone(),
        )
        .await;
        let (phase, message) = run_akahu_refresh(
            &client,
            AkahuRefreshPolicy {
                poll_for: std::time::Duration::ZERO,
                poll_interval: std::time::Duration::from_secs(10),
            },
            |_| {
                saved.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            || Ok(true),
            |_| {},
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(phase, AkahuRefreshPhase::Warning);
        assert!(message.contains("older or unknown source times"));
        assert!(!message.contains("timed out"));
    }

    #[test]
    fn akahu_cached_balances_save_independently_with_source_times() {
        let db = test_db();
        let now = DateTime::parse_from_rfc3339("2026-11-12T04:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut accounts = vec![
            akahu_account(
                "Sharesies",
                Some("ACTIVE"),
                Some("NZD"),
                Some("2026-11-11T04:00:00Z"),
            ),
            akahu_account(
                "Bank",
                Some("ACTIVE"),
                Some("NZD"),
                Some("2026-11-12T03:50:00Z"),
            ),
        ];
        assert_eq!(persist_akahu_accounts(&db, &accounts, now).unwrap(), 2);
        let source = account_freshness(&db, "account-sharesies")
            .unwrap()
            .unwrap();
        assert_eq!(
            source.source_updated_at.as_deref(),
            Some("2026-11-11T04:00:00+00:00")
        );
        assert_eq!(
            source.downloaded_at.as_deref(),
            Some("2026-11-12T04:00:00+00:00")
        );
        accounts[1].balance.as_mut().unwrap().current = Some(200.0);
        accounts[1].refreshed.as_mut().unwrap().balance = Some("2026-11-12T04:01:00Z".into());
        persist_akahu_accounts(&db, &accounts, now + Duration::minutes(2)).unwrap();
        let (count, balance): (i64, f64) = db.query_row("SELECT COUNT(*), MAX(balance) FROM account_values WHERE account_id = 'account-bank'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((count, balance), (1, 200.0));
        assert_eq!(
            balance_freshness_issues(&accounts, now, Duration::minutes(65)).len(),
            1
        );
        // A late cached response must not roll a newly downloaded balance back.
        accounts[1].balance.as_mut().unwrap().current = Some(50.0);
        accounts[1].refreshed.as_mut().unwrap().balance = Some("2026-11-12T03:50:00Z".into());
        persist_akahu_accounts(&db, &accounts, now + Duration::minutes(3)).unwrap();
        assert_eq!(
            query_accounts_summary(&db, false)
                .unwrap()
                .iter()
                .find(|a| a.account.id == "account-bank")
                .unwrap()
                .latest_balance,
            Some(200.0)
        );
    }

    #[test]
    fn akahu_missing_and_inactive_balances_preserve_history() {
        let db = test_db();
        let now = Utc::now();
        let mut accounts = vec![akahu_account(
            "Bank",
            Some("ACTIVE"),
            Some("NZD"),
            Some(&now.to_rfc3339()),
        )];
        persist_akahu_accounts(&db, &accounts, now).unwrap();
        accounts[0].balance.as_mut().unwrap().current = None;
        persist_akahu_accounts(&db, &accounts, now + Duration::days(1)).unwrap();
        accounts[0].balance.as_mut().unwrap().current = Some(0.0);
        accounts[0].status = Some("INACTIVE".into());
        persist_akahu_accounts(&db, &accounts, now + Duration::days(1)).unwrap();
        let (count, balance): (i64, f64) = db.query_row("SELECT COUNT(*), MAX(balance) FROM account_values WHERE account_id = 'account-bank'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((count, balance), (1, 100.0));
        assert_eq!(
            account_freshness(&db, "account-bank")
                .unwrap()
                .unwrap()
                .status,
            "INACTIVE"
        );
    }

    #[test]
    fn manual_akahu_balance_holds_until_a_new_source_update() {
        let db = test_db();
        // Use local noon to make the same-day assertions timezone independent.
        let today = Local::now().date_naive();
        let now = today
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .single()
            .unwrap()
            .with_timezone(&Utc);
        let source = now - Duration::days(1);
        let mut account = akahu_account(
            "Bank",
            Some("ACTIVE"),
            Some("NZD"),
            Some(&source.to_rfc3339()),
        );
        persist_akahu_accounts(&db, std::slice::from_ref(&account), now).unwrap();
        save_manual_balance(&db, &account.id, 175.0, &today.to_string()).unwrap();
        save_manual_balance(&db, &account.id, 180.0, &today.to_string()).unwrap();

        assert_eq!(
            persist_akahu_accounts(&db, std::slice::from_ref(&account), now + Duration::days(1))
                .unwrap(),
            0
        );
        let summaries = query_accounts_summary(&db, false).unwrap();
        let bank = summaries
            .iter()
            .find(|a| a.account.id == account.id)
            .unwrap();
        assert!(!bank.account.is_manual);
        assert_eq!(bank.latest_balance, Some(180.0));
        let total = summaries
            .iter()
            .find(|a| a.account.id == "__total__")
            .unwrap();
        assert_eq!(total.latest_balance, Some(180.0));

        account.balance.as_mut().unwrap().current = Some(205.0);
        account.refreshed.as_mut().unwrap().balance = Some(now.to_rfc3339());
        persist_akahu_accounts(&db, std::slice::from_ref(&account), now + Duration::days(1))
            .unwrap();
        let values = query_account_values(&db, &account.id, false).unwrap();
        assert_eq!(
            values.iter().map(|v| v.balance).collect::<Vec<_>>(),
            [180.0, 205.0]
        );
        let summaries = query_accounts_summary(&db, false).unwrap();
        let total = summaries
            .iter()
            .find(|a| a.account.id == "__total__")
            .unwrap();
        assert_eq!(total.latest_balance, Some(205.0));
    }

    #[test]
    fn undated_akahu_balance_is_compared_with_the_pre_manual_value() {
        let db = test_db();
        let now = Utc::now();
        let today = now.with_timezone(&Local).format("%Y-%m-%d").to_string();
        let mut account = akahu_account("Bank", Some("ACTIVE"), Some("NZD"), None);
        persist_akahu_accounts(&db, std::slice::from_ref(&account), now).unwrap();
        save_manual_balance(&db, &account.id, 175.0, &today).unwrap();
        save_manual_balance(&db, &account.id, 180.0, &today).unwrap();
        assert_eq!(
            persist_akahu_accounts(&db, std::slice::from_ref(&account), now).unwrap(),
            0
        );

        account.balance.as_mut().unwrap().current = Some(210.0);
        assert_eq!(
            persist_akahu_accounts(&db, std::slice::from_ref(&account), now).unwrap(),
            1
        );
        let values = query_account_values(&db, &account.id, false).unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].balance, 210.0);
    }

    #[test]
    fn akahu_refresh_rest_period_does_not_block_cached_downloads() {
        let db = test_db();
        let now = Utc::now();
        assert!(reserve_akahu_refresh(&db, now).unwrap());
        assert!(!reserve_akahu_refresh(&db, now + Duration::minutes(59)).unwrap());
        assert!(reserve_akahu_refresh(&db, now + Duration::hours(1)).unwrap());
    }

    fn akahu_account(
        name: &str,
        status: Option<&str>,
        currency: Option<&str>,
        balance_refreshed_at: Option<&str>,
    ) -> AkahuAccount {
        AkahuAccount {
            id: format!("account-{}", name.to_lowercase().replace(' ', "-")),
            name: name.to_string(),
            account_type: Some("CHECKING".to_string()),
            status: status.map(str::to_string),
            connection: None,
            balance: Some(AkahuBalance {
                current: Some(100.0),
                currency: currency.map(str::to_string),
            }),
            refreshed: Some(AkahuRefreshed {
                balance: balance_refreshed_at.map(str::to_string),
            }),
        }
    }

    fn test_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn);
        conn.execute(
            "INSERT INTO accounts (id, name, type, institution, currency, is_manual, is_ignored)
             VALUES ('account-1', 'Test', '', '', 'NZD', 1, 0)",
            [],
        )
        .unwrap();
        conn
    }

    fn liability_account(
        interest_rate: Option<f64>,
        repayment_amount: Option<f64>,
        frequency: Option<u32>,
        unit: Option<&str>,
        next_date: Option<&str>,
    ) -> Account {
        Account {
            id: "liability-1".into(),
            name: "Test Liability".into(),
            account_type: "LOAN".into(),
            institution: "Test Bank".into(),
            currency: "NZD".into(),
            is_manual: false,
            is_ignored: false,
            interest_rate,
            repayment_amount,
            repayment_frequency: frequency,
            repayment_frequency_unit: unit.map(str::to_string),
            is_floating: false,
            rate_expiry: Some("2026-12-31".into()),
            initial_next_repayment_date: next_date.map(str::to_string),
        }
    }

    fn provider_assets_db() -> Connection {
        let db = test_db();
        db.execute_batch("INSERT INTO accounts(id,name,currency) VALUES
            ('new','New provider','NZD'),('old','Old provider','NZD'),('third','Third provider','NZD'),
            ('loan','Loan','NZD'),('foreign','Foreign','USD');
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES
            ('old',100,'2026-01-01'),('old',110,'2026-02-01'),('new',0,'2026-02-01'),
            ('old',0,'2026-03-01'),('new',114,'2026-03-01'),('new',115,'2026-03-01'),
            ('new',120,'2026-04-01'),('third',50,'2026-01-01'),('loan',-10,'2026-01-01'),('foreign',10,'2026-01-01');
            INSERT INTO settings(key,value) VALUES('retired_account:old','true');").unwrap();
        db
    }

    #[test]
    #[ignore = "manual timing comparison with synthetic history"]
    fn dashboard_read_benchmark() {
        let db = test_db();
        db.execute_batch(
            "DELETE FROM accounts;
            WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<39)
            INSERT INTO accounts(id,name) SELECT 'a'||i,'Synthetic '||i FROM ids;
            INSERT INTO accounts(id,name) VALUES('__total__','Total');
            WITH RECURSIVE days(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM days WHERE n<1824)
            INSERT INTO account_values(account_id,balance,recorded_date)
            SELECT id,n%97,date('2020-01-01','+'||n||' days') FROM days CROSS JOIN accounts;",
        )
        .unwrap();
        let today = NaiveDate::from_ymd_opt(2024, 12, 30).unwrap();
        let mut timings = [vec![], vec![]];
        for _ in 0..7 {
            let start = std::time::Instant::now();
            let old = query_display_summaries(&db, false).unwrap();
            for item in &old {
                let values = query_account_values(&db, &item.account.id, true).unwrap();
                std::hint::black_box(changes_from_values(&values, today));
            }
            timings[0].push(start.elapsed());
            let start = std::time::Instant::now();
            let data = query_dashboard(&db, today).unwrap();
            timings[1].push(start.elapsed());
            assert_eq!(data.changes.len(), 40);
            assert_eq!(data.trend.len(), 1825);
        }
        for times in &mut timings {
            times.sort();
        }
        println!(
            "Median full histories vs dashboard (both indexed): {:?} vs {:?}",
            timings[0][3], timings[1][3]
        );
    }

    #[test]
    fn dashboard_matches_history_for_sparse_duplicate_and_linked_values() {
        let db = provider_assets_db();
        recompute_total(&db, "2026-04-01").unwrap();
        db.execute_batch(
            "UPDATE accounts SET is_ignored=1 WHERE id='foreign';
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES
            ('account-1',12,'2026-02-01'),('account-1',0,'2026-02-01'),('account-1',7,'2026-05-01'),
            ('__total__',91,'2026-01-02'),('__total__',92,'2026-01-02');",
        )
        .unwrap();
        set_linked_assets_in_db(&db, "new", &["old".into()]).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        let data = query_dashboard(&db, today).unwrap();
        assert_eq!(data.trend[0].balance, 92.);
        assert!(!data.changes.contains_key("foreign"));
        assert!(!data.changes.contains_key("old"));
        assert!(data
            .accounts
            .iter()
            .any(|a| a.account.id == "old" && a.is_retired));
        assert_eq!(data.changes["new"][5].change_amount, Some(20.));
        assert_eq!(data.changes["account-1"][5].previous_balance, Some(0.));
        for (id, changes) in data.changes {
            let history = query_account_values(&db, &id, true).unwrap();
            assert_eq!(
                serde_json::to_value(changes).unwrap(),
                serde_json::to_value(changes_from_values(&history, today)).unwrap(),
                "{id}"
            );
        }
    }

    #[test]
    fn linked_assets_continue_provider_history_and_leave_totals_untouched() {
        let db = provider_assets_db();
        recompute_total(&db, "2026-04-01").unwrap();
        let raw_before = serde_json::to_value(query_accounts_summary(&db, false).unwrap()).unwrap();
        let total_before = query_account_values(&db, "__total__", false).unwrap();
        set_linked_assets_in_db(&db, "new", &["old".into()]).unwrap();
        let history = query_account_history(&db, "new", true).unwrap();
        assert_eq!(
            history.values.iter().map(|v| v.balance).collect::<Vec<_>>(),
            vec![100.0, 110.0, 115.0, 120.0]
        );
        assert_eq!(history.current_balance, Some(120.0));
        assert_eq!(history.previous_balance, Some(115.0));
        assert_eq!(history.min_balance, Some(100.0));
        assert_eq!(history.min_balance_date.as_deref(), Some("2026-01-01"));
        assert_eq!(history.max_balance, Some(120.0));
        assert!(history.asset_links.unwrap().linked_assets[0].is_retired);
        let individual = query_account_history(&db, "new", false).unwrap();
        assert_eq!(individual.values.len(), 3);
        assert_eq!(individual.min_balance, Some(0.0));
        let changes = changes_from_values(
            &history.values,
            NaiveDate::from_ymd_opt(2026, 4, 1).unwrap(),
        );
        assert_eq!(changes[0].previous_balance, Some(115.0));
        assert_eq!(changes[0].change_amount, Some(5.0));
        assert_eq!(changes[1].change_amount, Some(20.0));
        assert_eq!(changes[2].change_amount, None);
        assert_eq!(changes.last().unwrap().change_percent, Some(20.0));
        let summaries = query_display_summaries(&db, false).unwrap();
        let new = summaries.iter().find(|a| a.account.id == "new").unwrap();
        assert_eq!(
            new.combined.as_ref().unwrap().latest_balance,
            history.current_balance
        );
        assert_eq!(new.combined.as_ref().unwrap().account_count, 2);
        assert_eq!(
            serde_json::to_value(query_accounts_summary(&db, false).unwrap()).unwrap(),
            raw_before
        );
        assert_eq!(
            serde_json::to_value(query_account_values(&db, "__total__", true).unwrap()).unwrap(),
            serde_json::to_value(total_before).unwrap()
        );
    }

    #[test]
    fn linked_assets_carry_forward_only_observed_values_and_preserve_unknowns() {
        let db = provider_assets_db();
        set_linked_assets_in_db(&db, "new", &["old".into(), "third".into()]).unwrap();
        db.execute("UPDATE accounts SET is_ignored=1 WHERE id='old'", [])
            .unwrap();
        let history = query_account_history(&db, "new", true).unwrap();
        assert_eq!(history.current_balance, Some(170.0));
        assert_eq!(history.values[1].balance, 160.0); // third carries forward
        assert!(history
            .asset_links
            .unwrap()
            .linked_assets
            .iter()
            .any(|a| a.id == "old" && a.is_ignored));
        db.execute("DELETE FROM account_values WHERE account_id='third'", [])
            .unwrap();
        let missing = query_account_history(&db, "new", true).unwrap();
        assert_eq!(missing.current_balance, None);
        assert!(missing.values.is_empty());
        assert_eq!(
            query_account_history(&db, "new", false)
                .unwrap()
                .current_balance,
            Some(120.0)
        );
        // Existing links can be removed even after a valuation disappears.
        set_linked_assets_in_db(&db, "new", &["old".into()]).unwrap();
        assert_eq!(
            query_account_history(&db, "new", true)
                .unwrap()
                .current_balance,
            Some(120.0)
        );
    }

    #[test]
    fn linked_asset_validation_is_atomic_and_rejects_cycles_and_shared_members() {
        let db = provider_assets_db();
        set_linked_assets_in_db(&db, "new", &["old".into()]).unwrap();
        for invalid in [
            vec!["new"],
            vec!["loan"],
            vec!["foreign"],
            vec!["__total__"],
            vec!["missing"],
            vec!["old", "old"],
            vec!["third", "loan"],
        ] {
            let ids = invalid.into_iter().map(String::from).collect::<Vec<_>>();
            assert!(set_linked_assets_in_db(&db, "new", &ids).is_err());
            assert_eq!(
                asset_parent_links(&db)
                    .unwrap()
                    .get("old")
                    .map(String::as_str),
                Some("new")
            );
            assert!(!asset_parent_links(&db).unwrap().contains_key("third"));
        }
        assert!(set_linked_assets_in_db(&db, "old", &["new".into()]).is_err());
        assert!(set_linked_assets_in_db(&db, "third", &["new".into()]).is_err());
        assert!(set_linked_assets_in_db(&db, "third", &["old".into()]).is_err());
        assert!(set_linked_assets_in_db(&db, "__total__", &[]).is_err());
        set_linked_assets_in_db(&db, "new", &[]).unwrap();
        assert_eq!(
            snapshot_setting(&db, "asset_parent:old").as_deref(),
            Some("")
        );
        set_linked_assets_in_db(&db, "third", &["old".into()]).unwrap();
        assert_eq!(
            query_account_history(&db, "old", true)
                .unwrap()
                .asset_links
                .unwrap()
                .primary_asset
                .unwrap()
                .id,
            "third"
        );
    }

    #[test]
    fn combined_equity_includes_each_members_debts_but_edits_remain_individual() {
        let db = provider_assets_db();
        db.execute_batch("INSERT INTO accounts(id,name,currency) VALUES('loan2','Other loan','NZD');
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES('loan2',-20,'2026-04-01');").unwrap();
        set_asset_liabilities_in_db(&db, "new", &["loan".into()]).unwrap();
        set_asset_liabilities_in_db(&db, "old", &["loan2".into()]).unwrap();
        set_linked_assets_in_db(&db, "new", &["old".into()]).unwrap();
        let history = query_account_history(&db, "new", true).unwrap();
        let combined = history.combined_financing.unwrap();
        assert_eq!(combined.linked_liabilities.len(), 2);
        assert_eq!(combined.total_debt, Some(30.0));
        assert_eq!(combined.equity_amount, Some(90.0));
        assert_eq!(combined.equity_percent, Some(75.0));
        assert_eq!(history.asset_financing.unwrap().linked_liabilities.len(), 1);
        let individual = query_account_history(&db, "new", false).unwrap();
        assert!(individual.combined_financing.is_none());
        assert_eq!(
            individual.asset_financing.unwrap().equity_amount,
            Some(110.0)
        );
        db.execute("DELETE FROM account_values WHERE account_id='loan2'", [])
            .unwrap();
        assert_eq!(
            query_account_history(&db, "new", true)
                .unwrap()
                .combined_financing
                .unwrap()
                .equity_amount,
            None
        );
    }

    #[test]
    fn asset_linked_history_keeps_zero_baselines_and_negative_changes_honest() {
        let db = provider_assets_db();
        set_linked_assets_in_db(&db, "new", &["old".into()]).unwrap();
        upsert_daily_account_value(&db, "old", 0.0, "2026-01-01").unwrap();
        let zero = changes_from_values(
            &query_account_values(&db, "new", true).unwrap(),
            NaiveDate::from_ymd_opt(2026, 4, 1).unwrap(),
        );
        assert_eq!(zero.last().unwrap().change_percent, None);
        assert_eq!(zero.last().unwrap().change_amount, Some(120.0));
        upsert_daily_account_value(&db, "new", -5.0, "2026-04-01").unwrap();
        assert_eq!(
            query_account_history(&db, "new", true)
                .unwrap()
                .current_balance,
            Some(-5.0)
        );
        set_linked_assets_in_db(&db, "new", &[]).unwrap();
    }

    fn equity_db() -> Connection {
        let db = test_db();
        db.execute_batch(
            "INSERT INTO accounts (id, name, currency) VALUES
            ('house', 'House', 'NZD'), ('other-house', 'Other house', 'NZD'),
            ('mortgage-a', 'Mortgage A', 'NZD'), ('mortgage-b', 'Mortgage B', 'NZD'),
            ('no-value', 'No value', 'NZD'), ('foreign-loan', 'Foreign loan', 'USD');
            INSERT INTO account_values (account_id, balance, recorded_date) VALUES
            ('house', 1000000, '2026-10-10'), ('other-house', 800000, '2026-10-10'),
            ('mortgage-a', -500000, '2026-10-10'), ('mortgage-b', -100000, '2026-10-10'),
            ('foreign-loan', -5000, '2026-10-10'),
            ('mortgage-a', -700000, '2026-09-01');",
        )
        .unwrap();
        db
    }

    fn link_mortgages(db: &Connection) {
        set_asset_liabilities_in_db(db, "house", &["mortgage-a".into(), "mortgage-b".into()])
            .unwrap();
    }

    #[test]
    fn equity_combines_latest_debts_without_changing_values_or_totals() {
        let db = equity_db();
        recompute_total(&db, "2026-10-10").unwrap();
        let before = serde_json::to_value(query_accounts_summary(&db, false).unwrap()).unwrap();
        link_mortgages(&db);
        let equity = query_asset_financing(&db, "house", Some(1000000.0))
            .unwrap()
            .unwrap();
        assert_eq!(equity.linked_liabilities.len(), 2);
        assert_eq!(equity.total_debt, Some(600000.0));
        assert_eq!(equity.equity_amount, Some(400000.0));
        assert_eq!(equity.equity_percent, Some(40.0));
        assert_eq!(
            equity.linked_liabilities[0].recorded_date.as_deref(),
            Some("2026-10-10")
        );
        assert_eq!(
            before,
            serde_json::to_value(query_accounts_summary(&db, false).unwrap()).unwrap()
        );
        assert!(query_asset_financing(&db, "__total__", Some(100.0))
            .unwrap()
            .is_none());
        assert!(query_asset_financing(&db, "mortgage-a", Some(-500000.0))
            .unwrap()
            .is_none());
    }

    #[test]
    fn equity_supports_negative_zero_and_missing_asset_values() {
        let db = equity_db();
        link_mortgages(&db);
        let equity = query_asset_financing(&db, "house", Some(400000.0))
            .unwrap()
            .unwrap();
        assert_eq!(equity.equity_amount, Some(-200000.0));
        assert_eq!(equity.equity_percent, Some(-50.0));
        let zero = query_asset_financing(&db, "house", Some(0.0))
            .unwrap()
            .unwrap();
        assert_eq!(zero.equity_amount, Some(-600000.0));
        assert_eq!(zero.equity_percent, None);
        let missing = query_asset_financing(&db, "house", None).unwrap().unwrap();
        assert_eq!(missing.total_debt, Some(600000.0));
        assert_eq!(missing.equity_amount, None);
        assert_eq!(missing.equity_percent, None);
        db.execute("DELETE FROM account_values WHERE account_id='house'", [])
            .unwrap();
        set_asset_liabilities_in_db(&db, "house", &[]).unwrap();
    }

    #[test]
    fn equity_keeps_paid_retired_and_ignored_links_and_handles_missing_debt() {
        let db = equity_db();
        link_mortgages(&db);
        set_account_retired_in_db(&db, "mortgage-a", true).unwrap();
        db.execute("UPDATE accounts SET is_ignored=1 WHERE id='mortgage-b'", [])
            .unwrap();
        let equity = query_asset_financing(&db, "house", Some(1000000.0))
            .unwrap()
            .unwrap();
        assert_eq!(equity.total_debt, Some(600000.0));
        assert!(equity.linked_liabilities[0].is_retired);
        assert!(equity.linked_liabilities[1].is_ignored);
        db.execute_batch(
            "INSERT INTO account_values (account_id, balance, recorded_date) VALUES
            ('mortgage-a', 0, '2026-10-11'), ('mortgage-b', 50, '2026-10-11');",
        )
        .unwrap();
        link_mortgages(&db); // Retaining a paid-off or credit balance is allowed.
        let paid = query_asset_financing(&db, "house", Some(1000000.0))
            .unwrap()
            .unwrap();
        assert_eq!(paid.linked_liabilities.len(), 2);
        assert_eq!(paid.equity_amount, Some(1000000.0));
        assert_eq!(paid.equity_percent, Some(100.0));
        db.execute(
            "DELETE FROM account_values WHERE account_id='mortgage-a'",
            [],
        )
        .unwrap();
        let missing = query_asset_financing(&db, "house", Some(1000000.0))
            .unwrap()
            .unwrap();
        assert_eq!(missing.total_debt, None);
        assert_eq!(missing.equity_amount, None);
    }

    #[test]
    fn liability_assignments_validate_atomically_and_unlink_reversibly() {
        let db = equity_db();
        link_mortgages(&db);
        let original = liability_asset_links(&db).unwrap();
        for invalid in [
            "house",
            "__total__",
            "no-value",
            "foreign-loan",
            "missing",
            "other-house",
        ] {
            assert!(set_asset_liabilities_in_db(
                &db,
                "house",
                &["mortgage-a".into(), invalid.into()]
            )
            .is_err());
            assert_eq!(liability_asset_links(&db).unwrap(), original);
        }
        assert!(set_asset_liabilities_in_db(
            &db,
            "house",
            &["mortgage-a".into(), "mortgage-a".into()]
        )
        .is_err());
        assert!(set_asset_liabilities_in_db(&db, "other-house", &["mortgage-a".into()]).is_err());
        assert!(set_asset_liabilities_in_db(&db, "mortgage-a", &["mortgage-b".into()]).is_err());
        assert!(set_asset_liabilities_in_db(&db, "__total__", &[]).is_err());
        assert!(set_asset_liabilities_in_db(&db, "missing", &[]).is_err());
        assert_eq!(liability_asset_links(&db).unwrap(), original);
        set_asset_liabilities_in_db(&db, "house", &[]).unwrap();
        let empty = query_asset_financing(&db, "house", Some(1000000.0))
            .unwrap()
            .unwrap();
        assert!(empty.linked_liabilities.is_empty());
        assert_eq!(empty.equity_amount, None);
        assert_eq!(empty.available_liabilities.len(), 2);
        assert_eq!(
            db.query_row(
                "SELECT value FROM settings WHERE key='liability_asset:mortgage-a'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            ""
        );
        set_asset_liabilities_in_db(&db, "other-house", &["mortgage-a".into()]).unwrap();
        let reassigned = query_asset_financing(&db, "other-house", Some(800000.0))
            .unwrap()
            .unwrap();
        assert_eq!(reassigned.equity_amount, Some(300000.0));
    }

    #[test]
    fn retirement_preserves_history_and_virtual_progress_and_is_reversible() {
        let conn = test_db();
        conn.execute_batch(
            "INSERT INTO account_values (account_id, balance, recorded_date)
            VALUES ('account-1', 100, '2026-08-01'), ('account-1', 150, '2026-08-02');",
        )
        .unwrap();
        recompute_total(&conn, "2026-08-02").unwrap();
        set_account_retired_in_db(&conn, "account-1", true).unwrap();
        // A later refresh must still include the retired account.
        recompute_total(&conn, "2026-08-03").unwrap();
        let summaries = query_accounts_summary(&conn, false).unwrap();
        let retired = summaries
            .iter()
            .find(|s| s.account.id == "account-1")
            .unwrap();
        assert!(retired.is_retired);
        assert_eq!(retired.latest_balance, Some(150.0));
        assert_eq!(retired.previous_balance, Some(100.0));
        assert_eq!(
            summaries
                .iter()
                .find(|s| s.account.id == "__total__")
                .unwrap()
                .latest_balance,
            Some(150.0)
        );
        let old_total: f64 = conn.query_row("SELECT balance FROM account_values WHERE account_id = '__total__' AND recorded_date = '2026-08-02'", [], |r| r.get(0)).unwrap();
        assert_eq!(old_total, 150.0);
        assert!(query_accounts_summary(&conn, true).unwrap().is_empty());
        set_account_retired_in_db(&conn, "account-1", false).unwrap();
        assert!(
            !query_accounts_summary(&conn, false)
                .unwrap()
                .iter()
                .find(|s| s.account.id == "account-1")
                .unwrap()
                .is_retired
        );
        assert!(set_account_retired_in_db(&conn, "__total__", true).is_err());
        assert!(set_account_retired_in_db(&conn, "missing", true).is_err());
        conn.execute(
            "UPDATE accounts SET is_ignored = 1 WHERE id = 'account-1'",
            [],
        )
        .unwrap();
        assert!(set_account_retired_in_db(&conn, "account-1", true).is_err());
    }

    #[test]
    fn other_accounts_summary_returns_only_ignored_real_accounts() {
        let conn = test_db();
        conn.execute_batch(
            "INSERT INTO accounts
                (id, name, type, institution, currency, is_manual, is_ignored)
             VALUES ('ignored-1', 'Archived Savings', 'SAVINGS', 'Test Bank', 'NZD', 0, 1);
             INSERT INTO account_values (account_id, balance, recorded_date)
             VALUES
                ('ignored-1', 100, '2026-08-20'),
                ('ignored-1', 125, '2026-08-21');
             UPDATE accounts SET is_ignored = 1 WHERE id = '__total__';",
        )
        .unwrap();

        let summaries = query_accounts_summary(&conn, true).unwrap();

        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].account.id, "ignored-1");
        assert_eq!(summaries[0].latest_balance, Some(125.0));
        assert_eq!(summaries[0].previous_balance, Some(100.0));
        assert_eq!(summaries[0].latest_date.as_deref(), Some("2026-08-21"));
    }

    #[test]
    fn liability_schema_migration_adds_nullable_fields_to_existing_accounts_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE accounts (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, type TEXT NOT NULL DEFAULT '',
                institution TEXT NOT NULL DEFAULT '', currency TEXT NOT NULL DEFAULT 'NZD',
                is_manual INTEGER NOT NULL DEFAULT 0, is_ignored INTEGER NOT NULL DEFAULT 0
             );",
        )
        .unwrap();

        init_db(&conn);
        let columns = {
            let mut stmt = conn.prepare("PRAGMA table_info(accounts)").unwrap();
            stmt.query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        for expected in [
            "interest_rate",
            "repayment_amount",
            "repayment_frequency",
            "repayment_frequency_unit",
            "rate_expiry",
            "initial_next_repayment_date",
        ] {
            assert!(columns.iter().any(|column| column == expected));
        }
    }

    #[test]
    fn next_repayment_advances_from_anchor_without_month_end_drift() {
        let anchor = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        assert_eq!(
            current_next_repayment_date(anchor, 1, "months", today),
            NaiveDate::from_ymd_opt(2026, 3, 31)
        );
    }

    #[test]
    fn zero_interest_payoff_date_counts_from_next_scheduled_payment() {
        let account = liability_account(
            Some(0.0),
            Some(250.0),
            Some(1),
            Some("months"),
            Some("2026-08-20"),
        );
        let result = calculate_repayment_dates(
            &account,
            Some(-1_000.0),
            NaiveDate::from_ymd_opt(2026, 8, 13).unwrap(),
        );
        assert_eq!(result.0.as_deref(), Some("2026-08-20"));
        assert_eq!(result.1.as_deref(), Some("2026-11-20"));
        assert_eq!(result.2, None);
    }

    #[test]
    fn payoff_estimate_uses_current_rate_after_rate_expiry() {
        let account = liability_account(
            Some(12.0),
            Some(100.0),
            Some(1),
            Some("months"),
            Some("2027-01-20"),
        );
        let result = calculate_repayment_dates(
            &account,
            Some(-1_000.0),
            NaiveDate::from_ymd_opt(2027, 1, 13).unwrap(),
        );
        assert_eq!(result.0.as_deref(), Some("2027-01-20"));
        assert!(result.1.is_some());
        assert_eq!(result.2, None);
    }

    #[test]
    fn payoff_estimate_rejects_negative_amortization() {
        let account = liability_account(
            Some(12.0),
            Some(5.0),
            Some(1),
            Some("months"),
            Some("2026-08-20"),
        );
        let result = calculate_repayment_dates(
            &account,
            Some(-1_000.0),
            NaiveDate::from_ymd_opt(2026, 8, 13).unwrap(),
        );
        assert_eq!(result.0.as_deref(), Some("2026-08-20"));
        assert_eq!(result.1, None);
        assert_eq!(
            result.2.as_deref(),
            Some("The repayment does not cover the interest charged each period.")
        );
    }

    #[test]
    fn liabilities_total_dates_are_derived_from_included_accounts() {
        let conn = test_db();
        conn.execute_batch(
            "INSERT INTO accounts
                (id, name, interest_rate, repayment_amount, repayment_frequency,
                 repayment_frequency_unit, initial_next_repayment_date)
             VALUES
                ('loan-a', 'Monthly Loan', 0, 500, 1, 'months', '2026-08-20'),
                ('loan-b', 'Weekly Loan', 0, 200, 1, 'weeks', '2026-08-15'),
                ('ignored-loan', 'Ignored Loan', NULL, NULL, NULL, NULL, NULL);
             UPDATE accounts SET is_ignored = 1 WHERE id = 'ignored-loan';
             INSERT INTO account_values (account_id, balance, recorded_date)
             VALUES
                ('loan-a', -1000, '2026-08-13'),
                ('loan-b', -600, '2026-08-13'),
                ('ignored-loan', -900, '2026-08-13');",
        )
        .unwrap();

        let result = calculate_liabilities_total_repayment_dates(
            &conn,
            NaiveDate::from_ymd_opt(2026, 8, 13).unwrap(),
        )
        .unwrap();
        assert_eq!(result.0.as_deref(), Some("2026-08-15"));
        assert_eq!(result.1.as_deref(), Some("2026-09-20"));
        assert_eq!(result.2, None);

        conn.execute_batch(
            "INSERT INTO accounts (id, name) VALUES ('loan-c', 'Incomplete Loan');
             INSERT INTO account_values (account_id, balance, recorded_date)
             VALUES ('loan-c', -100, '2026-08-13');",
        )
        .unwrap();
        let incomplete = calculate_liabilities_total_repayment_dates(
            &conn,
            NaiveDate::from_ymd_opt(2026, 8, 13).unwrap(),
        )
        .unwrap();
        assert_eq!(incomplete.0.as_deref(), Some("2026-08-15"));
        assert_eq!(incomplete.1, None);
        assert_eq!(
            incomplete.2.as_deref(),
            Some("Complete valid repayment details for: Incomplete Loan.")
        );
    }

    #[test]
    fn conflict_merge_fills_missing_repayment_details() {
        let live_path =
            std::env::temp_dir().join(format!("my-finances-live-{}.db", uuid::Uuid::new_v4()));
        let conflict_path =
            std::env::temp_dir().join(format!("my-finances-conflict-{}.db", uuid::Uuid::new_v4()));
        {
            let live = Connection::open(&live_path).unwrap();
            init_db(&live);
            live.execute(
                "INSERT INTO accounts (id, name) VALUES ('loan-1', 'Loan')",
                [],
            )
            .unwrap();
        }
        {
            let conflict = Connection::open(&conflict_path).unwrap();
            init_db(&conflict);
            conflict
                .execute(
                    "INSERT INTO accounts
                        (id, name, interest_rate, repayment_amount, repayment_frequency,
                         repayment_frequency_unit, initial_next_repayment_date)
                     VALUES ('loan-1', 'Loan', 6.5, 500, 2, 'weeks', '2026-08-20')",
                    [],
                )
                .unwrap();
        }

        let live = Connection::open(&live_path).unwrap();
        merge_one_conflict(&live, &conflict_path).unwrap();
        let details: (f64, f64, u32, String, String) = live
            .query_row(
                "SELECT interest_rate, repayment_amount, repayment_frequency,
                        repayment_frequency_unit, initial_next_repayment_date
                 FROM accounts WHERE id = 'loan-1'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            details,
            (6.5, 500.0, 2, "weeks".into(), "2026-08-20".into())
        );

        drop(live);
        let _ = fs::remove_file(live_path);
        let _ = fs::remove_file(conflict_path);
    }

    #[test]
    fn conflict_merge_accepts_pre_repayment_schema() {
        let live_path =
            std::env::temp_dir().join(format!("my-finances-live-old-{}.db", uuid::Uuid::new_v4()));
        let conflict_path = std::env::temp_dir().join(format!(
            "my-finances-conflict-old-{}.db",
            uuid::Uuid::new_v4()
        ));
        {
            let live = Connection::open(&live_path).unwrap();
            init_db(&live);
        }
        {
            let conflict = Connection::open(&conflict_path).unwrap();
            conflict
                .execute_batch(
                    "CREATE TABLE accounts (
                        id TEXT PRIMARY KEY, name TEXT NOT NULL, type TEXT NOT NULL DEFAULT '',
                        institution TEXT NOT NULL DEFAULT '', currency TEXT NOT NULL DEFAULT 'NZD',
                        is_manual INTEGER NOT NULL DEFAULT 0, is_ignored INTEGER NOT NULL DEFAULT 0
                     );
                     CREATE TABLE account_values (
                        id INTEGER PRIMARY KEY AUTOINCREMENT, account_id TEXT NOT NULL,
                        balance REAL NOT NULL, recorded_date TEXT NOT NULL
                     );
                     CREATE TABLE fetch_log (id INTEGER PRIMARY KEY AUTOINCREMENT, fetched_at TEXT NOT NULL);
                     CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                     INSERT INTO accounts (id, name) VALUES ('old-account', 'Old Account');",
                )
                .unwrap();
        }

        let live = Connection::open(&live_path).unwrap();
        merge_one_conflict(&live, &conflict_path).unwrap();
        let name: String = live
            .query_row(
                "SELECT name FROM accounts WHERE id = 'old-account'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "Old Account");

        drop(live);
        let _ = fs::remove_file(live_path);
        let _ = fs::remove_file(conflict_path);
    }

    #[test]
    fn daily_value_upsert_replaces_same_day_value() {
        let conn = test_db();
        upsert_daily_account_value(&conn, "account-1", 10.0, "2026-07-12").unwrap();
        upsert_daily_account_value(&conn, "account-1", 20.0, "2026-07-12").unwrap();

        let (count, balance): (i64, f64) = conn
            .query_row(
                "SELECT COUNT(*), MAX(balance) FROM account_values
                 WHERE account_id = 'account-1' AND recorded_date = '2026-07-12'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(balance, 20.0);
    }

    #[test]
    fn previous_balance_uses_the_second_newest_stored_value() {
        let values = vec![
            AccountValue {
                id: 1,
                account_id: "account-1".into(),
                balance: 10.0,
                recorded_date: "2026-08-13".into(),
            },
            AccountValue {
                id: 2,
                account_id: "account-1".into(),
                balance: 20.0,
                recorded_date: "2026-08-14".into(),
            },
            AccountValue {
                id: 3,
                account_id: "account-1".into(),
                balance: 30.0,
                recorded_date: "2026-08-15".into(),
            },
        ];

        assert_eq!(previous_stored_balance(&values), Some(20.0));
        assert_eq!(previous_stored_balance(&values[..1]), None);
    }

    #[test]
    fn balance_freshness_accepts_recent_source_timestamp() {
        let now = DateTime::parse_from_rfc3339("2026-08-08T08:30:00+12:00")
            .unwrap()
            .with_timezone(&Utc);
        let accounts = vec![akahu_account(
            "Current Account",
            Some("ACTIVE"),
            Some("NZD"),
            Some("2026-08-08T07:30:00+12:00"),
        )];

        assert!(balance_freshness_issues(&accounts, now, Duration::minutes(65)).is_empty());
    }

    #[test]
    fn balance_freshness_rejects_stale_or_missing_source_timestamp() {
        let now = DateTime::parse_from_rfc3339("2026-08-08T08:30:00+12:00")
            .unwrap()
            .with_timezone(&Utc);
        let accounts = vec![
            akahu_account(
                "Stale Account",
                Some("ACTIVE"),
                Some("NZD"),
                Some("2026-08-07T20:00:00+12:00"),
            ),
            akahu_account("Missing Timestamp", Some("ACTIVE"), Some("NZD"), None),
        ];

        let issues = balance_freshness_issues(&accounts, now, Duration::minutes(65));
        assert_eq!(issues.len(), 2);
        assert!(issues[0].starts_with("Stale Account"));
        assert!(issues[1].starts_with("Missing Timestamp"));
    }

    #[test]
    fn balance_freshness_ignores_inactive_and_non_nzd_accounts() {
        let now = DateTime::parse_from_rfc3339("2026-08-08T08:30:00+12:00")
            .unwrap()
            .with_timezone(&Utc);
        let accounts = vec![
            akahu_account(
                "Inactive Account",
                Some("INACTIVE"),
                Some("NZD"),
                Some("2025-01-01T00:00:00+12:00"),
            ),
            akahu_account(
                "Foreign Account",
                Some("ACTIVE"),
                Some("USD"),
                Some("2025-01-01T00:00:00+12:00"),
            ),
        ];

        assert!(balance_freshness_issues(&accounts, now, Duration::minutes(65)).is_empty());
    }

    #[test]
    fn totals_use_latest_date_not_highest_insert_id() {
        let conn = test_db();
        // Simulate conflict merging: an older row is inserted after the current
        // row and therefore receives the larger auto-increment id.
        upsert_daily_account_value(&conn, "account-1", 200.0, "2026-07-12").unwrap();
        upsert_daily_account_value(&conn, "account-1", 100.0, "2026-01-01").unwrap();

        recompute_total(&conn, "2026-07-12").unwrap();
        let total: f64 = conn
            .query_row(
                "SELECT balance FROM account_values
                 WHERE account_id = '__total__' AND recorded_date = '2026-07-12'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(total, 200.0);
    }

    #[test]
    fn last_fetch_time_prefers_precise_setting_and_falls_back_to_fetch_date() {
        let conn = test_db();
        conn.execute(
            "INSERT INTO fetch_log (fetched_at) VALUES ('2026-07-12')",
            [],
        )
        .unwrap();
        assert_eq!(
            get_last_fetch_at(&conn).unwrap().as_deref(),
            Some("2026-07-12")
        );

        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('last_fetch_at', '2026-07-12T08:42:15+00:00')",
            [],
        )
        .unwrap();
        assert_eq!(
            get_last_fetch_at(&conn).unwrap().as_deref(),
            Some("2026-07-12T08:42:15+00:00")
        );

        conn.execute(
            "INSERT INTO fetch_log (fetched_at) VALUES ('2026-07-13')",
            [],
        )
        .unwrap();
        assert_eq!(
            get_last_fetch_at(&conn).unwrap().as_deref(),
            Some("2026-07-13")
        );
    }

    #[test]
    fn restore_validation_accepts_app_database_and_rejects_wrong_schema() {
        let valid_path =
            std::env::temp_dir().join(format!("my-finances-valid-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = Connection::open(&valid_path).unwrap();
            init_db(&conn);
        }
        assert!(validate_restored_db(&valid_path).is_ok());

        let invalid_path =
            std::env::temp_dir().join(format!("my-finances-invalid-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = Connection::open(&invalid_path).unwrap();
            conn.execute("CREATE TABLE unrelated (id INTEGER)", [])
                .unwrap();
        }
        assert!(validate_restored_db(&invalid_path).is_err());

        let _ = fs::remove_file(valid_path);
        let _ = fs::remove_file(invalid_path);
    }
}

// ---------------------------------------------------------------------------
// Read-only mobile snapshots. Financial logic stays in this file.
// ---------------------------------------------------------------------------
const MOBILE_SNAPSHOT_VERSION: &str = "1";
const MAX_SNAPSHOT_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Default, Serialize)]
struct SyncStatus {
    read_only: bool,
    has_cache: bool,
    message: String,
    error: Option<String>,
    last_sync_at: Option<String>,
    source_updated_at: Option<String>,
    published_at: Option<String>,
}

#[derive(Default)]
struct SyncState {
    #[cfg(target_os = "ios")]
    operation: Mutex<()>,
    status: Mutex<SyncStatus>,
}

#[tauri::command]
fn get_sync_status(state: State<'_, SyncState>) -> Result<SyncStatus, String> {
    state
        .status
        .lock()
        .map(|s| s.clone())
        .map_err(|e| e.to_string())
}

fn snapshot_setting(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .ok()
}

/// Read-only validation: never run migrations or execute schema-provided code.
fn validate_mobile_snapshot(path: &std::path::Path) -> Result<(), String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size == 0 || size > MAX_SNAPSHOT_BYTES {
        return Err("Snapshot is empty or exceeds the 128 MB limit".into());
    }
    let db = open_db_ro(path)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(|e| e.to_string())?;
    let objects: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type IN ('view','trigger')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if objects != 0 {
        return Err("Snapshot must not contain views or triggers".into());
    }
    let integrity: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if integrity != "ok" {
        return Err("Snapshot failed its integrity check".into());
    }
    for sql in [
        "SELECT id,name,type,institution,currency,is_manual,is_ignored,interest_rate,repayment_amount,repayment_frequency,repayment_frequency_unit,rate_expiry,initial_next_repayment_date FROM accounts LIMIT 0",
        "SELECT id,account_id,balance,recorded_date FROM account_values LIMIT 0",
        "SELECT id,fetched_at FROM fetch_log LIMIT 0",
        "SELECT key,value FROM settings LIMIT 0",
    ] { db.prepare(sql).map_err(|e| format!("Unsupported snapshot schema: {e}"))?; }
    if snapshot_setting(&db, "mobile_snapshot_version").as_deref() != Some(MOBILE_SNAPSHOT_VERSION)
    {
        return Err("Unsupported snapshot version. Update My Finances on both devices.".into());
    }
    // Exercise the actual summary decoder, not just column existence.
    query_accounts_summary(&db, false)?;
    query_accounts_summary(&db, true)?;
    Ok(())
}

/// Create a fresh export from one SQLite read transaction. Only allowlisted
/// tables/settings cross the device boundary; deleted secrets/free pages do not.
fn create_mobile_snapshot(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> Result<(), String> {
    if destination.exists() {
        return Err("Snapshot staging file already exists".into());
    }
    // Financial exports must be private even while staged in the system temp
    // directory. create_new also refuses collisions/symlinks before cleanup owns it.
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    drop(options.open(destination).map_err(|e| e.to_string())?);
    let result = (|| {
        let source_db = Connection::open_with_flags(
            destination,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
                | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )
        .map_err(|e| e.to_string())?;
        init_db(&source_db);
        let encoded: String = source
            .to_string_lossy()
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"/-_.".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        source_db
            .execute(
                "ATTACH DATABASE ?1 AS origin",
                [format!("file:{encoded}?mode=ro")],
            )
            .map_err(|e| e.to_string())?;
        source_db.execute_batch("BEGIN;
            INSERT INTO main.accounts SELECT id,name,type,institution,currency,is_manual,is_ignored,interest_rate,repayment_amount,repayment_frequency,repayment_frequency_unit,rate_expiry,initial_next_repayment_date FROM origin.accounts;
            INSERT INTO main.account_values SELECT id,account_id,balance,recorded_date FROM origin.account_values;
            INSERT INTO main.fetch_log SELECT id,fetched_at FROM origin.fetch_log;
            INSERT INTO main.settings SELECT key,value FROM origin.settings
                WHERE key = 'last_fetch_at' OR key GLOB 'retired_account:*' OR key GLOB 'liability_asset:*' OR key GLOB 'asset_parent:*' OR key GLOB 'akahu_freshness:*' OR key GLOB 'floating_rate:*';")
            .map_err(|e| e.to_string())?;
        source_db
            .execute(
                "INSERT INTO main.settings VALUES ('mobile_snapshot_version', ?1)",
                [MOBILE_SNAPSHOT_VERSION],
            )
            .map_err(|e| e.to_string())?;
        source_db
            .execute(
                "INSERT INTO main.settings VALUES ('mobile_snapshot_published_at', ?1)",
                [Utc::now().to_rfc3339()],
            )
            .map_err(|e| e.to_string())?;
        source_db
            .execute_batch("COMMIT; DETACH DATABASE origin;")
            .map_err(|e| e.to_string())?;
        drop(source_db);
        validate_mobile_snapshot(destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

/// Only a validated closed file can replace the offline cache. Call under the
/// same local lock used by financial reads; a failed promotion preserves it.
#[cfg(any(target_os = "ios", test))]
fn promote_mobile_snapshot(
    incoming: &std::path::Path,
    cache: &std::path::Path,
) -> Result<bool, String> {
    validate_mobile_snapshot(incoming)?;
    if cache.exists()
        && fs::read(incoming).map_err(|e| e.to_string())?
            == fs::read(cache).map_err(|e| e.to_string())?
    {
        fs::remove_file(incoming).map_err(|e| e.to_string())?;
        return Ok(false);
    }
    fs::File::open(incoming)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    fs::rename(incoming, cache).map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(not(target_os = "ios"))]
fn start_mobile_publisher(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut previous_source: Vec<u8> = Vec::new();
        loop {
            let state = app.state::<AppState>();
            let sync = app.state::<SyncState>();
            let attempt = (|| -> Result<Option<(String, Option<String>)>, String> {
                let root = dirs_next::home_dir()
                    .ok_or("Home directory unavailable")?
                    .join("Library/Mobile Documents/com~apple~CloudDocs");
                if !state.db_path.starts_with(&root) || !root.is_dir() {
                    return Err("iPhone sync needs iCloud Drive on this Mac.".into());
                }
                let _guard = state.local_lock.lock().map_err(|e| e.to_string())?;
                if fs::metadata(&state.db_path)
                    .map_err(|e| e.to_string())?
                    .len()
                    > MAX_SNAPSHOT_BYTES
                {
                    return Err("Database exceeds the mobile snapshot size limit.".into());
                }
                let source_bytes = fs::read(&state.db_path).map_err(|e| e.to_string())?;
                let destination_dir = root.join("my_finances/mobile");
                let destination = destination_dir.join("read-only.db");
                if source_bytes == previous_source && destination.exists() {
                    return Ok(None);
                }
                let stage =
                    std::env::temp_dir().join(format!("my-finances-{}.db", uuid::Uuid::new_v4()));
                let publication = (|| {
                    create_mobile_snapshot(&state.db_path, &stage)?;
                    let snapshot = open_db_ro(&stage)?;
                    let published = snapshot_setting(&snapshot, "mobile_snapshot_published_at")
                        .unwrap_or_default();
                    let fetched = snapshot_setting(&snapshot, "last_fetch_at");
                    drop(snapshot);
                    fs::create_dir_all(&destination_dir).map_err(|e| e.to_string())?;
                    let upload =
                        destination_dir.join(format!(".snapshot-{}.tmp", uuid::Uuid::new_v4()));
                    let upload_result = (|| {
                        fs::copy(&stage, &upload).map_err(|e| e.to_string())?;
                        fs::File::open(&upload)
                            .and_then(|f| f.sync_all())
                            .map_err(|e| e.to_string())?;
                        fs::rename(&upload, &destination).map_err(|e| e.to_string())
                    })();
                    let _ = fs::remove_file(&upload);
                    upload_result?;
                    Ok::<_, String>((published, fetched))
                })();
                let _ = fs::remove_file(&stage);
                let values = publication?;
                previous_source = source_bytes;
                Ok(Some(values))
            })();
            if let Ok(mut status) = sync.status.lock() {
                match attempt {
                    Ok(Some((published, fetched))) => {
                        status.message =
                            "Snapshot published to iCloud Drive for your iPhone.".into();
                        status.error = None;
                        status.published_at = Some(published);
                        status.source_updated_at = fetched;
                    }
                    Ok(None) => {
                        status.error = None;
                    }
                    Err(error) => {
                        status.error = Some(error);
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    });
}

#[cfg(target_os = "ios")]
#[tauri::command]
async fn sync_mobile_snapshot(app: tauri::AppHandle, connect: bool) -> Result<SyncStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let sync = app.state::<SyncState>();
        // try_lock coalesces overlapping foreground, timer, and button requests.
        let _operation = sync
            .operation
            .try_lock()
            .map_err(|_| "A sync is already in progress")?;
        let state = app.state::<AppState>();
        let bridge = app.state::<tauri_plugin_finance_sync::FinanceSync<tauri::Wry>>();
        let incoming = state.db_path.with_file_name("incoming.db");
        let result = (|| {
            if connect {
                bridge.connect()?;
            }
            bridge.read_snapshot(&incoming)?;
            let _guard = state.local_lock.lock().map_err(|e| e.to_string())?;
            let changed = promote_mobile_snapshot(&incoming, &state.db_path)?;
            let db = open_db_ro(&state.db_path)?;
            let mut status = sync.status.lock().map_err(|e| e.to_string())?;
            status.has_cache = true;
            status.error = None;
            status.message = "Read-only · Automatic iCloud sync".into();
            status.last_sync_at = Some(Utc::now().to_rfc3339());
            status.source_updated_at = snapshot_setting(&db, "last_fetch_at");
            status.published_at = snapshot_setting(&db, "mobile_snapshot_published_at");
            if let Some(time) = &status.last_sync_at {
                let _ = fs::write(state.db_path.with_file_name("last-sync.txt"), time);
            }
            if changed {
                let _ = app.emit("db-changed", ());
            }
            Ok::<_, String>(())
        })();
        let _ = fs::remove_file(&incoming);
        if let Err(error) = result {
            let mut status = sync.status.lock().map_err(|e| e.to_string())?;
            status.error = Some(error);
            status.message = if status.has_cache {
                "Showing your saved data"
            } else {
                "Connect to iCloud Drive"
            }
            .into();
        }
        let response = sync
            .status
            .lock()
            .map(|s| s.clone())
            .map_err(|e| e.to_string());
        response
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "ios")]
#[tauri::mobile_entry_point]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_finance_sync::init())
        .setup(|app| {
            let directory = app.path().app_local_data_dir()?;
            fs::create_dir_all(&directory)?;
            let db_path = directory.join("read-only.db");
            let mut status = SyncStatus {
                read_only: true,
                message: "Connect to iCloud Drive".into(),
                ..Default::default()
            };
            if db_path.exists() {
                match validate_mobile_snapshot(&db_path) {
                    Ok(()) => {
                        status.has_cache = true;
                        status.message = "Showing your saved data".into();
                        let db = open_db_ro(&db_path)?;
                        status.source_updated_at = snapshot_setting(&db, "last_fetch_at");
                        status.published_at = snapshot_setting(&db, "mobile_snapshot_published_at");
                        status.last_sync_at =
                            fs::read_to_string(directory.join("last-sync.txt")).ok();
                    }
                    Err(error) => {
                        status.error = Some(error);
                    }
                }
            }
            app.manage(AppState {
                db_path,
                local_lock: Mutex::new(()),
            });
            app.manage(SyncState {
                status: Mutex::new(status),
                ..Default::default()
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_dashboard,
            get_accounts_summary,
            get_other_accounts_summary,
            get_account_history,
            get_account_changes,
            get_financial_report,
            get_app_version,
            get_sync_status,
            sync_mobile_snapshot
        ])
        .run(tauri::generate_context!())
        .expect("error while running iOS reader");
}

// ---------------------------------------------------------------------------
// App entry point
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "ios"))]
pub fn run() {
    // Load .env file if it exists
    dotenvy::dotenv().ok();

    // Initialize the macOS keychain store (ignored on other platforms)
    keyring::use_named_store("keychain").ok();

    // Determine database path (iCloud Drive CloudDocs when available, else local).
    let db_path = resolve_db_path();

    // One-time migration: copy the legacy local DB into iCloud on first launch.
    // (No-op when not using iCloud, when the iCloud copy already exists, or when
    // there's no legacy local DB to copy from.)
    migrate_legacy_into_icloud(&db_path);

    // Open once at startup to ensure schema exists / migrate, then close so the
    // file handle is released and iCloud can sync the new version.
    {
        let _conn = open_db_rw(&db_path).expect("Failed to initialize database");
        // _conn dropped here — file handle released.
    }

    // Filesystem watcher: emit a `db-changed` event whenever the DB file is
    // modified (including by the iCloud daemon replacing it after a remote
    // write). The frontend listens and re-loads. Created here with an empty
    // handler; re-bound to the AppHandle in `setup()` once it exists.
    let watcher = notify::recommended_watcher(move |_res: Result<notify::Event, notify::Error>| {
        // Replaced in setup() below — this closure is a placeholder.
    })
    .expect("Failed to create file watcher");

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup({
            let db_path = db_path.clone();
            move |app| {
                // Rebuild the watcher with a handler that emits a Tauri event.
                let app_handle = app.handle().clone();
                let mut watcher = notify::recommended_watcher(
                    move |_res: Result<notify::Event, notify::Error>| {
                        // Debounce in the frontend; just emit on every event.
                        let _ = app_handle.emit("db-changed", ());
                    },
                )
                .expect("Failed to create file watcher");
                watcher
                    .watch(&db_path, notify::RecursiveMode::NonRecursive)
                    .expect("Failed to watch database file");

                // Stash the live watcher in managed state, replacing the placeholder.
                let state = app.state::<AppState>();
                *state.watcher.lock().unwrap() = watcher;
                start_mobile_publisher(app.handle().clone());
                Ok(())
            }
        })
        .manage(SyncState::default())
        .manage(AkahuRefreshState::default())
        .manage(AppState {
            db_path,
            local_lock: Mutex::new(()),
            watcher: Mutex::new(watcher),
        })
        .invoke_handler(tauri::generate_handler![
            get_sync_status,
            fetch_akahu_balances,
            get_akahu_refresh_status,
            print_financial_report,
            get_dashboard,
            get_accounts_summary,
            set_account_retired,
            set_asset_liabilities,
            set_linked_assets,
            get_other_accounts_summary,
            get_account_history,
            get_account_changes,
            get_financial_report,
            get_all_accounts_config,
            toggle_ignore_account,
            add_manual_account,
            update_liability_repayment,
            add_manual_account_value,
            delete_last_manual_value,
            has_akahu_credentials,
            save_akahu_credentials,
            get_app_version,
            get_autofetch_setting,
            set_autofetch_setting,
            get_backup_settings,
            get_data_health,
            set_backup_frequency,
            do_backup_now,
            restore_backup,
            maybe_backup_on_launch,
            open_backups_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod mobile_sync_tests {
    use super::*;
    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("finance-sync-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn source(path: &std::path::Path) {
        let db = Connection::open(path).unwrap();
        init_db(&db);
        db.execute_batch("INSERT INTO accounts(id,name) VALUES ('savings','Savings'),('__total__','Total');
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES
                ('savings',150,'2026-09-25'),('__total__',123,'2026-09-25');
            INSERT INTO settings VALUES ('retired_account:savings','true'),('last_fetch_at','2026-09-25T12:00:00Z'),
                ('backup_dir','PRIVATE_DIRECTORY'),('akahu_user_token','SECRET_TOKEN');
            CREATE TABLE private_data(value TEXT); INSERT INTO private_data VALUES ('OTHER_SECRET');").unwrap();
    }
    #[test]
    fn mobile_export_is_consistent_allowlisted_and_does_not_change_source() {
        let dir = TestDirectory::new();
        let src = dir.path("source.db");
        let snapshot = dir.path("snapshot.db");
        source(&src);
        let before = fs::read(&src).unwrap();
        create_mobile_snapshot(&src, &snapshot).unwrap();
        assert_eq!(before, fs::read(&src).unwrap());
        let db = open_db_ro(&snapshot).unwrap();
        assert_eq!(
            snapshot_setting(&db, "retired_account:savings").as_deref(),
            Some("true")
        );
        assert_eq!(
            snapshot_setting(&db, "last_fetch_at").as_deref(),
            Some("2026-09-25T12:00:00Z")
        );
        assert!(snapshot_setting(&db, "backup_dir").is_none());
        assert!(snapshot_setting(&db, "akahu_user_token").is_none());
        assert!(db.prepare("SELECT * FROM private_data").is_err());
        assert_eq!(
            db.query_row(
                "SELECT balance FROM account_values WHERE account_id='__total__'",
                [],
                |r| r.get::<_, f64>(0)
            )
            .unwrap(),
            123.0
        );
        assert!(db.execute("DELETE FROM accounts", []).is_err());
        let bytes = String::from_utf8_lossy(&fs::read(&snapshot).unwrap()).into_owned();
        for secret in ["PRIVATE_DIRECTORY", "SECRET_TOKEN", "OTHER_SECRET"] {
            assert!(!bytes.contains(secret));
        }
    }
    #[test]
    fn mobile_snapshot_preserves_asset_links_and_equity() {
        let dir = TestDirectory::new();
        let src = dir.path("source.db");
        let snapshot = dir.path("snapshot.db");
        source(&src);
        let db = Connection::open(&src).unwrap();
        db.execute_batch("INSERT INTO accounts(id,name,currency) VALUES ('loan','Loan','NZD');
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES ('loan',-50,'2026-09-25');
            INSERT INTO settings VALUES ('liability_asset:loan','savings'),('liability_asset:old-loan','');").unwrap();
        drop(db);
        create_mobile_snapshot(&src, &snapshot).unwrap();
        let db = open_db_ro(&snapshot).unwrap();
        let equity = query_asset_financing(&db, "savings", Some(150.0))
            .unwrap()
            .unwrap();
        assert_eq!(equity.linked_liabilities.len(), 1);
        assert_eq!(equity.equity_amount, Some(100.0));
        assert!((equity.equity_percent.unwrap() - 200.0 / 3.0).abs() < 0.000001);
        assert_eq!(
            snapshot_setting(&db, "liability_asset:old-loan").as_deref(),
            Some("")
        );
        assert!(set_asset_liabilities_in_db(&db, "savings", &[]).is_err());
    }

    #[test]
    fn mobile_snapshot_preserves_provider_links_and_combined_history() {
        let dir = TestDirectory::new();
        let src = dir.path("source.db");
        let snapshot = dir.path("snapshot.db");
        source(&src);
        let db = Connection::open(&src).unwrap();
        db.execute_batch("INSERT INTO accounts(id,name,currency) VALUES ('old','Old provider','NZD');
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES ('old',100,'2026-08-01'),('old',0,'2026-09-25');
            INSERT INTO settings VALUES ('asset_parent:old','savings'),('asset_parent:removed','');").unwrap();
        drop(db);
        create_mobile_snapshot(&src, &snapshot).unwrap();
        let db = open_db_ro(&snapshot).unwrap();
        let history = query_account_history(&db, "savings", true).unwrap();
        assert_eq!(
            history.values.iter().map(|v| v.balance).collect::<Vec<_>>(),
            vec![100.0, 150.0]
        );
        assert_eq!(history.asset_links.unwrap().linked_assets[0].id, "old");
        assert_eq!(
            snapshot_setting(&db, "asset_parent:removed").as_deref(),
            Some("")
        );
        assert!(set_linked_assets_in_db(&db, "savings", &[]).is_err());
    }

    #[test]
    fn mobile_snapshot_exports_source_freshness_but_not_refresh_control() {
        let dir = TestDirectory::new();
        let src = dir.path("source.db");
        let snapshot = dir.path("snapshot.db");
        source(&src);
        let db = Connection::open(&src).unwrap();
        save_account_freshness(
            &db,
            "savings",
            &AccountFreshness {
                source_updated_at: Some("2026-11-11T04:00:00+00:00".into()),
                downloaded_at: Some("2026-11-12T04:00:00+00:00".into()),
                status: "ACTIVE".into(),
            },
        )
        .unwrap();
        reserve_akahu_refresh(&db, Utc::now()).unwrap();
        drop(db);
        create_mobile_snapshot(&src, &snapshot).unwrap();
        let db = open_db_ro(&snapshot).unwrap();
        let history = query_account_history(&db, "savings", false).unwrap();
        let freshness = history.freshness.unwrap();
        assert_eq!(
            freshness.source_updated_at.as_deref(),
            Some("2026-11-11T04:00:00+00:00")
        );
        assert_eq!(
            freshness.downloaded_at.as_deref(),
            Some("2026-11-12T04:00:00+00:00")
        );
        assert!(snapshot_setting(&db, "akahu_last_refresh_attempt").is_none());
    }

    #[test]
    fn invalid_downloads_preserve_cache_and_valid_updates_replace_it() {
        let dir = TestDirectory::new();
        let src = dir.path("source.db");
        let incoming = dir.path("incoming.db");
        let cache = dir.path("cache.db");
        source(&src);
        create_mobile_snapshot(&src, &incoming).unwrap();
        assert!(promote_mobile_snapshot(&incoming, &cache).unwrap());
        let saved = fs::read(&cache).unwrap();
        fs::write(&incoming, b"incomplete iCloud download").unwrap();
        assert!(promote_mobile_snapshot(&incoming, &cache).is_err());
        assert_eq!(saved, fs::read(&cache).unwrap());
        fs::copy(&cache, &incoming).unwrap();
        assert!(!promote_mobile_snapshot(&incoming, &cache).unwrap());
        let db = Connection::open(&src).unwrap();
        db.execute(
            "UPDATE account_values SET balance=200 WHERE account_id='savings'",
            [],
        )
        .unwrap();
        drop(db);
        create_mobile_snapshot(&src, &incoming).unwrap();
        assert!(promote_mobile_snapshot(&incoming, &cache).unwrap());
        let db = open_db_ro(&cache).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT balance FROM account_values WHERE account_id='savings'",
                [],
                |r| r.get::<_, f64>(0)
            )
            .unwrap(),
            200.0
        );
    }
    #[test]
    fn incompatible_versions_and_executable_schema_are_rejected() {
        let dir = TestDirectory::new();
        let src = dir.path("source.db");
        let incoming = dir.path("incoming.db");
        source(&src);
        create_mobile_snapshot(&src, &incoming).unwrap();
        let db = Connection::open(&incoming).unwrap();
        db.execute(
            "UPDATE settings SET value='999' WHERE key='mobile_snapshot_version'",
            [],
        )
        .unwrap();
        assert!(validate_mobile_snapshot(&incoming)
            .unwrap_err()
            .contains("version"));
        db.execute(
            "UPDATE settings SET value='1' WHERE key='mobile_snapshot_version'",
            [],
        )
        .unwrap();
        db.execute("CREATE VIEW bad AS SELECT * FROM accounts", [])
            .unwrap();
        assert!(validate_mobile_snapshot(&incoming)
            .unwrap_err()
            .contains("views"));
    }
}

#[cfg(test)]
mod report_tests {
    use super::*;
    fn report_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        init_db(&db);
        db.execute_batch("INSERT INTO accounts(id,name,type,currency,is_ignored) VALUES
          ('cash','Savings','SAVINGS','NZD',0), ('house','House','Property','NZD',0),
          ('loan','Mortgage','LOAN','NZD',0), ('retired','Old KiwiSaver','KIWISAVER','NZD',0),
          ('ignored','Everyday','CHECKING','NZD',1), ('new','New KiwiSaver','KIWISAVER','NZD',0),
          ('foreign','Foreign currency','CHECKING','USD',0),
          ('__total__','Total','','NZD',0), ('__assets_total__','Assets','','NZD',0),
          ('__liabilities_total__','Debt','','NZD',0);
          UPDATE accounts SET interest_rate=0, repayment_amount=50, repayment_frequency=1,
            repayment_frequency_unit='months', initial_next_repayment_date='2026-10-31' WHERE id='loan';
          INSERT INTO settings(key,value) VALUES ('retired_account:retired','true'), ('liability_asset:loan','house');
          INSERT INTO account_values(account_id,balance,recorded_date) VALUES
          ('cash',100,'2026-09-30'),('cash',120,'2026-10-10'),('cash',125,'2026-10-10'),
          ('house',1000,'2026-09-01'),('loan',-400,'2026-09-30'),('loan',-350,'2026-10-15'),('loan',-300,'2026-10-20'),
          ('retired',50,'2026-09-30'),('retired',0,'2026-10-03'),
          ('ignored',20,'2026-09-30'),('ignored',30,'2026-10-15'),('new',60,'2026-10-08'),
          ('foreign',99999,'2026-09-30'),
          ('__total__',750,'2026-09-30'),('__total__',835,'2026-10-15'),
          ('__assets_total__',1150,'2026-09-30'),('__assets_total__',1185,'2026-10-15'),
          ('__liabilities_total__',-400,'2026-09-30'),('__liabilities_total__',-350,'2026-10-15');").unwrap();
        db
    }
    #[test]
    fn floating_repayment_clears_expiry_and_can_be_switched_back() {
        let db = report_db();
        let read = || query_account_history(&db, "loan", false).unwrap().account;
        assert!(!read().is_floating);
        let expiry = "2027-06-30";
        for floating in [false, true, false] {
            let request = serde_json::from_value(serde_json::json!({
                "account_id": "loan", "is_floating": floating,
                "rate_expiry": expiry, "interest_rate": 5.25
            })).unwrap();
            save_liability_repayment(&db, request).unwrap();
            let account = read();
            assert_eq!(account.is_floating, floating);
            assert_eq!(account.rate_expiry.as_deref(), (!floating).then_some(expiry));
            assert_eq!(account.interest_rate, Some(5.25));
        }
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, 17).unwrap()
    }
    fn report(db: &Connection, all: bool) -> FinancialReport {
        query_financial_report(db, "2026-10-01", "2026-10-15", all, today()).unwrap()
    }
    #[test]
    fn reports_preserve_snapshots_and_reconcile_missing_opening_history() {
        let db = report_db();
        let before = db.total_changes();
        let r = report(&db, false);
        assert_eq!(db.total_changes(), before);
        assert_eq!(r.opening_date, "2026-09-30");
        assert_eq!(r.net_worth_change, Some(85.0));
        assert_eq!(r.comparable_change, 25.0); // cash +25, loan +50, retired -50
        assert_eq!(r.reconciliation_difference, Some(60.0));
        assert_eq!(r.accounts.len(), 5);
        assert!(r
            .accounts
            .iter()
            .any(|a| a.is_retired && a.change == Some(-50.0)));
        let cash = r.accounts.iter().find(|a| a.account.id == "cash").unwrap();
        assert_eq!(cash.closing.as_ref().unwrap().balance, 125.0);
        let new = r.accounts.iter().find(|a| a.account.id == "new").unwrap();
        assert!(new.opening.is_none() && new.change.is_none());
        assert_eq!(r.closing.debt.unwrap().balance, 350.0);
        assert_eq!(r.mortgages[0].closing_debt, Some(350.0)); // excludes future value
        assert_eq!(r.equities[0].closing.equity, Some(650.0));
    }
    #[test]
    fn reports_all_accounts_never_treat_unknown_opening_as_zero() {
        let db = report_db();
        let r = report(&db, true);
        assert!(r.opening.net_worth.is_none());
        assert_eq!(r.opening.missing_accounts, vec!["New KiwiSaver"]);
        assert_eq!(r.closing.net_worth.unwrap().balance, 865.0);
        assert!(r.net_worth_change.is_none());
        assert_eq!(r.accounts.len(), 6);
        let r = query_financial_report(&db, "2026-10-11", "2026-10-15", true, today()).unwrap();
        assert_eq!(r.net_worth_change, Some(60.0));
        assert_eq!(r.reconciliation_difference, Some(0.0));
    }
    #[test]
    fn reports_keep_historical_inclusion_and_show_unattributed_difference() {
        let db = report_db();
        db.execute("UPDATE accounts SET is_ignored=1 WHERE id='cash'", [])
            .unwrap();
        let r = report(&db, false);
        assert_eq!(r.net_worth_change, Some(85.0));
        assert_eq!(r.comparable_change, 0.0);
        assert_eq!(r.reconciliation_difference, Some(85.0));
    }
    #[test]
    fn reports_equity_includes_ignored_retired_debt_and_preserves_valuation_dates() {
        let db = report_db();
        db.execute_batch("UPDATE accounts SET is_ignored=1 WHERE id='loan'; INSERT INTO settings VALUES('retired_account:loan','true');").unwrap();
        let r = report(&db, false);
        assert!(r.mortgages.is_empty());
        let equity = &r.equities[0];
        assert_eq!(equity.change, Some(50.0));
        assert_eq!(
            equity.closing.valuation.as_ref().unwrap().recorded_date,
            "2026-09-01"
        );
        assert_eq!(equity.closing.equity_percent, Some(65.0));
        assert_eq!(equity.closing.loan_to_value, Some(35.0));
        assert!(equity.liabilities[0].is_ignored && equity.liabilities[0].is_retired);
        assert_eq!(
            equity.liabilities[0].recorded_date.as_deref(),
            Some("2026-10-15")
        );
        assert!(equity
            .history
            .iter()
            .all(|p| p.date.as_str() <= "2026-10-15"));
    }
    #[test]
    fn reports_handle_multiple_loans_missing_values_zero_valuation_and_paid_off_debt() {
        let db = report_db();
        db.execute_batch("INSERT INTO accounts(id,name,currency) VALUES('loan2','Second mortgage','NZD'); INSERT INTO settings VALUES('liability_asset:loan2','house');").unwrap();
        assert!(report(&db, false).equities[0].closing.equity.is_none());
        db.execute_batch("INSERT INTO account_values(account_id,balance,recorded_date) VALUES ('loan2',-50,'2026-10-15');").unwrap();
        assert_eq!(report(&db, false).equities[0].closing.debt, Some(400.0));
        db.execute_batch("INSERT INTO account_values(account_id,balance,recorded_date) VALUES ('house',0,'2026-10-15'),('loan',5,'2026-10-15');").unwrap();
        let r = report(&db, false);
        assert_eq!(r.equities[0].closing.equity, Some(-50.0));
        assert!(
            r.equities[0].closing.equity_percent.is_none()
                && r.equities[0].closing.loan_to_value.is_none()
        );
        let mortgage = r.mortgages.iter().find(|a| a.id == "loan").unwrap();
        assert_eq!(mortgage.closing_debt, Some(0.0));
        assert_eq!(mortgage.reduction, Some(400.0));
        assert!(mortgage.payoff_date.is_none());
    }
    #[test]
    fn reports_split_partial_months_and_validate_date_boundaries() {
        let db = report_db();
        let r = query_financial_report(&db, "2026-08-20", "2026-10-15", false, today()).unwrap();
        assert_eq!(r.months.len(), 3);
        assert_eq!(r.months[0].start_date, "2026-08-20");
        assert_eq!(r.months[0].end_date, "2026-08-31");
        assert!(r.months[0].change.is_none());
        assert_eq!(r.months[1].start_date, "2026-09-01");
        assert_eq!(r.months[2].end_date, "2026-10-15");
        for (a, b) in [
            ("2026-02-30", "2026-10-15"),
            ("2026-10-16", "2026-10-15"),
            ("2026-10-01", "2026-10-18"),
            ("2026-1-1", "2026-10-15"),
        ] {
            assert!(query_financial_report(&db, a, b, false, today()).is_err());
        }
        let leap = query_financial_report(&db, "2024-02-01", "2024-03-01", false, today()).unwrap();
        assert_eq!(leap.months[0].end_date, "2024-02-29");
    }
    #[test]
    fn reports_use_current_terms_for_payoff_and_surface_missing_terms() {
        let db = report_db();
        assert_eq!(
            report(&db, false).mortgages[0].payoff_date.as_deref(),
            Some("2027-04-30")
        );
        db.execute(
            "UPDATE accounts SET repayment_amount=NULL WHERE id='loan'",
            [],
        )
        .unwrap();
        let r = report(&db, false);
        assert!(r.mortgages[0].payoff_date.is_none());
        assert!(r.mortgages[0]
            .payoff_status
            .as_ref()
            .unwrap()
            .contains("repayment amount"));
    }
    #[test]
    fn reports_empty_database_has_no_fabricated_totals() {
        let db = Connection::open_in_memory().unwrap();
        init_db(&db);
        for all in [false, true] {
            let r = report(&db, all);
            assert!(r.opening.net_worth.is_none() && r.closing.net_worth.is_none());
            assert!(r.accounts.is_empty() && r.equities.is_empty() && r.mortgages.is_empty());
        }
    }
    #[test]
    fn reports_serialize_ui_fixture() {
        let json = serde_json::to_string_pretty(&report(&report_db(), false)).unwrap();
        assert!(json.contains("reconciliation_difference"));
        // Optional local browser-test fixture containing only synthetic data.
        if let Ok(path) = std::env::var("REPORT_FIXTURE_PATH") {
            fs::write(path, json).unwrap();
        }
    }
}

#[cfg(test)]
mod composition_tests {
    use super::*;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        init_db(&db);
        db.execute_batch("INSERT INTO accounts(id,name,currency,is_ignored) VALUES
            ('cash','Savings','NZD',0), ('loan','Mortgage','NZD',0),
            ('old','Retired provider','NZD',0), ('new','New provider','NZD',0),
            ('ignored','Ignored account','NZD',1), ('unknown','No history','NZD',0),
            ('__total__','Total','NZD',0), ('__assets_total__','Assets Total','NZD',0),
            ('__liabilities_total__','Liabilities Total','NZD',0);
            UPDATE accounts SET type = 'Savings' WHERE id = 'cash';
            UPDATE accounts SET type = 'Investment' WHERE id IN ('new', 'old');
            UPDATE accounts SET type = 'Mortgage' WHERE id = 'loan';
            INSERT INTO settings(key,value) VALUES ('retired_account:old','true'), ('asset_parent:old','new');
            INSERT INTO account_values(account_id,balance,recorded_date) VALUES
            ('cash',100,'2025-01-01'), ('loan',-40,'2025-01-01'), ('old',50,'2025-01-01'),
            ('cash',110,'2026-01-01'), ('cash',120,'2026-01-01'),
            ('new',70,'2026-10-01'), ('old',0,'2026-10-01'), ('loan',20,'2026-10-19'),
            ('ignored',9999,'2025-01-01'),
            ('__total__',110,'2025-01-01'), ('__total__',130,'2026-01-01'),
            ('__total__',150,'2026-10-01'), ('__total__',215,'2026-10-19'),
            ('__assets_total__',150,'2025-01-01'), ('__assets_total__',170,'2026-01-01'),
            ('__assets_total__',190,'2026-10-01'), ('__assets_total__',210,'2026-10-19'),
            ('__liabilities_total__',-40,'2025-01-01'), ('__liabilities_total__',-40,'2026-01-01'),
            ('__liabilities_total__',-40,'2026-10-01'), ('__liabilities_total__',0,'2026-10-19');").unwrap();
        db
    }

    #[test]
    fn composition_groups_linked_history_without_double_counting_or_writes() {
        let db = fixture();
        let before: i64 = db
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        let history = query_account_history(&db, "__total__", true).unwrap();
        let composition = history.composition.as_ref().unwrap();
        let index = |id: &str| {
            composition
                .accounts
                .iter()
                .position(|a| a.id == id)
                .unwrap()
        };
        assert!(!composition
            .accounts
            .iter()
            .any(|a| a.id == "ignored" || a.id.starts_with("__")));
        assert!(!composition.accounts.iter().any(|a| a.id == "old"));
        assert_eq!(composition.points[0].balances[index("new")], Some(50.0));
        assert_eq!(composition.points[1].balances[index("cash")], Some(120.0));
        assert_eq!(composition.points[2].balances[index("new")], Some(70.0));
        assert_eq!(
            composition.points[2].source_dates[index("cash")].as_deref(),
            Some("2026-01-01")
        );
        assert!(composition
            .points
            .iter()
            .all(|p| p.balances[index("unknown")].is_none()));
        assert_eq!(composition.points[3].positive_total, 210.0);
        assert_eq!(composition.points[3].negative_total, 0.0);
        assert_eq!(composition.points[3].difference, 5.0);
        assert_eq!(history.current_balance, Some(215.0));
        assert_eq!(history.values[0].balance, 110.0);
        let after: i64 = db
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            before, after,
            "Composition must never write to the database"
        );
    }

    #[test]
    fn composition_classifies_sign_at_each_date_and_keeps_retired_accounts() {
        let db = fixture();
        for (id, first, last) in [
            ("__assets_total__", 0.0, 20.0),
            ("__liabilities_total__", -40.0, 0.0),
        ] {
            let history = query_account_history(&db, id, true).unwrap();
            let composition = history.composition.unwrap();
            let loan = composition
                .accounts
                .iter()
                .position(|a| a.id == "loan")
                .unwrap();
            assert_eq!(composition.points[0].balances[loan], Some(first));
            assert_eq!(composition.points[3].balances[loan], Some(last));
            assert!(composition.points.iter().all(|p| p.difference == 0.0));
            if id == "__assets_total__" {
                assert!(composition.accounts.iter().any(|a| a.id == "new"));
                assert!(!composition.accounts.iter().any(|a| a.id == "old"));
                assert!(composition.points.iter().all(|p| p.negative_total == 0.0));
            } else {
                assert!(composition.points.iter().all(|p| p.positive_total == 0.0));
            }
        }
        assert!(query_account_history(&db, "cash", true)
            .unwrap()
            .composition
            .is_none());
    }

    #[test]
    fn composition_handles_empty_histories_and_no_contributors() {
        let db = fixture();
        db.execute(
            "DELETE FROM account_values WHERE account_id = '__total__'",
            [],
        )
        .unwrap();
        let history = query_account_history(&db, "__total__", true).unwrap();
        assert!(history.composition.unwrap().points.is_empty());
        db.execute("UPDATE accounts SET is_ignored = 1 WHERE id NOT IN ('__total__','__assets_total__','__liabilities_total__')", []).unwrap();
        let history = query_account_history(&db, "__assets_total__", true).unwrap();
        let composition = history.composition.unwrap();
        assert!(composition.accounts.is_empty());
        assert_eq!(composition.points[0].difference, 150.0);
    }

    #[test]
    fn composition_linked_groups_preserve_member_signs_and_ignore_scope() {
        let db = fixture();
        db.execute("UPDATE account_values SET balance = -30 WHERE account_id = 'old' AND recorded_date = '2026-10-01'", []).unwrap();
        for (id, expected) in [
            ("__total__", 40.0),
            ("__assets_total__", 70.0),
            ("__liabilities_total__", -30.0),
        ] {
            let composition = query_account_history(&db, id, true)
                .unwrap()
                .composition
                .unwrap();
            let group = composition
                .accounts
                .iter()
                .position(|a| a.id == "new")
                .unwrap();
            assert_eq!(composition.points[2].balances[group], Some(expected));
            assert!(!composition.accounts.iter().any(|a| a.id == "old"));
        }
        db.execute("UPDATE accounts SET is_ignored = 1 WHERE id = 'old'", [])
            .unwrap();
        let composition = query_account_history(&db, "__total__", true)
            .unwrap()
            .composition
            .unwrap();
        let group = composition
            .accounts
            .iter()
            .position(|a| a.id == "new")
            .unwrap();
        assert_eq!(composition.points[2].balances[group], Some(70.0));
        db.execute("UPDATE accounts SET is_ignored = CASE WHEN id = 'new' THEN 1 ELSE 0 END WHERE id IN ('new','old')", []).unwrap();
        let composition = query_account_history(&db, "__total__", true)
            .unwrap()
            .composition
            .unwrap();
        assert!(!composition.accounts.iter().any(|a| a.id == "new"));
        let old = composition
            .accounts
            .iter()
            .position(|a| a.id == "old")
            .unwrap();
        assert_eq!(composition.points[2].balances[old], Some(-30.0));
    }

    #[test]
    fn composition_linked_missing_history_and_unlinking_remain_honest() {
        let db = fixture();
        db.execute("DELETE FROM account_values WHERE account_id = 'new'", [])
            .unwrap();
        let composition = query_account_history(&db, "__total__", true)
            .unwrap()
            .composition
            .unwrap();
        let group = composition
            .accounts
            .iter()
            .position(|a| a.id == "new")
            .unwrap();
        assert!(composition
            .points
            .iter()
            .all(|p| p.balances[group].is_none()));
        db.execute(
            "UPDATE settings SET value = '' WHERE key = 'asset_parent:old'",
            [],
        )
        .unwrap();
        let composition = query_account_history(&db, "__total__", true)
            .unwrap()
            .composition
            .unwrap();
        let old = composition
            .accounts
            .iter()
            .position(|a| a.id == "old")
            .unwrap();
        assert_eq!(composition.points[0].balances[old], Some(50.0));
        assert_eq!(composition.points[2].balances[old], Some(0.0));
        assert!(composition.accounts.iter().any(|a| a.id == "new"));
    }

    #[test]
    fn account_type_breakdown_matches_current_subtotals_and_uses_underlying_types() {
        let db = fixture();
        db.execute_batch(
            "INSERT INTO accounts(id,name,type) VALUES
               ('cash2','Cash reserve',' SAVINGS '), ('card','Credit card','Credit Card'),
               ('mortgage','Home loan','Mortgage');
             UPDATE accounts SET type = '' WHERE id = 'old';
             INSERT INTO account_values(account_id,balance,recorded_date) VALUES
               ('cash2',30,'2026-10-19'), ('cash2',300,'2025-01-01'),
               ('old',10,'2026-10-19'), ('card',-50,'2026-10-19'),
               ('mortgage',-150,'2026-10-19');",
        )
        .unwrap();
        recompute_total(&db, "2026-10-19").unwrap();
        for (id, expected) in [
            (
                "__assets_total__",
                vec![
                    ("savings", 150.0),
                    ("investment", 70.0),
                    ("mortgage", 20.0),
                    ("", 10.0),
                ],
            ),
            (
                "__liabilities_total__",
                vec![("mortgage", 150.0), ("credit card", 50.0)],
            ),
        ] {
            let history = query_account_history(&db, id, true).unwrap();
            let total = history.current_balance.unwrap().abs();
            let breakdown = history.account_type_breakdown.unwrap();
            assert_eq!(breakdown.len(), expected.len());
            assert_eq!(breakdown.iter().map(|row| row.amount).sum::<f64>(), total);
            for (row, (account_type, amount)) in breakdown.iter().zip(expected) {
                assert_eq!(row.account_type, account_type);
                assert_eq!(row.amount, amount);
                assert_eq!(row.share, amount / total);
            }
        }
        for id in ["__total__", "cash"] {
            assert!(query_account_type_breakdown(&db, id).unwrap().is_none());
        }
        assert!(
            query_account_type_breakdown(&fixture(), "__liabilities_total__")
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn composition_serialize_ui_fixture() {
        let db = fixture();
        let fixtures: Vec<_> = [
            "__total__",
            "__assets_total__",
            "__liabilities_total__",
            "cash",
        ]
        .iter()
        .map(|id| query_account_history(&db, id, true).unwrap())
        .collect();
        if let Ok(path) = std::env::var("COMPOSITION_FIXTURE_PATH") {
            std::fs::write(path, serde_json::to_string(&fixtures).unwrap()).unwrap();
        }
    }
}
