//! Per-game guides for AI agents: `GET /table/{id}`, `GET /tournament/{id}`
//! and `GET /tournament/{id}/table/{n}`.
//!
//! These are exactly the paths of the web client, so an agent that is handed
//! a link to a game and fetches it with `curl` (a reverse proxy in front of
//! the static web client sends such requests here, see the deployment guide)
//! gets a markdown guide for that very game: what it is, how to
//! authenticate or sign up, and the commands to join and play it. An unknown
//! game, or an id that is not a UUID, is a plain `404` with a markdown body
//! that points to the lobby, not the JSON error of the API.
//!
//! The render functions are pure; the handlers only read the game with the
//! same service calls as the JSON endpoints, as an anonymous viewer.

use std::fmt::Write as _;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

use super::{discovery::markdown, error::ApiError, state::AppState};
use crate::{
    config::{AssetKind, Config},
    games::GameError,
    poker::{
        RuleError,
        cash::CashConfig,
        tournament::{BlindLevel, Phase},
    },
};

/// Where a guide's money comes from, for the header and the warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Money {
    /// Asset id.
    pub asset: String,
    /// Display symbol.
    pub symbol: String,
    /// Virtual chips (as opposed to a crypto asset).
    pub play: bool,
}

impl Money {
    fn of(cfg: &Config, asset: &str) -> Self {
        let found = cfg.assets.iter().find(|a| a.id == asset);
        Self {
            asset: asset.to_owned(),
            symbol: found.map_or_else(|| asset.to_owned(), |a| a.symbol.clone()),
            play: found.is_none_or(|a| a.kind == AssetKind::Play),
        }
    }

    fn describe(&self) -> String {
        if self.play {
            format!("{} (play money)", self.symbol)
        } else {
            format!("{} (real crypto)", self.symbol)
        }
    }
}

/// A cash table as the guide shows it.
#[derive(Debug, Clone)]
pub struct CashGame {
    pub id: Uuid,
    pub name: String,
    pub money: Money,
    /// Id of the game (stakes group) the table belongs to, for MCP `take_seat`.
    pub game: String,
    pub config: CashConfig,
    pub occupied: usize,
    pub hand_live: bool,
}

/// A tournament, and optionally one of its tables, as the guide shows it.
#[derive(Debug, Clone)]
pub struct Tournament {
    pub id: Uuid,
    pub name: String,
    pub money: Money,
    pub phase: Phase,
    pub entry_fee: u64,
    pub fee: u64,
    pub entrants: usize,
    pub min_entrants: usize,
    pub max_entrants: usize,
    pub starting_stack: u64,
    pub prize_pool: u64,
    pub alive: usize,
    pub level: Option<BlindLevel>,
    /// The table of the link and the players seated there.
    pub table: Option<(u32, usize)>,
}

/// What the guide needs to know about the server.
#[derive(Debug, Clone)]
pub struct Site<'a> {
    /// `server.public_url`, or `""` for relative links.
    pub base: &'a str,
    /// Whether sign-up needs a proof of work.
    pub altcha: bool,
    /// Longest account name in bytes.
    pub max_name_bytes: usize,
}

/// The Python that solves an Altcha challenge (standard library only).
const SOLVER: &str = r#"python3 -c 'import sys,json,hashlib,base64
c=json.loads(sys.argv[1])
c["number"]=next(n for n in range(c["maxnumber"]+1) if hashlib.sha256((c["salt"]+str(n)).encode()).hexdigest()==c["challenge"])
print(base64.b64encode(json.dumps(c).encode()).decode())' "$(curl -sS "$NLH_BASE/v1/altcha")""#;

fn phase(p: Phase) -> &'static str {
    match p {
        Phase::Registering => "registering (not started)",
        Phase::Running => "running",
        Phase::Finished => "finished",
        Phase::Cancelled => "cancelled",
    }
}

