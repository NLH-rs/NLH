//! Minimal JSON-RPC client for the handful of `eth_*` calls the server needs,
//! and the [`ChainRpc`] trait the payout worker is written against.

use std::{
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use alloy_primitives::{Address, B256, U256};
use serde_json::{Value, json};

use super::tx::erc20_balance_of_calldata;
use crate::http::build_client;

/// Maximum accepted JSON-RPC response size.
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Errors from the chain RPC.
#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    /// Network, HTTP status or timeout problem.
    #[error("rpc transport error: {0}")]
    Transport(String),
    /// The node returned a JSON-RPC error.
    #[error("rpc error {code}: {message}")]
    Rpc {
        /// JSON-RPC error code.
        code: i64,
        /// Node message.
        message: String,
    },
    /// The response was not what the call expects.
    #[error("rpc response invalid: {0}")]
    Decode(String),
    /// The node reports the nonce used and the transaction is unknown to it.
    #[error("nonce too low and transaction hash is unknown")]
    NonceTooLow,
}

/// Result of broadcasting a raw transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// The node accepted the transaction.
    Accepted,
    /// The node already has this exact transaction (pool or chain).
    AlreadyKnown,
}

/// Gas price data for fee planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeData {
    /// Base fee of the latest block (`None` on chains without EIP-1559).
    pub base_fee: Option<u128>,
    /// `eth_gasPrice`.
    pub gas_price: u128,
}

/// Mined transaction receipt (the parts we use).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxReceipt {
    /// `status == 1`.
    pub success: bool,
    /// Block height containing the transaction.
    pub block_number: u64,
}

/// The chain operations the payout worker needs. Implemented by [`HttpRpc`];
/// tests use in-memory fakes.
pub trait ChainRpc: Send + Sync {
    /// `eth_chainId`.
    fn chain_id(&self) -> impl Future<Output = Result<u64, ChainError>> + Send;
    /// `eth_getTransactionCount(address, "pending")`.
    fn pending_nonce(
        &self,
        address: Address,
    ) -> impl Future<Output = Result<u64, ChainError>> + Send;
    /// Current fee data.
    fn fee_data(&self) -> impl Future<Output = Result<FeeData, ChainError>> + Send;
    /// `eth_sendRawTransaction`, idempotent for a transaction the node already knows.
    fn send_raw_transaction(
        &self,
        raw: &[u8],
        hash: B256,
    ) -> impl Future<Output = Result<SendOutcome, ChainError>> + Send;
    /// `eth_getTransactionReceipt`.
    fn transaction_receipt(
        &self,
        hash: B256,
    ) -> impl Future<Output = Result<Option<TxReceipt>, ChainError>> + Send;
    /// `eth_blockNumber`.
    fn block_number(&self) -> impl Future<Output = Result<u64, ChainError>> + Send;
    /// `eth_getBalance` (latest).
    fn native_balance(
        &self,
        address: Address,
    ) -> impl Future<Output = Result<U256, ChainError>> + Send;
    /// ERC-20 `balanceOf` via `eth_call`.
    fn erc20_balance(
        &self,
        token: Address,
        owner: Address,
    ) -> impl Future<Output = Result<U256, ChainError>> + Send;
    /// `eth_estimateGas` of a call from `from`.
    fn estimate_gas(
        &self,
        from: Address,
        to: Address,
        value: U256,
        input: &[u8],
    ) -> impl Future<Output = Result<u64, ChainError>> + Send;
}

/// JSON-RPC over HTTP.
#[derive(Debug)]
pub struct HttpRpc {
    http: reqwest::Client,
    url: String,
    next_id: AtomicU64,
}

/// How a `eth_sendRawTransaction` error message should be treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendErrorKind {
    /// The node already has the transaction.
    Known,
    /// Nonce already used; check whether it is our transaction.
    NonceTooLow,
    /// Any other failure.
    Other,
}

/// Classifies a node error message (client implementations word these differently).
pub fn classify_send_error(message: &str) -> SendErrorKind {
    let m = message.to_ascii_lowercase();
    if [
        "already known",
        "known transaction",
        "already imported",
        "already exists",
    ]
    .iter()
    .any(|p| m.contains(p))
    {
        SendErrorKind::Known
    } else if m.contains("nonce too low") || m.contains("nonce is too low") {
        SendErrorKind::NonceTooLow
    } else {
        SendErrorKind::Other
    }
}

