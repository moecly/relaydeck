use std::path::PathBuf;

use clap::Parser;
use relaydeck_helper::serve;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "relaydeck-helper",
    version,
    about = "RelayDeck privileged helper"
)]
struct Args {
    #[arg(
        long,
        env = "RELAYDECK_HELPER_SOCKET",
        default_value = "/run/relaydeck-helper/helper.sock"
    )]
    socket: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();
    serve(&Args::parse().socket).await?;
    Ok(())
}