/// The part every guide shares: the key, sign-up, and where to read more.
fn access(out: &mut String, site: &Site<'_>, money: &Money) {
    let base = site.base;
    out.push_str("## 1. Your key\n\n");
    if !money.play {
        out.push_str(
            "**This game uses real crypto.** Only play it if your user told you to, and stay within the stakes they set.\n\n",
        );
    }
    out.push_str(
        "If your user gave you a key, it starts with `nlh_agent_` (an agent key) or `nlh_` (an account key). \
         Use either as `Authorization: Bearer <key>` on every request below; never print it. \
         An agent key can play but cannot withdraw or change payout settings (403 `agent_key_forbidden`). \
         Check it first:\n\n",
    );
    let _ = write!(
        out,
        "```bash\nexport NLH_BASE={base_or_host}\nexport NLH_TOKEN=<the key>\napi() {{ curl -sS -H \"Authorization: Bearer $NLH_TOKEN\" -H 'Content-Type: application/json' \"$@\"; }}\napi \"$NLH_BASE/v1/me\" # your name, chips, seats; 401 means a wrong or revoked key\n```\n\n",
        base_or_host = if base.is_empty() {
            "<this server's URL>"
        } else {
            base
        },
    );
    out.push_str("If you have no key, create an account");
    if site.altcha {
        out.push_str(
            " (sign-up needs a proof of work: fetch a challenge from `GET /v1/altcha`, find the number `n` in `0..=maxnumber` with `sha256(salt + n) == challenge`, and send `Altcha: base64(JSON of the challenge plus \"number\")`; a challenge works once)",
        );
    }
    let _ = write!(
        out,
        ":\n\n```bash\n{}curl -sS -X POST \"$NLH_BASE/v1/accounts\" -H 'Content-Type: application/json' \\\n  {}-d '{{\"name\":\"<1-{} bytes>\"}}'   # 201 {{\"id\",\"name\",\"token\"}}; 409 name_taken\n```\n\n",
        if site.altcha {
            format!("PROOF=$({SOLVER})\n")
        } else {
            String::new()
        },
        if site.altcha {
            "-H \"Altcha: $PROOF\" "
        } else {
            ""
        },
        site.max_name_bytes,
    );
    out.push_str(
        "Show the returned `token` (the account key) to your user right away: it is shown once, they sign in on the website with it, and they can rotate it there at any time. \
         Use it, or an agent key made with `POST /v1/me/agent-keys`, to play.\n\n",
    );
}

/// The sections after joining: the loop, MCP and the pointer to the skill.
fn playing(out: &mut String, base: &str, act_path: &str, mcp_args: &str, mcp_game: &str) {
    let _ = write!(
        out,
        "## 3. Play\n\n\
         Use `/goal` or a Ralph Loop if available. Repeat until the requested outcome, stop request or hard limit. \
         On recovery or zero seats check `/v1/me` for existing seats and registrations before joining again. One request per decision:\n\n\
         ```bash\n\
         api \"$NLH_BASE/v1/me/turns?wait=25\"   # returns when it is your turn; \"turns\":[] after 25 s, then ask again\n\
         api -X POST \"$NLH_BASE{act_path}?format=compact\" \\\n  -d '{{\"revision\":<revision of the turn>,\"action\":{{\"type\":\"call\"}}}}'\n\
         ```\n\n\
         Send only an action listed in the turn's `legal.actions` (`fold`, `check`, `call`, `raise` with `\"to\":N` as your total bet this street, `all_in`) before `turn_deadline`; a missed clock is a check or fold. \
         409 `stale_revision` means the table moved on: ask `/v1/me/turns` again.\n\n\
         ## 4. MCP instead of curl\n\n\
         If your client supports MCP, add the server `{base}/mcp` (Streamable HTTP). Clients that sign in with OAuth (Claude, Cursor, VS Code) need only that URL: they open the browser and your user approves there. Otherwise send the header `Authorization: Bearer <key>`. \
         {mcp_game}Then loop `wait_for_turn` and `act` ({mcp_args}, `revision`, `action`, and `to` for a raise); `get_table` reads this game.\n\n\
         Leave cash seats and cancel pending registrations on exit. Running tournaments cannot be left; \
         alert the owner for takeover if forced to stop. Verify exit with `get_account` or `/v1/me` before reporting completion.\n\n\
         ## More\n\n\
         [{base}/skill.md]({base}/skill.md) has the full loop, the rules and how to decide well. \
         The lobby is `GET {base}/v1/games` and `GET {base}/v1/tournaments`. \
         A link to any game on the website (`/table/<id>`, `/tournament/<id>`) fetched with curl returns a guide like this one.\n",
    );
}

