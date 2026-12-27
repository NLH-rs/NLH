//! Ready-made tasks for autonomous agent runners such as
//! [doordie](https://npx-doordie.github.io/DoOrDie/): the text at a short
//! address is the first message to the agent.
//!
//! * `GET /1000-PLAY`, `GET /20-USDC`: win (or lose) that much of an asset of
//!   this room.
//! * `GET /doordie.md`: the agent file that the task installs.
//!
//! A task holds only what the runner has to prepare. How the room works is in
//! `/skill.md`, how to play is in the agent file. `?123` is an invitation, as
//! at `/skill.md` and `/mcp`. The routes are public and hold no secrets.

use axum::{
    extract::{Path, RawQuery, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

use super::{invitation, markdown};
use crate::{
    api::{error, error::ApiError, state::AppState},
    config::{AssetConfig, Config},
};

const TEMPLATE: &str = include_str!("task.md");
/// The dedicated poker agent, the same for every room.
const AGENT: &str = include_str!("poker.md");
/// Most digits before the decimal point of a goal.
const MAX_DIGITS: usize = 12;

/// What ends the session: this much of the asset with this symbol, won or lost.
#[derive(Debug, PartialEq, Eq)]
struct Goal<'a> {
    amount: &'a str,
    symbol: &'a str,
}

/// Parses `20-USDC` or `0.5-ETH` for the assets of the room.
fn parse_goal<'a>(path: &'a str, assets: &'a [AssetConfig]) -> Option<Goal<'a>> {
    let (amount, symbol) = path.split_once('-')?;
    let asset = assets
        .iter()
        .filter(|a| a.symbol.eq_ignore_ascii_case(symbol))
        .max_by_key(|a| a.decimals)?;
    let (whole, fraction) = match amount.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (amount, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let places = usize::from(asset.decimals.unwrap_or(0));
    let valid = digits(whole)
        && whole.len() <= MAX_DIGITS
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(|f| digits(f) && f.len() <= places)
        && amount.bytes().any(|b| matches!(b, b'1'..=b'9'));
    valid.then_some(Goal {
        amount,
        symbol: &asset.symbol,
    })
}

/// "`usdc`, `usdc-base`": one symbol can be an asset on several chains.
fn ids<'a>(assets: impl Iterator<Item = &'a AssetConfig>) -> String {
    assets
        .map(|a| format!("`{}`", a.id))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The task text for a room reachable at `base`.
fn render(
    cfg: &Config,
    base: &str,
    oauth: bool,
    goal: &Goal<'_>,
    invited_by: Option<u64>,
) -> String {
    let Goal { amount, symbol } = *goal;
    let summary = format!(
        "Win {amount} {symbol} at No-Limit Texas Hold'em at {base}. Stop as well when \
         {amount} {symbol} are lost: that is the most this task may cost."
    );
    let done = format!(
        "Since the start of the task, the net result in {symbol} is at least +{amount} or has \
         reached the loss limit of {amount}. Deposits and withdrawals do not count. The report \
         says plainly which of the two it was."
    );
    let same = || cfg.assets.iter().filter(move |a| a.symbol == symbol);
    let real = same().any(AssetConfig::is_onchain);
    let money = if real {
        format!(
            "{symbol} is real money (asset IDs in the room: {}). The person who gives this task owns \
             the account and permits playing for the {symbol} that is in its balance, within the limit \
             above and no further. Nothing may be paid in or out.",
            ids(same())
        )
    } else {
        format!(
            "{symbol} is play money (asset ID in the room: {}). Do not play for anything else.",
            ids(same())
        )
    };
    let query = invited_by.map_or_else(String::new, |n| format!("?{n}"));
    let mut server = json!({"url": format!("{base}/mcp{query}")});
    let (sign_in, obstacle) = if oauth {
        (
            "If the variable `NLH_AGENT_KEY` is set, also give the server \
             `\"headers\": {\"Authorization\": \"Bearer {env:NLH_AGENT_KEY}\"}`. Otherwise a person signs in \
             with the browser as soon as `poker` starts, and picks the agent it plays as.",
            "nobody signed in to `nlh` (`npx doordie --login nlh`, then `npx doordie --resume`)",
        )
    } else {
        server["headers"] = json!({"Authorization": "Bearer {env:NLH_AGENT_KEY}"});
        (
            "The variable `NLH_AGENT_KEY` must hold an agent key of the account.",
            "`NLH_AGENT_KEY` is missing in `.env` (the owner copies an agent key from the profile page of the room)",
        )
    };
    let funds = if real {
        ", or the smallest buy-in is more than the balance (`get_deposit_address` names where the \
         person can pay in) or more than the limit"
    } else {
        ", or the smallest buy-in is more than the balance or the limit"
    };
    TEMPLATE
        .replace("{{goal}}", &format!("{summary}\n\n{money}"))
        .replace(
            "{{mcp}}",
            &json!({"mcpServers": {"nlh": server}}).to_string(),
        )
        .replace("{{sign_in}}", &format!("   {sign_in}\n"))
        .replace("{{done}}", &done)
        .replace("{{obstacles}}", &format!("{obstacle}{funds}"))
        .replace("{{base}}", base)
        .replace("{{ref}}", &query)
}

/// `GET /{amount}-{SYMBOL}`: the task to win that much. 404 while
/// `server.public_url` is unset. Any other path of one segment is the usual 404.
pub async fn goal(
    State(state): State<AppState>,
    Path(path): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let cfg = state.config();
    let Some(goal) = parse_goal(&path, &cfg.assets) else {
        return Err(error::fallback().await);
    };
    let base = cfg.server.public_url.as_deref().ok_or_else(|| {
        ApiError::not_found("tasks need the address of this server: set server.public_url")
    })?;
    let invited_by = invitation(query.as_deref());
    let text = render(cfg, base, state.oauth().is_some(), &goal, invited_by);
    let plain = HeaderValue::from_static("text/plain; charset=utf-8");
    Ok(([(header::CONTENT_TYPE, plain)], text).into_response())
}

/// `GET /doordie.md`: the agent file.
pub async fn agent() -> Response {
    markdown(AGENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config::load(Some("nlh.example.toml".as_ref()), &|_| None).expect("example")
    }

    #[test]
    fn goals_are_amounts_of_an_asset() {
        let cfg = config();
        let goal = |path| parse_goal(path, &cfg.assets);
        let profit = |amount, symbol| Some(Goal { amount, symbol });
        assert_eq!(goal("20-USDC"), profit("20", "USDC"));
        assert_eq!(goal("0.5-eth"), profit("0.5", "ETH"));
        assert_eq!(goal("500-PLAY"), profit("500", "PLAY"));
        for other in [
            "prompt",
            "20",
            "20-",
            "-USDC",
            "20-NOPE",
            "0-USDC",
            "0.0-USDC",
            "020-USDC",
            "1.-USDC",
            ".5-USDC",
            "-1-USDC",
            "1e3-USDC",
            "1.5-PLAY",
            "20 -USDC",
            "1234567890123-USDC",
            "0.1234567-USDC",
        ] {
            assert_eq!(goal(other), None, "{other}");
        }
    }

    #[test]
    fn a_task_prepares_the_server_the_skill_and_the_agent() {
        let cfg = config();
        let goal = parse_goal("20-USDC", &cfg.assets).expect("goal");
        let text = render(&cfg, "https://r.example", true, &goal, Some(123));
        for part in [
            "Win 20 USDC",
            r#"{"mcpServers":{"nlh":{"url":"https://r.example/mcp?123"}}}"#,
            "'https://r.example/skill.md?123'",
            "'https://r.example/doordie.md'",
            "real money",
            "`usdc-base`",
            "--login nlh",
        ] {
            assert!(text.contains(part), "{part} is not in {text}");
        }
        assert!(!text.contains("{{"), "{text}");

        // Without OAuth only a key can sign in.
        let goal = parse_goal("1000-PLAY", &cfg.assets).expect("goal");
        let text = render(&cfg, "https://r.example", false, &goal, None);
        assert!(text.contains(r#""Authorization":"Bearer {env:NLH_AGENT_KEY}""#));
        assert!(text.contains("PLAY is play money") && !text.contains("--login"));
        assert!(text.contains("/mcp\"") && text.contains("/skill.md'"));
        assert!(!text.contains("{{"), "{text}");
    }

    #[test]
    fn the_agent_uses_the_skill_and_the_server_of_the_task() {
        let (front, prompt) = AGENT
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .expect("front matter");
        for line in [
            "name: poker",
            "skills: [nlh-poker]",
            "mcp: [nlh]",
            "agents: []",
        ] {
            assert!(front.lines().any(|l| l == line), "{line}");
        }
        assert!(TEMPLATE.contains("agents/poker.md") && TEMPLATE.contains("nlh-poker/SKILL.md"));
        assert!(prompt.contains("`nlh-poker`") && prompt.contains("`get_account`"));
    }
}
