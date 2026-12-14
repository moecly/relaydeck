use std::path::PathBuf;

use clap::Parser;
use relaydeck_config::Paths;
use relaydeck_daemon::{MihomoServiceOptions, RunOptions, run};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "relaydeckd",
    version,
    about = "RelayDeck headless proxy daemon"
)]
struct Args {
    /// Use an isolated home directory instead of XDG defaults.
    #[arg(long, env = "RELAYDECK_HOME")]
    home: Option<PathBuf>,

    /// Directory containing the built WebUI assets.
    #[arg(long, env = "RELAYDECK_WEB_DIST")]
    web_dist: Option<PathBuf>,

    /// Keep the process in the foreground (the default).
    #[arg(long, default_value_t = true)]
    foreground: bool,

    /// Let this systemd user unit own the mihomo process.
    #[arg(long, env = "RELAYDECK_CORE_SERVICE", requires = "core_service_binary")]
    core_service: Option<String>,

    /// mihomo binary executed by the core service unit.
    #[arg(long, env = "RELAYDECK_CORE_SERVICE_BINARY", requires = "core_service")]
    core_service_binary: Option<PathBuf>,

    /// Unwrapped mihomo binary used for config validation.
    #[arg(
        long,
        env = "RELAYDECK_CORE_SERVICE_VALIDATE_BINARY",
        requires = "core_service"
    )]
    core_service_validate_binary: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let args = Args::parse();
    let paths = Paths::discover(args.home.as_deref())?;
    let web_dist = args.web_dist.or_else(|| {
        let candidate = PathBuf::from("apps/web/dist");
        candidate.exists().then_some(candidate)
    });
    let core_service = match (args.core_service, args.core_service_binary) {
        (Some(unit), Some(binary)) => Some(MihomoServiceOptions {
            unit,
            binary,
            validate_binary: args.core_service_validate_binary,
        }),
        (None, None) => None,
        _ => unreachable!("clap requires both core service arguments"),
    };
    run(RunOptions {
        paths,
        web_dist,
        core_service,
    })
    .await
}
