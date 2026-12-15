use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use chrono::Utc;
use relaydeck_config::normalize_subscription_url;
use relaydeck_protocol::{ApiError, ApiResult, ProfileKind, SubscriptionUpdateResult};
use reqwest::header::{
    CONTENT_DISPOSITION, ETAG, HeaderMap, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED,
};

use crate::Daemon;

const MAX_SUBSCRIPTION_BYTES: usize = 10 * 1024 * 1024;
const SUBSCRIPTION_USER_AGENT: &str = "clash.meta/1.19.34";

pub(crate) enum SubscriptionFetch {
    NotModified,
    Content(FetchedSubscription),
}

pub(crate) struct FetchedSubscription {
    pub(crate) content: String,
    pub(crate) etag: Option<String>,
    pub(crate) last_modified: Option<String>,
    pub(crate) subscription_userinfo: Option<String>,
    pub(crate) suggested_name: Option<String>,
}

pub(crate) async fn fetch_subscription(
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> ApiResult<SubscriptionFetch> {
    let url = normalize_subscription_url(url);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(format!(
            "{SUBSCRIPTION_USER_AGENT} relaydeck/{}",
            relaydeck_protocol::DAEMON_VERSION
        ))
        .build()
        .map_err(|error| ApiError::internal(error.to_string()))?;
    let mut request = client.get(&url);
    if let Some(etag) = etag {
        request = request.header(IF_NONE_MATCH, etag);
    }
    if let Some(last_modified) = last_modified {
        request = request.header(IF_MODIFIED_SINCE, last_modified);
    }
    let response = request.send().await.map_err(|error| {
        ApiError::new(
            relaydeck_protocol::ErrorCode::Unavailable,
            error.to_string(),
        )
    })?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(SubscriptionFetch::NotModified);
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
    let suggested_name = suggested_subscription_name(response.headers(), &url);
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
    Ok(SubscriptionFetch::Content(FetchedSubscription {
        content,
        etag,
        last_modified,
        subscription_userinfo,
        suggested_name,
    }))
}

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
        let normalized_url = normalize_subscription_url(url);
        let file = profile
            .file
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("subscription has no file"))?;

        let fetched = match fetch_subscription(
            &normalized_url,
            profile.etag.as_deref(),
            profile.last_modified.as_deref(),
        )
        .await?
        {
            SubscriptionFetch::NotModified => {
                let now = Utc::now();
                let mut config = self.config.write().await;
                if let Some(profile) = config.profiles.iter_mut().find(|profile| profile.id == id) {
                    profile.updated_at = Some(now);
                    profile.url = Some(normalized_url.clone());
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
            SubscriptionFetch::Content(fetched) => fetched,
        };
        let FetchedSubscription {
            content,
            etag,
            last_modified,
            subscription_userinfo,
            suggested_name: _,
        } = fetched;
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
                profile.url = Some(normalized_url);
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

fn suggested_subscription_name(headers: &HeaderMap, url: &str) -> Option<String> {
    content_disposition_filename(headers)
        .or_else(|| profile_title_name(headers))
        .or_else(|| url_path_filename(url))
        .and_then(|name| clean_profile_name(&name))
}

fn content_disposition_filename(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(CONTENT_DISPOSITION)?.to_str().ok()?;
    let mut plain = None;
    for part in split_header_parameters(value) {
        let Some((key, raw_value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let raw_value = raw_value.trim();
        if key.eq_ignore_ascii_case("filename*") {
            if let Some(name) = decode_rfc5987(raw_value)
                && !name.trim().is_empty()
            {
                return Some(name);
            }
        } else if plain.is_none() && key.eq_ignore_ascii_case("filename") {
            let name = unquote_header_value(raw_value);
            if !name.trim().is_empty() {
                plain = Some(name);
            }
        }
    }
    plain
}

fn split_header_parameters(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
        } else if ch == ';' && !quoted {
            parts.push(&value[start..index]);
            start = index + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

fn decode_rfc5987(value: &str) -> Option<String> {
    let encoded = value.splitn(3, '\'').nth(2).unwrap_or(value).trim();
    let encoded = encoded
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(encoded);
    percent_decode(encoded)
}

fn unquote_header_value(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        return value.to_string();
    };
    let mut result = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                result.push(next);
            }
        } else {
            result.push(ch);
        }
    }
    result
}

fn profile_title_name(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("profile-title")?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(prefix) = raw.get(..7)
        && prefix.eq_ignore_ascii_case("base64:")
        && let Some(encoded) = raw.get(7..)
    {
        let decoded = STANDARD
            .decode(encoded.trim())
            .or_else(|_| STANDARD_NO_PAD.decode(encoded.trim()))
            .or_else(|_| URL_SAFE_NO_PAD.decode(encoded.trim()))
            .ok()?;
        return String::from_utf8(decoded).ok();
    }
    Some(raw.to_string())
}

fn url_path_filename(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let segment = parsed
        .path_segments()?
        .rfind(|segment| !segment.is_empty())?;
    percent_decode(segment)
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn clean_profile_name(raw: &str) -> Option<String> {
    let cleaned = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        None
    } else {
        Some(cleaned.to_string())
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

    async fn flag_free_not_modified(
        axum::extract::RawQuery(query): axum::extract::RawQuery,
    ) -> impl IntoResponse {
        if query
            .as_deref()
            .is_some_and(|query| query.to_ascii_lowercase().contains("flag=clash"))
        {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                "flag=clash must be removed",
            );
        }
        (axum::http::StatusCode::NOT_MODIFIED, "")
    }

    async fn flag_free_subscription(
        axum::extract::RawQuery(query): axum::extract::RawQuery,
    ) -> impl IntoResponse {
        if query
            .as_deref()
            .is_some_and(|query| query.to_ascii_lowercase().contains("flag=clash"))
        {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                "flag=clash must be removed",
            );
        }
        (axum::http::StatusCode::OK, "proxies: []\n")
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
    async fn subscription_update_removes_flag_clash_for_304_and_2xx() {
        let (_root, daemon) = test_daemon().await;
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("skipping subscription normalization fixture: {error}");
                return;
            }
        };
        let address = listener.local_addr().expect("addr");
        let app = Router::new()
            .route("/not-modified", get(flag_free_not_modified))
            .route("/content", get(flag_free_subscription));
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });

        let profile = daemon
            .create_profile(ProfileCreateRequest {
                name: "normalized".into(),
                kind: ProfileKind::Subscription,
                url: Some(format!("http://{address}/not-modified")),
                content: None,
                interval_minutes: Some(60),
            })
            .await
            .expect("create profile");

        let not_modified_expected =
            format!("http://{address}/not-modified?token={{SECRET_qnbcnf8a}}");
        {
            let mut config = daemon.config.write().await;
            let stored = config
                .profiles
                .iter_mut()
                .find(|candidate| candidate.id == profile.id)
                .expect("profile");
            stored.url = Some(format!(
                "http://{address}/not-modified?token={{SECRET_qnbcnf8a}}&flag=clash"
            ));
            daemon.store.save(&config).expect("save legacy URL");
        }
        let unchanged = daemon
            .update_subscription(&profile.id)
            .await
            .expect("304 update");
        assert_eq!(unchanged.bytes, 0);
        let config = daemon.raw_config().await;
        let stored = config
            .profiles
            .iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("profile");
        assert_eq!(stored.url.as_deref(), Some(not_modified_expected.as_str()));

        let content_expected = format!("http://{address}/content?token={{SECRET_cqgbcibx}}");
        {
            let mut config = daemon.config.write().await;
            let stored = config
                .profiles
                .iter_mut()
                .find(|candidate| candidate.id == profile.id)
                .expect("profile");
            stored.url = Some(format!(
                "http://{address}/content?token={{SECRET_cqgbcibx}}&flag=clash"
            ));
            daemon.store.save(&config).expect("save legacy URL");
        }
        let updated = daemon
            .update_subscription(&profile.id)
            .await
            .expect("2xx update");
        assert!(updated.bytes > 0);
        let config = daemon.raw_config().await;
        let stored = config
            .profiles
            .iter()
            .find(|candidate| candidate.id == profile.id)
            .expect("profile");
        assert_eq!(stored.url.as_deref(), Some(content_expected.as_str()));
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

    #[test]
    fn extracts_subscription_name_from_headers_and_url() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_DISPOSITION,
            reqwest::header::HeaderValue::from_static(
                "attachment; filename*=UTF-8''My%20Airport.yaml; filename=fallback.yaml",
            ),
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/sub.yaml").as_deref(),
            Some("My Airport.yaml")
        );

        headers.insert(
            CONTENT_DISPOSITION,
            reqwest::header::HeaderValue::from_static(
                r#"attachment; FileName="My; \"Work\".yaml""#,
            ),
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/sub.yaml").as_deref(),
            Some(r#"My; "Work".yaml"#)
        );

        headers.insert(
            CONTENT_DISPOSITION,
            reqwest::header::HeaderValue::from_static(
                "attachment; filename*=UTF-8''%FF; filename=valid.yaml",
            ),
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/sub.yaml").as_deref(),
            Some("valid.yaml")
        );

        headers.clear();
        headers.insert(
            "profile-title",
            reqwest::header::HeaderValue::from_static("base64:VGVzdA=="),
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/sub.yaml").as_deref(),
            Some("Test")
        );

        headers.insert(
            "profile-title",
            reqwest::header::HeaderValue::from_static("base64:%%%"),
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/sub.yaml").as_deref(),
            Some("sub.yaml")
        );

        headers.clear();
        headers.insert(
            "profile-title",
            reqwest::header::HeaderValue::from_static("Raw Title"),
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/sub.yaml").as_deref(),
            Some("Raw Title")
        );

        headers.clear();
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/My%20Sub.yaml?token=value")
                .as_deref(),
            Some("My Sub.yaml")
        );
        assert_eq!(
            suggested_subscription_name(&headers, "https://example.com/"),
            None
        );
    }
}
