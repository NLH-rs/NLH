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
    let mut c = Config::from_toml_str(include_str!("../testdata/anvil.toml")).expect("example");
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
