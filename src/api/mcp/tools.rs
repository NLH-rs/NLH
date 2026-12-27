//! The MCP tools: their JSON Schemas and their implementations.
//!
//! Every tool calls the same service functions as the HTTP handlers (the game
//! runtime, the store, [`super::super::turns`]), never the HTTP API itself, so
//! a tool and its endpoint cannot disagree. Domain failures are returned as
//! [`ApiError`]s, which the transport turns into tool results with
//! `isError: true` (not JSON-RPC errors), carrying the API's error code.

use std::{collections::BTreeSet, fmt::Write, net::IpAddr};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use super::text;
use crate::{
    api::{
        accounts::load_me,
        agent_view::{self, AgentTable, AgentTurns},
        auth::Authed,
        error::ApiError,
        guard::Admission,
        hands::{parse_cursor, recent_details},
        money::account_deposit_addresses,
        players::{list_notes, store_note},
        state::AppState,
        tables::GameListQuery,
        turns::{wait_for_turns, wait_from},
    },
    chain::address::to_lower_hex,
    games::{ActionRequest, QuickSeat, Seating},
    poker::engine::Action,
    store::{HandFilter, NoteLabel, StoreError},
};

/// Longest `wait_for_turn` default, in seconds.
const DEFAULT_WAIT_SECS: u64 = 25;
/// Hands `hand_history` returns by default, and at most with the whole betting
/// (`full`) or without it (`summary`).
const DEFAULT_HANDS: usize = 3;
const MAX_HANDS_FULL: usize = 10;
const MAX_HANDS_SUMMARY: usize = 50;

/// What a successful tool call produced.
pub struct Outcome {
    /// The text content.
    pub text: String,
    /// The `structuredContent` object.
    pub structured: Value,
}

fn outcome(text: String, structured: &impl Serialize) -> Result<Outcome, ApiError> {
    let structured = serde_json::to_value(structured)
        .map_err(|e| ApiError::internal(format!("serialize tool result: {e}")))?;
    Ok(Outcome { text, structured })
}

/// Parses tool arguments strictly (unknown fields are refused).
fn parse<T: DeserializeOwned>(arguments: Value) -> Result<T, ApiError> {
    let arguments = if arguments.is_null() {
        json!({})
    } else {
        arguments
    };
    serde_json::from_value(arguments)
        .map_err(|e| ApiError::invalid(format!("invalid tool arguments: {e}")))
}

