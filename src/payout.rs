//! Hot wallet payout workers, one per configured chain.
//!
//! Each worker owns the withdrawals of its chain. Every [`PayoutWorker::tick`]:
//! 1. verifies once that the RPC node serves the worker's chain id;
//! 2. tracks in-flight withdrawals (`signed`/`broadcast`, by nonce): rebroadcasts
//!    transactions without a receipt (idempotent, which also covers restarts),
//!    marks them `confirmed` after the chain's `confirmations` blocks, or
//!    `failed` (refunding `chips + fee`) when they reverted on chain;
//! 3. claims `pending` withdrawals FIFO while fewer than `payout.max_pending`
//!    are in flight on the chain and the fee is under the chain's fee cap: the
//!    gas limit is `max(configured minimum, eth_estimateGas + 25%)` (L2s such
//!    as Arbitrum charge more than 21000 for a plain transfer), the nonce is
//!    reserved as `max(db next, chain pending)`, the EIP-1559 transaction is
//!    built and signed, and the signed bytes are persisted (`signed`) in ONE
//!    database transaction BEFORE anything is broadcast; then it is broadcast
//!    (`broadcast`).
//!
//! Success is judged only by the receipt's `status`: return data is never
//! decoded, so ERC-20 contracts whose `transfer` returns nothing (USDT on
//! Ethereum mainnet) are paid like any other. Fee cap and priority fee come
//! from the chain's configuration (Polygon needs a tip of 25 to 30 gwei).
//!
//! The worker never fabricates a failure for infrastructure problems: RPC
//! errors only delay work. A transaction whose nonce was consumed by someone
//! else is logged loudly and left for an operator (no automatic refund, as the
//! node's view might be stale).
//!
//! Database calls are short blocking calls on the worker task.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use alloy_consensus::{Transaction, TxEnvelope};
use alloy_eips::eip2718::Decodable2718;
use alloy_primitives::{Address, B256, U256};
use alloy_signer_local::PrivateKeySigner;
use tokio::sync::{RwLock, watch};

use crate::{
    chain::{
        ChainError, ChainRpc,
        address::{parse_address, to_lower_hex},
        tx::{SignError, TransferAsset, TransferRequest, build_transfer, sign_tx, transfer_call},
    },
    config::{AssetConfig, AssetKind, ChainConfig, Config, PayoutConfig},
    store::{Store, StoreError, Withdrawal, WithdrawalStatus},
    unix_millis,
};

