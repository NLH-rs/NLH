use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{StatusCode, Url, header};
use resvg::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    config::{FELTS, RoomConfig, RoomPrints},
    history::HandDetail,
    http,
    poker::MAX_SEATS,
    share_art::{Layout, referral, site_host, valid_accent},
};

use super::Commentary;

const MAX_HAND_BYTES: usize = 1024 * 1024;
const MAX_ROOM_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 1024 * 1024;
const MAX_URL_BYTES: usize = 4096;
const MAX_PRESENTATION_BYTES: usize = 16 * 1024;
const MAX_DISPLAY_NAME_CHARS: usize = 48;
const MAX_AVATAR_BYTES: usize = 4 * 1024 * 1024;
const MAX_AVATAR_DIMENSION: u32 = 1024;
const AVATAR_SIZE: u32 = 96;

pub(super) struct Loaded {
    pub(super) hand: HandDetail,
    pub(super) embedded: Option<Commentary>,
    pub(super) view: LinkView,
    /// How the hand's server presents itself, for a hand that was fetched.
    pub(super) room: Option<RoomConfig>,
}

#[derive(Default)]
pub(super) struct LinkView {
    pub(super) site: Option<String>,
    pub(super) lang: Option<String>,
    pub(super) theme: Option<String>,
    pub(super) felt: Option<String>,
    pub(super) deck: Option<String>,
    pub(super) accent: Option<String>,
    pub(super) step: Option<usize>,
    pub(super) layout: Option<Layout>,
    pub(super) referral: Option<u64>,
}

impl LinkView {
    fn from_url(url: &Url) -> Self {
        let mut view = Self {
            site: site_host(url),
            ..Self::default()
        };
        for (key, value) in url.query_pairs() {
            let target = match key.as_ref() {
                "lang" => &mut view.lang,
                "theme" if matches!(value.as_ref(), "dark" | "light") => &mut view.theme,
                "felt" if FELTS.contains(&value.as_ref()) => &mut view.felt,
                "deck" if matches!(value.as_ref(), "two" | "four") => &mut view.deck,
                "accent" if valid_accent(&value) => &mut view.accent,
                "step" => {
                    view.step = view.step.or_else(|| value.parse().ok());
                    continue;
                }
                "ref" => {
                    view.referral = view.referral.or_else(|| referral(&value));
                    continue;
                }
                "layout" => {
                    view.layout = view.layout.or(match value.as_ref() {
                        "landscape" => Some(Layout::Landscape),
                        "portrait" => Some(Layout::Portrait),
                        _ => None,
                    });
                    continue;
                }
                _ => continue,
            };
            if target.is_none() {
                *target = Some(value.into_owned());
            }
        }
        view
    }
}

#[derive(Deserialize)]
struct Embedded {
    commentary: Option<Commentary>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Presentation {
    version: u32,
    hand_id: Uuid,
    players: Vec<PlayerOverride>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlayerOverride {
    seat: usize,
    display_name: Option<String>,
    avatar: Option<PathBuf>,
}

#[derive(Default)]
pub(super) struct PlayerPresentation {
    pub(super) display_name: Option<String>,
    pub(super) avatar_data_uri: Option<String>,
}

pub(super) type Roster = [PlayerPresentation; MAX_SEATS];

pub(super) fn load(
    input: &OsStr,
    load_embedded_commentary: bool,
    load_room: bool,
) -> Result<Loaded, String> {
    if let Some(raw) = input.to_str()
        && let Some((scheme, _)) = raw.split_once("://")
    {
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err("unsupported URL scheme; use HTTP(S) or a local JSON path".into());
        }
        let (url, hand_id, view) = export_url(raw)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| format!("cannot start HTTP client runtime: {err}"))?;
        let client = http::build_client(Duration::from_secs(15)).map_err(|err| err.to_string())?;
        let (_, bytes) = runtime
            .block_on(fetch(&client, url.clone(), MAX_HAND_BYTES))
            .map_err(|err| format!("public hand export: {err}"))?;
        let hand = parse_hand(&bytes)?;
        if hand.summary.id != hand_id {
            return Err(format!(
                "public hand export returned ID {}, expected {hand_id}",
                hand.summary.id,
            ));
        }
        let room = load_room.then(|| runtime.block_on(fetch_room(&client, &url)));
        let room = room.and_then(|room| {
            room.inspect_err(|err| eprintln!("warning: using the built-in look: {err}"))
                .ok()
        });
        // A server cannot attach author commentary or choose a local file.
        return Ok(Loaded {
            hand,
            embedded: None,
            view,
            room,
        });
    }

    let bytes = read_local(Path::new(input), MAX_HAND_BYTES)?;
    let hand = parse_hand(&bytes)?;
    let embedded = if load_embedded_commentary {
        serde_json::from_slice::<Embedded>(&bytes)
            .map_err(|err| format!("invalid embedded commentary JSON: {err}"))?
            .commentary
    } else {
        None
    };
    Ok(Loaded {
        hand,
        embedded,
        view: LinkView::default(),
        room: None,
    })
}

