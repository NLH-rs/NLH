//! Public sharing. No handler in this module reads authentication, so the
//! same representation can be safely returned to a viewer, crawler or cache.

use axum::{
    Json, Router,
    extract::{RawQuery, State},
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use uuid::Uuid;

use super::{
    error::{ApiError, ApiPath},
    hands, players,
    state::AppState,
};
use crate::{
    config::ServerConfig,
    share_art::{self as art, HEIGHT, Language as Lang, WIDTH, replay::Frame},
    store::benchmarks::BenchmarkQuery,
};

const MAX_QUERY_BYTES: usize = 2048;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/benchmarks.png", get(benchmarks_png))
        .route("/benchmarks.svg", get(benchmarks_svg))
        .route("/hand/{file}", get(hand_export))
        .route("/share/benchmarks", get(benchmarks_meta))
        .route("/share/hand/{id}", get(hand_meta))
}

pub(super) fn is_share_path(path: &str) -> bool {
    matches!(
        path,
        "/benchmarks.png" | "/benchmarks.svg" | "/share/benchmarks"
    ) || path.starts_with("/hand/")
        || path.starts_with("/share/hand/")
}

#[derive(Clone, Copy)]
enum Image {
    Png,
    Svg,
}

impl Image {
    fn response(self, svg: String) -> Result<Response, ApiError> {
        let mut response = match self {
            Self::Png => (
                [(header::CONTENT_TYPE, "image/png")],
                art::png(&svg).map_err(ApiError::internal)?,
            )
                .into_response(),
            Self::Svg => ([(header::CONTENT_TYPE, "image/svg+xml")], svg).into_response(),
        };
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=30, must-revalidate"),
        );
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'none'; img-src data:; base-uri 'none'; frame-ancestors 'none'",
            ),
        );
        Ok(response)
    }
}

fn invalid_query(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "invalid_query", message)
}

fn bounded_query(raw: &Option<String>) -> Result<&str, ApiError> {
    let raw = raw.as_deref().unwrap_or_default();
    if raw.len() > MAX_QUERY_BYTES {
        return Err(invalid_query("share query too long"));
    }
    Ok(raw)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandQuery {
    lang: Option<String>,
    step: Option<usize>,
    theme: Option<String>,
    felt: Option<String>,
    deck: Option<String>,
    accent: Option<String>,
    layout: Option<art::Layout>,
}

impl HandQuery {
    fn parse(raw: &Option<String>) -> Result<Self, ApiError> {
        let query: Self = serde_urlencoded::from_str(bounded_query(raw)?)
            .map_err(|e| invalid_query(e.to_string()))?;
        if query
            .theme
            .as_deref()
            .is_some_and(|v| !matches!(v, "dark" | "light"))
        {
            return Err(invalid_query("theme must be dark or light"));
        }
        if query
            .felt
            .as_deref()
            .is_some_and(|v| !crate::config::FELTS.contains(&v))
        {
            return Err(invalid_query("unknown felt"));
        }
        if query
            .deck
            .as_deref()
            .is_some_and(|v| !matches!(v, "two" | "four"))
        {
            return Err(invalid_query("deck must be two or four"));
        }
        if query
            .accent
            .as_deref()
            .is_some_and(|v| !art::valid_accent(v))
        {
            return Err(invalid_query(
                "accent must be an RGB hex color such as #ffcb42",
            ));
        }
        Ok(query)
    }

    fn lang(&self) -> Lang {
        Lang::parse(self.lang.as_deref().unwrap_or_default())
    }

    fn suffix(&self) -> String {
        let mut pairs = Vec::new();
        if self.lang.is_some() {
            pairs.push(("lang", self.lang().code().to_owned()));
        }
        if let Some(step) = self.step {
            pairs.push(("step", step.to_string()));
        }
        for (key, value) in [
            ("theme", &self.theme),
            ("felt", &self.felt),
            ("deck", &self.deck),
            ("accent", &self.accent),
        ] {
            if let Some(value) = value {
                pairs.push((key, value.clone()));
            }
        }
        if let Some(layout) = self.layout {
            pairs.push(("layout", layout.code().into()));
        }
        suffix(&pairs)
    }
}

fn suffix(pairs: &[(&str, String)]) -> String {
    if pairs.is_empty() {
        String::new()
    } else {
        format!(
            "?{}",
            serde_urlencoded::to_string(pairs).expect("string pairs encode")
        )
    }
}

struct BenchQuery {
    filter: BenchmarkQuery,
    context: String,
    image_query: String,
    client_query: String,
    lang: Lang,
}

impl BenchQuery {
    fn parse(raw: &Option<String>) -> Result<Self, ApiError> {
        let mut api = Vec::new();
        let mut client = Vec::new();
        let mut lang = None;
        let pairs: Vec<(String, String)> = serde_urlencoded::from_str(bounded_query(raw)?)
            .map_err(|e| invalid_query(e.to_string()))?;
        for (key, value) in pairs {
            let api_key = match key.as_str() {
                "lang" => {
                    if lang.replace(Lang::parse(&value)).is_some() {
                        return Err(invalid_query("duplicate lang"));
                    }
                    continue;
                }
                "server" => continue, // Never choose an upstream from a query.
                "players" => "mode",
                "mode" if matches!(value.as_str(), "play" | "real") => "money",
                "from" => "from",
                "to" => "to",
                "player" => "player",
                "mode" => "mode",
                "kind" => "kind",
                "money" => "money",
                "asset" => "asset",
                "min_hands" => "min_hands",
                "sort" => "sort",
                "order" => "order",
                "limit" => "limit",
                "offset" => "offset",
                _ => return Err(invalid_query(format!("unknown filter: {key}"))),
            };
            let (api_value, client_value) = if matches!(api_key, "from" | "to") {
                date_values(&value, api_key == "to")?
            } else {
                (value.clone(), value)
            };
            api.push((api_key, api_value));
            let client_key = match api_key {
                "mode" => "players",
                "money" => "mode",
                _ => api_key,
            };
            client.push((client_key, client_value));
        }
        let filter = serde_urlencoded::from_str(suffix(&api).trim_start_matches('?'))
            .map_err(|e| invalid_query(e.to_string()))?;
        let locale = lang.unwrap_or_default();
        let value = |key| api.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
        let scope = match value("mode") {
            Some("key") => locale.text("Published keys", "Claves publicadas"),
            Some("agent") => locale.text("Agent-only players", "Solo jugadores agentes"),
            _ => locale.text("All players", "Todos los jugadores"),
        };
        let mut context = format!(
            "{scope}  ·  {} {}",
            locale.text("Min. hands", "Mín. manos"),
            value("min_hands").unwrap_or("1")
        );
        let date = |key| {
            client
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.as_str())
        };
        match (date("from"), date("to")) {
            (Some(from), Some(to)) => context.push_str(&format!("  ·  {from} — {to} UTC")),
            (Some(from), None) => {
                context.push_str(&format!("  ·  {} {from} UTC", locale.text("From", "Desde")))
            }
            (None, Some(to)) => context.push_str(&format!(
                "  ·  {} {to} UTC",
                locale.text("Through", "Hasta")
            )),
            _ => {}
        }
        if let Some(lang) = lang {
            for pairs in [&mut api, &mut client] {
                pairs.push(("lang", lang.code().to_owned()));
            }
        }
        Ok(Self {
            filter,
            context,
            image_query: suffix(&api),
            client_query: suffix(&client),
            lang: lang.unwrap_or_default(),
        })
    }
}