/// Worker failures (a failed tick is retried on the next poll).
#[derive(Debug, thiserror::Error)]
pub enum PayoutError {
    /// RPC problem.
    #[error("chain: {0}")]
    Chain(#[from] ChainError),
    /// Database problem.
    #[error("store: {0}")]
    Store(#[from] StoreError),
    /// Signing problem.
    #[error("signing: {0}")]
    Sign(#[from] SignError),
    /// The node serves a different chain than configured.
    #[error("rpc node serves chain {got}, configured chain is {expected}")]
    ChainMismatch {
        /// Configured chain id.
        expected: u64,
        /// Chain id reported by the node.
        got: u64,
    },
    /// The worker cannot run with this configuration.
    #[error("payout configuration: {0}")]
    Config(String),
}

/// What one tick did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Withdrawals signed and persisted.
    pub signed: u32,
    /// Withdrawals (re)broadcast and marked `broadcast`.
    pub broadcast: u32,
    /// Withdrawals confirmed.
    pub confirmed: u32,
    /// Withdrawals failed and refunded.
    pub failed: u32,
    /// New payouts were postponed because the network fee exceeds the cap.
    pub waiting_for_fee: bool,
    /// New payouts were postponed because the hot wallet cannot cover them.
    pub underfunded: bool,
}

/// The payout worker of one chain, generic over the chain connection.
pub struct PayoutWorker<R: ChainRpc> {
    store: Store,
    rpc: R,
    signer: PrivateKeySigner,
    cfg: PayoutConfig,
    chain: ChainConfig,
    /// Fee cap in wei.
    max_fee_cap: u128,
    /// Priority fee in wei.
    priority_fee: u128,
    /// The assets of this chain.
    assets: Vec<AssetConfig>,
    chain_verified: AtomicBool,
    drain: Option<Arc<RwLock<bool>>>,
}

fn is_transport(e: &ChainError) -> bool {
    matches!(e, ChainError::Transport(_))
}

impl<R: ChainRpc> PayoutWorker<R> {
    /// Creates the worker of the configured chain `chain_id`.
    pub fn new(
        store: Store,
        rpc: R,
        signer: PrivateKeySigner,
        cfg: &Config,
        chain_id: u64,
    ) -> Result<Self, PayoutError> {
        let chain = cfg
            .chain(chain_id)
            .cloned()
            .ok_or_else(|| PayoutError::Config(format!("chain {chain_id} is not configured")))?;
        Ok(Self {
            store,
            rpc,
            signer,
            cfg: cfg.payout.clone(),
            max_fee_cap: chain.max_fee_per_gas(&cfg.payout),
            priority_fee: chain.priority_fee(&cfg.payout),
            assets: cfg
                .assets
                .iter()
                .filter(|a| a.chain == Some(chain_id))
                .cloned()
                .collect(),
            chain,
            chain_verified: AtomicBool::new(false),
            drain: None,
        })
    }

    /// Pauses signing pending withdrawals during a deploy drain. Already
    /// signed bytes remain eligible for receipt tracking and rebroadcast.
    pub(crate) fn with_drain(mut self, drain: Arc<RwLock<bool>>) -> Self {
        self.drain = Some(drain);
        self
    }

    /// The EIP-155 id of the worker's chain.
    pub fn chain_id(&self) -> u64 {
        self.chain.id
    }

    /// The hot wallet address.
    pub fn address(&self) -> Address {
        self.signer.address()
    }

    /// Runs ticks every `poll_interval_ms` until `shutdown` turns `true` (or its
    /// sender is dropped). Errors are logged and retried.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let chain = self.chain.display_name();
        tracing::info!(address = %to_lower_hex(&self.address()), %chain, "payout worker started");
        let poll = Duration::from_millis(self.cfg.poll_interval_ms);
        loop {
            if *shutdown.borrow() {
                break;
            }
            match self.tick(unix_millis()).await {
                Ok(r) if r != TickReport::default() => tracing::info!(%chain, ?r, "payout tick"),
                Ok(_) => {}
                Err(e) => tracing::warn!(%chain, error = %e, "payout tick failed; will retry"),
            }
            tokio::select! {
                () = tokio::time::sleep(poll) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
        tracing::info!(%chain, "payout worker stopped");
    }

    /// One pass over in-flight and pending withdrawals.
    pub async fn tick(&self, now: u64) -> Result<TickReport, PayoutError> {
        self.verify_chain().await?;
        let mut report = TickReport::default();
        self.track_in_flight(now, &mut report).await?;
        self.sign_pending(now, &mut report).await?;
        Ok(report)
    }

    async fn verify_chain(&self) -> Result<(), PayoutError> {
        if self.chain_verified.load(Ordering::Relaxed) {
            return Ok(());
        }
        let got = self.rpc.chain_id().await?;
        if got != self.chain.id {
            return Err(PayoutError::ChainMismatch {
                expected: self.chain.id,
                got,
            });
        }
        self.chain_verified.store(true, Ordering::Relaxed);
        Ok(())
    }

    async fn track_in_flight(&self, now: u64, report: &mut TickReport) -> Result<(), PayoutError> {
        let chain = self.chain.id;
        let in_flight = self.store.with_read(|tx| tx.in_flight_withdrawals(chain))?;
        if in_flight.is_empty() {
            return Ok(());
        }
        let head = self.rpc.block_number().await?;
        for w in in_flight {
            let Some(hash) = w.tx_hash.as_deref().and_then(|h| h.parse::<B256>().ok()) else {
                tracing::error!(withdrawal = %w.id, "in-flight withdrawal without a valid tx hash");
                continue;
            };
            let receipt = self.rpc.transaction_receipt(hash).await?;
            // A receipt from a block the head has not reached yet (a lagging or
            // load-balanced RPC) counts as unconfirmed, not as one confirmation.
            let confirmations = |block: u64| {
                if block > head { 0 } else { head - block + 1 }
            };
            match receipt {
                // A revert refunds the hold, so it waits for the same depth as
                // a success: a reorg could still turn it into a mined transfer.
                Some(r)
                    if !r.success && confirmations(r.block_number) >= self.chain.confirmations =>
                {
                    let msg = format!("transaction {} reverted in block {}", hash, r.block_number);
                    self.store.with_tx(|tx| tx.mark_failed(&w.id, &msg, now))?;
                    tracing::warn!(withdrawal = %w.id, %hash, block = r.block_number, "payout reverted; refunded");
                    report.failed += 1;
                }
                Some(r) => {
                    if r.success && confirmations(r.block_number) >= self.chain.confirmations {
                        self.store
                            .with_tx(|tx| tx.mark_confirmed(&w.id, r.block_number, now))?;
                        tracing::info!(withdrawal = %w.id, %hash, block = r.block_number, "payout confirmed");
                        report.confirmed += 1;
                    } else if w.status == WithdrawalStatus::Signed {
                        self.store.with_tx(|tx| tx.mark_broadcast(&w.id, now))?;
                        report.broadcast += 1;
                    }
                }
                None => self.rebroadcast(&w, hash, now, report).await?,
            }
        }
        Ok(())
    }

    async fn rebroadcast(
        &self,
        w: &Withdrawal,
        hash: B256,
        now: u64,
        report: &mut TickReport,
    ) -> Result<(), PayoutError> {
        let Some(raw) = w
            .raw_tx
            .as_deref()
            .and_then(|r| r.strip_prefix("0x"))
            .and_then(|r| hex::decode(r).ok())
        else {
            tracing::error!(withdrawal = %w.id, "in-flight withdrawal without valid raw tx");
            return Ok(());
        };
        match self.rpc.send_raw_transaction(&raw, hash).await {
            Ok(outcome) => {
                if w.status == WithdrawalStatus::Signed {
                    self.store.with_tx(|tx| tx.mark_broadcast(&w.id, now))?;
                    report.broadcast += 1;
                    tracing::info!(withdrawal = %w.id, %hash, ?outcome, "payout broadcast");
                }
                Ok(())
            }
            Err(e) if is_transport(&e) => Err(e.into()),
            Err(ChainError::NonceTooLow) => {
                tracing::error!(
                    withdrawal = %w.id, %hash, nonce = ?w.nonce,
                    "payout nonce was consumed by another transaction; operator action required"
                );
                Ok(())
            }
            Err(e) => {
                tracing::warn!(withdrawal = %w.id, %hash, error = %e, "payout broadcast rejected; will retry");
                Ok(())
            }
        }
    }

    async fn sign_pending(&self, now: u64, report: &mut TickReport) -> Result<(), PayoutError> {
        if let Some(drain) = &self.drain
            && *drain.read().await
        {
            return Ok(());
        }
        let chain = self.chain.id;
        let in_flight = self.store.with_read(|tx| tx.in_flight_withdrawals(chain))?;
        let slots = (self.cfg.max_pending as usize).saturating_sub(in_flight.len());
        if slots == 0 {
            return Ok(());
        }
        let limit = u32::try_from(slots).unwrap_or(u32::MAX);
        let pending = self
            .store
            .with_read(|tx| tx.pending_withdrawals(chain, limit, now))?;
        if pending.is_empty() {
            return Ok(());
        }
        let fees = self.rpc.fee_data().await?;
        let (cap, priority) = (self.max_fee_cap, self.priority_fee);
        let base = fees.base_fee.unwrap_or(fees.gas_price);
        if base.saturating_add(priority) > cap {
            tracing::info!(
                base_fee = base,
                cap,
                "network fee above cap; payouts are waiting"
            );
            report.waiting_for_fee = true;
            return Ok(());
        }
        let max_fee = base.saturating_mul(2).saturating_add(priority).min(cap);
        let priority = priority.min(max_fee);

        // `latest` does not include the mempool. Start with everything still
        // outstanding, even after a restart, then debit each new signature
        // from this pass's balance snapshot. A mined but unconfirmed transfer
        // may be counted twice until finality; waiting is safer than overdrawing.
        let mut spend = WalletSpend::default();
        for w in &in_flight {
            spend.include_signed(w)?;
        }
        let native = self.rpc.native_balance(self.address()).await?;
        let mut balances = HashMap::new();
        for w in pending {
            let Some(mut plan) = self.plan(&w, now)? else {
                continue;
            };
            plan.gas_limit = self.gas_limit(&plan).await?;
            spend.include(plan.asset, plan.amount, plan.gas_limit, max_fee);
            let mut funded = spend.native <= native;
            if funded && let TransferAsset::Erc20(token) = plan.asset {
                let balance = match balances.entry(token) {
                    std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        *e.insert(self.rpc.erc20_balance(token, self.address()).await?)
                    }
                };
                funded = spend.tokens[&token] <= balance;
            }
            if !funded {
                tracing::warn!(withdrawal = %w.id, "hot wallet balance too low; payouts are waiting");
                report.underfunded = true;
                break;
            }
            let chain_nonce = self.rpc.pending_nonce(self.address()).await?;
            // Serialize signing with the transition. Never hold the gate
            // across RPC: once the bytes are durable, broadcasting them is
            // recovery work even if the drain is enabled in the meantime.
            let permit = match &self.drain {
                Some(drain) => Some(drain.read().await),
                None => None,
            };
            if permit.as_ref().is_some_and(|draining| **draining) {
                break;
            }
            let signed = self.store.with_tx(|tx| {
                let nonce = tx.reserve_nonce(chain, chain_nonce)?;
                let req = TransferRequest {
                    chain_id: self.chain.id,
                    nonce,
                    asset: plan.asset,
                    recipient: plan.recipient,
                    amount: plan.amount,
                    gas_limit: plan.gas_limit,
                    max_fee_per_gas: max_fee,
                    max_priority_fee_per_gas: priority,
                };
                let signed = sign_tx(build_transfer(&req), &self.signer)
                    .map_err(|e| StoreError::Invariant(format!("signing failed: {e}")))?;
                let hash = format!("0x{}", hex::encode(signed.hash));
                tx.mark_signed(&w.id, nonce, &signed.raw, &hash, now)?;
                Ok((signed, nonce))
            })?;
            drop(permit);
            let (signed, nonce) = signed;
            report.signed += 1;
            tracing::info!(withdrawal = %w.id, nonce, hash = %signed.hash, "payout signed");
            match self
                .rpc
                .send_raw_transaction(&signed.raw, signed.hash)
                .await
            {
                Ok(outcome) => {
                    self.store.with_tx(|tx| tx.mark_broadcast(&w.id, now))?;
                    report.broadcast += 1;
                    tracing::info!(withdrawal = %w.id, hash = %signed.hash, ?outcome, "payout broadcast");
                }
                Err(e) => {
                    // Already persisted as `signed`; later ticks rebroadcast it.
                    tracing::warn!(withdrawal = %w.id, error = %e, "broadcast failed; will retry from the persisted transaction");
                    break;
                }
            }
        }
        Ok(())
    }

    /// Resolves what to send for a pending withdrawal; permanently unpayable
    /// withdrawals are failed (and refunded) here.
    fn plan(&self, w: &Withdrawal, now: u64) -> Result<Option<Plan>, PayoutError> {
        let fail = |why: &str| -> Result<Option<Plan>, PayoutError> {
            tracing::error!(withdrawal = %w.id, reason = why, "withdrawal cannot be paid; refunding");
            self.store.with_tx(|tx| tx.mark_failed(&w.id, why, now))?;
            Ok(None)
        };
        let Some(asset) = self.assets.iter().find(|a| a.id == w.asset) else {
            return fail("asset is not configured on this chain");
        };
        let Ok(recipient) = parse_address(&w.address) else {
            return fail("invalid destination address");
        };
        let (kind, gas_limit) = match asset.kind {
            AssetKind::Native => (TransferAsset::Native, self.cfg.native_gas_limit),
            AssetKind::Erc20 => match asset.contract_address() {
                Some(c) => (TransferAsset::Erc20(c), self.cfg.erc20_gas_limit),
                None => return fail("asset has no contract address"),
            },
            AssetKind::Play => return fail("asset cannot be paid on chain"),
        };
        Ok(Some(Plan {
            asset: kind,
            recipient,
            amount: U256::from(w.amount),
            gas_limit,
        }))
    }

    /// The configured minimum gas limit, or the node's estimate plus 25% when
    /// that is higher. An estimate the node refuses (e.g. the transfer would
    /// revert for lack of funds) falls back to the minimum; the balance check
    /// decides then.
    async fn gas_limit(&self, plan: &Plan) -> Result<u64, ChainError> {
        let (to, value, input) = transfer_call(plan.asset, plan.recipient, plan.amount);
        match self
            .rpc
            .estimate_gas(self.address(), to, value, &input)
            .await
        {
            Ok(estimate) => Ok(plan.gas_limit.max(estimate.saturating_add(estimate / 4))),
            Err(e) if is_transport(&e) => Err(e),
            Err(e) => {
                tracing::debug!(error = %e, "gas estimate refused; using the configured gas limit");
                Ok(plan.gas_limit)
            }
        }
    }
}

/// Worst-case cost per chain, in base units. Token transfers also need gas
/// from the same native balance as native withdrawals.
#[derive(Default)]
struct WalletSpend {
    native: U256,
    tokens: HashMap<Address, U256>,
}

impl WalletSpend {
    fn include(&mut self, asset: TransferAsset, amount: U256, gas_limit: u64, max_fee: u128) {
        self.native += U256::from(gas_limit) * U256::from(max_fee);
        match asset {
            TransferAsset::Native => self.native += amount,
            TransferAsset::Erc20(token) => {
                *self.tokens.entry(token).or_default() += amount;
            }
        }
    }

    fn include_signed(&mut self, w: &Withdrawal) -> Result<(), StoreError> {
        // Read the contract and exact fee cap we signed, not today's config.
        let invalid = || StoreError::Invariant(format!("invalid signed transfer for {}", w.id));
        let raw = w
            .raw_tx
            .as_deref()
            .and_then(|s| s.strip_prefix("0x"))
            .and_then(|s| hex::decode(s).ok())
            .ok_or_else(invalid)?;
        let mut bytes = raw.as_slice();
        let tx = TxEnvelope::decode_2718(&mut bytes).map_err(|_| invalid())?;
        let amount = U256::from(w.amount);
        let recipient = parse_address(&w.address).map_err(|_| invalid())?;
        let asset = if tx.input().is_empty() {
            TransferAsset::Native
        } else {
            TransferAsset::Erc20(tx.to().ok_or_else(invalid)?)
        };
        let (to, value, input) = transfer_call(asset, recipient, amount);
        if !bytes.is_empty() || tx.to() != Some(to) || tx.value() != value || tx.input() != &input {
            return Err(invalid());
        }
        self.include(asset, amount, tx.gas_limit(), tx.max_fee_per_gas());
        Ok(())
    }
}

struct Plan {
    asset: TransferAsset,
    recipient: Address,
    amount: U256,
    gas_limit: u64,
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{
        chain::{FeeData, SendOutcome, TxReceipt, tx::parse_private_key},
        store::fixtures::{account, fund},
    };

    const GWEI: u128 = crate::config::Gwei::WEI;
    const KEY: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
    const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    struct FakeState {
        chain_id: u64,
        head: u64,
        pending_nonce: u64,
        base_fee: u128,
        native_balance: U256,
        token_balance: U256,
        /// `Ok(gas)` or the error of `eth_estimateGas` (`None` = refused).
        estimate: Option<u64>,
        send_error: Option<ChainError>,
        sent: Vec<(B256, Vec<u8>)>,
        receipts: HashMap<B256, TxReceipt>,
    }

    struct Fake(Mutex<FakeState>);

    impl Fake {
        fn new() -> Self {
            Self(Mutex::new(FakeState {
                chain_id: 31337,
                head: 100,
                pending_nonce: 0,
                base_fee: GWEI,
                native_balance: U256::from(10u128.pow(21)),
                token_balance: U256::from(10u128.pow(21)),
                estimate: Some(21_000),
                send_error: None,
                sent: Vec::new(),
                receipts: HashMap::new(),
            }))
        }
        fn with<T>(&self, f: impl FnOnce(&mut FakeState) -> T) -> T {
            f(&mut self.0.lock().expect("fake"))
        }
        fn mine(&self, hash: B256, success: bool) {
            self.with(|s| {
                s.head += 1;
                let b = s.head;
                s.receipts.insert(
                    hash,
                    TxReceipt {
                        success,
                        block_number: b,
                    },
                );
            });
        }
        fn sent_hashes(&self) -> Vec<B256> {
            self.with(|s| s.sent.iter().map(|(h, _)| *h).collect())
        }
    }

    impl ChainRpc for &Fake {
        async fn chain_id(&self) -> Result<u64, ChainError> {
            Ok(self.with(|s| s.chain_id))
        }
        async fn pending_nonce(&self, _: Address) -> Result<u64, ChainError> {
            Ok(self.with(|s| s.pending_nonce))
        }
        async fn fee_data(&self) -> Result<FeeData, ChainError> {
            Ok(self.with(|s| FeeData {
                base_fee: Some(s.base_fee),
                gas_price: s.base_fee,
            }))
        }
        async fn send_raw_transaction(
            &self,
            raw: &[u8],
            hash: B256,
        ) -> Result<SendOutcome, ChainError> {
            self.with(|s| {
                if let Some(e) = &s.send_error {
                    return Err(match e {
                        ChainError::Transport(m) => ChainError::Transport(m.clone()),
                        ChainError::NonceTooLow => ChainError::NonceTooLow,
                        _ => ChainError::Rpc {
                            code: -32000,
                            message: "rejected".into(),
                        },
                    });
                }
                if s.sent.iter().any(|(h, _)| *h == hash) {
                    return Ok(SendOutcome::AlreadyKnown);
                }
                s.sent.push((hash, raw.to_vec()));
                Ok(SendOutcome::Accepted)
            })
        }
        async fn transaction_receipt(&self, hash: B256) -> Result<Option<TxReceipt>, ChainError> {
            Ok(self.with(|s| s.receipts.get(&hash).copied()))
        }
        async fn block_number(&self) -> Result<u64, ChainError> {
            Ok(self.with(|s| s.head))
        }
        async fn native_balance(&self, _: Address) -> Result<U256, ChainError> {
            Ok(self.with(|s| s.native_balance))
        }
        async fn erc20_balance(&self, _: Address, _: Address) -> Result<U256, ChainError> {
            Ok(self.with(|s| s.token_balance))
        }
        async fn estimate_gas(
            &self,
            _: Address,
            _: Address,
            _: U256,
            _: &[u8],
        ) -> Result<u64, ChainError> {
            self.with(|s| s.estimate).ok_or(ChainError::Rpc {
                code: 3,
                message: "execution reverted".into(),
            })
        }
    }

    fn config() -> Config {
        let mut c = Config::from_toml_str(include_str!("testdata/anvil.toml")).expect("example");
        c.chains[0].confirmations = 2;
        c.payout.max_pending = 16;
        c
    }

    fn worker<'a>(store: &Store, fake: &'a Fake, cfg: &Config) -> PayoutWorker<&'a Fake> {
        let signer = parse_private_key(KEY).expect("key");
        PayoutWorker::new(store.clone(), fake, signer, cfg, 31337).expect("worker")
    }

