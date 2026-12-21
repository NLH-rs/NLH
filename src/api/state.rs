//! Shared application state.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
};

use alloy_primitives::Address;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

use super::{
    documents::Documents,
    error::ApiError,
    oauth::{MetadataFetcher, Oauth},
    ws::{self, WsShared},
};
use crate::{
    altcha::Altcha,
    chain::{HttpRpc, tx::parse_private_key},
    clock::Clock,
    config::{Config, ConfigErrors, Secret, Secrets},
    games::{GameError, Games},
    payroof::{PayroofClient, PayroofError, WebhookKey, WebhookVerifier},
    store::{Store, StoreError},
    voice::Voice,
};

/// Why the application could not be assembled.
#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    /// Configuration or secrets are invalid.
    #[error("{0}")]
    Config(#[from] ConfigErrors),
    /// The database could not be opened or used.
    #[error("{0}")]
    Store(#[from] StoreError),
    /// Stored games could not be restored.
    #[error("cannot restore games: {0}")]
    Games(#[from] GameError),
    /// The Payroof client could not be built.
    #[error("{0}")]
    Payroof(#[from] PayroofError),
    /// The chain RPC client could not be built.
    #[error("{0}")]
    Http(String),
    /// A secret has an unusable value.
    #[error("{0}")]
    Secret(String),
}

struct Inner {
    cfg: Arc<Config>,
    store: Store,
    games: Arc<Games>,
    clock: Clock,
    admin: Option<Secret>,
    payroof: Option<PayroofClient>,
    webhook: Option<WebhookVerifier>,
    rpcs: BTreeMap<u64, HttpRpc>,
    hot_wallet: Option<Address>,
    allocations: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Serializes account/payment admission with admin changes. The game
    /// driver uses the mirrored flag under the game registry lock instead.
    drain: Arc<RwLock<bool>>,
    ws: Arc<WsShared>,
    altcha: Option<Altcha>,
    voice: Option<Voice>,
    /// OAuth for MCP clients; `None` when `[oauth]` is off.
    oauth: Option<Oauth>,
    /// Responses built from the configuration once.
    documents: Documents,
    prices: super::prices::Prices,
    share_jobs: Arc<tokio::sync::Semaphore>,
    /// Slots for requests that wait for a turn (long polls and the MCP
    /// `wait_for_turn` tool); see [`super::turns`].
    turn_waiters: Arc<tokio::sync::Semaphore>,
}

/// Everything a request handler needs; cheap to clone.
///
/// Blocking work (SQLite, game mutations) must go through
/// [`AppState::blocking`], never run directly on the async runtime.
#[derive(Clone)]
pub struct AppState(Arc<Inner>);

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppState")
    }
}

impl AppState {
    /// Validates the configuration against the secrets, restores the games
    /// from `store` and builds the outbound clients.
    pub fn new(
        cfg: Config,
        secrets: &Secrets,
        store: Store,
        clock: Clock,
    ) -> Result<Self, StartupError> {
        cfg.validate()?;
        secrets.check(&cfg)?;
        let cfg = Arc::new(cfg);
        let games = Arc::new(Games::load(store.clone(), Arc::clone(&cfg), clock.now())?);
        let (mut payroof, mut webhook) = (None, None);
        if let (Some(p), true) = (&cfg.payroof, cfg.has_onchain_assets()) {
            if let Some(token) = &secrets.payroof_token {
                payroof = Some(PayroofClient::new(p, &cfg.chains, token)?);
            }
            if let Some(secret) = &secrets.payroof_webhook_secret {
                let key = WebhookKey::parse(secret)
                    .map_err(|e| StartupError::Secret(format!("webhook secret: {e}")))?;
                webhook = Some(WebhookVerifier::new(key, p.webhook_tolerance_secs));
            }
        }
        let rpcs = cfg
            .chains
            .iter()
            .map(|c| {
                HttpRpc::new(
                    &c.rpc_url,
                    std::time::Duration::from_secs(c.rpc_timeout_secs),
                )
                .map(|rpc| (c.id, rpc))
                .map_err(|e| StartupError::Http(e.to_string()))
            })
            .collect::<Result<_, _>>()?;
        let hot_wallet = secrets
            .payout_private_key
            .as_ref()
            .map(|k| {
                parse_private_key(k.expose())
                    .map(|s| s.address())
                    .map_err(|e| StartupError::Secret(format!("payout key: {e}")))
            })
            .transpose()?;
        let ws = Arc::new(WsShared::new(&cfg.websocket));
        let altcha = cfg
            .altcha
            .enabled
            .then(|| Altcha::new(&cfg.altcha, secrets.altcha_hmac_key.as_ref()))
            .transpose()
            .map_err(|e| StartupError::Secret(format!("altcha key: {e}")))?;
        let voice = Voice::new(&cfg.voice);
        let documents = Documents::build(&cfg, voice.is_some());
        Ok(Self(Arc::new(Inner {
            store,
            games,
            clock,
            admin: secrets.admin_token.clone(),
            payroof,
            webhook,
            rpcs,
            hot_wallet,
            allocations: Mutex::new(HashMap::new()),
            drain: Arc::new(RwLock::new(false)),
            ws,
            altcha,
            voice,
            oauth: Oauth::new(&cfg),
            documents,
            prices: Default::default(),
            share_jobs: Arc::new(tokio::sync::Semaphore::new(cfg.server.max_share_jobs)),
            // A separate budget: a waiter gives its admission slot back while
            // it sleeps (see `guard::Admission`), so waiters can never starve
            // other requests of `max_inflight`.
            turn_waiters: Arc::new(tokio::sync::Semaphore::new(cfg.server.max_turn_waiters)),
            cfg,
        })))
    }

    /// The validated configuration.
    pub fn config(&self) -> &Config {
        &self.0.cfg
    }

    /// The database handle.
    pub fn store(&self) -> &Store {
        &self.0.store
    }

    pub(super) fn share_slot(&self) -> Result<tokio::sync::OwnedSemaphorePermit, ApiError> {
        Arc::clone(&self.0.share_jobs)
            .try_acquire_owned()
            .map_err(|_| {
                ApiError::new(
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "share_busy",
                    "too many share requests, retry shortly",
                )
                .retry_after(1)
            })
    }

    /// The game runtime (drive it with [`Games::tick`] in tests).
    pub fn games(&self) -> &Arc<Games> {
        &self.0.games
    }

    /// The time source.
    pub fn clock(&self) -> &Clock {
        &self.0.clock
    }

    pub(crate) fn drain_gate(&self) -> Arc<RwLock<bool>> {
        Arc::clone(&self.0.drain)
    }

    /// Hold the permit through admission, including any detached blocking
    /// commit, so a successful drain cannot race that work.
    pub(super) async fn admit_new_activity(&self) -> Result<OwnedRwLockReadGuard<bool>, ApiError> {
        let permit = self.drain_gate().read_owned().await;
        if *permit {
            Err(ApiError::from(GameError::Draining))
        } else {
            Ok(permit)
        }
    }

    pub(super) fn admin_secret(&self) -> Option<&Secret> {
        self.0.admin.as_ref()
    }

    pub(super) fn payroof(&self) -> Option<&PayroofClient> {
        self.0.payroof.as_ref()
    }

    pub(super) fn webhook(&self) -> Option<&WebhookVerifier> {
        self.0.webhook.as_ref()
    }

    /// The RPC client of a configured chain.
    pub(super) fn rpc(&self, chain: u64) -> Option<&HttpRpc> {
        self.0.rpcs.get(&chain)
    }

    /// Every configured chain's RPC client, by chain id.
    pub(super) fn rpcs(&self) -> &BTreeMap<u64, HttpRpc> {
        &self.0.rpcs
    }

    pub(super) fn hot_wallet(&self) -> Option<Address> {
        self.0.hot_wallet
    }

    /// The proof-of-work service; `None` when `[altcha]` is disabled.
    pub(super) fn altcha(&self) -> Option<&Altcha> {
        self.0.altcha.as_ref()
    }

    /// The voice chat service; `None` when `[voice]` is disabled.
    pub fn voice(&self) -> Option<&Voice> {
        self.0.voice.as_ref()
    }

    pub(super) fn documents(&self) -> &Documents {
        &self.0.documents
    }

    pub(super) fn prices(&self) -> &super::prices::Prices {
        &self.0.prices
    }

    /// The OAuth service; `None` when `[oauth]` is off.
    pub(super) fn oauth(&self) -> Option<&Oauth> {
        self.0.oauth.as_ref()
    }

    /// Replaces how OAuth fetches client metadata documents (the default
    /// fetches over the public internet with SSRF guards). For tests and
    /// embedders that must not touch the network; a no-op when `[oauth]` is off.
    pub fn set_oauth_metadata_fetcher(&self, fetcher: Arc<dyn MetadataFetcher>) {
        if let Some(oauth) = self.oauth() {
            oauth.set_fetcher(fetcher);
        }
    }

    pub(super) fn ws(&self) -> &Arc<WsShared> {
        &self.0.ws
    }

    pub(super) fn turn_waiters(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.0.turn_waiters
    }

    /// Turns `true` when the server shuts down: long polls end then.
    pub(super) fn stop_signal(&self) -> tokio::sync::watch::Receiver<bool> {
        self.0.ws.stop_signal()
    }

    /// Tells every WebSocket connection to close (code 1001, going away) and
    /// ends waiting turn long polls. Called when the server shuts down; new
    /// upgrades are refused.
    pub fn close_websockets(&self) {
        self.0.ws.close_all();
    }

    /// How much rendering the WebSocket layer did and shared so far.
    pub fn websocket_stats(&self) -> ws::WsStats {
        self.0.ws.stats()
    }

    /// Waits until all WebSocket connections are gone, at most `grace`.
    /// Returns whether they all closed.
    pub async fn drain_websockets(&self, grace: std::time::Duration) -> bool {
        self.0.ws.drain(grace).await
    }

    /// Runs `f` on the blocking pool so SQLite never stalls the async runtime.
    pub async fn blocking<T, F>(&self, f: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&AppState) -> Result<T, ApiError> + Send + 'static,
    {
        let this = self.clone();
        match tokio::task::spawn_blocking(move || f(&this)).await {
            Ok(result) => result,
            Err(e) => Err(ApiError::internal(format!("blocking task failed: {e}"))),
        }
    }

    /// The lock serializing deposit-address allocation for one account, so
    /// concurrent first requests make a single upstream call.
    pub(super) fn allocation_lock(&self, account: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self
            .0
            .allocations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(map.entry(account.to_owned()).or_default())
    }

    /// Drops the lock entry once nobody else waits on it.
    pub(super) fn release_allocation_lock(&self, account: &str) {
        let mut map = self
            .0
            .allocations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.get(account).is_some_and(|l| Arc::strong_count(l) <= 1) {
            map.remove(account);
        }
    }
}
