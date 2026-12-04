//! Minimal Anvil JSON-RPC client plus the few ABI helpers the harness needs.
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use sha3::{Digest, Keccak256};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Rpc {
    http: reqwest::Client,
    url: String,
}

pub fn keccak(data: &[u8]) -> [u8; 32] {
    Keccak256::digest(data).into()
}

pub fn selector(sig: &str) -> [u8; 4] {
    let h = keccak(sig.as_bytes());
    [h[0], h[1], h[2], h[3]]
}

pub fn pad_addr(addr: &str) -> Result<[u8; 32]> {
    let raw = hex::decode(addr.trim_start_matches("0x")).context("address hex")?;
    if raw.len() != 20 {
        bail!("address must be 20 bytes: {addr}");
    }
    let mut out = [0u8; 32];
    out[12..].copy_from_slice(&raw);
    Ok(out)
}

pub fn pad_u128(v: u128) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[16..].copy_from_slice(&v.to_be_bytes());
    out
}

/// `transfer(address,uint256)` / `mint(address,uint256)` calldata.
pub fn call_addr_amount(sig: &str, to: &str, amount: u128) -> Result<Vec<u8>> {
    let mut d = selector(sig).to_vec();
    d.extend_from_slice(&pad_addr(to)?);
    d.extend_from_slice(&pad_u128(amount));
    Ok(d)
}

pub fn parse_quantity(v: &Value) -> Result<u128> {
    let s = v
        .as_str()
        .ok_or_else(|| anyhow!("quantity not a string: {v}"))?;
    let s = s.trim_start_matches("0x");
    if s.is_empty() {
        return Ok(0);
    }
    u128::from_str_radix(s, 16).with_context(|| format!("bad quantity {s}"))
}

impl Rpc {
    pub fn new(url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("http client");
        Self {
            http,
            url: url.trim_end_matches('/').to_string(),
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let resp: Value = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("rpc {method}"))?
            .json()
            .await
            .with_context(|| format!("rpc {method} body"))?;
        if let Some(e) = resp.get("error") {
            bail!("rpc {method} error: {e}");
        }
        Ok(resp["result"].clone())
    }

    pub async fn chain_id(&self) -> Result<u128> {
        parse_quantity(&self.call("eth_chainId", json!([])).await?)
    }

    pub async fn block_number(&self) -> Result<u128> {
        parse_quantity(&self.call("eth_blockNumber", json!([])).await?)
    }

    pub async fn balance(&self, addr: &str) -> Result<u128> {
        parse_quantity(&self.call("eth_getBalance", json!([addr, "latest"])).await?)
    }

    pub async fn erc20_balance(&self, token: &str, addr: &str) -> Result<u128> {
        let mut data = selector("balanceOf(address)").to_vec();
        data.extend_from_slice(&pad_addr(addr)?);
        let out = self
            .call(
                "eth_call",
                json!([{"to": token, "data": format!("0x{}", hex::encode(data))}, "latest"]),
            )
            .await?;
        parse_quantity(&out)
    }

    /// Sends from an unlocked (dev) account; returns the tx hash.
    pub async fn send(
        &self,
        from: &str,
        to: Option<&str>,
        value: u128,
        data: &[u8],
    ) -> Result<String> {
        let mut tx = json!({"from": from, "value": format!("{value:#x}")});
        if let Some(to) = to {
            tx["to"] = json!(to);
        }
        if !data.is_empty() {
            tx["data"] = json!(format!("0x{}", hex::encode(data)));
        }
        let h = self.call("eth_sendTransaction", json!([tx])).await?;
        Ok(h.as_str().ok_or_else(|| anyhow!("no tx hash"))?.to_string())
    }

    pub async fn receipt(&self, hash: &str) -> Result<Option<Value>> {
        let r = self
            .call("eth_getTransactionReceipt", json!([hash]))
            .await?;
        Ok(if r.is_null() { None } else { Some(r) })
    }

    /// Waits for a mined receipt; errors when the tx reverted.
    pub async fn wait_ok(&self, hash: &str, timeout: Duration) -> Result<Value> {
        let end = Instant::now() + timeout;
        loop {
            if let Some(r) = self.receipt(hash).await? {
                if r["status"].as_str() != Some("0x1") {
                    bail!("tx {hash} reverted: {r}");
                }
                return Ok(r);
            }
            if Instant::now() > end {
                bail!("tx {hash} not mined within {timeout:?}");
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    pub async fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let end = Instant::now() + timeout;
        loop {
            match self.chain_id().await {
                Ok(_) => return Ok(()),
                Err(e) if Instant::now() > end => return Err(e.context("anvil not ready")),
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    }
}