fn parse_hand(bytes: &[u8]) -> Result<HandDetail, String> {
    serde_json::from_slice(bytes)
        .map_err(|err| format!("invalid hand JSON; use a full /hand/<uuid>.json export: {err}"))
}

// Only the explicit CLI sidecar can choose local assets, never the hand JSON
// (whether it was fetched or saved to disk).
pub(super) fn load_presentation(path: Option<&Path>, hand: &HandDetail) -> Result<Roster, String> {
    let mut roster = Roster::default();
    let Some(path) = path else {
        return Ok(roster);
    };
    let bytes = read_local(path, MAX_PRESENTATION_BYTES)?;
    let presentation: Presentation = serde_json::from_slice(&bytes)
        .map_err(|err| format!("invalid presentation JSON in {}: {err}", path.display()))?;
    if presentation.version != 1 {
        return Err("unsupported presentation version; use version 1".into());
    }
    if presentation.hand_id != hand.summary.id {
        return Err(format!(
            "presentation hand_id does not match hand {}",
            hand.summary.id
        ));
    }
    if presentation.players.len() > hand.seats.len() {
        return Err("presentation has more overrides than dealt-in seats".into());
    }
    for player in presentation.players {
        let seat = player.seat;
        let invalid = |reason: &str| format!("presentation seat {seat}: {reason}");
        let slot = roster
            .get_mut(seat)
            .filter(|_| hand.seats.iter().any(|s| s.seat == seat))
            .ok_or_else(|| invalid("seat is not dealt into this hand"))?;
        if slot.display_name.is_some() || slot.avatar_data_uri.is_some() {
            return Err(invalid("duplicate seat override"));
        }
        if player.display_name.is_none() && player.avatar.is_none() {
            return Err(invalid("set display_name, avatar, or both"));
        }
        let display_name = if let Some(name) = player.display_name {
            let trimmed = name.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > MAX_DISPLAY_NAME_CHARS
                || name
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
            {
                return Err(invalid(&format!(
                    "display_name must have 1–{MAX_DISPLAY_NAME_CHARS} characters and no control or invalid XML characters"
                )));
            }
            Some(trimmed.to_owned())
        } else {
            None
        };
        let avatar_data_uri = player
            .avatar
            .as_deref()
            .map(|avatar| load_avatar(path, avatar))
            .transpose()
            .map_err(|err| invalid(&err))?;
        *slot = PlayerPresentation {
            display_name,
            avatar_data_uri,
        };
    }
    Ok(roster)
}

fn load_avatar(sidecar: &Path, avatar: &Path) -> Result<String, String> {
    let raw = avatar.to_string_lossy();
    if raw.is_empty() || (!avatar.is_absolute() && Url::parse(&raw).is_ok()) {
        return Err("avatar must be a local PNG path, not a URL or data URI".into());
    }
    let path = sidecar
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(avatar);
    let bytes = read_local(&path, MAX_AVATAR_BYTES)?;
    avatar_uri(&bytes).map_err(|err| format!("avatar {}: {err}", path.display()))
}

fn avatar_uri(bytes: &[u8]) -> Result<String, String> {
    // Bound the allocation before decoding. A PNG must start with its signature
    // and a 13-byte IHDR whose first eight bytes hold the dimensions.
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR") || bytes.len() < 24 {
        return Err("expected a PNG image".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().expect("IHDR width"));
    let height = u32::from_be_bytes(bytes[20..24].try_into().expect("IHDR height"));
    if !(1..=MAX_AVATAR_DIMENSION).contains(&width) || !(1..=MAX_AVATAR_DIMENSION).contains(&height)
    {
        return Err(format!(
            "PNG width and height must each be 1–{MAX_AVATAR_DIMENSION} pixels"
        ));
    }
    let source = Pixmap::decode_png(bytes).map_err(|err| format!("invalid PNG: {err}"))?;
    let scale = (AVATAR_SIZE as f32 / source.width().max(source.height()) as f32).min(1.0);
    let (width, height) = (
        (source.width() as f32 * scale).round().max(1.0),
        (source.height() as f32 * scale).round().max(1.0),
    );
    let mut avatar = Pixmap::new(width as u32, height as u32).expect("bounded avatar size");
    avatar.draw_pixmap(
        0,
        0,
        source.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bicubic,
            ..PixmapPaint::default()
        },
        Transform::from_scale(
            width / source.width() as f32,
            height / source.height() as f32,
        ),
        None,
    );
    let png = avatar
        .encode_png()
        .map_err(|err| format!("cannot encode avatar: {err}"))?;
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

fn export_url(raw: &str) -> Result<(Url, Uuid, LinkView), String> {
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
    let view = LinkView::from_url(&url);
    // Fetch only the canonical export, on the supplied origin. In particular,
    // client-side routing hints and authorization-like parameters never travel.
    url.set_path(&format!("/hand/{id}.json"));
    url.set_query(None);
    url.set_fragment(None);
    Ok((url, id, view))
}

