use std::time::Duration;

use chrono::Utc;
use relaydeck_protocol::{ApiError, ApiResult, ProfileKind, SubscriptionUpdateResult};
use reqwest::header::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};

use crate::Daemon;

const MAX_SUBSCRIPTION_BYTES: usize = 10 * 1024 * 1024;
const SUBSCRIPTION_USER_AGENT: &str = "clash.meta/1.19.34";

impl Daemon {
    pub async fn update_subscription(&self, id: &str) -> ApiResult<SubscriptionUpdateResult> {
        let (profile, selected) = {
            let config = self.config.read().await;
            let profile = config
                .profiles
                .iter()
                .find(|profile| profile.id == id)
                .cloned()
                .ok_or_else(|| ApiError::not_found(format!("profile {id}")))?;
            if profile.kind != ProfileKind::Subscription {
                return Err(ApiError::bad_request("profile is not a subscription"));
            }
            let selected = config.active_profile.as_deref() == Some(id) || profile.selected;
            (profile, selected)
        };
        let url = profile
            .url
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("subscription has no URL"))?;
        let file = profile
            .file
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("subscription has no file"))?;

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent(format!(
                "{SUBSCRIPTION_USER_AGENT} relaydeck/{}",
                relaydeck_protocol::DAEMON_VERSION
            ))
            .build()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let mut request = client.get(url);
        if let Some(etag) = &profile.etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if let Some(last_modified) = &profile.last_modified {
            request = request.header(IF_MODIFIED_SINCE, last_modified);
        }
        let response = request.send().await.map_err(|error| {
            ApiError::new(
                relaydeck_protocol::ErrorCode::Unavailable,
                error.to_string(),
            )
        })?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            let now = Utc::now();
            let mut config = self.config.write().await;
            if let Some(profile) = config.profiles.iter_mut().find(|profile| profile.id == id) {
                profile.updated_at = Some(now);
            }
            config.last_subscription_update = Some(now);
            self.store
                .save(&config)
                .map_err(|error| ApiError::internal(error.to_string()))?;
            drop(config);
            self.emit("subscription.unchanged", serde_json::json!({"id": id}));
            return Ok(SubscriptionUpdateResult {
                profile_id: id.to_string(),
                profile_name: profile.name,
                bytes: 0,
                updated_at: now,
                subscription_userinfo: None,
            });
        }
        if !response.status().is_success() {
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Unavailable,
                format!("subscription returned HTTP {}", response.status()),
            ));
        }
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let last_modified = response
            .headers()
            .get(LAST_MODIFIED)
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let subscription_userinfo = response
            .headers()
            .get("subscription-userinfo")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let content_length = response.content_length().unwrap_or(0) as usize;
        if content_length > MAX_SUBSCRIPTION_BYTES {
            return Err(ApiError::bad_request("subscription exceeds 10 MiB"));
        }
        let bytes = response.bytes().await.map_err(|error| {
            ApiError::new(
                relaydeck_protocol::ErrorCode::Unavailable,
                error.to_string(),
            )
        })?;
        if bytes.len() > MAX_SUBSCRIPTION_BYTES {
            return Err(ApiError::bad_request("subscription exceeds 10 MiB"));
        }
        let content = String::from_utf8(bytes.to_vec())
            .map_err(|_| ApiError::bad_request("subscription is not valid UTF-8"))?;
        validate_subscription_payload(&content)?;
        self.store
            .write_profile(file, &content)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let now = Utc::now();
        {
            let mut config = self.config.write().await;
            if let Some(profile) = config.profiles.iter_mut().find(|profile| profile.id == id) {
                profile.updated_at = Some(now);
                profile.etag = etag;
                profile.last_modified = last_modified;
                if subscription_userinfo.is_some() {
                    profile.subscription_userinfo = subscription_userinfo.clone();
                }
            }
            config.last_subscription_update = Some(now);
            self.store
                .save(&config)
                .map_err(|error| ApiError::internal(error.to_string()))?;
        }
        self.emit(
            "subscription.updated",
            serde_json::json!({"id": id, "bytes": content.len()}),
        );
        if selected
            && self.core_status().await.state == relaydeck_protocol::CoreState::Running
            && let Err(error) = self.reload_core().await
        {
            tracing::warn!(%error, "reload after subscription update failed");
        }
        Ok(SubscriptionUpdateResult {
            profile_id: id.to_string(),
            profile_name: profile.name,
            bytes: content.len(),
            updated_at: now,
            subscription_userinfo,
        })
    }

    pub async fn update_all_subscriptions(&self) -> ApiResult<Vec<SubscriptionUpdateResult>> {
        let ids = {
            let config = self.config.read().await;
            config
                .profiles
                .iter()
                .filter(|profile| {
                    profile.kind == ProfileKind::Subscription && profile.url.is_some()
                })
                .map(|profile| profile.id.clone())
                .collect::<Vec<_>>()
        };
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            results.push(self.update_subscription(&id).await?);
        }
        Ok(results)
    }

    pub async fn update_due_subscriptions(&self) -> ApiResult<()> {
        let now = Utc::now();
        let ids = {
            let config = self.config.read().await;
            config
                .profiles
                .iter()
                .filter(|profile| {
                    profile.kind == ProfileKind::Subscription
                        && profile.url.is_some()
                        && profile.auto_update
                        && profile.interval_minutes > 0
                        && profile
                            .updated_at
                            .map(|updated| {
                                (now - updated).num_minutes() >= profile.interval_minutes as i64
                            })
                            .unwrap_or(true)
                })
                .map(|profile| profile.id.clone())
                .collect::<Vec<_>>()
        };
        for id in ids {
            if let Err(error) = self.update_subscription(&id).await {
                tracing::warn!(%error, %id, "scheduled subscription update failed");
            }
        }
        Ok(())
    }
}

