use relaydeck_protocol::{
    ApiError, ApiResult, BackupBundle, WebDavBackupRequest, WebDavConfig, WebDavRestoreRequest,
};
use reqwest::Client;

use crate::Daemon;

const BACKUP_FILE: &str = "relaydeck-backup.json";

impl Daemon {
    pub async fn update_webdav(&self, mut incoming: WebDavConfig) -> ApiResult<WebDavConfig> {
        let mut config = self.config.write().await;
        if incoming.password == "***redacted***" {
            incoming.password = config.webdav.password.clone();
        }
        config.webdav = incoming.clone();
        self.store
            .save(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        self.emit(
            "webdav.updated",
            serde_json::json!({"enabled": incoming.enabled}),
        );
        Ok(incoming)
    }

    pub async fn webdav_backup(
        &self,
        request: WebDavBackupRequest,
    ) -> ApiResult<serde_json::Value> {
        let config = self.config.read().await.clone();
        if !config.webdav.enabled {
            return Err(ApiError::bad_request("WebDAV is disabled"));
        }
        let url = remote_url(&config.webdav)?;
        let bundle = self
            .store
            .backup_bundle(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let body = serde_json::to_vec_pretty(&bundle)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        if request.dry_run {
            return Ok(serde_json::json!({
                "dry_run": true,
                "url": url,
                "bytes": body.len(),
            }));
        }
        let response = self
            .webdav_request(reqwest::Method::PUT, &url, &config.webdav)
            .await?
            .body(body)
            .send()
            .await
            .map_err(webdav_error)?;
        if !response.status().is_success() {
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Unavailable,
                format!("WebDAV backup returned HTTP {}", response.status()),
            ));
        }
        self.emit("webdav.backup", serde_json::json!({"url": url}));
        Ok(serde_json::json!({"ok": true, "url": url}))
    }

    pub async fn webdav_restore(
        &self,
        request: WebDavRestoreRequest,
    ) -> ApiResult<serde_json::Value> {
        let config = self.config.read().await.clone();
        if !config.webdav.enabled {
            return Err(ApiError::bad_request("WebDAV is disabled"));
        }
        let url = remote_url(&config.webdav)?;
        if request.dry_run {
            return Ok(serde_json::json!({"dry_run": true, "url": url}));
        }
        let response = self
            .webdav_request(reqwest::Method::GET, &url, &config.webdav)
            .await?
            .send()
            .await
            .map_err(webdav_error)?;
        if !response.status().is_success() {
            return Err(ApiError::new(
                relaydeck_protocol::ErrorCode::Unavailable,
                format!("WebDAV restore returned HTTP {}", response.status()),
            ));
        }
        let bundle: BackupBundle = response
            .json()
            .await
            .map_err(|error| ApiError::bad_request(format!("invalid backup bundle: {error}")))?;
        self.store
            .restore_bundle(&bundle)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let restored = self
            .store
            .load()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        *self.config.write().await = restored;
        self.emit("webdav.restore", serde_json::json!({"url": url}));
        Ok(serde_json::json!({"ok": true, "url": url}))
    }

    async fn webdav_request(
        &self,
        method: reqwest::Method,
        url: &str,
        config: &WebDavConfig,
    ) -> ApiResult<reqwest::RequestBuilder> {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let mut request = client.request(method, url);
        if !config.username.is_empty() {
            request = request.basic_auth(&config.username, Some(&config.password));
        }
        Ok(request)
    }
}

fn remote_url(config: &WebDavConfig) -> ApiResult<String> {
    if config.url.trim().is_empty() {
        return Err(ApiError::bad_request("WebDAV URL is empty"));
    }
    let base = config.url.trim_end_matches('/');
    let directory = config.remote_dir.trim_matches('/');
    Ok(if directory.is_empty() {
        format!("{base}/{BACKUP_FILE}")
    } else {
        format!("{base}/{directory}/{BACKUP_FILE}")
    })
}

fn webdav_error(error: reqwest::Error) -> ApiError {
    ApiError::new(
        relaydeck_protocol::ErrorCode::Unavailable,
        format!("WebDAV request failed: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_url_joins_without_double_slashes() {
        let config = WebDavConfig {
            url: "https://dav.example/root/".into(),
            remote_dir: "/relaydeck/".into(),
            ..WebDavConfig::default()
        };
        assert_eq!(
            remote_url(&config).expect("webdav URL should be valid"),
            "https://dav.example/root/relaydeck/relaydeck-backup.json"
        );
    }
}
