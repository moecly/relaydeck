use chrono::Utc;
use relaydeck_config::normalize_subscription_url;
use relaydeck_protocol::{
    ApiError, ApiResult, ErrorCode, ProfileCreateRequest, ProfileImportRequest,
    ProfileImportResult, ProfileKind, SubscriptionUpdateResult,
};

use crate::Daemon;
use crate::subscriptions::{FetchedSubscription, SubscriptionFetch, fetch_subscription};

impl Daemon {
    pub async fn import_profile(
        &self,
        request: ProfileImportRequest,
    ) -> ApiResult<ProfileImportResult> {
        let raw_url = request.url.trim();
        if raw_url.is_empty() {
            return Err(ApiError::bad_request("subscription URL must not be empty"));
        }
        if !(raw_url.starts_with("http://") || raw_url.starts_with("https://")) {
            return Err(ApiError::bad_request(
                "subscription URL must use http or https",
            ));
        }
        let url = normalize_subscription_url(raw_url);
        if request.interval_minutes == Some(0) {
            return Err(ApiError::bad_request(
                "profile interval must be greater than zero",
            ));
        }
        let explicit_name = request
            .name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty());
        let fetched = match fetch_subscription(&url, None, None).await? {
            SubscriptionFetch::NotModified => {
                return Err(ApiError::new(
                    ErrorCode::Unavailable,
                    "subscription returned HTTP 304".to_string(),
                ));
            }
            SubscriptionFetch::Content(fetched) => fetched,
        };
        let FetchedSubscription {
            content,
            etag,
            last_modified,
            subscription_userinfo,
            suggested_name,
        } = fetched;
        let name = explicit_name
            .or(suggested_name)
            .unwrap_or_else(|| subscription_name(&url));
        let previous_active = self.config.read().await.active_profile.clone();
        let profile = self
            .create_profile(ProfileCreateRequest {
                name,
                kind: ProfileKind::Subscription,
                url: Some(url),
                content: Some(content.clone()),
                interval_minutes: request.interval_minutes,
            })
            .await?;
        let id = profile.id.clone();
        let now = Utc::now();
        let persisted = {
            let mut config = self.config.write().await;
            if let Some(stored) = config
                .profiles
                .iter_mut()
                .find(|candidate| candidate.id == id)
            {
                stored.updated_at = Some(now);
                stored.etag = etag;
                stored.last_modified = last_modified;
                if subscription_userinfo.is_some() {
                    stored.subscription_userinfo = subscription_userinfo.clone();
                }
            }
            config.last_subscription_update = Some(now);
            self.store
                .save(&config)
                .map_err(|error| ApiError::internal(error.to_string()))
        };
        if let Err(error) = persisted {
            self.remove_imported_profile(&id, previous_active.as_deref())
                .await;
            return Err(error);
        }
        self.emit(
            "subscription.updated",
            serde_json::json!({"id": id, "bytes": content.len()}),
        );
        let update = SubscriptionUpdateResult {
            profile_id: id.clone(),
            profile_name: profile.name.clone(),
            bytes: content.len(),
            updated_at: now,
            subscription_userinfo,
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
            [
                (
                    header::HeaderName::from_static("subscription-userinfo"),
                    "upload=1; download=2; total=3; expire=1700000000",
                ),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename*=UTF-8''Test%20Airport.yaml",
                ),
            ],
            "proxies:\n  - name: node\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: test\n",
        )
    }

    async fn failure() -> impl IntoResponse {
        (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom")
    }

    async fn flag_free_subscription(
        axum::extract::RawQuery(query): axum::extract::RawQuery,
    ) -> Result<&'static str, (axum::http::StatusCode, &'static str)> {
        if query
            .as_deref()
            .is_some_and(|query| query.to_ascii_lowercase().contains("flag=clash"))
        {
            return Err((
                axum::http::StatusCode::BAD_REQUEST,
                "flag=clash must be removed",
            ));
        }
        Ok("proxies: []\n")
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
        assert_eq!(result.profile.name, "Test Airport.yaml");
        assert_eq!(result.update.profile_name, "Test Airport.yaml");
        assert!(result.profile.updated_at.is_some());
        assert!(result.update.bytes > 0);
        assert_eq!(
            result.update.subscription_userinfo.as_deref(),
            Some("upload=1; download=2; total=3; expire=1700000000")
        );
        assert_eq!(
            result.profile.subscription_userinfo.as_deref(),
            result.update.subscription_userinfo.as_deref()
        );
        let content = daemon
            .profile_content(&result.profile.id)
            .await
            .expect("profile content");
        assert!(content.content.contains("name: node"));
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

    #[tokio::test]
    async fn import_prefers_explicit_name_and_uses_url_path_fallback() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping profile import name fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new().route("/sub.yaml", get(|| async { "proxies: []\n" }));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let fallback = daemon
            .import_profile(ProfileImportRequest {
                name: None,
                url: format!("http://{address}/sub.yaml"),
                interval_minutes: None,
                select: false,
                start_core: false,
            })
            .await
            .expect("import with URL path name");
        assert_eq!(fallback.profile.name, "sub.yaml");
        assert!(!fallback.selected);

        let explicit = daemon
            .import_profile(ProfileImportRequest {
                name: Some("Custom Name".into()),
                url: format!("http://{address}/sub.yaml"),
                interval_minutes: None,
                select: false,
                start_core: false,
            })
            .await
            .expect("import with explicit name");
        assert_eq!(explicit.profile.name, "Custom Name");
        assert!(!explicit.selected);
    }

    #[tokio::test]
    async fn import_normalizes_flag_clash_and_persists_clean_url() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping profile import normalization fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new().route("/sub", get(flag_free_subscription));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let expected = format!("http://{address}/sub?token={{SECRET_dnqxwvss}}#frag");
        let result = daemon
            .import_profile(ProfileImportRequest {
                name: Some("normalized".into()),
                url: format!("http://{address}/sub?token={{SECRET_dnqxwvss}}&flag=clash#frag"),
                interval_minutes: None,
                select: false,
                start_core: false,
            })
            .await
            .expect("import with flag=clash");
        assert_eq!(result.profile.url.as_deref(), Some(expected.as_str()));
        let config = daemon.raw_config().await;
        let stored = config
            .profiles
            .iter()
            .find(|profile| profile.id == result.profile.id)
            .expect("imported profile");
        assert_eq!(stored.url.as_deref(), Some(expected.as_str()));
    }
}