    fn setup(chips: u64, asset: &str) -> (Store, String) {
        let store = crate::store::fixtures::store();
        let a = account(&store, "alice");
        fund(&store, &a.id, asset, chips, "dep-1");
        (store, a.id)
    }

    fn request(store: &Store, acct: &str, asset: &str, chips: u64) -> Withdrawal {
        let a = crate::store::fixtures::asset(asset);
        store
            .with_tx(|tx| {
                tx.request_withdrawal(
                    acct,
                    &a,
                    chips,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    1,
                )
            })
            .expect("request")
    }

    fn get(store: &Store, id: &str) -> Withdrawal {
        store
            .with_read(|tx| tx.withdrawal(id))
            .expect("read")
            .expect("exists")
    }

    fn treasury_ok(store: &Store) {
        store
            .with_read(|tx| tx.check_treasury(&["eth", "usdt", "play"]))
            .expect("invariant");
    }

    #[tokio::test]
    async fn native_payout_full_lifecycle() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config();
        let w = worker(&store, &fake, &cfg);
        let wd = request(&store, &acct, "eth", 2000);

        let r = w.tick(10).await.expect("tick");
        assert_eq!((r.signed, r.broadcast), (1, 1));
        let s = get(&store, &wd.id);
        assert_eq!((s.status, s.nonce), (WithdrawalStatus::Broadcast, Some(0)));
        let (hash, raw) = fake.with(|f| f.sent[0].clone());
        assert_eq!(
            s.tx_hash.as_deref(),
            Some(format!("0x{}", hex::encode(hash)).as_str())
        );
        assert_eq!(
            s.raw_tx.as_deref(),
            Some(format!("0x{}", hex::encode(&raw)).as_str())
        );
        let env = TxEnvelope::decode_2718(&mut raw.as_slice()).expect("decode");
        assert_eq!(env.to(), Some(parse_address(DEST).expect("dest")));
        assert_eq!(env.value(), U256::from(2000u128 * 1_000_000_000_000));
        assert_eq!(
            (env.nonce(), env.chain_id(), env.gas_limit()),
            (0, Some(31337), 26_250),
            "the node's 21000 estimate plus 25%"
        );
        assert_eq!(env.max_fee_per_gas(), 2 * GWEI + GWEI); // 2*base + priority
        assert_eq!(env.max_priority_fee_per_gas(), Some(GWEI));
        treasury_ok(&store);

