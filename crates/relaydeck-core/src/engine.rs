use std::path::Path;

use async_trait::async_trait;
use relaydeck_protocol::{CoreConfig, CoreKind, CoreStatus};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("core is not configured: {0}")]
    NotConfigured(String),
    #[error("core process failed: {0}")]
    Process(String),
    #[error("core operation is not supported: {0}")]
    Unsupported(String),
    #[error("core I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type CoreResult<T> = std::result::Result<T, CoreError>;

#[async_trait]
pub trait CoreEngine: Send {
    fn kind(&self) -> CoreKind;

    async fn status(&mut self) -> CoreStatus;

    async fn start(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<CoreStatus>;

    async fn stop(&mut self) -> CoreResult<CoreStatus>;

    async fn reload(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<CoreStatus>;

    async fn health(&mut self) -> CoreResult<bool>;

    async fn validate(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<()> {
        let _ = (config_path, config);
        Ok(())
    }
}

pub fn create_engine(kind: CoreKind) -> Box<dyn CoreEngine> {
    create_engine_with_service(kind, None)
}

pub fn create_engine_with_service(
    kind: CoreKind,
    service: Option<&crate::MihomoServiceOptions>,
) -> Box<dyn CoreEngine> {
    match kind {
        CoreKind::Mihomo => match service {
            Some(options) => Box::new(crate::MihomoServiceCore::new(options.clone())),
            None => Box::new(crate::MihomoCore::new()),
        },
        CoreKind::Fake => Box::new(crate::FakeCore::new()),
    }
}