// ---- argument types ----------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DepositArgs {
    asset: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlayerArgs {
    player: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TakeSeatArgs {
    #[serde(default)]
    game: Option<String>,
    #[serde(default)]
    table: Option<Uuid>,
    #[serde(default)]
    buy_in: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TournamentArgs {
    tournament: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableArgs {
    #[serde(default)]
    table: Option<Uuid>,
    #[serde(default)]
    tournament: Option<Uuid>,
    #[serde(default)]
    table_no: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActionName {
    Fold,
    Check,
    Call,
    Raise,
    AllIn,
}

impl ActionName {
    fn as_str(self) -> &'static str {
        match self {
            Self::Fold => "fold",
            Self::Check => "check",
            Self::Call => "call",
            Self::Raise => "raise",
            Self::AllIn => "all_in",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActArgs {
    #[serde(default)]
    table: Option<Uuid>,
    #[serde(default)]
    tournament: Option<Uuid>,
    #[serde(default)]
    table_no: Option<u32>,
    revision: u64,
    action: ActionName,
    #[serde(default)]
    to: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaveArgs {
    table: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryArgs {
    #[serde(default)]
    table: Option<Uuid>,
    #[serde(default)]
    tournament: Option<Uuid>,
    #[serde(default)]
    limit: Option<usize>,
    /// The `next` cursor of the previous page.
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    detail: HistoryDetail,
}

/// How much of each hand `hand_history` returns.
#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum HistoryDetail {
    /// Seats, board, pot and winners and the betting.
    #[default]
    Full,
    /// Without the betting: many hands for little context.
    Summary,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetNoteArgs {
    /// Account id or exact display name.
    player: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    label: Option<NoteLabel>,
}

/// A table named by a tool call.
#[derive(Clone, Copy)]
enum Target {
    Cash(Uuid),
    Tournament(Uuid, u32),
}

/// Resolves `table`, or `tournament` with `table_no` (defaulting to the table
/// the account sits at in that tournament).
async fn target(
    state: &AppState,
    player: Uuid,
    table: Option<Uuid>,
    tournament: Option<Uuid>,
    table_no: Option<u32>,
) -> Result<Target, ApiError> {
    match (table, tournament, table_no) {
        (Some(table), None, None) => Ok(Target::Cash(table)),
        (None, Some(tournament), Some(no)) => Ok(Target::Tournament(tournament, no)),
        (None, Some(tournament), None) => {
            state
                .blocking(move |s| {
                    s.games()
                        .player_games(player)
                        .tournaments
                        .iter()
                        .find(|t| t.id == tournament)
                        .and_then(|t| t.table)
                        .map(|no| Target::Tournament(tournament, no))
                        .ok_or_else(|| {
                            ApiError::invalid("you have no table in that tournament; pass table_no")
                        })
                })
                .await
        }
        _ => Err(ApiError::invalid(
            "name a cash table with `table`, or a tournament table with `tournament` (and `table_no`)",
        )),
    }
}

// ---- dispatch ------------------------------------------------------------------

/// Everything a tool call needs from the request.
pub struct Caller<'a> {
    /// The application.
    pub state: &'a AppState,
    /// The authenticated account and credential.
    pub auth: &'a Authed,
    /// The client address, for the fair-play rules.
    pub ip: Option<IpAddr>,
    /// The request's admission slot, handed back while a tool waits.
    pub admission: &'a Admission,
}

/// Runs the tool `name`. `None` means there is no such tool.
pub async fn call(
    caller: &Caller<'_>,
    name: &str,
    arguments: Value,
) -> Option<Result<Outcome, ApiError>> {
    Some(match name {
        "get_account" => get_account(caller, arguments).await,
        "get_deposit_address" => get_deposit_address(caller, arguments).await,
        "list_games" => list_games(caller, arguments).await,
        "take_seat" => take_seat(caller, arguments).await,
        "list_tournaments" => list_tournaments(caller, arguments).await,
        "register_tournament" => register(caller, arguments, true).await,
        "unregister_tournament" => register(caller, arguments, false).await,
        "get_table" => get_table(caller, arguments).await,
        "wait_for_turn" => wait_for_turn(caller, arguments).await,
        "act" => act(caller, arguments).await,
        "leave_table" => leave_table(caller, arguments).await,
        "hand_history" => hand_history(caller, arguments).await,
        "get_notes" => get_notes(caller, arguments).await,
        "get_player" => get_player(caller, arguments).await,
        "set_note" => set_note(caller, arguments).await,
        _ => return None,
    })
}

async fn get_account(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    parse::<Empty>(arguments)?;
    let me = load_me(c.state, c.auth.account.clone()).await?;
    // No payout settings or creation time: an agent never needs them.
    let mut account = json!({
        "id": me.id,
        "name": me.name,
        "balances": me.balances,
        "games": me.games,
    });
    if let Some(agent) = &c.auth.agent {
        account["agent"] = json!(agent);
    }
    outcome(text::account(&me, c.auth.agent.as_deref()), &account)
}

async fn get_deposit_address(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: DepositArgs = parse(arguments)?;
    let config = c.state.config();
    let asset = config
        .asset(&args.asset)
        .filter(|a| a.is_onchain())
        .ok_or_else(|| ApiError::invalid("use an exact on-chain asset id from the lobby"))?;
    let chain = config
        .asset_chain(asset)
        .ok_or_else(|| ApiError::internal("deposit asset has no configured chain"))?;
    let decimals = asset
        .decimals
        .ok_or_else(|| ApiError::internal("deposit asset has no token decimals"))?;
    let stored = account_deposit_addresses(c.state, &c.auth.account.id).await?;
    let address = stored.addresses.get(&chain.id).ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "upstream_unavailable",
            "deposits on this network are not available right now",
        )
        .retry_after(60)
    })?;
    let deadline = if stored.watch_until.is_some() {
        "Call this tool again right before sending: an address that was never paid expires. "
    } else {
        ""
    };
    let chain_name = chain.display_name();
    let contract = asset.contract_address().as_ref().map(to_lower_hex);
    let token = contract.as_deref().map_or_else(
        || "Native coin (no token contract).".to_owned(),
        |address| format!("ERC-20 token contract: {address}."),
    );
    let unit = asset.unit_value().to_string();
    let text = format!(
        "Deposit {} ({}) on {} (chain ID {}) to {}. {token} \
         One chip = {unit} base units ({decimals} token decimals). {deadline}\
         The owner must verify the recipient, network and token and send from their own wallet. \
         Wait for the credited balance in get_account before playing.",
        asset.symbol, asset.id, chain_name, chain.id, address,
    );
    outcome(
        text,
        &json!({
            "address": address,
            "watch_until": stored.watch_until,
            "asset": asset.id,
            "symbol": asset.symbol,
            "kind": asset.kind.as_str(),
            "chain": chain.caip2(),
            "chain_id": chain.id,
            "chain_name": chain_name,
            "contract": contract,
            "decimals": decimals,
            "unit": unit,
        }),
    )
}

/// Describe only the assets shown on this page, once each.
fn lobby_assets<'a>(
    state: &AppState,
    ids: impl Iterator<Item = &'a str>,
    text: &mut String,
) -> Vec<Value> {
    ids.collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| state.config().asset(id))
        .map(|asset| {
            let kind = asset.kind.as_str();
            let symbol = &asset.symbol;
            let mut info = json!({"id": asset.id, "kind": kind, "symbol": symbol});
            if asset.is_onchain() {
                let unit = asset.unit_value().to_string();
                let decimals = asset.decimals.unwrap_or_default();
                let _ = writeln!(
                    text,
                    "Asset {}: REAL MONEY {symbol} ({kind}); 1 chip = {unit} base units, {decimals} token decimals.",
                    asset.id
                );
                info["unit"] = json!(unit);
                info["decimals"] = json!(decimals);
            } else {
                let _ = writeln!(text, "Asset {}: play chips ({symbol}).", asset.id);
            }
            info
        })
        .collect()
}

async fn list_games(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: ListArgs = parse(arguments)?;
    let query = GameListQuery {
        asset: args.asset,
        limit: args.limit,
    };
    let limit = query.limit();
    let games = c
        .state
        .blocking(move |s| Ok(s.games().list_games(query.asset.as_deref(), limit)))
        .await?;
    let mut text = text::games(&games);
    let assets = lobby_assets(c.state, games.iter().map(|g| g.asset.as_str()), &mut text);
    outcome(text, &json!({ "games": games, "assets": assets }))
}

async fn take_seat(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: TakeSeatArgs = parse(arguments)?;
    let (player, name, ip) = (c.auth.id, c.auth.account.name.clone(), c.ip);
    let detail = c
        .state
        .blocking(move |s| {
            let seating = Seating {
                player,
                name: &name,
                ip,
            };
            let now = s.clock().now();
            // Without a buy-in the game's minimum is used: the cheapest way in.
            match (args.table, args.game) {
                (Some(table), None) => {
                    let buy_in = match args.buy_in {
                        Some(chips) => chips,
                        None => s.games().table(table, None, now)?.table.config.min_buy_in,
                    };
                    s.games().join(table, seating, buy_in, None, now)
                }
                (None, Some(game)) => {
                    let buy_in = match args.buy_in {
                        Some(chips) => chips,
                        None => s.games().game(&game)?.min_buy_in,
                    };
                    let request = QuickSeat {
                        game: Some(game),
                        preset: None,
                        asset: None,
                        big_blind: None,
                        buy_in,
                    };
                    s.games().quick_seat(seating, &request, now)
                }
                _ => return Err(ApiError::invalid("pass either game or table")),
            }
            .map_err(ApiError::from)
        })
        .await?;
    let view = agent_view::cash_table(&detail);
    outcome(text::table(&view, c.state.clock().now()), &view)
}

async fn list_tournaments(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: ListArgs = parse(arguments)?;
    let query = GameListQuery {
        asset: args.asset,
        limit: args.limit,
    };
    let limit = query.limit();
    let list = c
        .state
        .blocking(move |s| Ok(s.games().list_tournaments(query.asset.as_deref(), limit)))
        .await?;
    let mut text = text::tournaments(&list);
    let assets = lobby_assets(c.state, list.iter().map(|t| t.asset.as_str()), &mut text);
    outcome(text, &json!({ "tournaments": list, "assets": assets }))
}

async fn register(c: &Caller<'_>, arguments: Value, enter: bool) -> Result<Outcome, ApiError> {
    let args: TournamentArgs = parse(arguments)?;
    let (player, name, ip) = (c.auth.id, c.auth.account.name.clone(), c.ip);
    let detail = c
        .state
        .blocking(move |s| {
            let now = s.clock().now();
            if enter {
                s.games().register(args.tournament, player, &name, ip, now)
            } else {
                s.games().unregister(args.tournament, player, now)
            }
            .map_err(ApiError::from)
        })
        .await?;
    let verb = if enter {
        "Registered. "
    } else {
        "Unregistered and refunded. "
    };
    let t = &detail.tournament;
    let overview = json!({
        "id": detail.id,
        "name": detail.name,
        "asset": detail.asset,
        "phase": t.phase,
        "entrants": t.entrants.len(),
        "max_entrants": t.config.max_entrants,
        "min_entrants": t.config.min_entrants,
        "entry_fee": t.config.entry_fee,
        "fee": t.config.fee,
        "starting_stack": t.config.starting_stack,
    });
    outcome(format!("{verb}{}", text::tournament(&detail)), &overview)
}

/// The table `target` as `player` sees it, with its text.
async fn table_view(state: &AppState, player: Uuid, target: Target) -> Result<Outcome, ApiError> {
    let (text, view) = state
        .blocking(move |s| {
            let now = s.clock().now();
            let view: AgentTable = match target {
                Target::Cash(id) => {
                    agent_view::cash_table(&s.games().table(id, Some(player), now)?)
                }
                Target::Tournament(id, no) => agent_view::tournament_table(
                    &s.games().tournament_table(id, no, Some(player))?,
                ),
            };
            Ok((text::table(&view, now), view))
        })
        .await?;
    outcome(text, &view)
}

async fn get_table(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: TableArgs = parse(arguments)?;
    let target = target(
        c.state,
        c.auth.id,
        args.table,
        args.tournament,
        args.table_no,
    )
    .await?;
    table_view(c.state, c.auth.id, target).await
}

async fn wait_for_turn(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: WaitArgs = parse(arguments)?;
    let wait = wait_from(args.timeout_secs.unwrap_or(DEFAULT_WAIT_SECS))?;
    let turns = AgentTurns::of(&wait_for_turns(c.state, c.admission, c.auth.id, wait).await?);
    outcome(text::turns(&turns, c.state.clock().now()), &turns)
}

async fn act(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: ActArgs = parse(arguments)?;
    let target = target(
        c.state,
        c.auth.id,
        args.table,
        args.tournament,
        args.table_no,
    )
    .await?;
    let mut action = json!({ "type": args.action.as_str() });
    match args.to {
        Some(to) => action["to"] = json!(to),
        None if args.action.as_str() == "raise" => {
            return Err(ApiError::invalid(
                "raise needs `to`: your total bet on this street, within the legal raise range",
            ));
        }
        None => {}
    }
    let action: Action = serde_json::from_value(action)
        .map_err(|e| ApiError::invalid(format!("invalid action: {e}")))?;
    let request = ActionRequest {
        revision: args.revision,
        action,
    };
    let (player, control) = (c.auth.id, c.auth.control());
    c.state
        .blocking(move |s| {
            let now = s.clock().now();
            match target {
                Target::Cash(id) => s
                    .games()
                    .act(id, player, control, &request, now)
                    .map(|_| ()),
                Target::Tournament(id, no) => s
                    .games()
                    .tournament_act(id, no, player, control, &request, now)
                    .map(|_| ()),
            }
            .map_err(ApiError::from)
        })
        .await?;
    let accepted = format!("Action accepted: {}.\n", args.action.as_str());
    // Show where the table stands now; the seat may be gone (eliminated).
    match table_view(c.state, player, target).await {
        Ok(view) => Ok(Outcome {
            text: format!("{accepted}{}", view.text),
            structured: view.structured,
        }),
        Err(_) => Ok(Outcome {
            text: accepted,
            structured: json!({ "accepted": true }),
        }),
    }
}

async fn leave_table(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: LeaveArgs = parse(arguments)?;
    let player = c.auth.id;
    let detail = c
        .state
        .blocking(move |s| {
            s.games()
                .leave(args.table, player, s.clock().now())
                .map_err(ApiError::from)
        })
        .await?;
    let note = "Leaving: between hands your stack is returned at once; in a hand you fold at your turn and are paid out when it ends.\n";
    let view = agent_view::cash_table(&detail);
    outcome(
        format!("{note}{}", text::table(&view, c.state.clock().now())),
        &view,
    )
}

async fn hand_history(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: HistoryArgs = parse(arguments)?;
    let filter = match (args.table, args.tournament) {
        (Some(table), None) => HandFilter::Table(table.to_string()),
        (None, Some(tournament)) => HandFilter::Tournament(tournament.to_string()),
        (None, None) => HandFilter::Player(c.auth.id.to_string()),
        (Some(_), Some(_)) => {
            return Err(ApiError::invalid(
                "give at most one of table and tournament",
            ));
        }
    };
    let max = match args.detail {
        HistoryDetail::Full => MAX_HANDS_FULL,
        HistoryDetail::Summary => MAX_HANDS_SUMMARY,
    };
    let limit = args.limit.unwrap_or(DEFAULT_HANDS).clamp(1, max);
    let before = args.before.as_deref().map(parse_cursor).transpose()?;
    let (hands, next) = recent_details(c.state, filter, limit, before, Some(c.auth.id)).await?;
    let with_actions = matches!(args.detail, HistoryDetail::Full);
    let hands: Vec<_> = hands
        .iter()
        .map(|h| agent_view::hand(h, with_actions))
        .collect();
    outcome(
        text::hands(&hands, next.as_deref()),
        &json!({ "hands": hands, "next": next }),
    )
}

async fn get_notes(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    parse::<Empty>(arguments)?;
    let notes = list_notes(c.state, c.auth.account.id.clone()).await?;
    outcome(text::notes(&notes.notes), &notes)
}

async fn get_player(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: PlayerArgs = parse(arguments)?;
    let profile = c
        .state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| crate::api::players::profile(tx, &args.player))
                .map_err(ApiError::from)
        })
        .await?;
    outcome(text::player(&profile), &profile)
}

