use std::path::PathBuf;

use anyhow::Context;
use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::{Shell, generate};
use relaydeck_client::Client;
use relaydeck_config::{ConfigStore, Paths};
use relaydeck_daemon::MihomoServiceOptions;
use relaydeck_helper::{HelperClient, HelperRequest};
use relaydeck_protocol::{
    AppConfig, ConfigUpdateResult, CoreInstallRequest, CoreRollbackRequest, CoreStatus,
    CoreUpdateStatus, DaemonStatus, GeoStatus, GeoUpdateResult, ProfileCreateRequest,
    ProfileImportRequest, ProfileImportResult, ProfileKind, ProfileUpdateRequest, RenderRequest,
    RenderResult, Rule, RulesUpdateRequest, RuntimeCloseResult, RuntimeConnections,
    RuntimeDelayRequest, RuntimeDelayResult, RuntimeHealth, RuntimeMode,
    RuntimeProviderRefreshRequest, RuntimeProviders, RuntimeProxies, RuntimeSelectRequest,
    RuntimeSelectionResult, SystemProxyUpdateRequest, TunPermissionStatus, TunUpdateRequest,
    UpdateStatus, WebDavBackupRequest, WebDavRestoreRequest, method,
};
use serde_json::Value;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "relaydeck", version, about = "RelayDeck control CLI")]
struct Cli {
    #[arg(long, env = "RELAYDECK_HOME", global = true)]
    home: Option<PathBuf>,

    #[arg(long, env = "RELAYDECK_SOCKET", global = true)]
    socket: Option<PathBuf>,

    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the daemon in the foreground.
    Daemon(DaemonArgs),
    Ping,
    Status,
    Config(ConfigArgs),
    Profile(ProfileArgs),
    Subscription(SubscriptionArgs),
    Rules(RulesArgs),
    Core(CoreArgs),
    Runtime(RuntimeArgs),
    Tun(TunArgs),
    Proxy(ToggleArgs),
    Geo(GeoArgs),
    Webdav(WebdavArgs),
    Update(UpdateArgs),
    Helper,
    Service(ServiceArgs),
    Web(WebArgs),
    /// Generate a shell completion script.
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
}

#[derive(Debug, Args)]
struct DaemonArgs {
    #[arg(long)]
    web_dist: Option<PathBuf>,

    /// Let this systemd user unit own the mihomo process.
    #[arg(long, env = "RELAYDECK_CORE_SERVICE", requires = "core_service_binary")]
    core_service: Option<String>,

    /// mihomo binary executed by the core service unit.
    #[arg(long, env = "RELAYDECK_CORE_SERVICE_BINARY", requires = "core_service")]
    core_service_binary: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ConfigArgs {
    #[command(subcommand)]
    command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    Get,
    Render {
        #[arg(long)]
        profile: Option<String>,
    },
    Set {
        #[arg(long)]
        mixed_port: Option<u16>,
        #[arg(long)]
        socks_port: Option<u16>,
        #[arg(long)]
        http_port: Option<u16>,
        #[arg(long)]
        allow_lan: Option<bool>,
        #[arg(long)]
        mode: Option<String>,
        #[arg(long)]
        log_level: Option<String>,
        #[arg(long)]
        ipv6: Option<bool>,
        #[arg(long)]
        unified_delay: Option<bool>,
        #[arg(long)]
        dns_enabled: Option<bool>,
        #[arg(long)]
        dns_listen: Option<String>,
        #[arg(long)]
        dns_mode: Option<String>,
        #[arg(long)]
        dns_nameserver: Option<String>,
        #[arg(long)]
        geo_enabled: Option<bool>,
    },
}

#[derive(Debug, Args)]
struct ProfileArgs {
    #[command(subcommand)]
    command: ProfileCommand,
}

#[derive(Debug, Subcommand)]
enum ProfileCommand {
    List,
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        content_file: Option<PathBuf>,
        #[arg(long)]
        interval: Option<u64>,
    },
    Select {
        id: String,
    },
    Delete {
        id: String,
    },
    Content {
        id: String,
    },
    SetContent {
        id: String,
        #[arg(long)]
        file: PathBuf,
    },
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        interval: Option<u64>,
        #[arg(long)]
        auto_update: Option<bool>,
    },
    Import {
        url: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        interval: Option<u64>,
        #[arg(long)]
        no_select: bool,
        #[arg(long)]
        start: bool,
    },
}

#[derive(Debug, Args)]
struct SubscriptionArgs {
    #[command(subcommand)]
    command: SubscriptionCommand,
}

