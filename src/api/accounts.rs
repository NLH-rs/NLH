//! Public configuration and account endpoints.

use std::collections::BTreeMap;

use axum::{Json, body::Bytes, extract::State, http::StatusCode, response::Response};
use serde::{Deserialize, Serialize};

use super::{
    altcha::Proof,
    auth::{Authed, OwnerAuthed},
    documents::json,
    error::{ApiError, ApiJson},
    state::AppState,
};
use crate::{
    config::{AssetConfig, AssetKind, ChainConfig, Config, RoomConfig},
    games::PlayerGames,
    store::{Account, validate_name},
};

/// One configured asset, as listed by `GET /v1/assets`.
#[derive(Debug, Serialize)]
pub struct AssetInfo {
    /// Asset id used in every other endpoint.
    pub id: String,
    /// `play`, `native` or `erc20`.
    pub kind: &'static str,
    /// Display symbol.
    pub symbol: String,
    /// Approximate USD per whole token; never used for accounting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usd_price: Option<f64>,
    /// Token decimals (on-chain assets).
    pub decimals: Option<u8>,
    /// Base units per chip as a decimal string (on-chain assets).
    pub unit: Option<String>,
    /// ERC-20 contract (lowercase).
    pub contract: Option<String>,
    /// EIP-155 chain id (on-chain assets).
    pub chain_id: Option<u64>,
    /// Chain display name (on-chain assets).
    pub chain: Option<String>,
    /// Block explorer origin of the chain (on-chain assets; `null` when none
    /// is configured), for links of the form `<explorer_url>/tx/<hash>`.
    pub explorer_url: Option<String>,
    /// Chips granted at sign-up (play assets).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starting_balance: Option<u64>,
    /// Smallest withdrawal in chips (on-chain assets).
    pub min_withdrawal: Option<u64>,
    /// Largest withdrawal in chips (on-chain assets).
    pub max_withdrawal: Option<u64>,
    /// Chips kept per withdrawal (on-chain assets).
    pub withdrawal_fee: Option<u64>,
}

fn asset_info(a: &AssetConfig, chain: Option<&ChainConfig>, usd_price: Option<f64>) -> AssetInfo {
    let onchain = a.is_onchain();
    AssetInfo {
        id: a.id.clone(),
        kind: a.kind.as_str(),
        symbol: a.symbol.clone(),
        usd_price,
        decimals: a.decimals,
        unit: onchain.then(|| a.unit_value().to_string()),
        contract: a.contract.clone(),
        chain_id: chain.filter(|_| onchain).map(|c| c.id),
        chain: chain.filter(|_| onchain).map(ChainConfig::display_name),
        explorer_url: chain
            .filter(|_| onchain)
            .and_then(|c| c.explorer_url.clone()),
        starting_balance: (!onchain).then_some(a.starting_balance),
        min_withdrawal: onchain.then_some(a.min_withdrawal),
        max_withdrawal: onchain.then_some(a.max_withdrawal),
        withdrawal_fee: onchain.then_some(a.withdrawal_fee),
    }
}

/// The body of `GET /v1/assets`.
pub(super) fn assets_document(cfg: &Config, prices: &BTreeMap<String, f64>) -> Bytes {
    let assets: Vec<AssetInfo> = cfg
        .assets
        .iter()
        .map(|a| asset_info(a, cfg.asset_chain(a), prices.get(&a.id).copied()))
        .collect();
    serialize(&assets)
}

/// `GET /v1/assets`: public limits and any fresh display quotes.
pub async fn assets(State(state): State<AppState>) -> Response {
    let cfg = state.config();
    if !cfg.prices.sources.is_empty() {
        let quotes = state.prices().fresh(cfg.prices.max_age_secs);
        if !quotes.is_empty() {
            return json(assets_document(cfg, &quotes));
        }
    }
    json(state.documents().assets.clone())
}

fn serialize<T: Serialize>(value: &T) -> Bytes {
    // Plain data structures: serialization cannot fail.
    serde_json::to_vec(value).unwrap_or_default().into()
}

