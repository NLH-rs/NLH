//! Minimal JSON-RPC client for the handful of `eth_*` calls the server needs,
//! and the [`ChainRpc`] trait the payout worker is written against.

use std::{
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use alloy_primitives::{Address, B256, U256};
use reqwest::StatusCode;
use serde::{Deserialize, Deserializer, de::IgnoredAny};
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

// A present `result: null` is a result, while `error: null` is malformed.
// Only an absent field should get the default `None`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

// Deriving rejects duplicate fields. Flattening extensions also requires JSON
// objects, rather than allowing positional arrays for either struct.
#[derive(Deserialize)]
struct RpcResponse {
    jsonrpc: String,
    id: u64,
    #[serde(default, deserialize_with = "present")]
    result: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    error: Option<RpcError>,
    #[serde(flatten)]
    _extra: IgnoredAny,
}

#[derive(Deserialize)]
struct RpcError {
    code: i64,
    message: String,
    #[serde(flatten)]
    _extra: IgnoredAny,
}

fn invalid_response(status: StatusCode, reason: &str) -> ChainError {
    if status.is_success() {
        ChainError::Decode(reason.into())
    } else {
        ChainError::Transport(format!("http status {status}"))
    }
}

fn decode_response(status: StatusCode, id: u64, bytes: &[u8]) -> Result<Value, ChainError> {
    let body: RpcResponse = serde_json::from_slice(bytes)
        .map_err(|_| invalid_response(status, "malformed JSON-RPC response"))?;
    if body.jsonrpc != "2.0" {
        return Err(invalid_response(status, "invalid JSON-RPC version"));
    }
    if body.id != id {
        return Err(invalid_response(status, "mismatched JSON-RPC id"));
    }
    // Only a well-formed, correlated RPC error takes precedence over HTTP failure.
    match (body.result, body.error) {
        (Some(result), None) if status.is_success() => Ok(result),
        (None, Some(error)) => Err(ChainError::Rpc {
            code: error.code,
            message: error.message.chars().take(300).collect(),
        }),
        _ => Err(invalid_response(
            status,
            "expected exactly one result or error",
        )),
    }
}

fn check_transaction_hash(value: &Value, expected: &str) -> Result<(), ChainError> {
    if !value
        .as_str()
        .is_some_and(|hash| hash.eq_ignore_ascii_case(expected))
    {
        return Err(ChainError::Decode(
            "missing or mismatched transaction hash".into(),
        ));
    }
    Ok(())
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
                return Err(invalid_response(status, "response too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        decode_response(status, id, &bytes)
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
        let expected = format!("0x{}", hex::encode(hash));
        match self.call("eth_sendRawTransaction", params).await {
            Ok(v) => {
                check_transaction_hash(&v, &expected)?;
                Ok(SendOutcome::Accepted)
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
                    .call("eth_getTransactionByHash", json!([expected]))
                    .await?;
                if found.is_null() {
                    return Err(ChainError::NonceTooLow);
                }
                check_transaction_hash(&found["hash"], &expected)?;
                Ok(SendOutcome::AlreadyKnown)
            }
            Err(e) => Err(e),
        }
    }

    async fn transaction_receipt(&self, hash: B256) -> Result<Option<TxReceipt>, ChainError> {
        let expected = format!("0x{}", hex::encode(hash));
        let r = self
            .call("eth_getTransactionReceipt", json!([expected]))
            .await?;
        if r.is_null() {
            return Ok(None);
        }
        check_transaction_hash(&r["transactionHash"], &expected)?;
        let block_number = parse_quantity_u64(
            r.get("blockNumber")
                .ok_or_else(|| ChainError::Decode("receipt without blockNumber".into()))?,
        )?;
        let success = match r.get("status").and_then(Value::as_str) {
            Some("0x0") => false,
            Some("0x1") => true,
            _ => return Err(ChainError::Decode("invalid receipt status".into())),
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

    #[test]
    fn rejects_malformed_or_uncorrelated_responses() {
        for body in [
            "not json",
            r#"["2.0",1,null]"#,
            r#"{"id":1,"result":null}"#,
            r#"{"jsonrpc":"1.0","id":1,"result":null}"#,
            r#"{"jsonrpc":"2.0","result":null}"#,
            r#"{"jsonrpc":"2.0","id":"1","result":null}"#,
            r#"{"jsonrpc":"2.0","id":1.0,"result":null}"#,
            r#"{"jsonrpc":"2.0","id":2,"result":null}"#,
            r#"{"jsonrpc":"2.0","id":1}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":null,"result":true}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":null}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":null,"error":null}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":null,"error":{"code":1,"message":"known"}}"#,
            r#"{"jsonrpc":"1.0","id":1,"error":{"code":1,"message":"already known"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"error":{"code":1,"message":"already known"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":[1,"already known"]}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":1}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"message":"already known"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":"1","message":"already known"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":false}}"#,
        ] {
            assert!(
                matches!(
                    decode_response(StatusCode::OK, 1, body.as_bytes()),
                    Err(ChainError::Decode(_))
                ),
                "{body}"
            );
            assert!(
                matches!(
                    decode_response(StatusCode::BAD_GATEWAY, 1, body.as_bytes()),
                    Err(ChainError::Transport(_))
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn only_a_valid_rpc_error_overrides_http_failure() {
        let result = br#"{"jsonrpc":"2.0","id":7,"result":null}"#;
        assert_eq!(
            decode_response(StatusCode::OK, 7, result).expect("null result"),
            Value::Null
        );
        assert!(matches!(
            decode_response(StatusCode::BAD_GATEWAY, 7, result),
            Err(ChainError::Transport(_))
        ));
        let error = br#"{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"no","data":1}}"#;
        assert!(matches!(
            decode_response(StatusCode::BAD_REQUEST, 7, error),
            Err(ChainError::Rpc { code: -32000, message }) if message == "no"
        ));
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
                            json!({
                                "transactionHash": v["params"][0],
                                "status": "0x0",
                                "blockNumber": "0xa"
                            })
                        }
                    }
                    "eth_getTransactionByHash" => json!({"hash": v["params"][0]}),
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

    async fn rpc_returning(result: Value) -> HttpRpc {
        let (url, _) = serve(move |req| {
            let v: Value = serde_json::from_str(&req.body).expect("request");
            (
                200,
                json!({"jsonrpc": "2.0", "id": v["id"], "result": result}).to_string(),
            )
        })
        .await;
        HttpRpc::new(&url, Duration::from_secs(5)).expect("client")
    }

    #[tokio::test]
    async fn successful_send_and_receipt_match_the_requested_hash() {
        let hash = B256::with_last_byte(0xab);
        let returned = format!("0x{}", hex::encode_upper(hash));
        let rpc = rpc_returning(json!(returned)).await;
        assert_eq!(
            rpc.send_raw_transaction(&[1], hash).await.expect("send"),
            SendOutcome::Accepted
        );
        let rpc = rpc_returning(json!({
            "transactionHash": returned, "status": "0x1", "blockNumber": "0xa"
        }))
        .await;
        assert_eq!(
            rpc.transaction_receipt(hash).await.expect("receipt"),
            Some(TxReceipt {
                success: true,
                block_number: 10
            })
        );
    }

    #[tokio::test]
    async fn rejects_invalid_receipt_status_or_hash() {
        let hash = B256::with_last_byte(1);
        let expected = format!("0x{}", hex::encode(hash));
        let other = format!("0x{}", hex::encode(B256::ZERO));
        for receipt in [
            json!({"transactionHash": expected, "blockNumber": "0xa"}),
            json!({"transactionHash": expected, "blockNumber": "0xa", "status": null}),
            json!({"transactionHash": expected, "blockNumber": "0xa", "status": "0x2"}),
            json!({"blockNumber": "0xa", "status": "0x1"}),
            json!({"transactionHash": other, "blockNumber": "0xa", "status": "0x1"}),
        ] {
            let rpc = rpc_returning(receipt).await;
            assert!(matches!(
                rpc.transaction_receipt(hash).await,
                Err(ChainError::Decode(_))
            ));
        }
    }

    async fn send_with_lookup(found: Value) -> Result<SendOutcome, ChainError> {
        let (url, _) = serve(move |req| {
            let v: Value = serde_json::from_str(&req.body).expect("request");
            let id = &v["id"];
            let body = if v["method"] == "eth_sendRawTransaction" {
                json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": -32000, "message": "nonce too low"}
                })
            } else {
                assert_eq!(v["method"], "eth_getTransactionByHash");
                json!({"jsonrpc": "2.0", "id": id, "result": found})
            };
            (200, body.to_string())
        })
        .await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        rpc.send_raw_transaction(&[1], B256::ZERO).await
    }

    #[tokio::test]
    async fn nonce_too_low_is_idempotent_only_when_hash_known() {
        let (url, _) = serve(rpc_server(
            || json!({"code": -32000, "message": "nonce too low"}),
        ))
        .await;
        let rpc = HttpRpc::new(&url, Duration::from_secs(5)).expect("client");
        assert_eq!(
            rpc.send_raw_transaction(&[1], B256::ZERO)
                .await
                .expect("send"),
            SendOutcome::AlreadyKnown
        );
        assert!(matches!(
            send_with_lookup(Value::Null).await,
            Err(ChainError::NonceTooLow)
        ));
        for found in [
            json!(true),
            json!({}),
            json!({"hash": 1}),
            json!({"hash": format!("0x{}", hex::encode(B256::with_last_byte(1)))}),
        ] {
            assert!(matches!(
                send_with_lookup(found).await,
                Err(ChainError::Decode(_))
            ));
        }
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