#[derive(Debug, Subcommand)]
enum SubscriptionCommand {
    Update {
        id: Option<String>,
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Args)]
struct RulesArgs {
    #[command(subcommand)]
    command: RulesCommand,
}

#[derive(Debug, Subcommand)]
enum RulesCommand {
    List,
    Set {
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Args)]
struct CoreArgs {
    #[command(subcommand)]
    command: CoreCommand,
}

#[derive(Debug, Args)]
struct RuntimeArgs {
    #[command(subcommand)]
    command: RuntimeCommand,
}

#[derive(Debug, Subcommand)]
enum RuntimeCommand {
    Health,
    Version,
    Proxies,
    Select {
        group: String,
        name: String,
    },
    Mode {
        #[arg(long)]
        set: Option<String>,
    },
    Connections,
    Close {
        id: Option<String>,
    },
    Delay {
        name: String,
        #[arg(long)]
        group: bool,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        timeout: Option<u64>,
    },
    Providers,
    RefreshProvider {
        kind: String,
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum CoreCommand {
    Start,
    Stop,
    Reload,
    Status,
    Check,
    UpdateStatus,
    Install {
        version: Option<String>,
        #[arg(long)]
        force: bool,
    },
    Rollback {
        version: Option<String>,
    },
}

#[derive(Debug, Args)]
struct ToggleArgs {
    #[command(subcommand)]
    command: ToggleCommand,
}

#[derive(Debug, Subcommand)]
enum ToggleCommand {
    On,
    Off,
    Status,
}

#[derive(Debug, Args)]
struct TunArgs {
    #[command(subcommand)]
    command: TunCommand,
}

#[derive(Debug, Subcommand)]
enum TunCommand {
    On,
    Off,
    Status,
    Authorize {
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Debug, Args)]
struct GeoArgs {
    #[command(subcommand)]
    command: GeoCommand,
}

#[derive(Debug, Subcommand)]
enum GeoCommand {
    Status,
    Update,
    Rollback,
}

#[derive(Debug, Args)]
struct WebdavArgs {
    #[command(subcommand)]
    command: WebdavCommand,
}

#[derive(Debug, Subcommand)]
enum WebdavCommand {
    Status,
    Backup {
        #[arg(long)]
        dry_run: bool,
    },
    Restore {
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Args)]
struct UpdateArgs {
    #[command(subcommand)]
    command: UpdateCommand,
}

#[derive(Debug, Subcommand)]
enum UpdateCommand {
    Status,
    Check,
    Apply,
    Install,
    Rollback,
}

#[derive(Debug, Args)]
struct ServiceArgs {
    #[command(subcommand)]
    command: ServiceCommand,
}

#[derive(Debug, Subcommand)]
enum ServiceCommand {
    Install,
    Status,
    Uninstall,
}

#[derive(Debug, Args)]
struct WebArgs {
    #[command(subcommand)]
    command: WebCommand,
}

#[derive(Debug, Subcommand)]
enum WebCommand {
    Token,
    Url,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .init();
    let cli = Cli::parse();
    if let Command::Completions { shell } = &cli.command {
        let mut command = Cli::command();
        generate(*shell, &mut command, "relaydeck", &mut std::io::stdout());
        return Ok(());
    }
    let paths = Paths::discover(cli.home.as_deref())?;
    let socket = cli.socket.unwrap_or_else(|| paths.socket_path.clone());
    let client = Client::new(socket);
    match cli.command {
        Command::Daemon(args) => {
            let web_dist = args.web_dist.or_else(|| {
                let candidate = PathBuf::from("apps/web/dist");
                candidate.exists().then_some(candidate)
            });
            let core_service = match (args.core_service, args.core_service_binary) {
                (Some(unit), Some(binary)) => Some(MihomoServiceOptions { unit, binary }),
                (None, None) => None,
                _ => unreachable!("clap requires both core service arguments"),
            };
            relaydeck_daemon::run(relaydeck_daemon::RunOptions {
                paths,
                web_dist,
                core_service,
            })
            .await?;
        }
        Command::Ping => {
            let ping = client.ping().await?;
            print_json(cli.json, &ping)?;
        }
        Command::Status => {
            let status = client.status().await?;
            print_status(cli.json, &status)?;
        }
        Command::Config(args) => match args.command {
            ConfigCommand::Get => {
                let config: AppConfig = client.call(method::CONFIG_GET, &Value::Null).await?;
                print_json(cli.json, &config)?;
            }
            ConfigCommand::Render { profile } => {
                let rendered: RenderResult = client
                    .call(
                        method::CONFIG_RENDER,
                        &RenderRequest {
                            profile_id: profile,
                            include_content: true,
                        },
                    )
                    .await?;
                print_json(cli.json, &rendered)?;
            }
            ConfigCommand::Set {
                mixed_port,
                socks_port,
                http_port,
                allow_lan,
                mode,
                log_level,
                ipv6,
                unified_delay,
                dns_enabled,
                dns_listen,
                dns_mode,
                dns_nameserver,
                geo_enabled,
            } => {
                if mixed_port.is_none()
                    && socks_port.is_none()
                    && http_port.is_none()
                    && allow_lan.is_none()
                    && mode.is_none()
                    && log_level.is_none()
                    && ipv6.is_none()
                    && unified_delay.is_none()
                    && dns_enabled.is_none()
                    && dns_listen.is_none()
                    && dns_mode.is_none()
                    && dns_nameserver.is_none()
                    && geo_enabled.is_none()
                {
                    anyhow::bail!("config set requires at least one field flag");
                }
                let mut config: AppConfig = client.call(method::CONFIG_GET, &Value::Null).await?;
                if let Some(value) = mixed_port {
                    config.network.mixed_port = value;
                }
                if let Some(value) = socks_port {
                    config.network.socks_port = value;
                }
                if let Some(value) = http_port {
                    config.network.http_port = value;
                }
                if let Some(value) = allow_lan {
                    config.network.allow_lan = value;
                }
                if let Some(value) = mode {
                    config.network.mode = value;
                }
                if let Some(value) = log_level {
                    config.network.log_level = value;
                }
                if let Some(value) = ipv6 {
                    config.network.ipv6 = value;
                }
                if let Some(value) = unified_delay {
                    config.network.unified_delay = value;
                }
                if let Some(value) = dns_enabled {
                    config.dns.enabled = value;
                }
                if let Some(value) = dns_listen {
                    config.dns.listen = value;
                }
                if let Some(value) = dns_mode {
                    config.dns.enhanced_mode = value;
                }
                if let Some(value) = dns_nameserver {
                    config.dns.nameserver = value
                        .split(',')
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                if let Some(value) = geo_enabled {
                    config.geo.enabled = value;
                }
                let result: ConfigUpdateResult =
                    client.call(method::CONFIG_UPDATE, &config).await?;
                if cli.json {
                    print_json(true, &result)?;
                } else {
                    println!(
                        "configuration saved; applied: {}; restart required: {}",
                        if result.applied.is_empty() {
                            "-".to_string()
                        } else {
                            result.applied.join(", ")
                        },
                        if result.restart_required.is_empty() {
                            "-".to_string()
                        } else {
                            result.restart_required.join(", ")
                        }
                    );
                }
            }
        },
        Command::Profile(args) => handle_profile(&client, cli.json, args).await?,
        Command::Subscription(args) => handle_subscription(&client, cli.json, args).await?,
        Command::Rules(args) => handle_rules(&client, cli.json, args).await?,
        Command::Core(args) => handle_core(&client, cli.json, args).await?,
        Command::Runtime(args) => handle_runtime(&client, cli.json, args).await?,
        Command::Tun(args) => handle_tun(&client, cli.json, args).await?,
        Command::Proxy(args) => handle_proxy(&client, cli.json, args).await?,
        Command::Geo(args) => handle_geo(&client, cli.json, args).await?,
        Command::Webdav(args) => handle_webdav(&client, cli.json, args).await?,
        Command::Update(args) => handle_update(&client, cli.json, args).await?,
        Command::Helper => {
            let helper = relaydeck_helper::HelperClient::new(&paths.helper_socket)
                .call(&HelperRequest::Status)
                .await
                .map_err(|error| anyhow::anyhow!(error))?;
            print_json(cli.json, &helper)?;
        }
        Command::Service(args) => handle_service(&paths, cli.json, args).await?,
        Command::Web(args) => {
            let store = ConfigStore::new(paths.clone());
            let config = store.load_or_create()?;
            let url = format!("http://{}:{}", config.web.bind, config.web.port);
            let bootstrap_url = format!("{url}/#token={}", fragment_encode(&config.web.token));
            match args.command {
                WebCommand::Token => {
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "token": config.web.token,
                                "url": url,
                                "bootstrap_url": bootstrap_url,
                            }))?
                        );
                    } else {
                        println!("URL:   {url}");
                        println!("Token: {}", config.web.token);
                        println!("Login: {bootstrap_url}");
                    }
                }
                WebCommand::Url => println!("{bootstrap_url}"),
            }
        }
        Command::Completions { .. } => unreachable!("completions handled before daemon paths"),
    }
    Ok(())
}