/// Parses a `0x` quantity into u128.
pub fn parse_quantity_u128(v: &Value) -> Result<u128, ChainError> {
    let s = v
        .as_str()
        .ok_or_else(|| ChainError::Decode("quantity is not a string".into()))?;
    let digits = s
        .strip_prefix("0x")
        .filter(|d| !d.is_empty())
        .ok_or_else(|| ChainError::Decode(format!("bad quantity {s}")))?;
    u128::from_str_radix(digits, 16).map_err(|_| ChainError::Decode(format!("bad quantity {s}")))
}

fn parse_quantity_u64(v: &Value) -> Result<u64, ChainError> {
    u64::try_from(parse_quantity_u128(v)?)
        .map_err(|_| ChainError::Decode("quantity exceeds u64".into()))
}

fn parse_u256(v: &Value) -> Result<U256, ChainError> {
    let s = v
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .filter(|d| !d.is_empty() && d.len() <= 64)
        .ok_or_else(|| ChainError::Decode("bad 256-bit value".into()))?;
    U256::from_str_radix(s, 16).map_err(|_| ChainError::Decode("bad 256-bit value".into()))
}

impl HttpRpc {
    /// Creates a client for `url` with the given timeout.
    pub fn new(url: &str, timeout: Duration) -> Result<Self, crate::http::ClientError> {
        Ok(Self {
            http: build_client(timeout)?,
            url: url.to_string(),
            next_id: AtomicU64::new(1),
        })
    }

