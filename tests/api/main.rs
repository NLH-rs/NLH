//! Integration tests: the HTTP API, driven through the axum `Router` with a
//! manual clock, temp SQLite and local mock servers for Payroof and the chain.

mod accounts;
mod agents;
mod altcha;
mod cash;
mod common;
mod cors;
mod errors;
mod fair_play;
mod fuzz;
mod games;
mod guide;
mod history;
mod mcp;
mod me_games;
mod money;
mod oauth;
mod players;
mod revenue;
mod server;
pub mod tournaments;
mod turns;
mod voice;
mod ws;