async fn handle_profile(client: &Client, json: bool, args: ProfileArgs) -> anyhow::Result<()> {
    match args.command {
        ProfileCommand::List => {
            let profiles: Value = client.call(method::PROFILES_LIST, &Value::Null).await?;
            print_json(json, &profiles)?;
        }
        ProfileCommand::Create {
            name,
            url,
            content_file,
            interval,
        } => {
            let content = content_file
                .as_deref()
                .map(std::fs::read_to_string)
                .transpose()?;
            let profile = client
                .call::<Value, _>(
                    method::PROFILE_CREATE,
                    &ProfileCreateRequest {
                        name,
                        kind: if url.is_some() {
                            ProfileKind::Subscription
                        } else {
                            ProfileKind::Local
                        },
                        url,
                        content,
                        interval_minutes: interval,
                    },
                )
                .await?;
            print_json(json, &profile)?;
        }
        ProfileCommand::Select { id } => {
            client
                .call::<Value, _>(method::PROFILE_SELECT, &serde_json::json!({"id": id}))
                .await?;
            println!("selected {id}");
        }
        ProfileCommand::Delete { id } => {
            client
                .call::<Value, _>(method::PROFILE_DELETE, &serde_json::json!({"id": id}))
                .await?;
            println!("deleted {id}");
        }
        ProfileCommand::Content { id } => {
            let content: Value = client
                .call(method::PROFILE_CONTENT_GET, &serde_json::json!({"id": id}))
                .await?;
            print_json(json, &content)?;
        }
        ProfileCommand::SetContent { id, file } => {
            let content = std::fs::read_to_string(file)?;
            let result: Value = client
                .call(
                    method::PROFILE_CONTENT_UPDATE,
                    &serde_json::json!({"id": id, "content": content}),
                )
                .await?;
            print_json(json, &result)?;
        }
        ProfileCommand::Update {
            id,
            name,
            url,
            interval,
            auto_update,
        } => {
            if name.is_none() && url.is_none() && interval.is_none() && auto_update.is_none() {
                anyhow::bail!("profile update requires at least one field flag");
            }
            let profile: Value = client
                .call(
                    method::PROFILE_UPDATE,
                    &ProfileUpdateRequest {
                        id,
                        name,
                        url,
                        interval_minutes: interval,
                        auto_update,
                    },
                )
                .await?;
            print_json(json, &profile)?;
        }
        ProfileCommand::Import {
            url,
            name,
            interval,
            no_select,
            start,
        } => {
            let result: ProfileImportResult = client
                .call(
                    method::PROFILE_IMPORT,
                    &ProfileImportRequest {
                        name,
                        url,
                        interval_minutes: interval,
                        select: !no_select,
                        start_core: start,
                    },
                )
                .await?;
            if json {
                print_json(true, &result)?;
            } else {
                println!(
                    "imported {} ({} bytes){}",
                    result.profile.name,
                    result.update.bytes,
                    if result.selected { "; selected" } else { "" }
                );
                if result.core_started {
                    println!("core started");
                }
                for warning in &result.warnings {
                    println!("warning: {warning}");
                }
            }
        }
    }
    Ok(())
}

