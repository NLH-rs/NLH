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
    clock::Clock,
    config::{AssetConfig, AssetKind, ChainConfig, Config, PayoutConfig},
    store::{Store, StoreError, Withdrawal, WithdrawalStatus},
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
    /// Time source of [`PayoutWorker::run`].
    clock: Clock,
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
            clock: Clock::system(),
        })
    }

    /// Pauses signing pending withdrawals during a deploy drain. Already
    /// signed bytes remain eligible for receipt tracking and rebroadcast.
    pub(crate) fn with_drain(mut self, drain: Arc<RwLock<bool>>) -> Self {
        self.drain = Some(drain);
        self
    }

    /// Reads time from `clock` instead of the system clock.
    pub(crate) fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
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
            match self.tick(self.clock.now()).await {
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
mod tests;
