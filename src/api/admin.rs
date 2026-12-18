//! Operator endpoints, enabled by `NLH_ADMIN_TOKEN`.

use std::{collections::BTreeMap, str::FromStr};

use alloy_primitives::U256;
use axum::{Json, extract::State};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};

use super::{
    auth::AdminAuth,
    error::{ApiError, ApiJson, ApiQuery},
    money::{DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT},
    state::AppState,
};
use crate::{
    chain::{ChainRpc, address::to_lower_hex},
    config::AssetKind,
    store::{
        AssetRevenue, AssetSeries, AssetTreasury, DepositReceipt, Period, PlayerSeries,
        ReceiptStatus, Window, Withdrawal, WithdrawalStatus,
    },
};

/// Deploy drain status, independent of dependency readiness (`/readyz`).
#[derive(Debug, Serialize)]
pub struct DrainStatus {
    /// Whether admission and new cash deals and payments are paused.
    pub draining: bool,
    /// Live cash hands.
    pub cash_hands: usize,
    /// Tournaments that started and have not yet settled.
    pub running_tournaments: usize,
    /// Drain is on and no play remains in progress.
    pub ready_to_stop: bool,
}

fn drain_status(draining: bool, (cash_hands, running_tournaments): (usize, usize)) -> DrainStatus {
    DrainStatus {
        draining,
        cash_hands,
        running_tournaments,
        ready_to_stop: draining && cash_hands == 0 && running_tournaments == 0,
    }
}

/// `GET /v1/admin/drain`: one snapshot of drain progress.
pub async fn drain(
    State(state): State<AppState>,
    _admin: AdminAuth,
) -> Result<Json<DrainStatus>, ApiError> {
    let gate = state.drain_gate().read_owned().await;
    state
        .blocking(move |s| Ok(Json(drain_status(*gate, s.games().active_play()))))
        .await
}

/// Body of `PUT /v1/admin/drain`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetDrain {
    /// `true` to drain, `false` to resume admission.
    pub draining: bool,
}

/// `PUT /v1/admin/drain`: enable or abort a drain for this process.
pub async fn set_drain(
    State(state): State<AppState>,
    _admin: AdminAuth,
    ApiJson(body): ApiJson<SetDrain>,
) -> Result<Json<DrainStatus>, ApiError> {
    let mut gate = state.drain_gate().write_owned().await;
    state
        .blocking(move |s| {
            let counts = s.games().set_draining(body.draining);
            let changed = *gate != body.draining;
            *gate = body.draining;
            if changed {
                tracing::info!(draining = body.draining, "operator changed deploy drain");
            }
            Ok(Json(drain_status(body.draining, counts)))
        })
        .await
}

/// On-chain balance of the payout wallet for one asset.
#[derive(Debug, Serialize)]
pub struct WalletBalance {
    /// Balance in base units (decimal string).
    pub base_units: Option<String>,
    /// Whole chips the balance covers (decimal string).
    pub chips: Option<String>,
    /// Why the balance is unknown (RPC trouble).
    pub error: Option<String>,
}

/// The payout wallet.
#[derive(Debug, Serialize)]
pub struct HotWallet {
    /// Wallet address (lowercase).
    pub address: String,
    /// Balance per on-chain asset id.
    pub balances: BTreeMap<String, WalletBalance>,
}

/// Game counts.
#[derive(Debug, Serialize)]
pub struct GameCounts {
    /// Cash tables in memory.
    pub tables: usize,
    /// Tournaments in memory.
    pub tournaments: usize,
}

/// Response of `GET /v1/admin/treasury`.
#[derive(Debug, Serialize)]
pub struct Treasury {
    /// Every asset satisfies `balances + escrow + holds == credits - withdrawn`.
    pub invariant_ok: bool,
    /// Per-asset totals (chips; dust in base units).
    pub assets: Vec<AssetTreasury>,
    /// Withdrawal counts per status.
    pub withdrawals: BTreeMap<&'static str, u64>,
    /// Games in memory.
    pub games: GameCounts,
    /// On-chain balances of the payout wallet (absent without a payout key).
    pub hot_wallet: Option<HotWallet>,
}

const STATUSES: [WithdrawalStatus; 6] = [
    WithdrawalStatus::Pending,
    WithdrawalStatus::Signed,
    WithdrawalStatus::Broadcast,
    WithdrawalStatus::Confirmed,
    WithdrawalStatus::Failed,
    WithdrawalStatus::Cancelled,
];

