use std::path::Path;

use async_trait::async_trait;
use relaydeck_protocol::{CoreConfig, CoreKind, CoreState, CoreStatus};

use crate::engine::{CoreEngine, CoreResult};

/// Deterministic engine used by daemon tests and `core.kind: fake`.
#[derive(Debug, Default)]
pub struct FakeCore {
    status: CoreStatus,
}

impl FakeCore {
    pub fn new() -> Self {
        Self {
            status: CoreStatus {
                kind: CoreKind::Fake,
                message: "fake core is stopped".to_string(),
                ..CoreStatus::default()
            },
        }
    }
}

#[async_trait]
impl CoreEngine for FakeCore {
    fn kind(&self) -> CoreKind {
        CoreKind::Fake
    }

    async fn status(&mut self) -> CoreStatus {
        self.status.clone()
    }

    async fn start(&mut self, config_path: &Path, _config: &CoreConfig) -> CoreResult<CoreStatus> {
        self.status = CoreStatus {
            state: CoreState::Running,
            kind: CoreKind::Fake,
            pid: Some(std::process::id()),
            version: Some("fake-0.1".to_string()),
            message: format!("fake core running with {}", config_path.display()),
            last_error: None,
            ..CoreStatus::default()
        };
        Ok(self.status.clone())
    }

    async fn stop(&mut self) -> CoreResult<CoreStatus> {
        self.status = CoreStatus {
            state: CoreState::Stopped,
            kind: CoreKind::Fake,
            pid: None,
            version: None,
            message: "fake core is stopped".to_string(),
            last_error: None,
            ..CoreStatus::default()
        };
        Ok(self.status.clone())
    }

    async fn reload(&mut self, config_path: &Path, config: &CoreConfig) -> CoreResult<CoreStatus> {
        self.start(config_path, config).await
    }

    async fn health(&mut self) -> CoreResult<bool> {
        Ok(self.status.state == CoreState::Running)
    }
}
