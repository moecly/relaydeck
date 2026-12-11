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
use relaydeck_protocol::{DaemonStatus, method};

#[derive(Debug, Parser)]
#[command(name = "relaydeck-tui", version, about = "RelayDeck terminal UI")]
struct Args {
    #[arg(long, env = "RELAYDECK_HOME")]
    home: Option<PathBuf>,
    #[arg(long, env = "RELAYDECK_SOCKET")]
    socket: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let paths = Paths::discover(args.home.as_deref())?;
    let client = Client::new(args.socket.unwrap_or(paths.socket_path));
    let mut terminal = setup_terminal()?;
    let result = run(&mut terminal, &client).await;
    restore_terminal(&mut terminal)?;
    result
}

async fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    client: &Client,
) -> anyhow::Result<()> {
    let mut status: Option<DaemonStatus> = None;
    let mut message = "r refresh · s start core · x stop core · l reload · q quit".to_string();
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
                .constraints([Constraint::Length(3), Constraint::Min(8), Constraint::Length(3)])
                .split(area);
            let title = Paragraph::new("RelayDeck")
                .style(Style::default().fg(Color::Cyan))
                .block(Block::default().borders(Borders::ALL));
            frame.render_widget(title, chunks[0]);
            let body = match &status {
                Some(status) => format!(
                    "daemon: {}  pid: {}\nuptime: {}s\ncore: {:?}  {}\nweb: {} {}\nprofiles: {}  active: {}\nsocket: {}",
                    status.daemon_version,
                    status.pid,
                    status.uptime_secs,
                    status.core.state,
                    status.core.message,
                    status.web.url,
                    status.web.enabled,
                    status.profile_count,
                    status.active_profile.as_deref().unwrap_or("-"),
                    status.socket_path,
                ),
                None => "connecting to daemon…".to_string(),
            };
            frame.render_widget(
                Paragraph::new(body).block(Block::default().borders(Borders::ALL).title("Status")),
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
                    message = "refreshed".to_string();
                }
                KeyCode::Char('s') => {
                    client
                        .call::<serde_json::Value, _>(method::CORE_START, &serde_json::json!({}))
                        .await
                        .context("start core")?;
                    status = Some(client.status().await?);
                    message = "core start requested".to_string();
                }
                KeyCode::Char('x') => {
                    client
                        .call::<serde_json::Value, _>(method::CORE_STOP, &serde_json::json!({}))
                        .await
                        .context("stop core")?;
                    status = Some(client.status().await?);
                    message = "core stop requested".to_string();
                }
                KeyCode::Char('l') => {
                    client
                        .call::<serde_json::Value, _>(method::CORE_RELOAD, &serde_json::json!({}))
                        .await
                        .context("reload core")?;
                    status = Some(client.status().await?);
                    message = "core reload requested".to_string();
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
