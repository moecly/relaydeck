use std::path::PathBuf;

use clap::Parser;
use relaydeck_config::Paths;
use relaydeck_daemon::{RunOptions, run};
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
    run(RunOptions { paths, web_dist }).await
}