/// `GET /v1/admin/treasury`: liabilities per asset, escrow and withdrawal
/// holds, withdrawal counts, the payout wallet's on-chain balances, and
/// whether the accounting invariant holds.
pub async fn treasury(
    State(state): State<AppState>,
    _admin: AdminAuth,
) -> Result<Json<Treasury>, ApiError> {
    let (report, withdrawals) = state
        .blocking(|s| {
            let ids: Vec<&str> = s.config().assets.iter().map(|a| a.id.as_str()).collect();
            s.store()
                .with_read(|tx| {
                    let report = tx.treasury_report(&ids)?;
                    let mut counts = BTreeMap::new();
                    for status in STATUSES {
                        counts.insert(status.as_str(), tx.count_withdrawals(status)?);
                    }
                    Ok((report, counts))
                })
                .map_err(ApiError::from)
        })
        .await?;
    let (tables, tournaments) = state.games().counts();
    Ok(Json(Treasury {
        invariant_ok: report.invariant_ok,
        assets: report.assets,
        withdrawals,
        games: GameCounts {
            tables,
            tournaments,
        },
        hot_wallet: hot_wallet(&state).await,
    }))
}

async fn hot_wallet(state: &AppState) -> Option<HotWallet> {
    let address = state.hot_wallet()?;
    if state.rpcs().is_empty() {
        return None;
    }
    // Bound concurrent RPCs so a slow network doesn't stall every other balance.
    const MAX_BALANCE_READS: usize = 4;
    let mut reads = Vec::new();
    for asset in &state.config().assets {
        let Some(rpc) = asset.chain.and_then(|id| state.rpc(id)) else {
            continue;
        };
        let token = match asset.kind {
            AssetKind::Native => None,
            AssetKind::Erc20 => {
                let Some(token) = asset.contract_address() else {
                    continue;
                };
                Some(token)
            }
            AssetKind::Play => continue,
        };
        let unit = U256::from(asset.unit_value().max(1));
        reads.push(async move {
            let raw = match token {
                None => rpc.native_balance(address).await,
                Some(token) => rpc.erc20_balance(token, address).await,
            };
            let entry = match raw {
                Ok(v) => WalletBalance {
                    base_units: Some(v.to_string()),
                    chips: Some((v / unit).to_string()),
                    error: None,
                },
                Err(e) => WalletBalance {
                    base_units: None,
                    chips: None,
                    error: Some(e.to_string()),
                },
            };
            (asset.id.clone(), entry)
        });
    }
    let balances = stream::iter(reads)
        .buffer_unordered(MAX_BALANCE_READS)
        .collect()
        .await;
    Some(HotWallet {
        address: to_lower_hex(&address),
        balances,
    })
}

/// Query of `GET /v1/admin/withdrawals`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawalsQuery {
    /// `pending|signed|broadcast|confirmed|failed|cancelled`; all when absent.
    #[serde(default)]
    pub status: Option<String>,
    /// Maximum items (default 50, at most 200).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `GET /v1/admin/withdrawals?status=`: all accounts' withdrawals, newest first.
pub async fn withdrawals(
    State(state): State<AppState>,
    _admin: AdminAuth,
    ApiQuery(q): ApiQuery<WithdrawalsQuery>,
) -> Result<Json<Vec<Withdrawal>>, ApiError> {
    let status = q
        .status
        .as_deref()
        .map(WithdrawalStatus::from_str)
        .transpose()?;
    let limit = q
        .limit
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let list = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.list_withdrawals_by_status(status, limit))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(list))
}

/// Query of `GET /v1/admin/revenue`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevenueQuery {
    /// Only this asset; all assets (configured or with revenue) when absent.
    #[serde(default)]
    pub asset: Option<String>,
    /// Only bookings made at or after this time (Unix ms).
    #[serde(default)]
    pub since: Option<u64>,
}

/// Response of `GET /v1/admin/revenue`.
#[derive(Debug, Serialize)]
pub struct RevenueReport {
    /// The `since` filter that was applied.
    pub since: Option<u64>,
    /// House revenue per asset, in chips (decimal strings), by kind.
    pub assets: Vec<AssetRevenue>,
}