fn validate_subscription_payload(content: &str) -> ApiResult<()> {
    let value = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(content).map_err(|error| {
        ApiError::bad_request(format!("subscription is not valid YAML: {error}"))
    })?;
    match value {
        serde_yaml_ng::Value::Mapping(_) | serde_yaml_ng::Value::Null => Ok(()),
        _ => Err(ApiError::bad_request(
            "subscription must contain a Clash/mihomo YAML mapping at the top level; \
             base64 subscription formats are not supported",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::http::header;
    use axum::response::IntoResponse;
    use axum::routing::get;
    use relaydeck_config::Paths;
    use relaydeck_protocol::{ProfileCreateRequest, ProfileKind, ProfileUpdateRequest};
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

    async fn with_userinfo() -> impl IntoResponse {
        (
            [(
                header::HeaderName::from_static("subscription-userinfo"),
                "upload=1; download=2; total=3; expire=1700000000",
            )],
            "proxies: []\n",
        )
    }

    async fn without_userinfo() -> impl IntoResponse {
        "proxies: []\n"
    }

    async fn base64_subscription() -> &'static str {
        "dmxlc3M6Ly9leGFtcGxlLmNvbTo0NDM="
    }

    async fn clash_only_subscription(headers: axum::http::HeaderMap) -> impl IntoResponse {
        let user_agent = headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if user_agent.contains("clash") {
            (
                axum::http::StatusCode::OK,
                "proxies: []\nproxy-groups: []\nrules:\n  - MATCH,DIRECT\n",
            )
        } else {
            (
                axum::http::StatusCode::OK,
                "dmxlc3M6Ly9leGFtcGxlLmNvbTo0NDM=",
            )
        }
    }

    #[tokio::test]
    async fn keeps_userinfo_when_later_response_omits_header() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping subscription userinfo fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new()
            .route("/with", get(with_userinfo))
            .route("/without", get(without_userinfo));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "userinfo".into(),
                kind: ProfileKind::Subscription,
                url: Some(format!("http://{address}/with")),
                content: None,
                interval_minutes: Some(60),
            })
            .await
            .expect("create profile");
        let first = daemon
            .update_subscription(&profile.id)
            .await
            .expect("first update");
        assert!(first.subscription_userinfo.is_some());

        daemon
            .update_profile(ProfileUpdateRequest {
                id: profile.id.clone(),
                name: None,
                url: Some(format!("http://{address}/without")),
                interval_minutes: None,
                auto_update: None,
            })
            .await
            .expect("update url");
        let second = daemon
            .update_subscription(&profile.id)
            .await
            .expect("second update");
        assert!(second.subscription_userinfo.is_none());
        let config = daemon.raw_config().await;
        let stored = config
            .profiles
            .iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("profile");
        assert_eq!(
            stored.subscription_userinfo.as_deref(),
            Some("upload=1; download=2; total=3; expire=1700000000")
        );
    }

    #[tokio::test]
    async fn rejects_non_mapping_subscription_without_overwriting_the_profile() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping subscription mapping fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new().route("/base64", get(base64_subscription));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "base64".into(),
                kind: ProfileKind::Subscription,
                url: Some(format!("http://{address}/base64")),
                content: None,
                interval_minutes: Some(60),
            })
            .await
            .expect("create profile");
        let error = daemon
            .update_subscription(&profile.id)
            .await
            .expect_err("base64 payload must be rejected");
        assert!(error.message.contains("YAML mapping"));
        assert!(error.message.contains("base64"));

        let content = daemon
            .profile_content(&profile.id)
            .await
            .expect("profile content");
        assert_eq!(content.content, "proxies: []\n");
    }

    #[tokio::test]
    async fn requests_clash_yaml_with_a_clash_compatible_user_agent() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping subscription user-agent fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new().route("/clash-only", get(clash_only_subscription));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "clash".into(),
                kind: ProfileKind::Subscription,
                url: Some(format!("http://{address}/clash-only")),
                content: None,
                interval_minutes: Some(60),
            })
            .await
            .expect("create profile");
        daemon
            .update_subscription(&profile.id)
            .await
            .expect("Clash-compatible subscription update");
        let content = daemon
            .profile_content(&profile.id)
            .await
            .expect("profile content");
        assert!(content.content.contains("proxies: []"));
    }
}
