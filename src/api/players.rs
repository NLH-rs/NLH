//! Player profiles and the private notes players keep about each other.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    auth::Authed,
    error::{ApiError, ApiJson, ApiPath, ApiQuery},
    state::AppState,
};
use crate::store::benchmarks::{BenchmarkQuery, Rankings};
use crate::store::{BenchmarkKeyProfile, Note, NoteLabel, PlayerStats, StatsContext};

pub(crate) async fn benchmarks(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<BenchmarkQuery>,
) -> Result<Json<Rankings>, ApiError> {
    validate_benchmarks(&state, &q)?;
    state
        .blocking(move |s| query_benchmarks(s, &q).map(Json))
        .await
}

pub(super) fn validate_benchmarks(state: &AppState, q: &BenchmarkQuery) -> Result<(), ApiError> {
    let invalid = |message| ApiError::new(StatusCode::BAD_REQUEST, "invalid_query", message);
    if q.from.is_some_and(|t| t < 0) || q.to.is_some_and(|t| t <= q.from.unwrap_or(0)) {
        return Err(invalid("expected nonnegative timestamps with from < to"));
    }
    if q.limit.is_some_and(|n| !(1..=100).contains(&n)) {
        return Err(invalid("limit must be 1 to 100"));
    }
    if q.asset
        .as_deref()
        .is_some_and(|a| !crate::config::valid_asset_id(a))
    {
        return Err(invalid("invalid asset id"));
    }
    if let Some(key) = &q.player
        && key.parse::<Uuid>().is_err()
        && crate::store::validate_name(key, &state.config().accounts).is_err()
    {
        return Err(invalid("expected a player name or UUID"));
    }
    Ok(())
}

pub(super) fn query_benchmarks(state: &AppState, q: &BenchmarkQuery) -> Result<Rankings, ApiError> {
    let assets = q.money.map(|money| money.assets(state.config()));
    state
        .store()
        .with_read(|tx| tx.benchmarks(q, assets.as_deref()))
        .map_err(ApiError::from)
}

/// A player as anyone sees them.
#[derive(Debug, Serialize)]
pub struct Profile {
    /// Account id, the stable public identity (seat views and hand histories
    /// name players by it).
    pub id: String,
    /// Display name, unique among players (case-insensitively).
    pub name: String,
    /// Sign-up time, Unix ms.
    pub created_at: u64,
    /// Hands the player was dealt into since the hand history began.
    pub hands_played: u64,
    /// Lifetime public action frequencies for completed hands.
    pub stats: Stats,
    /// The same measures split by table, stakes and dealt seats.
    pub segments: Vec<Segment>,
    /// The public benchmark identity when the stats cover only this key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub benchmark_key: Option<BenchmarkKeyProfile>,
}

#[derive(Debug, Serialize)]
pub struct Segment {
    #[serde(flatten)]
    pub context: StatsContext,
    pub hands_played: u64,
    pub stats: Stats,
}

/// Each preflop metric counts a hand at most once.
#[derive(Debug, Serialize)]
pub struct Stats {
    /// Voluntary preflop calls or raises, excluding forced posts.
    pub vpip: Frequency,
    /// Preflop raises, including re-raises.
    pub pfr: Frequency,
    /// Postflop bets and raises among bets, raises, calls and folds.
    pub aggression: Frequency,
    pub three_bet: Frequency,
    pub ats: Frequency,
    pub fold_to_three_bet: Frequency,
    pub flop_cbet: Frequency,
    pub wtsd: Frequency,
    pub wsd: Frequency,
    pub bb_per_100: WinRate,
}

/// Big blinds per hundred dealt hands, not a percentage.
#[derive(Debug, Serialize)]
pub struct WinRate {
    pub sample_size: u64,
    pub rate: Option<f64>,
}

impl From<PlayerStats> for Stats {
    fn from(s: PlayerStats) -> Self {
        let frequency = |(count, sample)| Frequency::new(count, sample);
        Self {
            vpip: Frequency::new(s.vpip, s.hands),
            pfr: Frequency::new(s.pfr, s.hands),
            aggression: Frequency::new(s.aggressive, s.decisions),
            three_bet: frequency(s.three_bet),
            ats: frequency(s.ats),
            fold_to_three_bet: frequency(s.fold_to_three_bet),
            flop_cbet: frequency(s.flop_cbet),
            wtsd: Frequency::new(s.showdowns, s.flops),
            wsd: Frequency::new(s.wins, s.showdowns),
            bb_per_100: WinRate {
                sample_size: s.hands,
                rate: (s.hands != 0).then(|| s.net_bb * 100.0 / s.hands as f64),
            },
        }
    }
}

/// Exact counts and their ratio. All-ins over the price are bets or raises;
/// other all-ins are calls.
#[derive(Debug, Serialize)]
pub struct Frequency {
    /// Qualifying hands or actions.
    pub count: u64,
    /// Eligible hands or actions.
    pub sample_size: u64,
    /// Fraction from zero to one, absent evidence represented by JSON null.
    pub rate: Option<f64>,
}

