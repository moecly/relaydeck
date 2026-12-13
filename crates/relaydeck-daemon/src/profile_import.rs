use relaydeck_protocol::{
    ApiError, ApiResult, ProfileCreateRequest, ProfileImportRequest, ProfileImportResult,
    ProfileKind,
};

use crate::Daemon;

impl Daemon {
    pub async fn import_profile(
        &self,
        request: ProfileImportRequest,
    ) -> ApiResult<ProfileImportResult> {
        let url = request.url.trim();
        if url.is_empty() {
            return Err(ApiError::bad_request("subscription URL must not be empty"));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(ApiError::bad_request(
                "subscription URL must use http or https",
            ));
        }
        let name = request
            .name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| subscription_name(url));
        let previous_active = self.config.read().await.active_profile.clone();
        let profile = self
            .create_profile(ProfileCreateRequest {
                name,
                kind: ProfileKind::Subscription,
                url: Some(url.to_string()),
                content: None,
                interval_minutes: request.interval_minutes,
            })
            .await?;
        let id = profile.id.clone();
        let update = match self.update_subscription(&id).await {
            Ok(update) => update,
            Err(error) => {
                self.remove_imported_profile(&id, previous_active.as_deref())
                    .await;
                return Err(error);
            }
        };

        let mut selected = false;
        if request.select {
            if let Err(error) = self.select_profile(&id).await {
                self.remove_imported_profile(&id, previous_active.as_deref())
                    .await;
                return Err(error);
            }
            selected = true;
        }

        let mut core_started = false;
        let mut warnings = Vec::new();
        if request.start_core {
            match self.start_core().await {
                Ok(_) => core_started = true,
                Err(error) => warnings.push(format!(
                    "profile imported but core did not start: {}",
                    error.message
                )),
            }
        }
        let profile = self
            .config
            .read()
            .await
            .profiles
            .iter()
            .find(|profile| profile.id == id)
            .cloned()
            .unwrap_or(profile);
        self.emit(
            "profile.imported",
            serde_json::json!({"id": id, "selected": selected}),
        );
        Ok(ProfileImportResult {
            profile,
            update,
            selected,
            core_started,
            warnings,
        })
    }

    async fn remove_imported_profile(&self, id: &str, previous_active: Option<&str>) {
        let file = {
            let mut config = self.config.write().await;
            let file = config
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .and_then(|profile| profile.file.clone());
            if let Some(previous) = previous_active {
                config.select_profile(previous);
            } else {
                for profile in &mut config.profiles {
                    profile.selected = false;
                }
                config.active_profile = None;
            }
            config.profiles.retain(|profile| profile.id != id);
            if let Err(error) = self.store.save(&config) {
                tracing::error!(%error, "failed to persist profile import rollback");
            }
            file
        };
        if let Some(file) = file
            && let Err(error) = self.store.delete_profile(&file)
        {
            tracing::warn!(%error, "failed to delete rolled back profile file");
        }
        if self.core_status().await.state == relaydeck_protocol::CoreState::Running
            && let Err(error) = self.apply_runtime_config_with_effect().await
        {
            tracing::warn!(%error, "failed to apply runtime after profile import rollback");
        }
    }
}

fn subscription_name(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .filter(|host| !host.is_empty())
        .map(|host| format!("订阅 {host}"))
        .unwrap_or_else(|| "订阅".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::http::header;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use relaydeck_config::Paths;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    async fn test_daemon() -> (tempfile::TempDir, Arc<Daemon>) {
        let root = tempfile::tempdir().expect("temp");
        let paths = Paths::from_dirs(
            root.path().join("config"),
            root.path().join("data"),
            root.path().join("state"),
            root.path().join("run"),
        );
        let daemon = Daemon::load(paths, None).await.expect("daemon");
        (root, daemon)
    }

    async fn subscription() -> impl IntoResponse {
        (
            [(
                header::HeaderName::from_static("subscription-userinfo"),
                "upload=1; download=2; total=3; expire=1700000000",
            )],
            "proxies:\n  - name: node\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: test\n",
        )
    }

    async fn failure() -> impl IntoResponse {
        (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom")
    }

    #[tokio::test]
    async fn imports_selects_and_persists_subscription_userinfo() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping profile import fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new()
            .route("/ok", get(subscription))
            .route("/fail", get(failure));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let result = daemon
            .import_profile(ProfileImportRequest {
                name: None,
                url: format!("http://{address}/ok"),
                interval_minutes: Some(30),
                select: true,
                start_core: false,
            })
            .await
            .expect("import");
        assert!(result.selected);
        assert_eq!(
            result.update.subscription_userinfo.as_deref(),
            Some("upload=1; download=2; total=3; expire=1700000000")
        );
        assert_eq!(
            result.profile.subscription_userinfo.as_deref(),
            result.update.subscription_userinfo.as_deref()
        );
        let config = daemon.raw_config().await;
        assert_eq!(
            config.active_profile.as_deref(),
            Some(result.profile.id.as_str())
        );

        let before = config.profiles.len();
        let error = daemon
            .import_profile(ProfileImportRequest {
                name: Some("broken".into()),
                url: format!("http://{address}/fail"),
                interval_minutes: None,
                select: true,
                start_core: false,
            })
            .await
            .expect_err("failed import");
        assert_eq!(error.code, relaydeck_protocol::ErrorCode::Unavailable);
        let config = daemon.raw_config().await;
        assert_eq!(config.profiles.len(), before);
        assert_eq!(
            config.active_profile.as_deref(),
            Some(result.profile.id.as_str())
        );
    }
}
