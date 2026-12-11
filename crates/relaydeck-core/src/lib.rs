//! Proxy engine adapters.
//!
//! The daemon only knows this trait. mihomo is the first adapter; other
//! engines can be added without changing configuration or RPC code.

pub mod engine;
pub mod fake;
pub mod mihomo;

pub use engine::{CoreEngine, CoreError, create_engine};
pub use fake::FakeCore;
pub use mihomo::MihomoCore;