impl Frequency {
    fn new(count: u64, sample_size: u64) -> Self {
        Self {
            count,
            sample_size,
            rate: (sample_size != 0).then(|| count as f64 / sample_size as f64),
        }
    }
}

/// Query of `GET /v1/players/{id}`.
#[derive(Debug, Deserialize)]
pub struct ProfileQuery {
    /// Only hands attributed to this public benchmark key.
    pub benchmark_key: Option<Uuid>,
}

/// `GET /v1/players/{id}`: a player by account id, or by name (compared
/// case-insensitively) when `id` is not the id of an account. Public. When
/// given, `benchmark_key` must be a published UUID with profile consent.
pub async fn get(
    State(state): State<AppState>,
    ApiPath(key): ApiPath<String>,
    ApiQuery(query): ApiQuery<ProfileQuery>,
) -> Result<Json<Profile>, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| profile_in(tx, &key, query.benchmark_key))
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

/// A player's public profile by account id, or by name (compared
/// case-insensitively) when `key` is not the id of an account.
pub(crate) fn profile(
    tx: &crate::store::Tx<'_>,
    key: &str,
) -> Result<Profile, crate::store::StoreError> {
    profile_in(tx, key, None)
}

fn profile_in(
    tx: &crate::store::Tx<'_>,
    key: &str,
    benchmark_key: Option<Uuid>,
) -> Result<Profile, crate::store::StoreError> {
    let by_id = match key.parse::<Uuid>() {
        Ok(id) => tx.account(&id.to_string())?,
        Err(_) => None,
    };
    let account = match by_id {
        Some(account) => account,
        None => tx
            .account_by_name(key)?
            .ok_or(crate::store::StoreError::UnknownPlayer)?,
    };
    let (benchmark_key, stats, segments) = match benchmark_key {
        Some(key) => {
            let stats = tx.benchmark_player_stats(&account.id, key)?;
            (Some(stats.key), stats.totals, stats.segments)
        }
        None => (
            None,
            tx.player_stats(&account.id)?,
            tx.player_segments(&account.id)?,
        ),
    };
    Ok(Profile {
        hands_played: stats.hands,
        stats: stats.into(),
        segments: segments
            .into_iter()
            .map(|(context, stats)| Segment {
                context,
                hands_played: stats.hands,
                stats: stats.into(),
            })
            .collect(),
        id: account.id,
        name: account.name,
        created_at: account.created_at,
        benchmark_key,
    })
}

/// Response of `GET /v1/me/notes`.
#[derive(Debug, Serialize)]
pub struct Notes {
    /// The account's notes, most recently changed first.
    pub notes: Vec<Note>,
}

/// `GET /v1/me/notes`: every note the account keeps. Private.
pub async fn notes(State(state): State<AppState>, auth: Authed) -> Result<Json<Notes>, ApiError> {
    list_notes(&state, auth.account.id).await.map(Json)
}

/// The notes of `account` (shared with the MCP `get_notes` tool).
pub(super) async fn list_notes(state: &AppState, account: String) -> Result<Notes, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.notes(&account))
                .map(|notes| Notes { notes })
                .map_err(ApiError::from)
        })
        .await
}

/// Body of `PUT /v1/me/notes/{player}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteBody {
    /// The note (at most `accounts.max_note_bytes` bytes); may be empty when
    /// there is a label.
    pub text: String,
    /// `red`, `orange`, `yellow`, `green`, `blue`, `purple` or `null`.
    #[serde(default)]
    pub label: Option<NoteLabel>,
}

/// `PUT /v1/me/notes/{player}`: creates or replaces the note about a player
/// (200 with the note). Empty text with a `null` label deletes it (204).
/// 404 `player_not_found`, 422 for a note about yourself or an overlong text,
/// 409 `notes_limit` at `accounts.max_notes` notes.
pub async fn put_note(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(player): ApiPath<Uuid>,
    ApiJson(body): ApiJson<NoteBody>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;

    let note = store_note(&state, auth.account.id, player, body.text, body.label).await?;
    Ok(match note {
        Some(note) => Json(note).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

/// Creates, replaces or (empty text and no label) deletes the note of `account`
/// about `player` (shared with the MCP `set_note` tool).
pub(super) async fn store_note(
    state: &AppState,
    account: String,
    player: Uuid,
    text: String,
    label: Option<NoteLabel>,
) -> Result<Option<Note>, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| {
                    tx.set_note(
                        &account,
                        &player.to_string(),
                        &text,
                        label,
                        &s.config().accounts,
                        s.clock().now(),
                    )
                })
                .map_err(ApiError::from)
        })
        .await
}

/// `DELETE /v1/me/notes/{player}`: removes the note about a player (204; also
/// when there was none). 404 `player_not_found` for an unknown player.
pub async fn delete_note(
    State(state): State<AppState>,
    auth: Authed,
    ApiPath(player): ApiPath<Uuid>,
) -> Result<StatusCode, ApiError> {
    state
        .blocking(move |s| {
            s.store()
                .with_tx(|tx| tx.delete_note(&auth.account.id, &player.to_string()))
                .map_err(ApiError::from)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
