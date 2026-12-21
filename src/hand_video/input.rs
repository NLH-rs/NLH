use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::Path,
    time::Duration,
};

use reqwest::{StatusCode, Url, header};
use serde::Deserialize;
use uuid::Uuid;

use crate::{history::HandDetail, http};

use super::Commentary;

const MAX_HAND_BYTES: usize = 1024 * 1024;
const MAX_URL_BYTES: usize = 4096;

pub(super) struct Loaded {
    pub(super) hand: HandDetail,
    pub(super) embedded: Option<Commentary>,
    pub(super) url_lang: Option<String>,
}

#[derive(Deserialize)]
struct Embedded {
    commentary: Option<Commentary>,
}

pub(super) fn load(input: &OsStr) -> Result<Loaded, String> {
    if let Some(raw) = input.to_str()
        && let Some((scheme, _)) = raw.split_once("://")
    {
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err("unsupported URL scheme; use HTTP(S) or a local JSON path".into());
        }
        let (url, hand_id, url_lang) = export_url(raw)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| format!("cannot start HTTP client runtime: {err}"))?;
        let bytes = runtime.block_on(fetch(url))?;
        let hand = parse_hand(&bytes)?;
        if hand.summary.id != hand_id {
            return Err(format!(
                "public hand export returned ID {}, expected {hand_id}",
                hand.summary.id,
            ));
        }
        // A server cannot attach author commentary or choose a local file.
        return Ok(Loaded {
            hand,
            embedded: None,
            url_lang,
        });
    }

    let bytes = read_local(Path::new(input), MAX_HAND_BYTES)?;
    let hand = parse_hand(&bytes)?;
    let embedded = serde_json::from_slice::<Embedded>(&bytes)
        .map_err(|err| format!("invalid embedded commentary JSON: {err}"))?
        .commentary;
    Ok(Loaded {
        hand,
        embedded,
        url_lang: None,
    })
}

fn parse_hand(bytes: &[u8]) -> Result<HandDetail, String> {
    serde_json::from_slice(bytes)
        .map_err(|err| format!("invalid hand JSON; use a full /hand/<uuid>.json export: {err}"))
}

fn export_url(raw: &str) -> Result<(Url, Uuid, Option<String>), String> {
    if raw.len() > MAX_URL_BYTES {
        return Err(format!("hand URL exceeds {MAX_URL_BYTES} bytes"));
    }
    let mut url = Url::parse(raw).map_err(|err| format!("invalid hand URL: {err}"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("hand URL must be HTTP(S) without embedded credentials".into());
    }
    let expected = "expected a public /hand/<uuid> or /hand/<uuid>.json URL";
    let path = url.path().trim_end_matches('/');
    let id = path
        .strip_prefix("/hand/")
        .or_else(|| path.strip_prefix("/share/hand/"))
        .ok_or(expected)?;
    let id = [".json", ".png", ".svg"]
        .into_iter()
        .find_map(|suffix| id.strip_suffix(suffix))
        .unwrap_or(id)
        .parse::<Uuid>()
        .map_err(|_| expected)?;
    let lang = url
        .query_pairs()
        .find_map(|(key, value)| (key == "lang").then(|| value.into_owned()));
    // Fetch only the canonical export, on the supplied origin. In particular,
    // client-side routing hints and authorization-like parameters never travel.
    url.set_path(&format!("/hand/{id}.json"));
    url.set_query(None);
    url.set_fragment(None);
    Ok((url, id, lang))
}

async fn fetch(url: Url) -> Result<Vec<u8>, String> {
    let client = http::build_client(Duration::from_secs(15)).map_err(|err| err.to_string())?;
    let err_context = |err: reqwest::Error| format!("cannot fetch the public hand export: {err}");
    let mut response = client
        .get(url)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(err_context)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(format!(
            "public hand export returned HTTP {status}; redirects are disabled, use the final URL",
        ));
    }
    if status != StatusCode::OK {
        return Err(format!(
            "public hand export returned HTTP {status}; check the hand URL and that public exports are enabled",
        ));
    }
    let too_large = || format!("public hand export exceeds {MAX_HAND_BYTES} bytes");
    if response
        .content_length()
        .is_some_and(|n| n > MAX_HAND_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(err_context)? {
        if chunk.len() > MAX_HAND_BYTES - bytes.len() {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) fn read_local(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let err_context = |err| format!("cannot read {}: {err}", path.display());
    let too_large = || format!("{} exceeds the limit of {max_bytes} bytes", path.display());
    let metadata = fs::metadata(path).map_err(err_context)?;
    if !metadata.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if metadata.len() > max_bytes as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(err_context)?
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(err_context)?;
    if bytes.len() > max_bytes {
        return Err(too_large());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_url_normalizes_without_following_routing_hints() {
        let id = Uuid::nil();
        for path in [
            format!("/hand/{id}"),
            format!("/share/hand/{id}"),
            format!("/hand/{id}.json"),
            format!("/hand/{id}.png"),
        ] {
            let (url, parsed, lang) = export_url(&format!(
                "https://room.example{path}?lang=es-419&step=1&server=http://elsewhere#fragment",
            ))
            .unwrap();
            assert_eq!(url.as_str(), format!("https://room.example/hand/{id}.json"));
            assert_eq!(parsed, id);
            assert_eq!(lang.as_deref(), Some("es-419"));
        }
        assert!(export_url(&format!("https://user:pass@room.example/hand/{id}")).is_err());
        assert!(export_url(&format!("https://room.example/not-hand/{id}")).is_err());
    }
}
