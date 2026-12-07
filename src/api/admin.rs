//! Operator endpoints, enabled by `NLH_ADMIN_TOKEN`.

use std::{collections::BTreeMap, str::FromStr};

use alloy_primitives::U256;
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};

use super::{
    auth::AdminAuth,
    error::{ApiError, ApiQuery},
    money::{DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT},
    state::AppState,
};
use crate::{
    chain::{ChainRpc, address::to_lower_hex},
    config::AssetKind,
    store::{
        AssetRevenue, AssetTreasury, DepositReceipt, ReceiptStatus, Withdrawal, WithdrawalStatus,
    },
};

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
    let mut balances = BTreeMap::new();
    for asset in state.config().assets.iter().filter(|a| a.is_onchain()) {
        let Some(rpc) = asset.chain.and_then(|c| state.rpc(c)) else {
            continue;
        };
        let raw = match (asset.kind, asset.contract_address()) {
            (AssetKind::Native, _) => rpc.native_balance(address).await,
            (_, Some(token)) => rpc.erc20_balance(token, address).await,
            _ => continue,
        };
        let unit = U256::from(asset.unit_value().max(1));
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
        balances.insert(asset.id.clone(), entry);
    }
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