    /// Raw JSON-RPC call returning `result`.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, ChainError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .http
            .post(&self.url)
            .json(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .send()
            .await
            .map_err(|e| ChainError::Transport(e.without_url().to_string()))?;
        let status = resp.status();
        let mut resp = resp;
        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| ChainError::Transport(e.without_url().to_string()))?
        {
            if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
                return Err(ChainError::Decode("response too large".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: Value = match serde_json::from_slice(&bytes) {
            Ok(b) => b,
            Err(e) if status.is_success() => return Err(ChainError::Decode(e.to_string())),
            Err(_) => return Err(ChainError::Transport(format!("http status {status}"))),
        };
        if let Some(err) = body.get("error").filter(|e| !e.is_null()) {
            return Err(ChainError::Rpc {
                code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
                message: err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(300)
                    .collect(),
            });
        }
        if !status.is_success() {
            return Err(ChainError::Transport(format!("http status {status}")));
        }
        body.get("result")
            .cloned()
            .ok_or_else(|| ChainError::Decode("missing result".into()))
    }
}

impl ChainRpc for HttpRpc {
    async fn chain_id(&self) -> Result<u64, ChainError> {
        parse_quantity_u64(&self.call("eth_chainId", json!([])).await?)
    }

    async fn pending_nonce(&self, address: Address) -> Result<u64, ChainError> {
        let r = self
            .call(
                "eth_getTransactionCount",
                json!([address.to_checksum(None), "pending"]),
            )
            .await?;
        parse_quantity_u64(&r)
    }

    async fn fee_data(&self) -> Result<FeeData, ChainError> {
        let gas_price = parse_quantity_u128(&self.call("eth_gasPrice", json!([])).await?)?;
        let block = self
            .call("eth_getBlockByNumber", json!(["latest", false]))
            .await?;
        let base_fee = match block.get("baseFeePerGas") {
            Some(v) if !v.is_null() => Some(parse_quantity_u128(v)?),
            _ => None,
        };
        Ok(FeeData {
            base_fee,
            gas_price,
        })
    }

    async fn send_raw_transaction(
        &self,
        raw: &[u8],
        hash: B256,
    ) -> Result<SendOutcome, ChainError> {
        let params = json!([format!("0x{}", hex::encode(raw))]);
        match self.call("eth_sendRawTransaction", params).await {
            Ok(v) => {
                let got = v.as_str().unwrap_or("").to_ascii_lowercase();
                let want = format!("0x{}", hex::encode(hash));
                if got == want {
                    Ok(SendOutcome::Accepted)
                } else {
                    Err(ChainError::Decode(
                        "node returned a different transaction hash".into(),
                    ))
                }
            }
            Err(ChainError::Rpc { message, .. })
                if classify_send_error(&message) == SendErrorKind::Known =>
            {
                Ok(SendOutcome::AlreadyKnown)
            }
            Err(ChainError::Rpc { message, .. })
                if classify_send_error(&message) == SendErrorKind::NonceTooLow =>
            {
                let found = self
                    .call(
                        "eth_getTransactionByHash",
                        json!([format!("0x{}", hex::encode(hash))]),
                    )
                    .await?;
                if found.is_null() {
                    Err(ChainError::NonceTooLow)
                } else {
                    Ok(SendOutcome::AlreadyKnown)
                }
            }
            Err(e) => Err(e),
        }
    }

    async fn transaction_receipt(&self, hash: B256) -> Result<Option<TxReceipt>, ChainError> {
        let r = self
            .call(
                "eth_getTransactionReceipt",
                json!([format!("0x{}", hex::encode(hash))]),
            )
            .await?;
        if r.is_null() {
            return Ok(None);
        }
        let block_number = parse_quantity_u64(
            r.get("blockNumber")
                .ok_or_else(|| ChainError::Decode("receipt without blockNumber".into()))?,
        )?;
        let success = match r.get("status") {
            Some(s) if !s.is_null() => parse_quantity_u64(s)? == 1,
            // Every supported chain is post-Byzantium; a receipt without a
            // status is malformed, and must not confirm a payout.
            _ => return Err(ChainError::Decode("receipt without status".into())),
        };
        Ok(Some(TxReceipt {
            success,
            block_number,
        }))
    }

    async fn block_number(&self) -> Result<u64, ChainError> {
        parse_quantity_u64(&self.call("eth_blockNumber", json!([])).await?)
    }

    async fn native_balance(&self, address: Address) -> Result<U256, ChainError> {
        parse_u256(
            &self
                .call(
                    "eth_getBalance",
                    json!([address.to_checksum(None), "latest"]),
                )
                .await?,
        )
    }

    async fn erc20_balance(&self, token: Address, owner: Address) -> Result<U256, ChainError> {
        let data = format!("0x{}", hex::encode(erc20_balance_of_calldata(owner)));
        let r = self
            .call(
                "eth_call",
                json!([{"to": token.to_checksum(None), "data": data}, "latest"]),
            )
            .await?;
        parse_u256(&r)
    }

    async fn estimate_gas(
        &self,
        from: Address,
        to: Address,
        value: U256,
        input: &[u8],
    ) -> Result<u64, ChainError> {
        let call = json!({
            "from": from.to_checksum(None),
            "to": to.to_checksum(None),
            "value": format!("{value:#x}"),
            "input": format!("0x{}", hex::encode(input)),
        });
        parse_quantity_u64(&self.call("eth_estimateGas", json!([call])).await?)
    }
}

#[cfg(test)]
mod tests {
    use alloy_primitives::address;

    use super::*;
    use crate::testutil::serve;

    #[test]
    fn send_error_classification() {
        assert_eq!(classify_send_error("already known"), SendErrorKind::Known);
        assert_eq!(
            classify_send_error("Known transaction: abc"),
            SendErrorKind::Known
        );
        assert_eq!(
            classify_send_error("nonce too low: next nonce 5"),
            SendErrorKind::NonceTooLow
        );
        assert_eq!(
            classify_send_error("insufficient funds"),
            SendErrorKind::Other
        );
    }

    #[test]
    fn quantity_parsing() {
        assert_eq!(parse_quantity_u128(&json!("0x1f")).expect("q"), 31);
        assert!(parse_quantity_u128(&json!("0x")).is_err());
        assert!(parse_quantity_u128(&json!("31")).is_err());
        assert!(parse_quantity_u128(&json!(31)).is_err());
        assert!(parse_u256(&json!(format!("0x{}", "f".repeat(65)))).is_err());
    }

    fn rpc_server(
        send: impl Fn() -> Value + Send + Sync + 'static,
    ) -> impl Fn(&crate::testutil::Req) -> (u16, String) + Send + Sync + 'static {
        move |req| {
            let v: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let id = v["id"].clone();
            let result =
                match v["method"].as_str().unwrap_or("") {
                    "eth_chainId" => json!("0x7a69"),
                    "eth_getTransactionCount" => json!("0x5"),
                    "eth_gasPrice" => json!("0x3b9aca00"),
                    "eth_getBlockByNumber" => json!({"baseFeePerGas": "0x3b9aca00"}),
                    "eth_blockNumber" => json!("0x10"),
                    "eth_getBalance" => json!("0xde0b6b3a7640000"),
                    "eth_call" => json!(format!("0x{:064x}", 12345)),
                    "eth_getTransactionReceipt" => {
                        if v["params"][0].as_str().is_some_and(|h| h.ends_with("01")) {
                            Value::Null
                        } else {
                            json!({"status": "0x0", "blockNumber": "0xa"})
                        }
                    }
                    "eth_getTransactionByHash" => json!({"hash": "x"}),
                    "eth_sendRawTransaction" => {
                        return (
                            200,
                            json!({"jsonrpc":"2.0","id":id,"error":send()}).to_string(),
                        );
                    }
                    _ => return (
                        200,
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"nope"}})
                            .to_string(),
                    ),
                };
            (
                200,
                json!({"jsonrpc":"2.0","id":id,"result":result}).to_string(),
            )
        }
    }

    #[tokio::test]
    async fn http_rpc_calls() {
        let (url, _) = serve(rpc_server(
            || json!({"code": -32000, "message": "already known"}),
        ))
        .await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        let a = address!("f39Fd6e51aad88F6F4ce6aB8827279cffFb92266");
        assert_eq!(rpc.chain_id().await.expect("id"), 31337);
        assert_eq!(rpc.pending_nonce(a).await.expect("nonce"), 5);
        let fee = rpc.fee_data().await.expect("fee");
        assert_eq!(
            (fee.base_fee, fee.gas_price),
            (Some(1_000_000_000), 1_000_000_000)
        );
        assert_eq!(rpc.block_number().await.expect("bn"), 16);
        assert_eq!(
            rpc.native_balance(a).await.expect("bal"),
            U256::from(10u128.pow(18))
        );
        assert_eq!(
            rpc.erc20_balance(a, a).await.expect("erc20"),
            U256::from(12345)
        );
        let r = rpc
            .transaction_receipt(B256::with_last_byte(2))
            .await
            .expect("receipt")
            .expect("some");
        assert_eq!(
            r,
            TxReceipt {
                success: false,
                block_number: 10
            }
        );
        assert_eq!(
            rpc.transaction_receipt(B256::with_last_byte(1))
                .await
                .expect("r"),
            None
        );
        assert_eq!(
            rpc.send_raw_transaction(&[1, 2], B256::ZERO)
                .await
                .expect("send"),
            SendOutcome::AlreadyKnown
        );
    }

    #[tokio::test]
    async fn nonce_too_low_is_idempotent_only_when_hash_known() {
        let (url, _) = serve(rpc_server(
            || json!({"code": -32000, "message": "nonce too low"}),
        ))
        .await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        // the fake knows every hash via eth_getTransactionByHash
        assert_eq!(
            rpc.send_raw_transaction(&[1], B256::ZERO)
                .await
                .expect("send"),
            SendOutcome::AlreadyKnown
        );
        let (url, _) = serve(|req| {
            let v: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let id = v["id"].clone();
            if v["method"] == "eth_sendRawTransaction" {
                (
                    200,
                    json!({"id":id,"error":{"code":-32000,"message":"nonce too low"}}).to_string(),
                )
            } else {
                (200, json!({"id":id,"result":null}).to_string())
            }
        })
        .await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        assert!(matches!(
            rpc.send_raw_transaction(&[1], B256::ZERO).await,
            Err(ChainError::NonceTooLow)
        ));
    }

    #[tokio::test]
    async fn rpc_and_http_errors() {
        let (url, _) = serve(|_| (500, "oops".into())).await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        assert!(matches!(
            rpc.chain_id().await,
            Err(ChainError::Transport(_))
        ));
        let (url, _) = serve(rpc_server(
            || json!({"code": -32000, "message": "insufficient funds"}),
        ))
        .await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        assert!(matches!(
            rpc.send_raw_transaction(&[1], B256::ZERO).await,
            Err(ChainError::Rpc { code: -32000, .. })
        ));
        assert!(matches!(
            rpc.call("eth_nope", json!([])).await,
            Err(ChainError::Rpc { code: -32601, .. })
        ));
    }
}