/// `GET /v1/admin/revenue?asset&since`: house revenue per asset broken down
/// into `rake`, `tournament_fee` and `withdrawal_fee`.
pub async fn revenue(
    State(state): State<AppState>,
    _admin: AdminAuth,
    ApiQuery(q): ApiQuery<RevenueQuery>,
) -> Result<Json<RevenueReport>, ApiError> {
    if let Some(asset) = q.asset.as_deref()
        && state.config().asset(asset).is_none()
    {
        return Err(ApiError::invalid(format!("unknown asset {asset:?}")));
    }
    let since = q.since;
    let assets = state
        .blocking(move |s| {
            let ids: Vec<&str> = s.config().assets.iter().map(|a| a.id.as_str()).collect();
            s.store()
                .with_read(|tx| tx.revenue(q.asset.as_deref(), since, &ids))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(RevenueReport { since, assets }))
}

/// Query of `GET /v1/admin/deposits`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepositsQuery {
    /// `credited` or `rejected` (the default: deposits that need attention).
    #[serde(default)]
    pub status: Option<String>,
    /// Maximum items (default 50, at most 200).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// `GET /v1/admin/deposits?status=`: deposit receipts of all accounts, newest
/// first. `rejected` lists transfers that were received but could not be
/// credited (see the receipt's `reason`).
pub async fn deposits(
    State(state): State<AppState>,
    _admin: AdminAuth,
    ApiQuery(q): ApiQuery<DepositsQuery>,
) -> Result<Json<Vec<DepositReceipt>>, ApiError> {
    let status = q
        .status
        .as_deref()
        .map_or(Ok(ReceiptStatus::Rejected), ReceiptStatus::parse)?;
    let limit = q
        .limit
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let list = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.list_receipts_by_status(status, limit))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(list))
}

/// Query of `GET /v1/admin/series`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeriesQuery {
    /// `24h`, `7d` (the default), `30d` or `all`.
    #[serde(default)]
    pub period: Option<String>,
    /// Only this configured asset.
    #[serde(default)]
    pub asset: Option<String>,
    /// Only configured assets of this mode: `real` (on chain) or `play`.
    #[serde(default)]
    pub mode: Option<String>,
}

/// Response of `GET /v1/admin/series`.
#[derive(Debug, Serialize)]
pub struct SeriesReport {
    /// The period that was applied.
    pub period: &'static str,
    /// Start of the first bucket (Unix ms).
    pub from: u64,
    /// End of the last bucket (exclusive, Unix ms).
    pub to: u64,
    /// Length of every bucket in ms (an hour, a day or a week).
    pub bucket_ms: u64,
    /// Start of the previous period (equals `from` for `all`, which has no baseline).
    pub previous_from: u64,
    /// Money per asset; every series has one entry per bucket.
    pub assets: Vec<AssetSeries>,
    /// Account counts (not split by asset).
    pub players: PlayerSeries,
}

/// `GET /v1/admin/series?period&asset&mode`: revenue (rake and fees),
/// credited deposits and confirmed withdrawals per asset, and registered,
/// new and active players, in equal time buckets with the totals of the
/// previous period for comparison. Without `asset` and `mode`, every
/// configured asset appears, plus assets with bookings that are no longer
/// configured. Amounts are chips as decimal strings.
pub async fn series(
    State(state): State<AppState>,
    _admin: AdminAuth,
    ApiQuery(q): ApiQuery<SeriesQuery>,
) -> Result<Json<SeriesReport>, ApiError> {
    let period = Period::parse(q.period.as_deref().unwrap_or("7d"))?;
    if let Some(asset) = q.asset.as_deref()
        && state.config().asset(asset).is_none()
    {
        return Err(ApiError::invalid(format!("unknown asset {asset:?}")));
    }
    let mode = match q.mode.as_deref() {
        None => None,
        Some("real") => Some(false),
        Some("play") => Some(true),
        Some(other) => {
            return Err(ApiError::invalid(format!(
                "unknown mode {other:?} (real or play)"
            )));
        }
    };
    let only = q.asset.is_some() || mode.is_some();
    let now = state.clock().now();
    let report = state
        .blocking(move |s| {
            let ids: Vec<&str> = s
                .config()
                .assets
                .iter()
                .filter(|a| q.asset.as_deref().is_none_or(|id| id == a.id))
                .filter(|a| mode.is_none_or(|play| play == (a.kind == AssetKind::Play)))
                .map(|a| a.id.as_str())
                .collect();
            s.store()
                .with_read(|tx| {
                    let earliest = if period == Period::All {
                        tx.first_account_at()?
                    } else {
                        None
                    };
                    let window = Window::new(period, now, earliest);
                    Ok(SeriesReport {
                        period: period.as_str(),
                        from: window.from,
                        to: window.to,
                        bucket_ms: window.bucket_ms,
                        previous_from: window.previous_from(),
                        assets: tx.asset_series(&window, &ids, only)?,
                        players: tx.player_series(&window)?,
                    })
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(report))
}