async fn handle_subscription(
    client: &Client,
    json: bool,
    args: SubscriptionArgs,
) -> anyhow::Result<()> {
    match args.command {
        SubscriptionCommand::Update { id, all } => {
            if all || id.is_none() {
                let result: Value = client
                    .call(method::SUBSCRIPTION_UPDATE_ALL, &Value::Null)
                    .await?;
                print_json(json, &result)?;
            } else if let Some(id) = id {
                let result: Value = client
                    .call(method::SUBSCRIPTION_UPDATE, &serde_json::json!({"id": id}))
                    .await?;
                print_json(json, &result)?;
            }
        }
    }
    Ok(())
}

async fn handle_rules(client: &Client, json: bool, args: RulesArgs) -> anyhow::Result<()> {
    match args.command {
        RulesCommand::List => {
            let rules: Value = client.call(method::RULES_GET, &Value::Null).await?;
            print_json(json, &rules)?;
        }
        RulesCommand::Set { file } => {
            let content = std::fs::read_to_string(file)?;
            let rules: Vec<Rule> = serde_yaml_ng::from_str(&content)
                .context("rules file must be a JSON or YAML array")?;
            let result: Value = client
                .call(method::RULES_UPDATE, &RulesUpdateRequest { rules })
                .await?;
            print_json(json, &result)?;
        }
    }
    Ok(())
}

