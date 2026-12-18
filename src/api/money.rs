//! Deposits, withdrawals and the Payroof webhook.

use axum::{
    Json,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};

use super::{
    auth::{Authed, OwnerAuthed},
    error::{ApiError, ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use crate::{
    chain::address::to_lower_hex,
    payroof::{EventKind, WebhookHeaders},
    store::{DepositInput, DepositOutcome, DepositReceipt, Withdrawal, reference_for_account},
};

/// Items returned by list endpoints when `limit` is absent.
pub const DEFAULT_LIST_LIMIT: u32 = 50;
/// Largest accepted `limit`.
pub const MAX_LIST_LIMIT: u32 = 200;

/// Query of the list endpoints.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitQuery {
    /// Maximum items (default 50, at most 200).
    #[serde(default)]
    pub limit: Option<u32>,
}

impl LimitQuery {
    fn limit(&self) -> u32 {
        self.limit
            .unwrap_or(DEFAULT_LIST_LIMIT)
            .clamp(1, MAX_LIST_LIMIT)
    }
}

/// One chain of `GET /v1/deposit-address`.
#[derive(Debug, Clone, Serialize)]
pub struct DepositChain {
    /// CAIP-2 chain, `eip155:<id>`.
    pub chain: String,
    /// EIP-155 chain id.
    pub chain_id: u64,
    /// Display name.
    pub name: String,
    /// Assets credited when sent to the address on this chain.
    pub assets: Vec<String>,
}

/// Response of `GET /v1/deposit-address`.
#[derive(Debug, Serialize)]
pub struct DepositAddressInfo {
    /// Your deposit address (lowercase), the same on every listed chain.
    pub address: String,
    /// Payroof reference of the account.
    pub reference: String,
    /// Every on-chain asset id credited when sent to this address.
    pub assets: Vec<String>,
    /// The chains and their assets.
    pub chains: Vec<DepositChain>,
}

/// `GET /v1/deposit-address`: allocates the account's address on first use
/// (idempotent; concurrent first requests converge on one address).
pub async fn deposit_address(
    State(state): State<AppState>,
    auth: Authed,
) -> Result<Json<DepositAddressInfo>, ApiError> {
    let permit = state.admit_new_activity().await?;
    let Some(payroof) = state.payroof() else {
        return Err(ApiError::not_found(
            "deposits are not enabled on this server",
        ));
    };
    let account = auth.account.id;
    let cfg = state.config();
    let onchain = || cfg.assets.iter().filter(|a| a.is_onchain());
    let assets: Vec<String> = onchain().map(|a| a.id.clone()).collect();
    let chains: Vec<DepositChain> = cfg
        .chains
        .iter()
        .map(|c| DepositChain {
            chain: c.caip2(),
            chain_id: c.id,
            name: c.display_name(),
            assets: onchain()
                .filter(|a| a.chain == Some(c.id))
                .map(|a| a.id.clone())
                .collect(),
        })
        .collect();
    let info = |address: String, reference: String| DepositAddressInfo {
        address,
        reference,
        assets: assets.clone(),
        chains: chains.clone(),
    };
    let lookup = |state: &AppState, account: String| {
        let state = state.clone();
        async move {
            state
                .blocking(move |s| {
                    s.store()
                        .with_read(|tx| tx.deposit_address(&account))
                        .map_err(ApiError::from)
                })
                .await
        }
    };
    if let Some(existing) = lookup(&state, account.clone()).await? {
        return Ok(Json(info(existing.address, existing.reference)));
    }
    let gate = state.allocation_lock(&account);
    let result = {
        let _turn = gate.lock().await;
        allocate(&state, payroof, &account, permit).await
    };
    drop(gate);
    state.release_allocation_lock(&account);
    let stored = result?;
    Ok(Json(info(stored.address, stored.reference)))
}

async fn allocate(
    state: &AppState,
    payroof: &crate::payroof::PayroofClient,
    account: &str,
    permit: tokio::sync::OwnedRwLockReadGuard<bool>,
) -> Result<crate::store::DepositAddress, ApiError> {
    // Another request may have finished while this one waited for its turn.
    let id = account.to_owned();
    if let Some(existing) = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.deposit_address(&id))
                .map_err(ApiError::from)
        })
        .await?
    {
        return Ok(existing);
    }
    let reference = reference_for_account(account);
    let address = payroof.allocate_address(&reference).await?;
    let id = account.to_owned();
    state
        .blocking(move |s| {
            let _permit = permit;
            s.store()
                .with_tx(|tx| {
                    tx.insert_deposit_address(
                        &id,
                        &to_lower_hex(&address),
                        &reference,
                        s.clock().now(),
                    )
                })
                .map_err(ApiError::from)
        })
        .await
}

/// `GET /v1/deposits`: the account's credited deposits, newest first.
pub async fn deposits(
    State(state): State<AppState>,
    auth: Authed,
    ApiQuery(q): ApiQuery<LimitQuery>,
) -> Result<Json<Vec<DepositReceipt>>, ApiError> {
    let (id, limit) = (auth.account.id, q.limit());
    let list = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.list_receipts(&id, limit))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(list))
}

/// Body of `POST /v1/withdrawals`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawalRequest {
    /// On-chain asset id.
    pub asset: String,
    /// Chips to send (the asset's `withdrawal_fee` is charged on top).
    pub chips: u64,
    /// Destination; defaults to the saved payout address.
    #[serde(default)]
    pub address: Option<String>,
}

