//! Integration tests: the HTTP API, driven through the axum `Router` with a
//! manual clock, temp SQLite and local mock servers for Payroof and the chain.

mod accounts;
mod cash;
mod common;
mod cors;
mod errors;
mod fuzz;
mod money;
mod revenue;
mod server;
mod tournaments;
mod ws;
