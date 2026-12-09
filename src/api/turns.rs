//! `GET /v1/me/turns`: "is it my turn anywhere?", answered by a long poll.
//!
//! An AI agent has no push channel into its reasoning loop, so the server
//! offers the next best thing: one request that returns as soon as any seat of
//! the account is to act, or empty after `wait` seconds. Looping
//! `GET /v1/me/turns?wait=25` is the whole trigger an agent needs; the answer
//! carries the table view, so the next call is the action itself.
//!
//! The wait is built on the [`notify`](crate::notify) hub like the WebSocket
//! API: the request subscribes to the tables the account sits at (and to its
//! `account` topic, which announces new seats) and sleeps until one of them
//! changes. While it sleeps it holds **no database connection and no game
//! lock**, only one of the `max_inflight / 2` waiter slots (503 `capacity`
//! beyond that, so waiters can never starve other requests). The request
//! timeout of the admission guard is extended by the longest wait
//! ([`MAX_WAIT_SECS`], see `guard`), and shutdown ends every wait at once.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use tokio::time::Instant;
use uuid::Uuid;

use super::{
    agent_view::AgentTurns,
    auth::Authed,
    error::{ApiError, ApiQuery},
    state::AppState,
};
use crate::{
    games::Turns,
    notify::{Hub, Subscriber, Topic},
};

/// The longest wait a client may ask for, in seconds.
pub const MAX_WAIT_SECS: u64 = 50;

/// Query of `GET /v1/me/turns`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnsQuery {
    /// Seconds to wait for a turn when none is pending: 0 to 50, default 0.
    #[serde(default)]
    pub wait: Option<u64>,
}

/// `GET /v1/me/turns?wait=<0..=50>`: the account's seats that are to act, as
/// `{"turns": [...], "seats": N}` where each turn is the compact table view
/// (see [`AgentTurns`]). With `wait` it blocks until a turn comes up, the wait
/// expires (an empty `turns`) or the server stops.
pub async fn get(
    State(state): State<AppState>,
    auth: Authed,
    ApiQuery(q): ApiQuery<TurnsQuery>,
) -> Result<Json<AgentTurns>, ApiError> {
    let wait = wait_from(q.wait.unwrap_or(0))?;
    let turns = wait_for_turns(&state, auth.id, wait).await?;
    Ok(Json(AgentTurns::of(&turns)))
}

/// Validates a wait in seconds.
pub(super) fn wait_from(secs: u64) -> Result<Duration, ApiError> {
    if secs > MAX_WAIT_SECS {
        return Err(ApiError::invalid(format!(
            "wait must be between 0 and {MAX_WAIT_SECS} seconds"
        )));
    }
    Ok(Duration::from_secs(secs))
}

/// Unsubscribes a waiter however its future ends (also when the client hangs up).
struct Waiter {
    hub: Arc<Hub>,
    subscriber: Arc<Subscriber>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        self.hub.remove(&self.subscriber);
    }
}

async fn scan(state: &AppState, player: Uuid) -> Result<Turns, ApiError> {
    state
        .blocking(move |s| Ok(s.games().turns(player, s.clock().now())))
        .await
}

/// Returns the turns of `player` that are pending now; when there are none,
/// waits up to `wait` for one. Shared by the HTTP endpoint and the MCP tool.
pub(super) async fn wait_for_turns(
    state: &AppState,
    player: Uuid,
    wait: Duration,
) -> Result<Turns, ApiError> {
    let mut turns = scan(state, player).await?;
    if !turns.turns.is_empty() || wait.is_zero() {
        return Ok(turns);
    }
    let _slot = Arc::clone(state.turn_waiters())
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "capacity",
                "too many clients are waiting for a turn, retry shortly",
            )
            .retry_after(1)
        })?;
    let deadline = Instant::now() + wait;
    let mut stop = state.stop_signal();
    let waiter = Waiter {
        hub: Arc::clone(state.store().hub()),
        subscriber: Subscriber::new(),
    };
    let mut watching = BTreeSet::new();
    loop {
        // Subscribe first, then look again: a change that lands between the
        // look and the subscription would otherwise be missed. Once the
        // subscriptions match what the scan asked for, any later change wakes us.
        let wanted: BTreeSet<Topic> = turns.topics.iter().cloned().collect();
        if wanted != watching {
            for topic in wanted.difference(&watching) {
                waiter.hub.subscribe(&waiter.subscriber, topic.clone());
            }
            for topic in watching.difference(&wanted) {
                waiter.hub.unsubscribe(&waiter.subscriber, topic);
            }
            watching = wanted;
            turns = scan(state, player).await?;
            if !turns.turns.is_empty() {
                return Ok(turns);
            }
            continue;
        }
        tokio::select! {
            () = waiter.subscriber.woken() => {}
            () = tokio::time::sleep_until(deadline) => return Ok(turns),
            _ = stop.wait_for(|stopped| *stopped) => return Ok(turns),
        }
        waiter.subscriber.take_dirty();
        turns = scan(state, player).await?;
        if !turns.turns.is_empty() {
            return Ok(turns);
        }
    }
}
