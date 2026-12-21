//! Optional USD price feeds for public asset metadata.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{Config, Errs, validation::valid_http_url};

/// A JSON endpoint returning USD per whole token.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceSource {
    /// Operator-controlled HTTP(S) endpoint.
    pub url: String,
    /// RFC 6901 JSON pointer; empty selects the entire response.
    #[serde(default)]
    pub pointer: String,
}

/// `[prices]`. No endpoints are contacted by default.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PricesConfig {
    /// Delay after a refresh attempt.
    pub refresh_secs: u64,
    /// Maximum age of a successful quote.
    pub max_age_secs: u64,
    /// Ordered sources by on-chain asset id.
    pub sources: BTreeMap<String, Vec<PriceSource>>,
}

impl Default for PricesConfig {
    fn default() -> Self {
        Self {
            refresh_secs: 60,
            max_age_secs: 600,
            sources: BTreeMap::new(),
        }
    }
}

impl PricesConfig {
    pub(super) fn validate(&self, cfg: &Config, e: &mut Errs) {
        if !(15..=3600).contains(&self.refresh_secs) {
            e.push("prices.refresh_secs", "must be 15 to 3600");
        }
        if !(self.refresh_secs..=86400).contains(&self.max_age_secs) {
            e.push(
                "prices.max_age_secs",
                "must be at least refresh_secs and at most 86400",
            );
        }
        if self.sources.len() > 16 {
            e.push("prices.sources", "at most 16 assets");
        }
        for (asset, sources) in &self.sources {
            let key = format!("prices.sources.{asset}");
            if !cfg.asset(asset).is_some_and(super::AssetConfig::is_onchain) {
                e.push(&key, "must name a configured on-chain asset");
            }
            if !(1..=4).contains(&sources.len()) {
                e.push(&key, "provide 1 to 4 ordered sources");
            }
            for (i, source) in sources.iter().enumerate() {
                if !valid_http_url(&source.url)
                    || source.url.len() > 2048
                    || !reqwest::Url::parse(&source.url).is_ok_and(|url| {
                        url.has_host()
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none()
                    })
                {
                    e.push(
                        format!("{key}[{i}].url"),
                        "expected HTTP(S) URL without credentials or fragment",
                    );
                }
                let p = &source.pointer;
                if p.len() > 256
                    || (!p.is_empty() && !p.starts_with('/'))
                    || p.split('~').skip(1).any(|s| !s.starts_with(['0', '1']))
                {
                    e.push(
                        format!("{key}[{i}].pointer"),
                        "expected JSON pointer of at most 256 bytes",
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_feeds_and_timing() {
        let cfg = Config::from_toml_str(
            r#"
            [prices]
            refresh_secs = 10
            max_age_secs = 5
            [prices.sources]
            unknown = []
            play = [{url="file:///bad", pointer="/bad~2"}]
        "#,
        )
        .unwrap();
        let errors = cfg.validate().unwrap_err().0;
        for key in [
            "prices.refresh_secs",
            "prices.max_age_secs",
            "prices.sources.unknown",
            "prices.sources.play",
            "prices.sources.play[0].url",
            "prices.sources.play[0].pointer",
        ] {
            assert!(errors.iter().any(|err| err.key == key), "{key}");
        }
    }
}