/// A player named by account id or by exact display name (names are unique).
async fn resolve_player(state: &AppState, who: &str) -> Result<Uuid, ApiError> {
    if let Ok(id) = who.parse::<Uuid>() {
        return Ok(id);
    }
    let name = who.to_owned();
    let account = state
        .blocking(move |s| {
            s.store()
                .with_read(|tx| tx.account_by_name(&name))
                .map_err(ApiError::from)
        })
        .await?
        .ok_or_else(|| ApiError::from(StoreError::UnknownPlayer))?;
    account
        .id
        .parse()
        .map_err(|_| ApiError::internal("account id is not a uuid"))
}

async fn set_note(c: &Caller<'_>, arguments: Value) -> Result<Outcome, ApiError> {
    let args: SetNoteArgs = parse(arguments)?;
    let player = resolve_player(c.state, &args.player).await?;
    let note = store_note(
        c.state,
        c.auth.account.id.clone(),
        player,
        args.text.unwrap_or_default(),
        args.label,
    )
    .await?;
    match note {
        Some(note) => outcome(format!("Note saved: {}", note.text), &note),
        None => outcome("Note deleted.".into(), &json!({ "deleted": true })),
    }
}

// ---- definitions ---------------------------------------------------------------

fn uuid_schema(description: &str) -> Value {
    json!({"type": "string", "format": "uuid", "description": description})
}

