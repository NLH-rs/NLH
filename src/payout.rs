//! Hot wallet payout worker.
//!
//! Each [`PayoutWorker::tick`]:
//! 1. verifies once that the RPC node serves the configured chain id;
//! 2. tracks in-flight withdrawals (`signed`/`broadcast`, by nonce): rebroadcasts
//!    transactions without a receipt (idempotent, which also covers restarts),
//!    marks them `confirmed` after `chain.confirmations` blocks, or `failed`
//!    (refunding `chips + fee`) when they reverted on chain;
//! 3. claims `pending` withdrawals FIFO while fewer than `payout.max_pending`
//!    are in flight and the fee is under `payout.max_fee_per_gas_gwei`: the nonce
//!    is reserved as `max(db next, chain pending)`, the EIP-1559 transaction is
//!    built and signed, and the signed bytes are persisted (`signed`) in ONE
//!    database transaction BEFORE anything is broadcast; then it is broadcast
//!    (`broadcast`).
//!
//! The worker never fabricates a failure for infrastructure problems: RPC
//! errors only delay work. A transaction whose nonce was consumed by someone
//! else is logged loudly and left for an operator (no automatic refund, as the
//! node's view might be stale).
//!
//! Database calls are short blocking calls on the worker task.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use alloy_primitives::{Address, B256, U256};
use alloy_signer_local::PrivateKeySigner;
use tokio::sync::watch;

use crate::{
    chain::{
        ChainError, ChainRpc,
        address::{parse_address, to_lower_hex},
        tx::{SignError, TransferAsset, TransferRequest, build_transfer, sign_tx},
    },
    config::{AssetConfig, AssetKind, ChainConfig, Config, PayoutConfig},
    store::{Store, StoreError, Withdrawal, WithdrawalStatus},
    unix_millis,
};

const GWEI: u128 = 1_000_000_000;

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

/// The payout worker, generic over the chain connection.
pub struct PayoutWorker<R: ChainRpc> {
    store: Store,
    rpc: R,
    signer: PrivateKeySigner,
    cfg: PayoutConfig,
    chain: ChainConfig,
    assets: Vec<AssetConfig>,
    chain_verified: AtomicBool,
}

fn is_transport(e: &ChainError) -> bool {
    matches!(e, ChainError::Transport(_))
}

impl<R: ChainRpc> PayoutWorker<R> {
    /// Creates a worker; requires the `[chain]` section.
    pub fn new(
        store: Store,
        rpc: R,
        signer: PrivateKeySigner,
        cfg: &Config,
    ) -> Result<Self, PayoutError> {
        let chain = cfg
            .chain
            .clone()
            .ok_or_else(|| PayoutError::Config("[chain] section is required".into()))?;
        Ok(Self {
            store,
            rpc,
            signer,
            cfg: cfg.payout.clone(),
            chain,
            assets: cfg.assets.clone(),
            chain_verified: AtomicBool::new(false),
        })
    }

    /// The hot wallet address.
    pub fn address(&self) -> Address {
        self.signer.address()
    }