/// Body of `GET /v1/room`: the `[room]` section plus what the room offers.
#[derive(Debug, Serialize)]
pub struct RoomInfo {
    #[serde(flatten)]
    room: RoomConfig,
    money_mode: MoneyMode,
    voice: VoiceInfo,
    web_url: Option<String>,
    invitations: InvitationRates,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum MoneyMode {
    Play,
    Real,
    Both,
}

#[derive(Debug, Serialize)]
struct InvitationRates {
    inviter_bps: u16,
    friend_bps: u16,
}

/// `voice` of `GET /v1/room`.
#[derive(Debug, Serialize)]
struct VoiceInfo {
    /// Table voice chat is available.
    enabled: bool,
    /// ... also at tables whose asset is not play chips.
    real_money: bool,
}

/// `GET /v1/room`: the room's name, logo and look for the web client (the
/// `[room]` section as configured) and whether table voice chat is on
/// (`voice`). Public.
pub async fn room(State(state): State<AppState>) -> Response {
    json(state.documents().room.clone())
}

/// The body of `GET /v1/room`; `voice` is whether voice chat runs.
pub(super) fn room_document(cfg: &Config, voice: bool) -> Bytes {
    let money_mode = match (
        cfg.assets.iter().any(|asset| asset.kind == AssetKind::Play),
        cfg.has_onchain_assets(),
    ) {
        (true, true) => MoneyMode::Both,
        (false, true) => MoneyMode::Real,
        (_, false) => MoneyMode::Play, // Valid configurations have at least one asset.
    };
    serialize(&RoomInfo {
        room: cfg.room.clone(),
        money_mode,
        web_url: cfg.server.web_url.clone(),
        invitations: InvitationRates {
            inviter_bps: cfg.referrals.inviter_bps,
            friend_bps: cfg.referrals.friend_bps,
        },
        voice: VoiceInfo {
            enabled: voice,
            real_money: cfg.voice.real_money,
        },
    })
}

/// Body of `POST /v1/accounts`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateAccount {
    /// Display name (1 to `accounts.max_name_bytes` bytes).
    pub name: String,
    /// Public number of the inviting player. Only accepted at sign-up.
    pub invited_by: Option<u64>,
}

/// Response of `POST /v1/accounts`.
#[derive(Debug, Serialize)]
pub struct CreatedAccount {
    /// Public number for sharing invitations, not a credential.
    pub invite_number: u64,
    /// Account id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The API token; shown exactly once.
    pub token: String,
}