        // no receipt yet: rebroadcast is idempotent, nothing else changes
        let r = w.tick(11).await.expect("tick");
        assert_eq!(r, TickReport::default());
        assert_eq!(fake.sent_hashes().len(), 1);

        fake.mine(hash, true); // 1 confirmation, 2 required
        w.tick(12).await.expect("tick");
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
        fake.with(|f| f.head += 1);
        let r = w.tick(13).await.expect("tick");
        assert_eq!(r.confirmed, 1);
        let c = get(&store, &wd.id);
        assert_eq!(
            (c.status, c.block),
            (WithdrawalStatus::Confirmed, Some(101))
        );
        treasury_ok(&store);
        assert_eq!(
            store.with_read(|tx| tx.balance(&acct, "eth")).expect("bal"),
            50_000 - 2010
        );
    }

    #[tokio::test]
    async fn deploy_drain_reconciles_signed_payouts_without_signing_pending_ones() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config();
        let drain = Arc::new(RwLock::new(false));
        let w = worker(&store, &fake, &cfg).with_drain(drain.clone());
        let sent = request(&store, &acct, "eth", 2000);
        assert_eq!(w.tick(10).await.expect("tick").signed, 1);
        let hash = fake.sent_hashes()[0];
        fake.mine(hash, true);
        fake.with(|f| f.head += 1);

        let pending = request(&store, &acct, "eth", 3000);
        *drain.write().await = true;
        let report = w.tick(11).await.expect("draining tick");
        assert_eq!((report.confirmed, report.signed), (1, 0));
        assert_eq!(get(&store, &sent.id).status, WithdrawalStatus::Confirmed);
        assert_eq!(get(&store, &pending.id).status, WithdrawalStatus::Pending);
        assert_eq!(fake.sent_hashes(), vec![hash]);
        treasury_ok(&store);

        *drain.write().await = false;
        assert_eq!(w.tick(12).await.expect("resumed tick").signed, 1);
        assert_eq!(get(&store, &pending.id).status, WithdrawalStatus::Broadcast);
        treasury_ok(&store);
    }

    #[tokio::test]
    async fn a_withdrawal_is_taken_only_once_its_delay_has_passed() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config();
        let w = worker(&store, &fake, &cfg);
        let delayed = crate::config::WithdrawalsConfig {
            playthrough_bps: 0,
            delay_secs: 10,
            new_address_delay_secs: 0,
        };
        let eth = crate::store::fixtures::asset("eth");
        // Requested at t = 1000 ms, due at t = 11_000 ms.
        let wd = store
            .with_tx(|tx| tx.request_withdrawal(&acct, &eth, 2000, Some(DEST), &delayed, 1000))
            .expect("request");
        // An undelayed one requested later is not held back by the older one.
        let quick = request(&store, &acct, "eth", 1000);

        let r = w.tick(5000).await.expect("tick");
        assert_eq!((r.signed, r.broadcast), (1, 1), "only the due one");
        assert_eq!(get(&store, &quick.id).status, WithdrawalStatus::Broadcast);
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Pending);
        assert_eq!(w.tick(10_999).await.expect("tick").signed, 0);
        let r = w.tick(11_000).await.expect("tick");
        assert_eq!(r.signed, 1);
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
        treasury_ok(&store);
    }

    #[tokio::test]
    async fn erc20_payout_encodes_transfer() {
        let (store, acct) = setup(50_000, "usdt");
        let fake = Fake::new();
        let cfg = config();
        let w = worker(&store, &fake, &cfg);
        request(&store, &acct, "usdt", 500);
        w.tick(10).await.expect("tick");
        let raw = fake.with(|f| f.sent[0].1.clone());
        let env = TxEnvelope::decode_2718(&mut raw.as_slice()).expect("decode");
        let contract = crate::store::fixtures::asset("usdt")
            .contract_address()
            .expect("contract");
        assert_eq!(env.to(), Some(contract));
        assert_eq!(env.value(), U256::ZERO);
        assert_eq!(env.gas_limit(), cfg.payout.erc20_gas_limit);
        let input = env.input().to_vec();
        assert_eq!(&input[..4], &[0xa9, 0x05, 0x9c, 0xbb]);
        assert_eq!(&input[16..36], parse_address(DEST).expect("d").as_slice());
        assert_eq!(
            U256::from_be_slice(&input[36..]),
            U256::from(500u128 * 10_000)
        );
    }

    #[tokio::test]
    async fn reverted_payout_is_failed_and_refunded() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let w = worker(&store, &fake, &config());
        let wd = request(&store, &acct, "eth", 2000);
        w.tick(10).await.expect("tick");
        fake.mine(fake.sent_hashes()[0], false);
        // One confirmation: a reorg could still mine it, so no refund yet.
        let r = w.tick(11).await.expect("tick");
        assert_eq!(r.failed, 0);
        assert_ne!(get(&store, &wd.id).status, WithdrawalStatus::Failed);
        fake.with(|f| f.head += 1);
        let r = w.tick(12).await.expect("tick");
        assert_eq!(r.failed, 1);
        let f = get(&store, &wd.id);
        assert_eq!(f.status, WithdrawalStatus::Failed);
        assert!(f.error.as_deref().is_some_and(|e| e.contains("reverted")));
        assert_eq!(
            store.with_read(|tx| tx.balance(&acct, "eth")).expect("bal"),
            50_000
        );
        treasury_ok(&store);
    }

    #[tokio::test]
    async fn waits_while_fee_exceeds_cap() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config(); // cap 500 gwei, priority 1 gwei
        let w = worker(&store, &fake, &cfg);
        let wd = request(&store, &acct, "eth", 2000);
        fake.with(|f| f.base_fee = 500 * GWEI);
        let r = w.tick(10).await.expect("tick");
        assert!(r.waiting_for_fee);
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Pending);
        assert!(fake.sent_hashes().is_empty());
        fake.with(|f| f.base_fee = 400 * GWEI);
        w.tick(11).await.expect("tick");
        let raw = fake.with(|f| f.sent[0].1.clone());
        let env = TxEnvelope::decode_2718(&mut raw.as_slice()).expect("decode");
        assert_eq!(
            env.max_fee_per_gas(),
            500 * GWEI,
            "max fee is clamped to the cap"
        );
    }

    #[tokio::test]
    async fn respects_max_pending() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let mut cfg = config();
        cfg.payout.max_pending = 2;
        let w = worker(&store, &fake, &cfg);
        let ids: Vec<_> = (0..3)
            .map(|i| request(&store, &acct, "eth", 1000 + i).id)
            .collect();
        let r = w.tick(10).await.expect("tick");
        assert_eq!(r.signed, 2);
        assert_eq!(get(&store, &ids[2]).status, WithdrawalStatus::Pending);
        // FIFO nonces
        assert_eq!(get(&store, &ids[0]).nonce, Some(0));
        assert_eq!(get(&store, &ids[1]).nonce, Some(1));
        // confirm the first two; the third goes out afterwards
        for h in fake.sent_hashes() {
            fake.mine(h, true);
        }
        fake.with(|f| f.head += 1);
        let r = w.tick(11).await.expect("tick");
        assert_eq!((r.confirmed, r.signed), (2, 1));
        assert_eq!(get(&store, &ids[2]).nonce, Some(2));
    }

    #[tokio::test]
    async fn signed_transaction_survives_failed_broadcast_and_restart() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config();
        let wd = request(&store, &acct, "eth", 2000);
        fake.with(|f| f.send_error = Some(ChainError::Transport("down".into())));
        {
            let w = worker(&store, &fake, &cfg);
            let r = w.tick(10).await.expect("tick");
            assert_eq!((r.signed, r.broadcast), (1, 0));
        }
        let s = get(&store, &wd.id);
        assert_eq!(
            s.status,
            WithdrawalStatus::Signed,
            "persisted before broadcast"
        );
        assert!(s.raw_tx.is_some() && s.tx_hash.is_some());
        // "restart": new worker, node reachable again
        fake.with(|f| f.send_error = None);
        let w = worker(&store, &fake, &cfg);
        let r = w.tick(11).await.expect("tick");
        assert_eq!(r.broadcast, 1);
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
        let sent = fake.sent_hashes();
        assert_eq!(
            format!("0x{}", hex::encode(sent[0])),
            s.tx_hash.expect("hash")
        );
        // the same row is never re-signed: the next withdrawal gets the next nonce
        let wd2 = request(&store, &acct, "eth", 1000);
        w.tick(12).await.expect("tick");
        assert_eq!(get(&store, &wd2.id).nonce, Some(1));
    }

    #[tokio::test]
    async fn already_known_counts_as_broadcast_and_rejection_is_retried() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config();
        let wd = request(&store, &acct, "eth", 2000);
        fake.with(|f| {
            f.send_error = Some(ChainError::Rpc {
                code: -32000,
                message: "x".into(),
            })
        });
        let w = worker(&store, &fake, &cfg);
        w.tick(10).await.expect("tick");
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Signed);
        fake.with(|f| f.send_error = None);
        // the node learned of the tx by other means (e.g. earlier broadcast)
        let hash: B256 = get(&store, &wd.id)
            .tx_hash
            .expect("hash")
            .parse()
            .expect("hash");
        fake.with(|f| f.sent.push((hash, vec![])));
        w.tick(11).await.expect("tick");
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
    }

    #[tokio::test]
    async fn nonce_follows_chain_when_ahead() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        fake.with(|f| f.pending_nonce = 5);
        let w = worker(&store, &fake, &config());
        let wd = request(&store, &acct, "eth", 1000);
        w.tick(10).await.expect("tick");
        assert_eq!(get(&store, &wd.id).nonce, Some(5));
    }

    #[tokio::test]
    async fn waits_when_hot_wallet_is_underfunded() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let w = worker(&store, &fake, &config());
        let wd = request(&store, &acct, "eth", 2000);
        fake.with(|f| f.native_balance = U256::from(1000u64));
        let r = w.tick(10).await.expect("tick");
        assert!(r.underfunded);
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Pending);
        fake.with(|f| f.native_balance = U256::from(10u128.pow(21)));
        w.tick(11).await.expect("tick");
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
    }

    #[tokio::test]
    async fn outstanding_transfers_reserve_funds_across_batches_and_restarts() {
        for asset in ["eth", "usdt"] {
            let (store, account) = setup(50_000, asset);
            let first = request(&store, &account, asset, 2_000);
            let second = request(&store, &account, asset, 2_000);
            let fake = Fake::new();
            fake.with(|f| {
                if asset == "eth" {
                    // Enough for both amounts but only one transfer's gas.
                    f.native_balance = U256::from(first.amount * 2 + 26_250 * 3 * GWEI);
                } else {
                    f.token_balance = U256::from(first.amount);
                }
            });
            for (now, signed) in [(10, 1), (11, 0)] {
                let report = worker(&store, &fake, &config()).tick(now).await.unwrap();
                assert_eq!(report.signed, signed, "{asset}");
                assert!(report.underfunded);
                assert_eq!(get(&store, &second.id).status, WithdrawalStatus::Pending);
                assert_eq!(get(&store, &second.id).nonce, None);
            }
            fake.mine(fake.sent_hashes()[0], true);
            fake.with(|f| f.head += 1);
            let report = worker(&store, &fake, &config()).tick(12).await.unwrap();
            assert_eq!((report.confirmed, report.signed), (1, 1));
            assert_eq!(get(&store, &second.id).nonce, Some(1));
            treasury_ok(&store);
        }
    }

    #[tokio::test]
    async fn erc20_needs_token_and_gas_balance() {
        let (store, acct) = setup(50_000, "usdt");
        let fake = Fake::new();
        let w = worker(&store, &fake, &config());
        let wd = request(&store, &acct, "usdt", 500);
        fake.with(|f| f.token_balance = U256::from(1u8));
        assert!(w.tick(10).await.expect("tick").underfunded);
        fake.with(|f| f.token_balance = U256::from(10u128.pow(21)));
        w.tick(11).await.expect("tick");
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
    }

    #[tokio::test]
    async fn unpayable_withdrawal_is_refunded() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let mut cfg = config();
        let wd = request(&store, &acct, "eth", 2000);
        cfg.assets.retain(|a| a.id != "eth"); // asset removed from config after the request
        let w = worker(&store, &fake, &cfg);
        w.tick(10).await.expect("tick");
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Failed);
        assert_eq!(
            store.with_read(|tx| tx.balance(&acct, "eth")).expect("bal"),
            50_000
        );
    }

    #[tokio::test]
    async fn wrong_chain_is_fatal_for_the_tick() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        fake.with(|f| f.chain_id = 1);
        let w = worker(&store, &fake, &config());
        let wd = request(&store, &acct, "eth", 2000);
        assert!(matches!(
            w.tick(10).await,
            Err(PayoutError::ChainMismatch {
                expected: 31337,
                got: 1
            })
        ));
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Pending);
        assert!(fake.sent_hashes().is_empty());
    }

    #[tokio::test]
    async fn run_loop_processes_and_stops_on_shutdown() {
        let (store, acct) = setup(50_000, "eth");
        let fake: &'static Fake = Box::leak(Box::new(Fake::new()));
        let mut cfg = config();
        cfg.payout.poll_interval_ms = 5;
        let w = worker(&store, fake, &cfg);
        let wd = request(&store, &acct, "eth", 2000);
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(w.run(rx));
        for _ in 0..200 {
            if get(&store, &wd.id).status == WithdrawalStatus::Broadcast {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(get(&store, &wd.id).status, WithdrawalStatus::Broadcast);
        tx.send(true).expect("signal");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("stops")
            .expect("join");
    }

    #[test]
    fn requires_a_configured_chain() {
        let cfg = config();
        let fake = Fake::new();
        let signer = parse_private_key(KEY).expect("key");
        let store = crate::store::fixtures::store();
        assert!(matches!(
            PayoutWorker::new(store, &fake, signer, &cfg, 1),
            Err(PayoutError::Config(_))
        ));
    }

    #[tokio::test]
    async fn gas_limit_follows_a_higher_estimate() {
        let (store, acct) = setup(50_000, "eth");
        let fake = Fake::new();
        let cfg = config();
        let w = worker(&store, &fake, &cfg);
        // An L2 such as Arbitrum: a plain transfer needs more than 21000 gas.
        fake.with(|f| f.estimate = Some(40_000));
        request(&store, &acct, "eth", 2000);
        w.tick(10).await.expect("tick");
        // The node refuses to estimate: the configured minimum is used.
        fake.with(|f| f.estimate = None);
        request(&store, &acct, "eth", 2000);
        w.tick(11).await.expect("tick");
        let limits: Vec<u64> = fake.with(|f| {
            f.sent
                .iter()
                .map(|(_, raw)| {
                    TxEnvelope::decode_2718(&mut raw.as_slice())
                        .expect("decode")
                        .gas_limit()
                })
                .collect()
        });
        assert_eq!(limits, [50_000, cfg.payout.native_gas_limit]);
    }

    #[tokio::test]
    async fn fees_and_withdrawals_are_per_chain() {
        let mut cfg = config();
        let mut base = cfg.chains[0].clone();
        base.id = 8453;
        base.max_fee_per_gas_gwei = Some(crate::config::Gwei::parse_decimal("0.5").expect("cap"));
        base.priority_fee_gwei = Some(crate::config::Gwei::parse_decimal("0.001").expect("tip"));
        cfg.chains.push(base);
        let mut eth_base = cfg.asset("eth").expect("eth").clone();
        eth_base.id = "eth-base".into();
        eth_base.chain = Some(8453);
        cfg.assets.push(eth_base.clone());
        cfg.validate().expect("valid");

        let (store, acct) = setup(50_000, "eth");
        store
            .with_tx(|tx| {
                tx.credit_deposit(
                    &eth_base,
                    &crate::store::DepositInput {
                        transfer: "dep-2",
                        account: &acct,
                        amount: 50_000 * eth_base.unit_value(),
                        tx: "0xaa",
                        block_height: 1,
                        block_hash: "0xbb",
                    },
                    1,
                )
            })
            .expect("fund eth-base");
        let wd_local = request(&store, &acct, "eth", 2000);
        let wd_base = store
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &acct,
                    &eth_base,
                    3000,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    1,
                )
            })
            .expect("request");
        assert_eq!((wd_local.chain, wd_base.chain), (31337, 8453));

        let fake = Fake::new();
        fake.with(|f| {
            f.chain_id = 8453;
            f.base_fee = 10_000_000; // 0.01 gwei
        });
        let signer = parse_private_key(KEY).expect("key");
        let w = PayoutWorker::new(store.clone(), &fake, signer, &cfg, 8453).expect("worker");
        let r = w.tick(10).await.expect("tick");
        assert_eq!(r.signed, 1, "only the Base withdrawal");
        assert_eq!(get(&store, &wd_local.id).status, WithdrawalStatus::Pending);
        let s = get(&store, &wd_base.id);
        assert_eq!((s.status, s.nonce), (WithdrawalStatus::Broadcast, Some(0)));
        let raw = fake.with(|f| f.sent[0].1.clone());
        let env = TxEnvelope::decode_2718(&mut raw.as_slice()).expect("decode");
        assert_eq!(env.chain_id(), Some(8453));
        assert_eq!(env.max_priority_fee_per_gas(), Some(1_000_000));
        assert_eq!(env.max_fee_per_gas(), 2 * 10_000_000 + 1_000_000);
    }
}