async fn handle_core(client: &Client, json: bool, args: CoreArgs) -> anyhow::Result<()> {
    match args.command {
        CoreCommand::Start => print_core_status(client, json, method::CORE_START, "start").await?,
        CoreCommand::Stop => print_core_status(client, json, method::CORE_STOP, "stop").await?,
        CoreCommand::Reload => {
            print_core_status(client, json, method::CORE_RELOAD, "reload").await?
        }
        CoreCommand::Status => {
            print_core_status(client, json, method::CORE_STATUS, "status").await?
        }
        CoreCommand::Check => {
            let status: CoreUpdateStatus =
                client.call(method::CORE_UPDATE_CHECK, &Value::Null).await?;
            print_core_update(json, "check", &status)?;
        }
        CoreCommand::UpdateStatus => {
            let status: CoreUpdateStatus = client
                .call(method::CORE_UPDATE_STATUS, &Value::Null)
                .await?;
            print_core_update(json, "status", &status)?;
        }
        CoreCommand::Install { version, force } => {
            let status: CoreUpdateStatus = client
                .call(method::CORE_INSTALL, &CoreInstallRequest { version, force })
                .await?;
            print_core_update(json, "install", &status)?;
        }
        CoreCommand::Rollback { version } => {
            let status: CoreUpdateStatus = client
                .call(method::CORE_ROLLBACK, &CoreRollbackRequest { version })
                .await?;
            print_core_update(json, "rollback", &status)?;
        }
    }
    Ok(())
}

async fn print_core_status(
    client: &Client,
    json: bool,
    method: &str,
    label: &str,
) -> anyhow::Result<()> {
    let status: CoreStatus = client.call(method, &Value::Null).await?;
    if json {
        print_json(true, &status)?;
    } else {
        println!("{label}: {:?} {}", status.state, status.message);
    }
    Ok(())
}

fn print_core_update(json: bool, label: &str, status: &CoreUpdateStatus) -> anyhow::Result<()> {
    if json {
        return print_json(true, status);
    }
    println!(
        "{label}: {:?} source={} current={} available={}",
        status.state,
        status.source,
        status.current_version.as_deref().unwrap_or("-"),
        status.available_version.as_deref().unwrap_or("-")
    );
    if let Some(error) = &status.error {
        println!("error: {error}");
    }
    Ok(())
}