/// `POST /v1/withdrawals`: holds `chips + fee` and queues the payout (201).
/// Owner only: agent keys get 403 `agent_key_forbidden`.
pub async fn request_withdrawal(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiJson(body): ApiJson<WithdrawalRequest>,
) -> Result<(StatusCode, Json<Withdrawal>), ApiError> {
    let permit = state.admit_new_activity().await?;
    let asset = state
        .config()
        .asset(&body.asset)
        .ok_or_else(|| ApiError::invalid(format!("unknown asset {:?}", body.asset)))?
        .clone();
    let policy = state.config().withdrawals.clone();
    let id = auth.account.id.clone();
    let withdrawal = state
        .blocking(move |s| {
            let _permit = permit;
            s.store()
                .with_tx(|tx| {
                    tx.request_withdrawal(
                        &id,
                        &asset,
                        body.chips,
                        body.address.as_deref(),
                        &policy,
                        s.clock().now(),
                    )
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(withdrawal)))
}

/// `GET /v1/withdrawals`: the account's withdrawals, newest first.
pub async fn withdrawals(
    State(state): State<AppState>,
    auth: Authed,
    ApiQuery(q): ApiQuery<LimitQuery>,
) -> Result<Json<Vec<Withdrawal>>, ApiError> {
    let (id, limit) = (auth.account.id, q.limit());
    let list = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.list_withdrawals(&id, limit))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(list))
}

/// `GET /v1/withdrawals/{id}`: one of the account's withdrawals (404 otherwise).
pub async fn withdrawal(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Withdrawal>, ApiError> {
    let account = auth.account.id;
    state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.withdrawal_of(&account, &id))
                .map_err(ApiError::from)
        })
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("withdrawal not found"))
}

/// `DELETE /v1/withdrawals/{id}`: cancels a withdrawal that is still pending
/// and refunds the hold (409 once it is signed or later). Owner only.
pub async fn cancel_withdrawal(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Withdrawal>, ApiError> {
    let account = auth.account.id.clone();
    let w = state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.cancel_withdrawal(&account, &id, s.clock().now()))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(w))
}

/// `POST /v1/payroof/webhook`: Payroof deliveries.
///
/// The signature (`payroof-signature: v1=<hex>` over `timestamp.body`) and the
/// timestamp tolerance are checked on the raw body (401 on failure, 400 for a
/// malformed event). Only `confirmed` events credit, once per `transfer`.
/// Events for unknown projects, chains, assets, references or addresses are
/// logged and answered with 204 so Payroof does not retry them forever;
/// database trouble answers 503 so it does. A deposit that cannot be credited
/// (it would overflow the account's balance) is recorded as a `rejected`
/// receipt with its reason, logged at `warn` and answered with 204: retrying
/// cannot help, and the event is neither lost nor delivered forever.
pub async fn webhook(
    State(state): State<AppState>,
    request: Request,
) -> Result<StatusCode, ApiError> {
    let (Some(verifier), Some(payroof)) = (state.webhook(), state.config().payroof.as_ref()) else {
        return Err(ApiError::not_found(
            "webhooks are not enabled on this server",
        ));
    };
    let (parts, body) = request.into_parts();
    let limit = state.config().server.max_body_bytes;
    let bytes = axum::body::to_bytes(Body::new(body), limit)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "webhook body too large",
            )
        })?;
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
    let headers = WebhookHeaders {
        id: header("payroof-id"),
        timestamp: header("payroof-timestamp"),
        signature: header("payroof-signature"),
    };
    let event = verifier.verify_and_parse(&headers, &bytes, state.clock().now() / 1000)?;
    if event.kind() != EventKind::Confirmed {
        tracing::debug!(event = %event.event, transfer = %event.transfer, "payroof event ignored");
        return Ok(StatusCode::NO_CONTENT);
    }
    let resolved = match event.resolve(payroof, &state.config().chains, &state.config().assets) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(transfer = %event.transfer, error = %e, "payroof deposit ignored");
            return Ok(StatusCode::NO_CONTENT);
        }
    };
    let outcome = state
        .blocking(move |s| {
            let now = s.clock().now();
            s.store()
                .with_tx(|tx| {
                    let Some(account) = tx.account_by_reference(&resolved.reference)? else {
                        tracing::warn!(transfer = %resolved.transfer, "payroof deposit for unknown reference ignored");
                        return Ok(None);
                    };
                    let address = to_lower_hex(&resolved.address);
                    if tx.account_by_deposit_address(&address)?.as_deref() != Some(&account) {
                        tracing::warn!(transfer = %resolved.transfer, "payroof deposit address does not match the reference; ignored");
                        return Ok(None);
                    }
                    let Some(asset) = s.config().asset(&resolved.asset_id) else {
                        return Ok(None);
                    };
                    tx.credit_deposit(
                        asset,
                        &DepositInput {
                            transfer: &resolved.transfer,
                            account: &account,
                            amount: resolved.amount,
                            tx: &resolved.transaction,
                            block_height: resolved.block_height,
                            block_hash: &resolved.block_hash,
                        },
                        now,
                    )
                    .map(Some)
                })
                .map_err(ApiError::from)
        })
        .await?;
    match outcome {
        Some(DepositOutcome::Credited { chips, dust }) => {
            tracing::info!(chips, dust = %dust, "deposit credited");
        }
        Some(DepositOutcome::Rejected { reason }) => {
            // 204 on purpose: the receipt is stored as `rejected` (visible to
            // the operator), so a retry could never succeed and would only be
            // delivered again and again.
            tracing::warn!(reason, "deposit rejected and recorded; nothing credited");
        }
        Some(DepositOutcome::Duplicate) => tracing::debug!("duplicate deposit delivery"),
        None => {}
    }
    Ok(StatusCode::NO_CONTENT)
}