/// The browser's date picker uses inclusive calendar dates, unlike the API's
/// exclusive upper bound. Without a browser time zone, use UTC at the proxy.
fn date_values(value: &str, end: bool) -> Result<(String, String), ApiError> {
    let bytes = value.as_bytes();
    if let [a, b, c, d, b'-', e, f, b'-', g, h] = bytes
        && [a, b, c, d, e, f, g, h].iter().all(|b| b.is_ascii_digit())
    {
        let date = (|| {
            let mut fields = value.split('-');
            let year = fields.next()?.parse().ok()?;
            let month = fields.next()?.parse::<u8>().ok()?.try_into().ok()?;
            let day = fields.next()?.parse().ok()?;
            let date = time::Date::from_calendar_date(year, month, day).ok()?;
            if end { date.next_day() } else { Some(date) }
        })()
        .ok_or_else(|| invalid_query("invalid calendar date"))?;
        return Ok((
            (date.midnight().assume_utc().unix_timestamp() * 1000).to_string(),
            value.into(),
        ));
    }
    let day = value
        .parse::<i64>()
        .ok()
        .and_then(|ms| if end { ms.checked_sub(1) } else { Some(ms) })
        .and_then(|ms| time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok())
        .map_or_else(|| value.to_owned(), |dt| dt.date().to_string());
    Ok((value.to_owned(), day))
}

async fn benchmarks_png(
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    benchmark_image(state, raw, Image::Png).await
}

async fn benchmarks_svg(
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    benchmark_image(state, raw, Image::Svg).await
}

async fn benchmark_image(
    state: AppState,
    raw: Option<String>,
    format: Image,
) -> Result<Response, ApiError> {
    let query = BenchQuery::parse(&raw)?;
    players::validate_benchmarks(&state, &query.filter)?;
    let slot = state.share_slot()?;
    state
        .blocking(move |s| {
            let _slot = slot;
            let rows = players::query_benchmarks(s, &query.filter)?;
            let svg = art::benchmarks(
                art::Board {
                    rows: &rows,
                    offset: query.filter.offset.unwrap_or_default(),
                    by_key: query.filter.by_key(),
                    compact: matches!(format, Image::Png),
                    context: &query.context,
                },
                &art::CardBrand::of(&s.config().room),
                query.lang,
                |id, key| {
                    let mut path = format!("/player/{id}");
                    if let Some(key) = key {
                        path.push_str(&format!("?benchmark_key={key}"));
                    }
                    client_link(&s.config().server, &path)
                },
            );
            format.response(svg)
        })
        .await
}