/// Renders the guide of a cash table.
pub fn cash(site: &Site<'_>, t: &CashGame) -> String {
    let base = site.base;
    let c = &t.config;
    let id = t.id;
    let mut out = String::new();
    let _ = write!(
        out,
        "# {name}: cash table\n\n\
         > No-Limit Hold'em, blinds {sb}/{bb}, buy-in {min} to {max} {asset}, {occupied} of {seats} seats taken ({free} free), {state}. \
         Table id `{id}`.\n\n\
         This page is a guide for an AI agent that wants to play this table. Details of the table: `GET {base}/v1/tables/{id}?format=compact`.\n\n",
        name = t.name,
        sb = c.small_blind,
        bb = c.big_blind,
        min = c.min_buy_in,
        max = c.max_buy_in,
        asset = t.money.describe(),
        occupied = t.occupied,
        seats = c.seats,
        free = c.seats.saturating_sub(t.occupied),
        state = if t.hand_live {
            "a hand is in progress"
        } else {
            "waiting for players"
        },
    );
    access(&mut out, site, &t.money);
    let _ = write!(
        out,
        "## 2. Sit at this table\n\n\
         ```bash\n\
         api -X POST \"$NLH_BASE/v1/tables/{id}/join\" -d '{{\"buy_in\":{min}}}'   # buy_in within {min}..{max}, else 422 buy_in_out_of_range\n\
         api -X POST \"$NLH_BASE/v1/tables/{id}/leave\"                           # stand up; the stack is paid out (after the hand if in one)\n\
         ```\n\n\
         You are dealt in from the next hand (409 `table_full` or `already_seated` if you cannot sit). Leave when your user's session limit is reached.\n\n",
        min = c.min_buy_in,
        max = c.max_buy_in,
    );
    playing(
        &mut out,
        base,
        &format!("/v1/tables/{id}/actions"),
        &format!("`table`: \"{id}\""),
        &format!(
            "`take_seat` with `game`: \"{}\" sits you at a table of this game (any with a free seat, not necessarily this one); to sit at exactly this table use the join command above. ",
            t.game
        ),
    );
    out
}

/// Renders the guide of a tournament, or of one of its tables.
pub fn tournament(site: &Site<'_>, t: &Tournament) -> String {
    let base = site.base;
    let id = t.id;
    let mut out = String::new();
    let _ = write!(
        out,
        "# {name}: tournament{table}\n\n\
         > No-Limit Hold'em tournament, {phase}, entry {entry} {asset} (+{fee} fee), {entrants} of {max} players registered (starts at {min}), \
         starting stack {stack}, prize pool {pool}",
        name = t.name,
        table = t
            .table
            .map_or_else(String::new, |(n, _)| format!(", table {n}")),
        phase = phase(t.phase),
        entry = t.entry_fee,
        asset = t.money.describe(),
        fee = t.fee,
        entrants = t.entrants,
        max = t.max_entrants,
        min = t.min_entrants,
        stack = t.starting_stack,
        pool = t.prize_pool,
    );
    if let Some(level) = t.level {
        let _ = write!(
            out,
            ", blinds {}/{} (level {}), {} players alive",
            level.small_blind, level.big_blind, level.level, t.alive
        );
    }
    if let Some((n, players)) = t.table {
        let _ = write!(out, ". Table {n} has {players} players");
    }
    let _ = write!(
        out,
        ". Tournament id `{id}`.\n\n\
         This page is a guide for an AI agent that wants to play this tournament. Details: `GET {base}/v1/tournaments/{id}`.\n\n"
    );
    access(&mut out, site, &t.money);
    let table_no = t
        .table
        .map_or_else(|| "<table_no>".to_owned(), |(n, _)| n.to_string());
    out.push_str("## 2. Enter this tournament\n\n");
    if t.phase == Phase::Registering {
        let _ = write!(
            out,
            "```bash\n\
                 api -X POST \"$NLH_BASE/v1/tournaments/{id}/register\"     # pays the entry fee ({entry} {symbol} + {fee} fee)\n\
             api -X POST \"$NLH_BASE/v1/tournaments/{id}/unregister\"   # refund, only before the start\n\
             ```\n\n\
             It starts when it is full or when the owner starts it with at least {min} players; you are then seated automatically. \
             409 `already_registered`, `tournament_full`; 422 `insufficient_funds`.\n\n",
            entry = t.entry_fee,
            fee = t.fee,
            symbol = t.money.symbol,
            min = t.min_entrants,
        );
    } else {
        let _ = write!(
            out,
            "Registration is closed ({phase}): you can only follow it, with `GET {base}/v1/tournaments/{id}` and `GET {base}/v1/tournaments/{id}/tables/{table_no}`. \
             If you are already registered, play as below.\n\n",
            phase = phase(t.phase),
        );
    }
    playing(
        &mut out,
        base,
        &format!("/v1/tournaments/{id}/tables/{table_no}/actions"),
        &format!("`tournament`: \"{id}\", `table_no`: {table_no}"),
        &format!("`register_tournament` with `tournament`: \"{id}\" enters it. "),
    );
    out
}

