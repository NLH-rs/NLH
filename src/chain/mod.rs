//! EVM chain access: addresses, transaction signing and a JSON-RPC client.

pub mod address;
pub mod rpc;
pub mod tx;

pub use rpc::{ChainError, ChainRpc, FeeData, HttpRpc, SendOutcome, TxReceipt};
