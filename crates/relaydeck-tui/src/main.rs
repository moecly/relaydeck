use std::io;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::Parser;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Paragraph};
use relaydeck_client::Client;
use relaydeck_config::Paths;
use relaydeck_i18n::{I18n, Language};
use relaydeck_protocol::{DaemonStatus, RuntimeConnections, RuntimeMode, RuntimeProxies, method};

#[derive(Debug, Parser)]
#[command(name = "relaydeck-tui", version, about = "RelayDeck terminal UI")]
struct Args {
    #[arg(long, env = "RELAYDECK_HOME")]
    home: Option<PathBuf>,
    #[arg(long, env = "RELAYDECK_SOCKET")]
    socket: Option<PathBuf>,
    /// Interface language: en or zh-CN (default: en).
    #[arg(long, env = "RELAYDECK_LANG", value_name = "LANG")]
    lang: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let language = match args.lang.as_deref() {
        Some(value) => Language::parse(value)
            .ok_or_else(|| anyhow::anyhow!("unsupported language {value}; use en or zh-CN"))?,
        None => Language::from_env(),
    };
    let mut i18n = I18n::new(language);
    let paths = Paths::discover(args.home.as_deref())?;
    let client = Client::new(args.socket.unwrap_or(paths.socket_path));
    let mut terminal = setup_terminal()?;
    let result = run(&mut terminal, &client, &mut i18n).await;
    restore_terminal(&mut terminal)?;
    result
}

async fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    client: &Client,
    i18n: &mut I18n,
) -> anyhow::Result<()> {
    let mut status: Option<DaemonStatus> = None;
    let mut runtime: Option<RuntimeProxies> = None;
    let mut message = i18n
        .text(
            "r refresh · s start · x stop · l reload · m mode · g proxies · c connections · L language · q quit",
            "r 刷新 · s 启动 · x 停止 · l 重载 · m 模式 · g 代理组 · c 连接 · L 语言 · q 退出",
        )
        .to_string();
    loop {
        if status.is_none() {
            match client.status().await {
                Ok(next) => status = Some(next),
                Err(error) => message = error.to_string(),
            }
        }
        terminal.draw(|frame| {
            let area = frame.area();
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(8),
                    Constraint::Length(3),
                ])
                .split(area);
            let title = Paragraph::new("RelayDeck")
                .style(Style::default().fg(Color::Cyan))
                .block(Block::default().borders(Borders::ALL));
            frame.render_widget(title, chunks[0]);
            let body = match &status {
                Some(status) => {
                    let mut body = format!(
                        "{} {}  {} {}\n{} {}s\n{} {:?}  {}\n{} {} {}\n{} {}  {}={}\n{} {}\n",
                        i18n.text("daemon:", "daemon："),
                        status.daemon_version,
                        i18n.text("pid:", "pid："),
                        status.pid,
                        i18n.text("uptime:", "运行时长："),
                        status.uptime_secs,
                        i18n.text("core:", "内核："),
                        status.core.state,
                        status.core.message,
                        i18n.text("web:", "Web："),
                        status.web.url,
                        status.web.enabled,
                        i18n.text("profiles:", "Profiles："),
                        status.profile_count,
                        i18n.text("active", "当前"),
                        status.active_profile.as_deref().unwrap_or("-"),
                        i18n.text("socket:", "套接字："),
                        status.socket_path,
                    );
                    if let Some(runtime) = &runtime {
                        body.push_str(&format!(
                            "\n{} {}  {} {}\n",
                            i18n.text("mihomo:", "mihomo："),
                            runtime.version.as_deref().unwrap_or("-"),
                            i18n.text("mode:", "模式："),
                            runtime.mode
                        ));
                        for group in runtime.groups.iter().filter(|group| !group.hidden).take(8) {
                            body.push_str(&format!(
                                "  {} [{}] -> {}\n",
                                group.name,
                                group.kind,
                                group.now.as_deref().unwrap_or("-")
                            ));
                        }
                    } else {
                        body.push_str(i18n.text(
                            "\nruntime: unavailable (fake core or core stopped)\n",
                            "\n运行时：不可用（fake core 或内核已停止）\n",
                        ));
                    }
                    body
                }
                None => i18n
                    .text("connecting to daemon…", "正在连接 daemon…")
                    .to_string(),
            };
            frame.render_widget(
                Paragraph::new(body).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(i18n.text("Status", "状态")),
                ),
                chunks[1],
            );
            frame.render_widget(
                Paragraph::new(message.clone()).block(Block::default().borders(Borders::ALL)),
                chunks[2],
            );
        })?;

        if event::poll(Duration::from_millis(200))?
            && let Event::Key(key) = event::read()?
        {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                KeyCode::Char('r') => {
                    status = Some(client.status().await?);
                    runtime = client
                        .call::<RuntimeProxies, _>(
                            method::RUNTIME_PROXIES,
                            &serde_json::Value::Null,
                        )
                        .await
                        .ok();
                    message = i18n.text("refreshed", "已刷新").to_string();
                }
                KeyCode::Char('s') => {
                    client
                        .call::<serde_json::Value, _>(method::CORE_START, &serde_json::json!({}))
                        .await
                        .with_context(|| i18n.text("start core", "启动内核"))?;
                    status = Some(client.status().await?);
                    message = i18n
                        .text("core start requested", "已请求启动内核")
                        .to_string();
                }
                KeyCode::Char('x') => {
                    client
                        .call::<serde_json::Value, _>(method::CORE_STOP, &serde_json::json!({}))
                        .await
                        .with_context(|| i18n.text("stop core", "停止内核"))?;
                    status = Some(client.status().await?);
                    message = i18n
                        .text("core stop requested", "已请求停止内核")
                        .to_string();
                }
                KeyCode::Char('l') => {
                    client
                        .call::<serde_json::Value, _>(method::CORE_RELOAD, &serde_json::json!({}))
                        .await
                        .with_context(|| i18n.text("reload core", "重载内核"))?;
                    status = Some(client.status().await?);
                    message = i18n
                        .text("core reload requested", "已请求重载内核")
                        .to_string();
                }
                KeyCode::Char('g') => {
                    runtime = client
                        .call::<RuntimeProxies, _>(
                            method::RUNTIME_PROXIES,
                            &serde_json::Value::Null,
                        )
                        .await
                        .ok();
                    message = if runtime.is_some() {
                        i18n.text("runtime proxies refreshed", "运行时代理已刷新")
                            .to_string()
                    } else {
                        i18n.text("runtime proxies unavailable", "运行时代理不可用")
                            .to_string()
                    };
                }
                KeyCode::Char('m') => {
                    let current = runtime
                        .as_ref()
                        .map(|runtime| runtime.mode.as_str())
                        .unwrap_or("rule");
                    let next = match current {
                        "rule" => "global",
                        "global" => "direct",
                        _ => "rule",
                    };
                    client
                        .call::<RuntimeMode, _>(
                            method::RUNTIME_MODE_SET,
                            &RuntimeMode {
                                mode: next.to_string(),
                            },
                        )
                        .await
                        .with_context(|| i18n.text("set runtime mode", "设置运行模式"))?;
                    if let Some(runtime) = &mut runtime {
                        runtime.mode = next.to_string();
                    }
                    message = i18n.render("runtime mode -> {}", "运行模式 -> {}", &[next]);
                }
                KeyCode::Char('c') => {
                    let connections: RuntimeConnections = client
                        .call(method::RUNTIME_CONNECTIONS, &serde_json::Value::Null)
                        .await
                        .with_context(|| i18n.text("read runtime connections", "读取运行时连接"))?;
                    message = i18n.render(
                        "connections: {}  down {}  up {}",
                        "连接：{}  下行 {}  上行 {}",
                        &[
                            &connections.connections.len().to_string(),
                            &connections.download_total.to_string(),
                            &connections.upload_total.to_string(),
                        ],
                    );
                }
                KeyCode::Char('L') => {
                    let language = i18n.toggle();
                    message = i18n.render(
                        "language: {}",
                        "语言：{}",
                        &[match language {
                            Language::English => "English",
                            Language::Chinese => "中文",
                        }],
                    );
                }
                _ => {}
            }
        }
    }
}

fn setup_terminal() -> anyhow::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    Terminal::new(CrosstermBackend::new(stdout)).map_err(Into::into)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> anyhow::Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}
