//! `bootstrap-payroof`: create a Payroof project (ALTCHA, recovery key, address mode) and a webhook.
use crate::keys;
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use bip32::{DerivationPath, XPrv};
use rand::Rng;
use serde_json::{Value, json};
use std::time::Duration;

/// How a project makes its deposit addresses.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Mode {
    /// Deposit contracts, swept by the merchant through Payroof's factory.
    Create2,
    /// Children of a BIP-32 public key.
    Bip32,
}

pub struct Bootstrapped {
    pub project: String,
    pub token: String,
    pub webhook_secret: String,
    pub webhook_id: String,
    pub mnemonic: String,
    pub recovery_secret_hex: String,
}

pub async fn solve_altcha(http: &reqwest::Client, base: &str, purpose: &str) -> Result<Value> {
    let resp = http
        .get(format!("{base}/v1/altcha?purpose={purpose}"))
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("altcha challenge: {status} {text}");
    }
    let challenge: altcha::Challenge =
        serde_json::from_str(&text).context("parse altcha challenge")?;
    let (challenge, solution) = tokio::task::spawn_blocking(move || {
        let sol = altcha::solve_challenge(altcha::SolveChallengeOptions::new(&challenge))
            .map_err(|e| anyhow!("altcha solve: {e:?}"))?
            .ok_or_else(|| anyhow!("altcha: no solution"))?;
        anyhow::Ok((challenge, sol))
    })
    .await??;
    Ok(json!({"challenge": challenge, "solution": solution}))
}

pub async fn wait_ready(http: &reqwest::Client, base: &str, timeout: Duration) -> Result<()> {
    let end = std::time::Instant::now() + timeout;
    loop {
        match http.get(format!("{base}/readyz")).send().await {
            Ok(r) if r.status().is_success() => return Ok(()),
            _ if std::time::Instant::now() > end => bail!("payroof {base} not ready"),
            _ => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
}

pub async fn bootstrap(
    base: &str,
    project: &str,
    mode: Mode,
    webhook_url: &str,
) -> Result<Bootstrapped> {
    let base = base.trim_end_matches('/');
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    wait_ready(&http, base, Duration::from_secs(90)).await?;

    // Per-run random test mnemonic: the watch root is m/44'/60'/0'/1, the merchant of deposit
    // contracts m/44'/60'/0'/0/0.
    let mut entropy = [0u8; 16];
    rand::rng().fill_bytes(&mut entropy);
    let mnemonic = bip39::Mnemonic::from_entropy(&entropy)?;
    let seed = mnemonic.to_seed("");
    let derive = |path: &str| -> Result<XPrv> {
        let path: DerivationPath = path.parse().map_err(|e| anyhow!("{e}"))?;
        XPrv::derive_from_path(&seed, &path).map_err(|e| anyhow!("{e}"))
    };

    let mut rk = [0u8; 32];
    rand::rng().fill_bytes(&mut rk);
    let recovery = ed25519_dalek::SigningKey::from_bytes(&rk);

    let altcha = solve_altcha(&http, base, "project").await?;
    let mut body = json!({
        "project": project,
        "recovery_key": {"algorithm": "ed25519", "public_key": B64.encode(recovery.verifying_key().to_bytes())},
        "altcha": altcha,
    });
    match mode {
        Mode::Create2 => {
            let mut namespace = [0u8; 32];
            rand::rng().fill_bytes(&mut namespace);
            body["mode"] = json!("create2");
            body["create2"] = json!({
                "namespace": format!("0x{}", hex::encode(namespace)),
                "merchant": keys::address_of(&derive("m/44'/60'/0'/0/0")?),
            });
        }
        Mode::Bip32 => {
            let root = derive("m/44'/60'/0'/1")?.public_key();
            body["mode"] = json!("bip32");
            body["watch_root"] = json!({
                "family": "eip155",
                "path": "m/44'/60'/0'/1",
                "key": {
                    "algorithm": "bip32-secp256k1",
                    "public_key": B64.encode(root.to_bytes()),
                    "chain_code": B64.encode(root.attrs().chain_code),
                },
            });
        }
    }
    let resp = http
        .post(format!("{base}/v1/projects"))
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let created: Value = resp.json().await?;
    if status.as_u16() != 201 {
        bail!("create project: {status} {created}");
    }
    let token = created["token"]
        .as_str()
        .context("project token")?
        .to_string();

    let resp = http
        .post(format!("{base}/v1/projects/{project}/webhooks"))
        .bearer_auth(&token)
        .json(&json!({"url": webhook_url, "events": ["seen", "confirmed"]}))
        .send()
        .await?;
    let status = resp.status();
    let wh: Value = resp.json().await?;
    if status.as_u16() != 201 {
        bail!("create webhook: {status} {wh}");
    }
    Ok(Bootstrapped {
        project: project.to_string(),
        token,
        webhook_secret: wh["secret"].as_str().context("webhook secret")?.to_string(),
        webhook_id: wh["id"].as_str().unwrap_or_default().to_string(),
        mnemonic: mnemonic.to_string(),
        recovery_secret_hex: hex::encode(rk),
    })
}