/// `POST /v1/accounts`: registers an account, crediting each play asset's
/// starting balance. Public, rate limited per peer (`signups_per_minute`) and
/// guarded by a proof of work (the `Altcha` header, see [`Proof`]). Names are
/// unique case-insensitively: 409 `name_taken`.
pub async fn create_account(
    State(state): State<AppState>,
    proof: Proof,
    ApiJson(body): ApiJson<CreateAccount>,
) -> Result<(StatusCode, Json<CreatedAccount>), ApiError> {
    let permit = state.admit_new_activity().await?;
    // A malformed name is refused before the proof is spent.
    validate_name(&body.name, &state.config().accounts)?;
    proof.require(&state)?;
    let created = state
        .blocking(move |s| {
            let _permit = permit;
            let cfg = s.config();
            s.store()
                .with_tx(|tx| {
                    tx.create_account_with_invite(
                        &body.name,
                        &cfg.accounts,
                        &cfg.assets,
                        s.clock().now(),
                        body.invited_by,
                    )
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedAccount {
            invite_number: created.account.invite_number,
            id: created.account.id,
            name: created.account.name,
            token: created.token,
        }),
    ))
}

/// Response of `GET /v1/me`.
#[derive(Debug, Serialize)]
pub struct Me {
    /// Public number for sharing invitations.
    pub invite_number: u64,
    /// Inviting player's number, if supplied at sign-up.
    pub invited_by: Option<u64>,
    /// Account id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Chips per configured asset (zero included).
    pub balances: BTreeMap<String, u64>,
    /// Chips of each withdrawable (on-chain) asset the account may withdraw
    /// now: its balance minus the deposits not played through yet. Winnings
    /// above the deposits count at once.
    pub withdrawable: BTreeMap<String, u64>,
    /// Deposited chips of each withdrawable asset that unlock as the account
    /// plays (see `[withdrawals]`).
    pub locked: BTreeMap<String, u64>,
    /// Saved payout address.
    pub payout_address: Option<String>,
    /// Withdraw cash-outs and prizes automatically.
    pub auto_withdraw: bool,
    /// Creation time, Unix ms.
    pub created_at: u64,
    /// The cash seats and live tournaments of the account.
    pub games: PlayerGames,
}

impl Me {
    /// Builds the response from the account, its non-zero balances and its
    /// locked deposit chips per asset; every configured asset appears in
    /// `balances`, zero included, every on-chain one in `withdrawable` and
    /// `locked`. Shared with the WebSocket
    /// `account` topic so both show exactly the same JSON.
    pub(super) fn build(
        account: Account,
        mut balances: BTreeMap<String, u64>,
        locks: &BTreeMap<String, u64>,
        assets: &[AssetConfig],
        games: PlayerGames,
    ) -> Self {
        let (mut withdrawable, mut locked) = (BTreeMap::new(), BTreeMap::new());
        for a in assets {
            let balance = *balances.entry(a.id.clone()).or_insert(0);
            if a.is_onchain() {
                // Locked chips are part of the balance unless they were played away.
                let lock = locks.get(&a.id).copied().unwrap_or(0).min(balance);
                locked.insert(a.id.clone(), lock);
                withdrawable.insert(a.id.clone(), balance - lock);
            }
        }
        Self {
            invite_number: account.invite_number,
            invited_by: account.invited_by,
            id: account.id,
            name: account.name,
            balances,
            withdrawable,
            locked,
            payout_address: account.payout_address,
            auto_withdraw: account.auto_withdraw,
            created_at: account.created_at,
            games,
        }
    }
}

/// `GET /v1/me`: the account and its balances (chips in games are not included).
pub async fn me(State(state): State<AppState>, auth: Authed) -> Result<Json<Me>, ApiError> {
    load_me(&state, auth.account).await.map(Json)
}

/// Builds the [`Me`] of `account` (shared with the MCP `get_account` tool).
pub(super) async fn load_me(state: &AppState, account: Account) -> Result<Me, ApiError> {
    let id = account.id.clone();
    let bps = state.config().withdrawals.playthrough_bps;
    let (balances, locks, games) = state
        .blocking(move |s| {
            let games = id
                .parse()
                .map(|player| s.games().player_games(player))
                .unwrap_or_default();
            let (balances, locks) = s
                .store()
                .with_read(|tx| Ok((tx.balances(&id)?, tx.locked_chips(&id, bps)?)))
                .map_err(ApiError::from)?;
            Ok((balances, locks, games))
        })
        .await?;
    Ok(Me::build(
        account,
        balances,
        &locks,
        &state.config().assets,
        games,
    ))
}

/// Response of `POST /v1/me/token`.
#[derive(Debug, Serialize)]
pub struct Token {
    /// The new token; the old one stops working at once.
    pub token: String,
}

/// `POST /v1/me/token`: rotates the account token (owner only; agent keys are
/// not affected and stay valid).
pub async fn rotate_token(
    State(state): State<AppState>,
    auth: OwnerAuthed,
) -> Result<Json<Token>, ApiError> {
    let id = auth.account.id.clone();
    let token = state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.rotate_token(&id))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(Token { token }))
}

/// Body of `PUT /v1/me/payout`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayoutSettings {
    /// Destination address (EIP-55 or all-lowercase), or `null` to clear it.
    #[serde(default)]
    pub address: Option<String>,
    /// Queue a withdrawal whenever chips return from a game; needs an address.
    #[serde(default)]
    pub auto_withdraw: bool,
}

/// `PUT /v1/me/payout`: sets the payout address and the auto-withdraw flag.
pub async fn set_payout(
    State(state): State<AppState>,
    auth: OwnerAuthed,
    ApiJson(body): ApiJson<PayoutSettings>,
) -> Result<Json<Account>, ApiError> {
    let permit = state.admit_new_activity().await?;
    let id = auth.account.id.clone();
    let account = state
        .blocking(move |s| {
            let _permit = permit;
            s.store()
                .with_tx(|tx| {
                    tx.set_payout_settings(
                        &id,
                        body.address.as_deref(),
                        body.auto_withdraw,
                        s.clock().now(),
                    )
                })
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(account))
}
