//! Configuration storage and deterministic mihomo configuration rendering.
//!
//! This crate deliberately has no network or process-management code. It is
//! safe to use from tests, the daemon, and a future migration tool.

pub mod paths;
pub mod render;
pub mod store;
pub mod subscription;

pub use paths::Paths;
pub use render::{
    RenderInputs, RenderedConfig, render_mihomo_config, validate_dns, validate_dns_fields,
    validate_geo,
};
pub use store::ConfigStore;
pub use subscription::normalize_subscription_url;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid configuration: {0}")]
    Invalid(String),
    #[error("YAML error: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("script error: {0}")]
    Script(String),
}

pub type Result<T> = std::result::Result<T, ConfigError>;