    /// Runs ticks every `poll_interval_ms` until `shutdown` turns `true` (or its
    /// sender is dropped). Errors are logged and retried.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        tracing::info!(address = %to_lower_hex(&self.address()), "payout worker started");
        let poll = Duration::from_millis(self.cfg.poll_interval_ms);
        loop {
            if *shutdown.borrow() {
                break;
            }
            match self.tick(unix_millis()).await {
                Ok(r) if r != TickReport::default() => tracing::info!(?r, "payout tick"),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "payout tick failed; will retry"),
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
        tracing::info!("payout worker stopped");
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
        let in_flight = self.store.with_read(|tx| tx.in_flight_withdrawals())?;
        if in_flight.is_empty() {
            return Ok(());
        }
        let head = self.rpc.block_number().await?;
        for w in in_flight {
            let Some(hash) = w.tx_hash.as_deref().and_then(|h| h.parse::<B256>().ok()) else {
                tracing::error!(withdrawal = %w.id, "in-flight withdrawal without a valid tx hash");
                continue;
            };
            match self.rpc.transaction_receipt(hash).await? {
                Some(r) if !r.success => {
                    let msg = format!("transaction {} reverted in block {}", hash, r.block_number);
                    self.store.with_tx(|tx| tx.mark_failed(&w.id, &msg, now))?;
                    tracing::warn!(withdrawal = %w.id, %hash, block = r.block_number, "payout reverted; refunded");
                    report.failed += 1;
                }
                Some(r) => {
                    let confirmations = head.saturating_sub(r.block_number).saturating_add(1);
                    if confirmations >= self.chain.confirmations {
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
        let in_flight = self.store.with_read(|tx| tx.in_flight_withdrawals())?.len();
        let slots = (self.cfg.max_pending as usize).saturating_sub(in_flight);
        if slots == 0 {
            return Ok(());
        }
        let pending = self
            .store
            .with_read(|tx| tx.pending_withdrawals(u32::try_from(slots).unwrap_or(u32::MAX)))?;
        if pending.is_empty() {
            return Ok(());
        }
        let fees = self.rpc.fee_data().await?;
        let cap = u128::from(self.cfg.max_fee_per_gas_gwei).saturating_mul(GWEI);
        let priority = u128::from(self.cfg.priority_fee_gwei).saturating_mul(GWEI);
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

        for w in pending {
            let Some(plan) = self.plan(&w, now)? else {
                continue;
            };
            if !self.can_afford(&plan, max_fee).await? {
                tracing::warn!(withdrawal = %w.id, "hot wallet balance too low; payouts are waiting");
                report.underfunded = true;
                break;
            }
            let chain_nonce = self.rpc.pending_nonce(self.address()).await?;
            let signed = self.store.with_tx(|tx| {
                let nonce = tx.reserve_nonce(chain_nonce)?;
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
            return fail("asset is no longer configured");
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

    async fn can_afford(&self, plan: &Plan, max_fee: u128) -> Result<bool, ChainError> {
        let me = self.address();
        let gas_cost = U256::from(plan.gas_limit).saturating_mul(U256::from(max_fee));
        let native = self.rpc.native_balance(me).await?;
        match plan.asset {
            TransferAsset::Native => Ok(native >= plan.amount.saturating_add(gas_cost)),
            TransferAsset::Erc20(token) => {
                Ok(native >= gas_cost && self.rpc.erc20_balance(token, me).await? >= plan.amount)
            }
        }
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
    use std::{collections::HashMap, sync::Mutex};

    use alloy_consensus::{Transaction, TxEnvelope};
    use alloy_eips::eip2718::Decodable2718;

    use super::*;
    use crate::{
        chain::{FeeData, SendOutcome, TxReceipt, tx::parse_private_key},
        store::fixtures::{account, fund},
    };

    const KEY: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
    const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    struct FakeState {
        chain_id: u64,
        head: u64,
        pending_nonce: u64,
        base_fee: u128,
        native_balance: U256,
        token_balance: U256,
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
    }

    fn config() -> Config {
        let mut c = Config::from_toml_str(include_str!("../nlh.example.toml")).expect("example");
        c.chain.as_mut().expect("chain").confirmations = 2;
        c.payout.max_pending = 16;
        c
    }

    fn worker<'a>(store: &Store, fake: &'a Fake, cfg: &Config) -> PayoutWorker<&'a Fake> {
        let signer = parse_private_key(KEY).expect("key");
        PayoutWorker::new(store.clone(), fake, signer, cfg).expect("worker")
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
            .with_tx(|tx| tx.request_withdrawal(acct, &a, chips, Some(DEST), 1))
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
            (0, Some(31337), 21_000)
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
        let r = w.tick(11).await.expect("tick");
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
    fn requires_chain_section() {
        let mut cfg = config();
        cfg.chain = None;
        let fake = Fake::new();
        let signer = parse_private_key(KEY).expect("key");
        let store = crate::store::fixtures::store();
        assert!(matches!(
            PayoutWorker::new(store, &fake, signer, &cfg),
            Err(PayoutError::Config(_))
        ));
    }
}