async fn handle_runtime(client: &Client, json: bool, args: RuntimeArgs) -> anyhow::Result<()> {
    match args.command {
        RuntimeCommand::Health => {
            let health: RuntimeHealth = client.call(method::RUNTIME_HEALTH, &Value::Null).await?;
            if json {
                print_json(true, &health)?;
            } else if health.ready {
                println!(
                    "controller ready: mode={} version={}",
                    health.mode.as_deref().unwrap_or("-"),
                    health.version.as_deref().unwrap_or("-")
                );
            } else {
                println!(
                    "controller unavailable: {}",
                    health.error.as_deref().unwrap_or("unknown error")
                );
            }
        }
        RuntimeCommand::Version => {
            let version: Value = client.call(method::RUNTIME_VERSION, &Value::Null).await?;
            print_json(json, &version)?;
        }
        RuntimeCommand::Proxies => {
            let proxies: RuntimeProxies =
                client.call(method::RUNTIME_PROXIES, &Value::Null).await?;
            if json {
                print_json(true, &proxies)?;
            } else {
                println!(
                    "mode: {}  version: {}",
                    proxies.mode,
                    proxies.version.as_deref().unwrap_or("-")
                );
                for group in &proxies.groups {
                    if group.hidden {
                        continue;
                    }
                    println!(
                        "\n{} [{}] -> {}",
                        group.name,
                        group.kind,
                        group.now.as_deref().unwrap_or("-")
                    );
                    for member in &group.members {
                        let delay = proxies
                            .nodes
                            .get(member)
                            .and_then(|node| {
                                node.history
                                    .iter()
                                    .rev()
                                    .find(|entry| entry.delay > 0)
                                    .map(|entry| entry.delay)
                            })
                            .map(|delay| format!("{delay} ms"))
                            .unwrap_or_else(|| "-".to_string());
                        let marker = if group.now.as_deref() == Some(member.as_str()) {
                            "*"
                        } else {
                            " "
                        };
                        println!("  {marker} {member}  {delay}");
                    }
                }
            }
        }
        RuntimeCommand::Select { group, name } => {
            let result: RuntimeSelectionResult = client
                .call(
                    method::RUNTIME_PROXY_SELECT,
                    &RuntimeSelectRequest {
                        group: group.clone(),
                        name: name.clone(),
                    },
                )
                .await?;
            if json {
                print_json(true, &result)?;
            } else {
                println!(
                    "selected {group} -> {name}{}{}",
                    result
                        .followed_group
                        .as_deref()
                        .map(|parent| format!("; followed parent {parent}"))
                        .unwrap_or_default(),
                    if result.closed_connections > 0 {
                        format!("; closed {} stale connections", result.closed_connections)
                    } else {
                        String::new()
                    }
                );
            }
        }
        RuntimeCommand::Mode { set } => {
            let mode: RuntimeMode = if let Some(mode) = set {
                client
                    .call(method::RUNTIME_MODE_SET, &RuntimeMode { mode })
                    .await?
            } else {
                client.call(method::RUNTIME_MODE_GET, &Value::Null).await?
            };
            if json {
                print_json(true, &mode)?;
            } else {
                println!("mode: {}", mode.mode);
            }
        }
        RuntimeCommand::Connections => {
            let connections: RuntimeConnections = client
                .call(method::RUNTIME_CONNECTIONS, &Value::Null)
                .await?;
            if json {
                print_json(true, &connections)?;
            } else {
                println!(
                    "{} connections  down={}  up={}",
                    connections.connections.len(),
                    connections.download_total,
                    connections.upload_total
                );
                for connection in &connections.connections {
                    println!(
                        "{} {} {} -> {}",
                        connection.id,
                        connection.metadata.network,
                        connection.metadata.host,
                        connection.chains.join(" -> ")
                    );
                }
            }
        }
        RuntimeCommand::Close { id } => {
            let result: RuntimeCloseResult = if let Some(id) = id {
                client
                    .call(
                        method::RUNTIME_CONNECTION_CLOSE,
                        &serde_json::json!({ "id": id }),
                    )
                    .await?
            } else {
                client
                    .call(method::RUNTIME_CONNECTIONS_CLOSE_ALL, &Value::Null)
                    .await?
            };
            if json {
                print_json(true, &result)?;
            } else {
                println!("closed {}", result.closed);
            }
        }
        RuntimeCommand::Delay {
            name,
            group,
            url,
            timeout,
        } => {
            let result: RuntimeDelayResult = client
                .call(
                    method::RUNTIME_DELAY,
                    &RuntimeDelayRequest {
                        name,
                        group,
                        url,
                        timeout_ms: timeout,
                    },
                )
                .await?;
            if json {
                print_json(true, &result)?;
            } else if let Some(error) = &result.error {
                println!("{}: failed: {error}", result.name);
            } else {
                println!("{}: {} ms", result.name, result.delay);
            }
            if let Some(error) = result.error {
                anyhow::bail!("delay test failed: {error}");
            }
        }
        RuntimeCommand::Providers => {
            let providers: RuntimeProviders =
                client.call(method::RUNTIME_PROVIDERS, &Value::Null).await?;
            if json {
                print_json(true, &providers)?;
            } else {
                for provider in providers.proxies.iter().chain(providers.rules.iter()) {
                    println!(
                        "{} {} [{}] items={} updated={}",
                        provider.kind,
                        provider.name,
                        provider.vehicle_type,
                        provider.item_count,
                        provider.updated_at.as_deref().unwrap_or("-")
                    );
                }
            }
        }
        RuntimeCommand::RefreshProvider { kind, name } => {
            let providers: RuntimeProviders = client
                .call(
                    method::RUNTIME_PROVIDER_REFRESH,
                    &RuntimeProviderRefreshRequest { kind, name },
                )
                .await?;
            print_json(json, &providers)?;
        }
    }
    Ok(())
}

