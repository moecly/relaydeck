//! Proxy engine adapters.
//!
//! The daemon only knows this trait. mihomo is the first adapter; other
//! engines can be added without changing configuration or RPC code.

pub mod engine;
pub mod fake;
pub(crate) mod geo_bundle;
pub mod mihomo;
pub mod mihomo_service;

pub use engine::{CoreEngine, CoreError, create_engine, create_engine_with_service};
pub use fake::FakeCore;
pub use mihomo::MihomoCore;
pub use mihomo_service::{MihomoServiceCore, MihomoServiceOptions};
