//! nlh: a compact no-limit Texas Hold'em server with crypto bankrolls.
//!
//! * [`altcha`]: the proof of work guarding sign-up and table creation.
//! * [`poker`]: pure game rules (hands, cash tables, tournaments).
//! * [`config`]: `nlh.toml` schema, validation and secrets.
//! * [`store`]: SQLite ledger, accounts, deposits, withdrawals, game snapshots.
//! * [`payroof`]: deposit address allocation and webhook verification.
//! * [`chain`]: EVM JSON-RPC client, addresses and transaction signing.
//! * [`payout`]: the hot wallet payout worker.
//! * [`history`]: finished hands and the policy deciding who sees their cards.
//! * [`games`]: the in-memory game registry, driver and lobby.
//! * [`notify`]: change notifications feeding the WebSocket API.
//! * [`api`]: the HTTP and WebSocket API; [`app`] and [`cli`] assemble the process.
//! * [`clock`]: the injectable wall clock.
#![forbid(unsafe_code)]

mod agent;
pub mod altcha;
pub mod api;
pub mod app;
pub mod chain;
pub mod cli;
pub mod clock;
pub mod config;
pub mod games;
mod hand_video;
pub mod healthcheck;
pub mod history;
mod http;
pub mod notify;
pub mod payout;
pub mod payroof;
pub mod poker;
mod share_art;
pub mod store;
#[cfg(test)]
mod testutil;
pub mod voice;

pub use clock::Clock;

/// Current wall clock as Unix milliseconds (0 if the clock is before the epoch).
pub fn unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