async fn handle_tun(client: &Client, json: bool, args: TunArgs) -> anyhow::Result<()> {
    match args.command {
        TunCommand::Status => {
            let status: Value = client.call(method::TUN_GET, &Value::Null).await?;
            print_json(json, &status)?;
        }
        TunCommand::On => {
            let status: Value = client
                .call(
                    method::TUN_UPDATE,
                    &TunUpdateRequest {
                        enabled: true,
                        config: None,
                    },
                )
                .await?;
            print_json(json, &status)?;
        }
        TunCommand::Off => {
            let status: Value = client
                .call(
                    method::TUN_UPDATE,
                    &TunUpdateRequest {
                        enabled: false,
                        config: None,
                    },
                )
                .await?;
            print_json(json, &status)?;
        }
        TunCommand::Authorize { apply } => {
            let status: TunPermissionStatus = client
                .call(method::CORE_TUN_PERMISSION, &Value::Null)
                .await?;
            if json {
                print_json(true, &status)?;
            } else {
                println!("{}", status.message);
                if let Some(binary) = &status.binary {
                    println!("binary: {binary}");
                }
                if let Some(command) = &status.command {
                    println!("command: {command}");
                }
                println!(
                    "cap_net_admin={} cap_net_raw={} root={}",
                    status.cap_net_admin, status.cap_net_raw, status.root
                );
            }
            if apply {
                if status.root || (status.cap_net_admin && status.cap_net_raw) {
                    println!("TUN capabilities are already available");
                    return Ok(());
                }
                let Some(command) = status.command.as_deref() else {
                    anyhow::bail!(
                        "TUN capabilities are managed by the deployment; fix myRelayDeck.tun / security.wrappers.mihomo"
                    );
                };
                let binary = status
                    .binary
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("mihomo binary is not installed"))?;
                if !command.contains(binary) {
                    anyhow::bail!("refusing to apply an unexpected TUN command: {command}");
                }
                let exit = std::process::Command::new("sudo")
                    .args(["setcap", "cap_net_admin,cap_net_raw+ep", binary])
                    .status()
                    .context("failed to run sudo setcap")?;
                if !exit.success() {
                    anyhow::bail!("sudo setcap exited with {exit}");
                }
                let status: TunPermissionStatus = client
                    .call(method::CORE_TUN_PERMISSION, &Value::Null)
                    .await?;
                print_json(json, &status)?;
            }
        }
    }
    Ok(())
}

async fn handle_geo(client: &Client, json: bool, args: GeoArgs) -> anyhow::Result<()> {
    match args.command {
        GeoCommand::Status => {
            let status: GeoStatus = client.call(method::GEO_STATUS, &Value::Null).await?;
            print_geo(json, &status)?;
        }
        GeoCommand::Update => {
            let result: GeoUpdateResult = client.call(method::GEO_UPDATE, &Value::Null).await?;
            if json {
                print_json(true, &result)?;
            } else {
                println!("updated: {}", result.updated.join(", "));
                print_geo(false, &result.status)?;
            }
        }
        GeoCommand::Rollback => {
            let status: GeoStatus = client.call(method::GEO_ROLLBACK, &Value::Null).await?;
            print_geo(json, &status)?;
        }
    }
    Ok(())
}

fn print_geo(json: bool, status: &GeoStatus) -> anyhow::Result<()> {
    if json {
        return print_json(true, status);
    }
    println!(
        "enabled={} ready={} {}",
        status.enabled, status.all_present, status.message
    );
    for file in &status.files {
        println!(
            "  {} present={} size={} backup={}",
            file.name, file.present, file.size, file.backup
        );
    }
    Ok(())
}

async fn handle_proxy(client: &Client, json: bool, args: ToggleArgs) -> anyhow::Result<()> {
    match args.command {
        ToggleCommand::Status => {
            let status: Value = client.call(method::SYSTEM_PROXY_GET, &Value::Null).await?;
            print_json(json, &status)?;
        }
        ToggleCommand::On => {
            let status: Value = client
                .call(
                    method::SYSTEM_PROXY_UPDATE,
                    &SystemProxyUpdateRequest {
                        enabled: true,
                        config: None,
                    },
                )
                .await?;
            print_json(json, &status)?;
        }
        ToggleCommand::Off => {
            let status: Value = client
                .call(
                    method::SYSTEM_PROXY_UPDATE,
                    &SystemProxyUpdateRequest {
                        enabled: false,
                        config: None,
                    },
                )
                .await?;
            print_json(json, &status)?;
        }
    }
    Ok(())
}

async fn handle_webdav(client: &Client, json: bool, args: WebdavArgs) -> anyhow::Result<()> {
    match args.command {
        WebdavCommand::Status => {
            let status: Value = client.call(method::WEBDAV_GET, &Value::Null).await?;
            print_json(json, &status)?;
        }
        WebdavCommand::Backup { dry_run } => {
            let result: Value = client
                .call(method::WEBDAV_BACKUP, &WebDavBackupRequest { dry_run })
                .await?;
            print_json(json, &result)?;
        }
        WebdavCommand::Restore { dry_run } => {
            let result: Value = client
                .call(method::WEBDAV_RESTORE, &WebDavRestoreRequest { dry_run })
                .await?;
            print_json(json, &result)?;
        }
    }
    Ok(())
}