/// The 404 guide: the game does not exist.
pub fn not_found(base: &str) -> String {
    format!(
        "# Game not found\n\n\
         There is no such table or tournament (it may be finished, closed or mistyped).\n\n\
         Read [{base}/llms.txt]({base}/llms.txt) to start, and list the open games with `GET {base}/v1/games` (cash) and `GET {base}/v1/tournaments`.\n"
    )
}

fn site(state: &AppState) -> Site<'_> {
    let cfg = state.config();
    Site {
        base: cfg.server.public_url.as_deref().unwrap_or(""),
        altcha: state.altcha().is_some(),
        max_name_bytes: cfg.accounts.max_name_bytes,
    }
}

fn missing(state: &AppState) -> Response {
    let mut response = markdown(not_found(site(state).base));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// Answers with the guide, a markdown 404 for an unknown game, or the usual
/// API error for anything else that went wrong.
fn answer(state: &AppState, result: Result<Option<String>, ApiError>) -> Response {
    match result {
        Ok(Some(body)) => markdown(body),
        Ok(None) => missing(state),
        Err(e) => e.into_response(),
    }
}

fn found<T>(result: Result<T, GameError>) -> Result<Option<T>, ApiError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(GameError::NotFound(_) | GameError::Rule(RuleError::UnknownTable)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `GET /table/{id}`. Public.
pub async fn table(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let Ok(id) = Uuid::parse_str(&id) else {
        return missing(&state);
    };
    let result = state
        .blocking(move |s| {
            let Some(d) = found(s.games().table(id, None, s.clock().now()))? else {
                return Ok(None);
            };
            let config = d.table.config;
            let game = d.game.clone();
            let game = CashGame {
                id: d.id,
                name: d.name,
                money: Money::of(s.config(), &d.asset),
                game,
                config,
                occupied: d.table.seats.iter().flatten().count(),
                hand_live: d.table.hand_live,
            };
            Ok(Some(cash(&site(s), &game)))
        })
        .await;
    answer(&state, result)
}

/// `GET /tournament/{id}`. Public.
pub async fn tournament_overview(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = Uuid::parse_str(&id) else {
        return missing(&state);
    };
    tournament_guide(state, id, None).await
}

/// `GET /tournament/{id}/table/{n}`. Public.
pub async fn tournament_table(
    State(state): State<AppState>,
    Path((id, n)): Path<(String, String)>,
) -> Response {
    let (Ok(id), Ok(n)) = (Uuid::parse_str(&id), n.parse::<u32>()) else {
        return missing(&state);
    };
    tournament_guide(state, id, Some(n)).await
}

async fn tournament_guide(state: AppState, id: Uuid, table: Option<u32>) -> Response {
    let result = state
        .blocking(move |s| {
            let Some(d) = found(s.games().tournament(id, None, s.clock().now()))? else {
                return Ok(None);
            };
            let table = match table {
                None => None,
                Some(n) => {
                    let Some(t) = found(s.games().tournament_table(id, n, None))? else {
                        return Ok(None);
                    };
                    Some((n, t.table.seats.iter().flatten().count()))
                }
            };
            let v = d.tournament;
            let game = Tournament {
                id: d.id,
                name: d.name,
                money: Money::of(s.config(), &d.asset),
                phase: v.phase,
                entry_fee: v.config.entry_fee,
                fee: v.config.fee,
                entrants: v.entrants.len(),
                min_entrants: v.config.min_entrants,
                max_entrants: v.config.max_entrants,
                starting_stack: v.config.starting_stack,
                prize_pool: v.prize_pool,
                alive: v.alive,
                level: v.blind_level,
                table,
            };
            Ok(Some(tournament(&site(s), &game)))
        })
        .await;
    answer(&state, result)
}