/// The room's look as its server publishes it. Parts a different version
/// describes in a way this one does not know are left out.
async fn fetch_room(client: &reqwest::Client, hand: &Url) -> Result<RoomConfig, String> {
    let resolve = |path: &str| hand.join(path).map_err(|err| err.to_string());
    let (_, body) = fetch(client, resolve("/v1/room")?, MAX_ROOM_BYTES)
        .await
        .map_err(|err| format!("room settings: {err}"))?;
    let mut room = known_room(&body)?;
    let image = async |path: Option<&str>| {
        let path = path?;
        if path.starts_with("data:") {
            return RoomPrints::data(path);
        }
        // The image is drawn, never run; still, only the room's own origin counts.
        let url = resolve(path)
            .ok()
            .filter(|url| url.origin() == hand.origin())?;
        match fetch(client, url, MAX_IMAGE_BYTES).await {
            Ok((media, body)) => RoomPrints::print(&media, &body),
            Err(err) => {
                eprintln!("warning: room image {path}: {err}");
                None
            }
        }
    };
    room.prints = RoomPrints {
        logo: image(room.logo.as_deref()).await,
        table: image(room.art.table.as_deref()).await,
        card_back: image(room.art.card_back.as_deref()).await,
    };
    Ok(room)
}

fn known_room(body: &[u8]) -> Result<RoomConfig, String> {
    let mut document: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(body).map_err(|err| format!("invalid room settings: {err}"))?;
    let mut known = serde_json::Map::new();
    for key in ["name", "logo", "art", "layout", "website", "theme"] {
        let Some(value) = document.remove(key) else {
            continue;
        };
        let single = serde_json::Map::from_iter([(key.to_owned(), value)]);
        if serde_json::from_value::<RoomConfig>(single.clone().into()).is_ok() {
            known.extend(single);
        }
    }
    serde_json::from_value(known.into()).map_err(|err| err.to_string())
}

/// Media type and body of a public document.
async fn fetch(
    client: &reqwest::Client,
    url: Url,
    limit: usize,
) -> Result<(String, Vec<u8>), String> {
    let failed = |err: reqwest::Error| format!("cannot fetch: {err}");
    let mut response = client.get(url).send().await.map_err(failed)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(format!(
            "HTTP {status}; redirects are disabled, use the final URL",
        ));
    }
    if status != StatusCode::OK {
        return Err(format!(
            "HTTP {status}; check the hand URL and that public exports are enabled",
        ));
    }
    let too_large = || format!("exceeds {limit} bytes");
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(too_large());
    }
    let media = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if chunk.len() > limit - bytes.len() {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((media, bytes))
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
    fn avatar_is_reencoded_and_bounded_before_decoding() {
        let source = Pixmap::new(256, 128).unwrap().encode_png().unwrap();
        let uri = avatar_uri(&source).unwrap();
        let fitted = STANDARD
            .decode(uri.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let fitted = Pixmap::decode_png(&fitted).unwrap();
        assert_eq!((fitted.width(), fitted.height()), (96, 48));

        let mut invalid = source;
        invalid[16..20].copy_from_slice(&4096_u32.to_be_bytes());
        assert!(avatar_uri(&invalid).unwrap_err().contains("1024 pixels"));
        invalid[16..20].copy_from_slice(&256_u32.to_be_bytes());
        assert!(
            avatar_uri(&invalid[..24])
                .unwrap_err()
                .contains("invalid PNG")
        );
        assert!(
            avatar_uri(b"<svg />")
                .unwrap_err()
                .contains("expected a PNG")
        );
    }

    #[test]
    fn public_url_normalizes_without_following_routing_hints() {
        let id = Uuid::nil();
        for path in [
            format!("/hand/{id}"),
            format!("/share/hand/{id}"),
            format!("/hand/{id}.json"),
            format!("/hand/{id}.png"),
        ] {
            let (url, parsed, view) = export_url(&format!(
                "https://room.example{path}?lang=es-419&step=1&theme=light&felt=burgundy&deck=four&accent=%2342cdff&layout=portrait&ref=123&server=http://elsewhere#fragment",
            ))
            .unwrap();
            assert_eq!(url.as_str(), format!("https://room.example/hand/{id}.json"));
            assert_eq!(parsed, id);
            assert_eq!(view.lang.as_deref(), Some("es-419"));
            assert_eq!(view.step, Some(1));
            assert_eq!(view.theme.as_deref(), Some("light"));
            assert_eq!(view.felt.as_deref(), Some("burgundy"));
            assert_eq!(view.deck.as_deref(), Some("four"));
            assert_eq!(view.accent.as_deref(), Some("#42cdff"));
            assert!(matches!(view.layout, Some(Layout::Portrait)));
            assert_eq!(view.referral, Some(123));
        }
        assert!(export_url(&format!("https://user:pass@room.example/hand/{id}")).is_err());
        assert!(export_url(&format!("https://room.example/not-hand/{id}")).is_err());
    }
}
