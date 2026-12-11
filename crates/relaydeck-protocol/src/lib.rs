//! Shared wire format and domain models for RelayDeck.
//!
//! The daemon is the source of truth. Every frontend talks to it through the
//! versioned JSON-RPC envelope in this crate, either over a Unix socket or the
//! loopback HTTP bridge.

pub mod error;
pub mod model;
pub mod rpc;

pub use error::{ApiError, ApiResult, ErrorCode};
pub use model::*;
pub use rpc::*;

/// Bumped only when the wire format changes incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;
pub const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");
