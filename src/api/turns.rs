//! `GET /v1/me/turns`: "is it my turn anywhere?", answered by a long poll.
//!
//! An AI agent has no push channel into its reasoning loop, so the server
//! offers the next best thing: one request that returns as soon as any seat of
//! the account is to act, or empty after `wait` seconds. Looping
//! `GET /v1/me/turns?wait=25` is the whole trigger an agent needs; the answer
//! carries the table view, so the next call is the action itself.
//!
//! The wait is built on the [`notify`](crate::notify) hub like the WebSocket
//! API: the request subscribes to one topic, [`Topic::Turn`] of the account,
//! which the game runtime publishes when a new turn of that account begins at
//! any of its seats (cash or tournament, including new hands and timeouts),
//! and sleeps until it fires. While it sleeps it holds **no database
//! connection, no game lock and no admission slot**, only one of the
//! `server.max_turn_waiters` waiter slots (503 `capacity` beyond that), so
//! waiters can never starve other requests. Looking up the turns costs the
//! number of the account's own seats (the seat index of the games runtime).
//! The request timeout of the admission guard is extended by the longest wait
//! ([`MAX_WAIT_SECS`], see `guard`), and shutdown ends every wait at once.

use std::{sync::Arc, time::Duration};

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use tokio::time::Instant;
use uuid::Uuid;

use super::{
    agent_view::AgentTurns,
    auth::Authed,
    error::{ApiError, ApiQuery},
    guard::Admission,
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
    admission: Admission,
    auth: Authed,
    ApiQuery(q): ApiQuery<TurnsQuery>,
) -> Result<Json<AgentTurns>, ApiError> {
    let wait = wait_from(q.wait.unwrap_or(0))?;
    let turns = wait_for_turns(&state, &admission, auth.id, wait).await?;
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

/// Looks up the pending turns of `player`: O(own seats), but it takes the
/// registry lock, which writers hold across their database commit, so it runs
/// on the blocking pool and never stalls the event loop.
async fn scan(state: &AppState, player: Uuid) -> Result<Turns, ApiError> {
    state
        .blocking(move |s| Ok(s.games().turns(player, s.clock().now())))
        .await
}

/// Returns the turns of `player` that are pending now; when there are none,
/// waits up to `wait` for one. Shared by the HTTP endpoint and the MCP tool.
///
/// While it sleeps the request holds no admission slot (`admission` is
/// released) but one of the `server.max_turn_waiters` waiter slots, and it
/// listens to a single topic, [`Topic::Turn`] of the player, which the game
/// runtime publishes exactly when a new turn of that player begins. So an
/// action elsewhere at the player's tables wakes nobody.
pub(super) async fn wait_for_turns(
    state: &AppState,
    admission: &Admission,
    player: Uuid,
    wait: Duration,
) -> Result<Turns, ApiError> {
    let turns = scan(state, player).await?;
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
    admission.release();
    let deadline = Instant::now() + wait;
    let mut stop = state.stop_signal();
    let waiter = Waiter {
        hub: Arc::clone(state.store().hub()),
        subscriber: Subscriber::new(),
    };
    // Subscribe first, then look: a turn that begins between the look and the
    // subscription would otherwise be missed. From here on every new turn
    // wakes us, and the permit it leaves makes the next sleep return at once.
    waiter
        .hub
        .subscribe(&waiter.subscriber, Topic::Turn(player));
    loop {
        waiter.subscriber.take_dirty();
        let turns = scan(state, player).await?;
        if !turns.turns.is_empty() {
            return Ok(turns);
        }
        let woken = tokio::select! {
            () = waiter.subscriber.woken() => true,
            () = tokio::time::sleep_until(deadline) => false,
            _ = stop.wait_for(|stopped| *stopped) => false,
        };
        if !woken {
            // The wait is over: answer with the current seat count.
            return scan(state, player).await;
        }
    }
}