async fn handle_update(client: &Client, json: bool, args: UpdateArgs) -> anyhow::Result<()> {
    let (method, label) = match args.command {
        UpdateCommand::Status => (method::UPDATE_STATUS, "status"),
        UpdateCommand::Check => (method::UPDATE_CHECK, "check"),
        UpdateCommand::Apply => (method::UPDATE_APPLY, "apply"),
        UpdateCommand::Install => (method::UPDATE_INSTALL, "install"),
        UpdateCommand::Rollback => (method::UPDATE_ROLLBACK, "rollback"),
    };
    let status: UpdateStatus = client.call(method, &Value::Null).await?;
    if json {
        print_json(true, &status)?;
    } else {
        println!(
            "{label}: {:?} current={} available={}",
            status.state,
            status.current_version,
            status.available_version.unwrap_or_else(|| "-".to_string())
        );
    }
    Ok(())
}

async fn handle_service(paths: &Paths, json: bool, args: ServiceArgs) -> anyhow::Result<()> {
    let client = HelperClient::new(&paths.helper_socket);
    let request = match args.command {
        ServiceCommand::Install => {
            let binary = std::env::current_exe()?;
            HelperRequest::InstallUserService {
                binary: binary.display().to_string(),
                home: user_service_home(paths)?,
            }
        }
        ServiceCommand::Status => HelperRequest::ServiceStatus,
        ServiceCommand::Uninstall => HelperRequest::UninstallUserService,
    };
    let result = client.call(&request).await?;
    print_json(json, &result)?;
    Ok(())
}

fn user_service_home(paths: &Paths) -> anyhow::Result<Option<String>> {
    let default_config_dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config/relaydeck"));
    if default_config_dir.as_ref() == Some(&paths.config_dir) {
        return Ok(None);
    }
    if paths.config_dir.ends_with(".config/relaydeck") {
        let home = paths
            .config_dir
            .parent()
            .and_then(|config| config.parent())
            .ok_or_else(|| anyhow::anyhow!("cannot derive home from config directory"))?;
        return Ok(Some(home.display().to_string()));
    }
    anyhow::bail!(
        "cannot derive --home for service install from {}; use a HOME-style config path",
        paths.config_dir.display()
    )
}

fn print_json<T: serde::Serialize>(_json: bool, value: &T) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn fragment_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn print_status(json: bool, status: &DaemonStatus) -> anyhow::Result<()> {
    if json {
        return print_json(true, status);
    }
    println!("RelayDeck {} (pid {})", status.daemon_version, status.pid);
    println!("uptime: {}s", status.uptime_secs);
    println!("core:   {:?} {}", status.core.state, status.core.message);
    println!("socket: {}", status.socket_path);
    println!("web:    {} {}", status.web.url, status.web.enabled);
    println!(
        "profiles: {} active={}",
        status.profile_count,
        status.active_profile.as_deref().unwrap_or("-")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Cli, fragment_encode, user_service_home};
    use clap::CommandFactory;
    use relaydeck_config::Paths;
    use std::path::PathBuf;

    #[test]
    fn fragment_encoding_preserves_uuid_and_escapes_specials() {
        assert_eq!(
            fragment_encode("3fa85f64-5717-4562-b3fc-2c963f66afa6"),
            "3fa85f64-5717-4562-b3fc-2c963f66afa6"
        );
        assert_eq!(fragment_encode("a b#c"), "a%20b%23c");
    }

    #[test]
    fn service_install_derives_home_style_override() {
        let paths = Paths::from_dirs(
            PathBuf::from("/tmp/relaydeck-test-home/.config/relaydeck"),
            PathBuf::from("/tmp/relaydeck-test-home/.local/share/relaydeck"),
            PathBuf::from("/tmp/relaydeck-test-home/.local/state/relaydeck"),
            PathBuf::from("/tmp/relaydeck-test-home/.run/relaydeck"),
        );
        assert_eq!(
            user_service_home(&paths).expect("derive home"),
            Some("/tmp/relaydeck-test-home".to_string())
        );
    }

    #[test]
    fn completion_scripts_include_cli_commands() {
        for shell in [
            clap_complete::Shell::Bash,
            clap_complete::Shell::Fish,
            clap_complete::Shell::Zsh,
        ] {
            let mut output = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "relaydeck", &mut output);
            let output = String::from_utf8(output).expect("completion output is UTF-8");
            assert!(output.contains("relaydeck"));
            assert!(output.contains("completions"));
        }
    }
}
