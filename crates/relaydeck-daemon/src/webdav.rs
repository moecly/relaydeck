use relaydeck_protocol::{
    ApiError, ApiResult, BackupEnvelope, WebDavBackupRequest, WebDavConfig, WebDavRestoreRequest,
};
use reqwest::Client;

use crate::Daemon;
use crate::backup_crypto::{decrypt_bundle, encrypt_bundle};

const BACKUP_FILE: &str = "relaydeck-backup.json";

impl Daemon {
    pub async fn update_webdav(&self, mut incoming: WebDavConfig) -> ApiResult<WebDavConfig> {
        let mut config = self.config.write().await;
        if incoming.password == "***redacted***" {
            incoming.password = config.webdav.password.clone();
        }
        if incoming.backup_passphrase == "***redacted***" {
            incoming.backup_passphrase = config.webdav.backup_passphrase.clone();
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
        let envelope = encrypt_bundle(
            &bundle,
            &config.webdav.backup_passphrase,
            config.webdav.backup_kdf_iterations,
        )?;
        let body = serde_json::to_vec_pretty(&envelope)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        if request.dry_run {
            return Ok(serde_json::json!({
                "dry_run": true,
                "url": url,
                "bytes": body.len(),
                "encrypted": true,
                "kdf": envelope.kdf,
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
        let envelope: BackupEnvelope = response
            .json()
            .await
            .map_err(|error| ApiError::bad_request(format!("invalid backup bundle: {error}")))?;
        let encrypted = matches!(envelope, BackupEnvelope::Encrypted(_));
        let mut bundle = match envelope {
            BackupEnvelope::Legacy(bundle) => *bundle,
            BackupEnvelope::Encrypted(envelope) => {
                decrypt_bundle(&envelope, &config.webdav.backup_passphrase)?
            }
        };
        let previous = self.raw_config().await;
        let previous_bundle = self
            .store
            .backup_bundle(&previous)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let previous_profile_files = self
            .store
            .profile_files()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let previous_core_running =
            self.core_status().await.state == relaydeck_protocol::CoreState::Running;
        bundle.config = preserve_local_secrets(bundle.config, &previous);
        self.store
            .restore_bundle(&bundle)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let restored = self
            .store
            .load()
            .map_err(|error| ApiError::internal(error.to_string()))?;
        *self.config.write().await = restored.clone();
        if let Err(error) = self
            .apply_restored_config(&restored, &previous, previous_core_running)
            .await
        {
            if let Err(rollback) = self.store.restore_bundle(&previous_bundle) {
                tracing::error!(
                    %rollback,
                    "failed to restore previous config files after WebDAV apply failure"
                );
            }
            match self.store.profile_files() {
                Ok(files) => {
                    for file in files {
                        if !previous_profile_files.contains(&file)
                            && let Err(rollback) = self.store.delete_profile(&file)
                        {
                            tracing::error!(
                                %rollback,
                                path = %file,
                                "failed to remove profile introduced by failed WebDAV restore"
                            );
                        }
                    }
                }
                Err(rollback) => {
                    tracing::error!(
                        %rollback,
                        "failed to list profiles after WebDAV restore rollback"
                    );
                }
            }
            *self.config.write().await = previous.clone();
            if let Err(restore_error) = self
                .apply_restored_config(&previous, &restored, previous_core_running)
                .await
            {
                tracing::error!(%restore_error, "failed to re-apply previous config after WebDAV failure");
            }
            self.set_system_proxy_state(false, Some(error.message.clone()))
                .await;
            self.set_tun_state(false, Some(error.message.clone())).await;
            return Err(error);
        }
        self.set_system_proxy_state(true, None).await;
        self.set_tun_state(true, None).await;
        self.emit("webdav.restore", serde_json::json!({"url": url}));
        self.request_backup();
        Ok(serde_json::json!({"ok": true, "url": url, "encrypted": encrypted}))
    }

    async fn apply_restored_config(
        &self,
        restored: &relaydeck_protocol::AppConfig,
        previous: &relaydeck_protocol::AppConfig,
        previous_core_running: bool,
    ) -> ApiResult<()> {
        let core_kind_changed = restored.core.kind != previous.core.kind;
        if core_kind_changed {
            self.replace_engine(restored.core.kind).await;
            if previous_core_running {
                self.start_core().await?;
                if !restored.tun.enabled && previous.tun.enabled {
                    self.call_helper(relaydeck_helper::HelperRequest::Tun {
                        enabled: false,
                        config: restored.tun.clone(),
                    })
                    .await?;
                }
            } else if previous.tun.enabled && !restored.tun.enabled {
                self.call_helper(relaydeck_helper::HelperRequest::Tun {
                    enabled: false,
                    config: restored.tun.clone(),
                })
                .await?;
            }
        } else if previous_core_running {
            self.apply_runtime_config().await?;
            if restored.tun.enabled || previous.tun.enabled {
                self.call_helper(relaydeck_helper::HelperRequest::Tun {
                    enabled: restored.tun.enabled,
                    config: restored.tun.clone(),
                })
                .await?;
            }
        } else if previous.tun.enabled && !restored.tun.enabled {
            self.call_helper(relaydeck_helper::HelperRequest::Tun {
                enabled: false,
                config: restored.tun.clone(),
            })
            .await?;
        }
        if restored.system_proxy.enabled || previous.system_proxy.enabled {
            self.apply_system_proxy_config(&restored.system_proxy)
                .await?;
        }
        Ok(())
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

fn preserve_local_secrets(
    mut restored: relaydeck_protocol::AppConfig,
    previous: &relaydeck_protocol::AppConfig,
) -> relaydeck_protocol::AppConfig {
    restored.core.api_secret = previous.core.api_secret.clone();
    restored.webdav.password = previous.webdav.password.clone();
    restored.webdav.backup_passphrase = previous.webdav.backup_passphrase.clone();
    restored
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
    fn restore_keeps_local_control_plane_secrets() {
        let mut previous = relaydeck_protocol::AppConfig::default();
        previous.core.api_secret = "local-api".into();
        previous.webdav.password = "local_dav_password".into();
        previous.webdav.backup_passphrase = "local_backup_passphrase".into();
        let mut restored = relaydeck_protocol::AppConfig::default();
        restored.core.api_secret = "remote-api".into();
        restored.webdav.password = "***redacted***".into();
        restored.webdav.backup_passphrase = "***redacted***".into();
        let merged = preserve_local_secrets(restored, &previous);
        assert_eq!(merged.core.api_secret, "local-api");
        assert_eq!(merged.webdav.password, "local_dav_password");
        assert_eq!(merged.webdav.backup_passphrase, "local_backup_passphrase");
    }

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