/// The cash table or tournament table properties shared by several tools.
fn table_properties() -> Value {
    json!({
        "table": uuid_schema("Cash table id."),
        "tournament": uuid_schema("Tournament id (for a tournament table)."),
        "table_no": {
            "type": "integer", "minimum": 0,
            "description": "Table number within the tournament; defaults to the table you sit at."
        }
    })
}

fn annotations(read_only: bool, destructive: bool, idempotent: bool) -> Value {
    if read_only {
        json!({"readOnlyHint": true, "idempotentHint": idempotent, "openWorldHint": false})
    } else {
        json!({
            "readOnlyHint": false,
            "destructiveHint": destructive,
            "idempotentHint": idempotent,
            "openWorldHint": false
        })
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

/// The `tools/list` result.
pub fn definitions() -> Value {
    let list_props = json!({
        "asset": {"type": "string", "description": "Only this asset id."},
        "limit": {"type": "integer", "minimum": 1, "maximum": 200, "description": "At most this many (default 50)."}
    });
    let mut table_ref = table_properties();
    let get_table_props = table_ref.clone();
    table_ref["revision"] = json!({
        "type": "integer", "minimum": 0,
        "description": "The `revision` of the turn you are answering (from wait_for_turn or get_table). A stale revision is refused with stale_revision."
    });
    table_ref["action"] = json!({
        "type": "string", "enum": ["fold", "check", "call", "raise", "all_in"],
        "description": "Only an action listed as legal in the table text."
    });
    table_ref["to"] = json!({
        "type": "integer", "minimum": 1,
        "description": "Required for `raise` and omitted otherwise: the total bet on this street (not the extra chips), between the minimum and maximum the turn lists for raise."
    });
    let turn_schema = object(
        json!({
            "turns": {"type": "array", "items": {"type": "object"}, "description": "Tables where it is your turn, each the compact table view: table or tournament+table_no, revision, turn_deadline (Unix ms), board, pot, seats, legal."},
            "seats": {"type": "integer", "description": "Seats you hold (cash tables and running tournament tables)."}
        }),
        &["turns", "seats"],
    );
    json!({ "tools": [
        {
            "name": "get_account",
            "title": "Get account",
            "description": "Your account: name, the agent (agent key) you play as, chip balances per asset and the cash tables and tournaments you are in.",
            "inputSchema": object(json!({}), &[]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "get_deposit_address",
            "title": "Get deposit address",
            "description": "If the owner authorized real-money play and needs to top up, get the authenticated player's deposit recipient, network and token for one exact asset. May allocate an address on first use. Does not send funds or change payouts.",
            "inputSchema": object(json!({
                "asset": {"type": "string", "description": "Exact on-chain asset id from list_games or list_tournaments, e.g. usdc-base; not a token symbol."}
            }), &["asset"]),
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": true}
        },
        {
            "name": "list_games",
            "title": "List cash games",
            "description": "Cash games with stakes, buy-in range, free seats and asset details. Use a game's id with take_seat.",
            "inputSchema": object(list_props.clone(), &[]),
            "outputSchema": object(json!({"games": {"type": "array", "items": {"type": "object"}}, "assets": {"type": "array", "items": {"type": "object"}}}), &["games", "assets"]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "take_seat",
            "title": "Take a seat",
            "description": "Sit down at a cash table: pass game for any table of it with a free seat (a new one if needed), or table to join exactly that one, for example to play a certain opponent. You are dealt in from the next hand, or wait for it; entering a running game costs one big blind. Then call wait_for_turn.",
            "inputSchema": object(json!({
                "game": {"type": "string", "description": "Game id from list_games. Omit when table is given."},
                "table": {"type": "string", "description": "Table id, to join exactly this table. Omit when game is given."},
                "buy_in": {"type": "integer", "minimum": 1, "description": "Chips to bring, within the game's buy-in range. Default: the minimum."}
            }), &[]),
            "annotations": annotations(false, false, false)
        },
        {
            "name": "list_tournaments",
            "title": "List tournaments",
            "description": "Open and running tournaments with entry fee, entrants, prize pool and asset details.",
            "inputSchema": object(list_props, &[]),
            "outputSchema": object(json!({"tournaments": {"type": "array", "items": {"type": "object"}}, "assets": {"type": "array", "items": {"type": "object"}}}), &["tournaments", "assets"]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "register_tournament",
            "title": "Register for a tournament",
            "description": "Enter a tournament that has not started; the entry fee is taken from your balance.",
            "inputSchema": object(json!({"tournament": uuid_schema("Tournament id from list_tournaments.")}), &["tournament"]),
            "annotations": annotations(false, false, false)
        },
        {
            "name": "unregister_tournament",
            "title": "Leave a tournament before it starts",
            "description": "Withdraw your registration before the start; the entry fee is refunded.",
            "inputSchema": object(json!({"tournament": uuid_schema("Tournament id.")}), &["tournament"]),
            "annotations": annotations(false, false, true)
        },
        {
            "name": "get_table",
            "title": "Get a table",
            "description": "A table as you see it: your hole cards, the board, pot, stacks of the occupied seats, whose turn it is, and when it is your turn the legal actions and the revision to act with. Name a cash `table`, or a `tournament` (and `table_no`). Prefer wait_for_turn, which already carries this view.",
            "inputSchema": object(get_table_props, &[]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "wait_for_turn",
            "title": "Wait for your turn",
            "description": "Blocks until your turn or timeout. Returns pending turns with decision views. On empty turns, wait again if seated; otherwise check get_account for registrations or completion.",
            "inputSchema": object(json!({
                "timeout_secs": {"type": "integer", "minimum": 0, "maximum": 50, "description": "Seconds to wait (default 25)."}
            }), &[]),
            "outputSchema": turn_schema,
            "annotations": annotations(true, false, true)
        },
        {
            "name": "act",
            "title": "Act at a table",
            "description": "Fold, check, call, raise or go all-in at your turn. Send the revision from the turn you are answering, and act before its turn_deadline: otherwise the server checks or folds for you. Only send an action the table lists as legal.",
            "inputSchema": object(table_ref, &["revision", "action"]),
            "annotations": annotations(false, false, false)
        },
        {
            "name": "leave_table",
            "title": "Leave a cash table",
            "description": "Stand up from a cash table. Between hands your stack returns to your balance at once; in a hand you fold at your turn and are paid out when it ends.",
            "inputSchema": object(json!({"table": uuid_schema("Cash table id.")}), &["table"]),
            "annotations": annotations(false, false, true)
        },
        {
            "name": "hand_history",
            "title": "Hand history",
            "description": "Your recent finished hands (or those of one table or tournament), newest first, with the betting by street and the winners. Your own hole cards are shown; cards of others only when tabled at showdown or after the room's reveal delay. Use detail=summary to scan many hands cheaply and `before` to page back.",
            "inputSchema": object(json!({
                "table": uuid_schema("Only hands of this cash table."),
                "tournament": uuid_schema("Only hands of this tournament."),
                "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "How many hands (default 3; at most 10 with detail=full)."},
                "detail": {"type": "string", "enum": ["full", "summary"], "description": "`full` (default) includes the betting; `summary` leaves it out."},
                "before": {"type": "string", "description": "The `next` cursor of the previous page, for older hands."}
            }), &[]),
            "outputSchema": object(json!({"hands": {"type": "array", "items": {"type": "object"}}, "next": {"type": ["string", "null"], "description": "Pass as `before` for the next page; null on the last."}}), &["hands", "next"]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "get_notes",
            "title": "Get player notes",
            "description": "The private notes you keep about other players.",
            "inputSchema": object(json!({}), &[]),
            "outputSchema": object(json!({"notes": {"type": "array", "items": {"type": "object"}}}), &["notes"]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "get_player",
            "title": "Get player stats",
            "description": "Public lifetime stats of a player (VPIP, PFR, aggression, 3-bet, c-bet, WTSD, W$SD, bb/100) with sample sizes, by display name or account id. Small samples are noise.",
            "inputSchema": object(json!({
                "player": {"type": "string", "description": "The player's display name, or account id."}
            }), &["player"]),
            "annotations": annotations(true, false, true)
        },
        {
            "name": "set_note",
            "title": "Write a player note",
            "description": "Create or replace your private note about a player, named by display name or account id. Empty text with no label deletes it.",
            "inputSchema": object(json!({
                "player": {"type": "string", "description": "The player's exact display name, or account id."},
                "text": {"type": "string", "description": "The note; keep it short."},
                "label": {"type": "string", "enum": ["red", "orange", "yellow", "green", "blue", "purple"], "description": "Optional colour label."}
            }), &["player"]),
            "annotations": annotations(false, true, true)
        }
    ]})
}