async fn hand_export(
    State(state): State<AppState>,
    ApiPath(file): ApiPath<String>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    let (id, format) = file
        .rsplit_once('.')
        .ok_or_else(|| ApiError::not_found("no such endpoint"))?;
    let format = match format {
        "png" => Some(Image::Png),
        "svg" => Some(Image::Svg),
        "json" => None,
        _ => return Err(ApiError::not_found("no such endpoint")),
    };
    let id = id
        .parse()
        .map_err(|_| ApiError::not_found("hand not found"))?;
    let query = HandQuery::parse(&raw)?;
    let slot = state.share_slot()?;
    state
        .blocking(move |s| {
            let _slot = slot;
            let detail = hands::detail(s, id, None)?;
            match format {
                Some(image) => image.response(art::hand(
                    &detail,
                    Frame::select(&detail, query.step),
                    query.lang(),
                    None,
                    art::HandStyle::new(
                        query.theme.as_deref(),
                        query.felt.as_deref(),
                        query.deck.as_deref() == Some("four"),
                        query.accent.as_deref(),
                        Some(&s.config().room),
                    )
                    .with_brand(
                        None,
                        detail.room.as_ref().and_then(|r| r.website.as_deref()),
                    )
                    .with_layout(query.layout.unwrap_or_default()),
                    &Default::default(),
                )),
                None => Ok(Json(detail).into_response()),
            }
        })
        .await
}

async fn benchmarks_meta(
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
) -> Result<Html<String>, ApiError> {
    let query = BenchQuery::parse(&raw)?;
    players::validate_benchmarks(&state, &query.filter)?;
    let lang = query.lang;
    let title = lang.text("Poker benchmarks", "Clasificación de póquer");
    let desc = lang.text(
        "Public leaderboard for completed hands.",
        "Clasificación pública de manos terminadas.",
    );
    let cfg = &state.config().server;
    Ok(metadata(
        cfg,
        lang,
        title,
        desc,
        &format!("/benchmarks{}", query.client_query),
        &format!("/benchmarks.png{}", query.image_query),
        (WIDTH, HEIGHT),
    ))
}

async fn hand_meta(
    State(state): State<AppState>,
    ApiPath(id): ApiPath<Uuid>,
    RawQuery(raw): RawQuery,
) -> Result<Html<String>, ApiError> {
    let query = HandQuery::parse(&raw)?;
    let slot = state.share_slot()?;
    state
        .blocking(move |s| {
            let _slot = slot;
            let hand = hands::detail(s, id, None)?;
            let lang = query.lang();
            let title = format!(
                "{} #{}",
                lang.text("Poker hand", "Mano de póquer"),
                hand.summary.hand_number
            );
            let desc = lang.text(
                "Replay a completed Texas Hold'em hand.",
                "Repite una mano terminada de Texas Hold'em.",
            );
            let suffix = query.suffix();
            Ok(metadata(
                &s.config().server,
                lang,
                &title,
                desc,
                &format!("/hand/{id}{suffix}"),
                &format!("/hand/{id}.png{suffix}"),
                query.layout.unwrap_or_default().dimensions(),
            ))
        })
        .await
}

fn client_link(cfg: &ServerConfig, path: &str) -> String {
    let Some(origin) = cfg.web_url.as_deref().or(cfg.public_url.as_deref()) else {
        return path.to_owned();
    };
    match reqwest::Url::parse(&format!("{origin}{path}")) {
        Ok(url) => cfg
            .web_routing
            .client_link(url, cfg.public_url.as_deref())
            .into(),
        Err(_) => path.to_owned(),
    }
}

fn metadata(
    cfg: &ServerConfig,
    lang: Lang,
    title: &str,
    desc: &str,
    page: &str,
    png: &str,
    (width, height): (u32, u32),
) -> Html<String> {
    use art::escape;
    let page = escape(&client_link(cfg, page));
    let png = escape(&format!(
        "{}{png}",
        cfg.public_url.as_deref().unwrap_or_default()
    ));
    let language = lang.code();
    let title = escape(title);
    let desc = escape(desc);
    let open = lang.text("Open in NLH", "Abrir en NLH");
    Html(format!(
        "<!doctype html><html lang=\"{language}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><meta name=\"description\" content=\"{desc}\">\
         <link rel=\"canonical\" href=\"{page}\">\
         <meta property=\"og:type\" content=\"website\"><meta property=\"og:url\" content=\"{page}\">\
         <meta property=\"og:title\" content=\"{title}\"><meta property=\"og:description\" content=\"{desc}\">\
         <meta property=\"og:image\" content=\"{png}\"><meta property=\"og:image:type\" content=\"image/png\">\
         <meta property=\"og:image:width\" content=\"{width}\"><meta property=\"og:image:height\" content=\"{height}\">\
         <meta property=\"og:image:alt\" content=\"{title}\">\
         <meta name=\"twitter:card\" content=\"summary_large_image\"><meta name=\"twitter:image\" content=\"{png}\">\
         </head><body><h1>{title}</h1><p>{desc}</p><p><a href=\"{page}\">{open}</a></p></body></html>"
    ))
}
