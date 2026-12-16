//! RelayDeck daemon: the only process that owns proxy state.

mod auth;
pub mod backup;
mod backup_crypto;
pub(crate) mod core_manager;
mod core_update;
mod geo;
mod ip_info;
pub(crate) mod package_update;
mod profile_import;
pub mod runtime;
pub mod server;
pub mod state;
pub mod subscriptions;
pub mod updates;
pub mod webdav;

use std::path::PathBuf;

use relaydeck_config::Paths;
pub use relaydeck_core::MihomoServiceOptions;

pub use state::Daemon;

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub paths: Paths,
    pub web_dist: Option<PathBuf>,
    pub core_service: Option<MihomoServiceOptions>,
}

pub async fn run(options: RunOptions) -> anyhow::Result<()> {
    let daemon =
        Daemon::load_with_core_service(options.paths, options.web_dist, options.core_service)
            .await?;
    daemon.start_pac_server().await?;
    daemon.start_auto().await;
    tokio::spawn(daemon.clone().run_scheduler());
    let daemon_for_signal = daemon.clone();
    tokio::select! {
        result = daemon.run_servers() => result?,
        _ = shutdown_signal() => {
            tracing::info!("shutdown signal received");
            daemon_for_signal.request_shutdown();
        }
    }
    daemon.shutdown().await;
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to install SIGTERM handler; falling back to Ctrl-C");
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
