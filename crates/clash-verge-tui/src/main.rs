mod app;
mod controller;
mod daemon;
mod model;
mod runtime_probe;
mod service;
mod ui;
mod view;
mod workspace;

use anyhow::Result;
use clap::Parser;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::time::Duration;

use crate::app::{App, AppCommand};
use crate::daemon::run_daemon;
use crate::service::{WorkerCommand, WorkerOutput, spawn_worker};
use crate::workspace::{WorkspaceMode, resolve_workspace};

#[derive(Parser)]
#[command(name = "clash-verge-rev-tui")]
#[command(about = "A lazygit-inspired TUI frontend for clash-verge-rev")]
struct Cli {
    #[arg(long, value_enum, default_value_t = WorkspaceMode::Auto)]
    workspace_mode: WorkspaceMode,
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[arg(long, hide = true)]
    daemon: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let workspace = resolve_workspace(cli.workspace_mode, cli.data_dir)?;
    if cli.daemon {
        return run_daemon(workspace);
    }
    let (cmd_tx, out_rx, worker_handle) = spawn_worker(workspace);

    let mut app = App::new(wait_for_initial_snapshot(&out_rx));
    let mut terminal = TerminalSession::new()?;

    loop {
        drain_worker(&out_rx, &mut app);
        app.tick();

        terminal.terminal.draw(|frame| ui::draw(frame, &app))?;

        if app.should_quit {
            break;
        }

        if event::poll(Duration::from_millis(120))?
            && let Event::Key(key) = event::read()?
            && let Some(command) = app.handle_key(key)
        {
            let worker_command = match command {
                AppCommand::Refresh => WorkerCommand::Refresh,
                AppCommand::SwitchProxy { group, candidate } => WorkerCommand::SwitchProxy { group, candidate },
                AppCommand::SetProxyMode { mode } => WorkerCommand::SetProxyMode { mode },
                AppCommand::TestProxyDelay { name, url, timeout_ms } => {
                    WorkerCommand::TestProxyDelay { name, url, timeout_ms }
                }
                AppCommand::StartCore => WorkerCommand::StartCore,
                AppCommand::StopCore => WorkerCommand::StopCore,
                AppCommand::ToggleSystemProxy { enabled } => WorkerCommand::ToggleSystemProxy { enabled },
                AppCommand::ToggleTun { enabled } => WorkerCommand::ToggleTun { enabled },
                AppCommand::SetAutoLaunch { enabled } => WorkerCommand::SetAutoLaunch { enabled },
                AppCommand::SetSilentStart { enabled } => WorkerCommand::SetSilentStart { enabled },
                AppCommand::ImportProfileUrl { url } => WorkerCommand::ImportProfileUrl { url },
                AppCommand::ImportProfileFile { path } => WorkerCommand::ImportProfileFile { path },
                AppCommand::ActivateProfile { uid } => WorkerCommand::ActivateProfile { uid },
                AppCommand::UpdateProfile { uid } => WorkerCommand::UpdateProfile { uid },
                AppCommand::CloseAllConnections => WorkerCommand::CloseAllConnections,
                AppCommand::ClearLogs => WorkerCommand::ClearLogs,
                AppCommand::RestartCore => WorkerCommand::RestartCore,
            };
            let _ = cmd_tx.send(worker_command);
        }
    }

    let _ = cmd_tx.send(WorkerCommand::Quit);
    let _ = worker_handle.join();

    Ok(())
}

fn wait_for_initial_snapshot(out_rx: &std::sync::mpsc::Receiver<WorkerOutput>) -> model::Snapshot {
    while let Ok(output) = out_rx.recv() {
        match output {
            WorkerOutput::Snapshot(snapshot) => return snapshot,
            WorkerOutput::Status(_) => continue,
        }
    }

    model::Snapshot::default()
}

fn drain_worker(out_rx: &std::sync::mpsc::Receiver<WorkerOutput>, app: &mut App) {
    while let Ok(output) = out_rx.try_recv() {
        app.handle_output(output);
    }
}

struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalSession {
    fn new() -> Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}
