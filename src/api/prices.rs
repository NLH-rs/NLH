//! Display-only quotes. Neither startup nor public requests wait for a feed.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use reqwest::Client;
use serde_json::Value;
use tokio::{
    sync::watch,
    task::{JoinHandle, JoinSet},
};

use super::AppState;
use crate::{config::PriceSource, http::build_client};

const MAX_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(super) struct Prices(Mutex<BTreeMap<String, (Instant, f64)>>);

impl Prices {
    pub(super) fn fresh(&self, max_age_secs: u64) -> BTreeMap<String, f64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, (at, _))| at.elapsed() < Duration::from_secs(max_age_secs))
            .map(|(id, (_, value))| (id.clone(), *value))
            .collect()
    }

    async fn refresh(&self, client: &Client, asset: &str, sources: &[PriceSource]) {
        for source in sources {
            if let Some(price) = fetch(client, source).await {
                self.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(asset.to_owned(), (Instant::now(), price));
                return;
            }
        }
        // Failed attempts must not extend the lifetime of an old quote.
        tracing::debug!(asset, "no USD price source available");
    }
}

async fn fetch(client: &Client, source: &PriceSource) -> Option<f64> {
    let mut response = client.get(&source.url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_BYTES - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    let json: Value = serde_json::from_slice(&body).ok()?;
    let value = json.pointer(&source.pointer)?;
    let price = value.as_f64().or_else(|| value.as_str()?.parse().ok())?;
    (price.is_finite() && price > 0.0).then_some(price)
}

impl AppState {
    /// One non-overlapping refresh loop per asset (at most 16).
    pub(crate) fn start_prices(&self, mut stop: watch::Receiver<bool>) -> Option<JoinHandle<()>> {
        let cfg = &self.config().prices;
        if cfg.sources.is_empty() {
            return None;
        }
        let Ok(client) = build_client(Duration::from_secs(3)) else {
            tracing::warn!("cannot build USD price client; continuing without prices");
            return None;
        };
        let delay = Duration::from_secs(cfg.refresh_secs);
        let mut tasks = JoinSet::new();
        for (asset, sources) in cfg.sources.clone() {
            let state = self.clone();
            let client = client.clone();
            tasks.spawn(async move {
                loop {
                    state.prices().refresh(&client, &asset, &sources).await;
                    tokio::time::sleep(delay).await;
                }
            });
        }
        Some(tokio::spawn(async move {
            let _ = stop.wait_for(|stop| *stop).await;
            tasks.shutdown().await;
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, testutil::serve};

    #[tokio::test]
    async fn ordered_fallback_cached_until_expiry() {
        let (base, log) = serve(|req| match req.path.as_str() {
            "/down" => (503, "42".into()),
            "/large" => (200, format!("42{}", " ".repeat(MAX_BYTES))),
            "/bad" => (200, r#"{"usd":"NaN"}"#.into()),
            "/ok" => (200, r#"{"usd":"1234.5"}"#.into()),
            _ => (200, "99".into()),
        })
        .await;
        let sources = ["large", "bad", "ok", "unused"].map(|path| PriceSource {
            url: format!("{base}/{path}"),
            pointer: if path == "large" {
                String::new()
            } else {
                "/usd".into()
            },
        });
        let client = build_client(Duration::from_secs(3)).unwrap();
        let prices = Prices::default();
        prices.refresh(&client, "eth", &sources).await;
        assert_eq!(
            log.lock()
                .unwrap()
                .iter()
                .map(|r| r.path.clone())
                .collect::<Vec<_>>(),
            ["/large", "/bad", "/ok"]
        );
        prices
            .refresh(
                &client,
                "eth",
                &[PriceSource {
                    url: format!("{base}/down"),
                    pointer: String::new(),
                }],
            )
            .await;
        let cfg = Config::from_toml_str(include_str!("../../nlh.example.toml")).unwrap();
        let document = |age| {
            let bytes = super::super::accounts::assets_document(&cfg, &prices.fresh(age));
            serde_json::from_slice::<Vec<Value>>(&bytes).unwrap()
        };
        let assets = document(60);
        let eth = assets.iter().find(|a| a["id"] == "eth").unwrap();
        assert_eq!(eth["usd_price"], 1234.5);
        assert!(
            assets
                .iter()
                .filter(|a| a["id"] != "eth")
                .all(|a| a.get("usd_price").is_none())
        );
        assert!(document(0).iter().all(|a| a.get("usd_price").is_none()));
    }
}
