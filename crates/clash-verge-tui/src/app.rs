use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::{Focus, Snapshot, StatusLevel, StatusMessage, TAB_COUNT, Tab};
use crate::service::{WorkerOutput, current_profile_items};
use crate::view::{build_tab_view, pane_lengths};

const DEFAULT_DELAY_TEST_URL: &str = "http://cp.cloudflare.com";

#[derive(Debug, Clone, Copy, Default)]
pub struct TabSelection {
    pub primary: usize,
    pub secondary: usize,
}

pub enum AppCommand {
    Refresh,
    SwitchProxy { group: String, candidate: String },
    SetProxyMode { mode: String },
    TestProxyDelay { name: String, url: String, timeout_ms: u32 },
    StartCore,
    StopCore,
    ToggleSystemProxy { enabled: bool },
    ToggleTun { enabled: bool },
    SetAutoLaunch { enabled: bool },
    SetSilentStart { enabled: bool },
    ImportProfileUrl { url: String },
    ImportProfileFile { path: PathBuf },
    ActivateProfile { uid: String },
    UpdateProfile { uid: String },
    CloseAllConnections,
    ClearLogs,
    RestartCore,
}

pub struct App {
    pub snapshot: Snapshot,
    pub active_tab: Tab,
    pub focus: Focus,
    pub show_help: bool,
    pub should_quit: bool,
    pub status: Option<VisibleStatus>,
    pub overlay: Option<OverlayState>,
    selections: [TabSelection; TAB_COUNT],
}

pub struct VisibleStatus {
    pub message: StatusMessage,
    pub expires_at: Instant,
}

pub enum OverlayState {
    Confirm {
        title: String,
        message: String,
        action: ConfirmAction,
    },
    Input {
        title: String,
        prompt: String,
        value: String,
        submit: InputSubmit,
    },
}

pub enum ConfirmAction {
    CloseAllConnections,
    ClearLogs,
    RestartCore,
}

pub enum InputSubmit {
    ImportProfileUrl,
    ImportProfileFile,
}

impl App {
    pub fn new(snapshot: Snapshot) -> Self {
        Self {
            snapshot,
            active_tab: Tab::Home,
            focus: Focus::Primary,
            show_help: false,
            should_quit: false,
            status: None,
            overlay: None,
            selections: [TabSelection::default(); TAB_COUNT],
        }
    }

    pub fn handle_output(&mut self, output: WorkerOutput) {
        match output {
            WorkerOutput::Snapshot(snapshot) => {
                self.snapshot = snapshot;
                self.clamp_selection();
            }
            WorkerOutput::Status(message) => {
                self.status = Some(VisibleStatus {
                    message,
                    expires_at: Instant::now() + Duration::from_secs(6),
                });
            }
        }
    }

    pub fn tick(&mut self) {
        if self
            .status
            .as_ref()
            .is_some_and(|status| Instant::now() > status.expires_at)
        {
            self.status = None;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        if let Some(command) = self.handle_overlay_key(key) {
            return Some(command);
        }

        if self.show_help {
            match key.code {
                KeyCode::Char('?') | KeyCode::Esc | KeyCode::Enter => {
                    self.show_help = false;
                }
                KeyCode::Char('q') => {
                    self.show_help = false;
                    self.should_quit = true;
                }
                _ => {}
            }
            return None;
        }

        match key.code {
            KeyCode::Char('?') => {
                self.show_help = true;
                None
            }
            KeyCode::Char('q') => {
                self.should_quit = true;
                None
            }
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
                self.focus = Focus::Primary;
                self.clamp_selection();
                None
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
                self.focus = Focus::Primary;
                self.clamp_selection();
                None
            }
            KeyCode::Char(number) if ('1'..='8').contains(&number) => {
                self.active_tab = Tab::from_index((number as usize) - ('1' as usize));
                self.focus = Focus::Primary;
                self.clamp_selection();
                None
            }
            KeyCode::Char('r') => Some(AppCommand::Refresh),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Esc => {
                self.focus = Focus::Primary;
                None
            }
            KeyCode::Char('l') | KeyCode::Right => {
                let view = self.current_view();
                if view.center_interactive {
                    self.focus = Focus::Secondary;
                }
                None
            }
            KeyCode::Enter => self.handle_enter_key(),
            KeyCode::Char('j') | KeyCode::Down => {
                self.move_selection(1);
                None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.move_selection(-1);
                None
            }
            KeyCode::Char('g') => {
                self.jump_selection(false);
                None
            }
            KeyCode::Char('G') => {
                self.jump_selection(true);
                None
            }
            KeyCode::Char('s') | KeyCode::Char(' ') => self.handle_apply_key(),
            KeyCode::Char('t') => self.proxy_delay_command(),
            KeyCode::Char('m') => self.proxy_mode_command(),
            KeyCode::Char('u') => self.profile_update_command(),
            KeyCode::Char('i') => {
                self.open_import_overlay(InputSubmit::ImportProfileUrl);
                None
            }
            KeyCode::Char('I') => {
                self.open_import_overlay(InputSubmit::ImportProfileFile);
                None
            }
            KeyCode::Char('x') => {
                self.open_confirm_for_current_tab();
                None
            }
            _ => {
                if key.modifiers.contains(KeyModifiers::SHIFT) && key.code == KeyCode::Char('g') {
                    self.jump_selection(true);
                }
                None
            }
        }
    }

    pub fn selection(&self) -> TabSelection {
        self.selections[self.active_tab.index()]
    }

    fn handle_overlay_key(&mut self, key: KeyEvent) -> Option<AppCommand> {
        let Some(overlay) = self.overlay.as_mut() else {
            return None;
        };

        match overlay {
            OverlayState::Confirm { action, .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    let action = std::mem::replace(action, ConfirmAction::ClearLogs);
                    self.overlay = None;
                    Some(match action {
                        ConfirmAction::CloseAllConnections => AppCommand::CloseAllConnections,
                        ConfirmAction::ClearLogs => AppCommand::ClearLogs,
                        ConfirmAction::RestartCore => AppCommand::RestartCore,
                    })
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.overlay = None;
                    None
                }
                _ => None,
            },
            OverlayState::Input { value, submit, .. } => match key.code {
                KeyCode::Enter => {
                    let input = value.trim().to_string();
                    if input.is_empty() {
                        return None;
                    }
                    let submit = std::mem::replace(submit, InputSubmit::ImportProfileUrl);
                    self.overlay = None;
                    Some(match submit {
                        InputSubmit::ImportProfileUrl => AppCommand::ImportProfileUrl { url: input },
                        InputSubmit::ImportProfileFile => AppCommand::ImportProfileFile {
                            path: PathBuf::from(input),
                        },
                    })
                }
                KeyCode::Backspace => {
                    value.pop();
                    None
                }
                KeyCode::Esc => {
                    self.overlay = None;
                    None
                }
                KeyCode::Char(character) => {
                    value.push(character);
                    None
                }
                _ => None,
            },
        }
    }

    fn handle_enter_key(&mut self) -> Option<AppCommand> {
        if self.focus == Focus::Secondary {
            if matches!(self.active_tab, Tab::Proxies | Tab::Settings) {
                return self.handle_apply_key();
            }
        }

        let view = self.current_view();
        if view.center_interactive {
            self.focus = Focus::Secondary;
        }
        None
    }

    fn handle_apply_key(&mut self) -> Option<AppCommand> {
        match self.active_tab {
            Tab::Proxies => self.proxy_switch_command(),
            Tab::Profiles => self.profile_activate_command(),
            Tab::Settings => self.settings_command(),
            _ => None,
        }
    }

    fn open_import_overlay(&mut self, submit: InputSubmit) {
        let (title, prompt) = match submit {
            InputSubmit::ImportProfileUrl => ("Import Remote Profile", "Subscription URL"),
            InputSubmit::ImportProfileFile => ("Import Local Profile", "YAML file path"),
        };

        self.overlay = Some(OverlayState::Input {
            title: title.to_string(),
            prompt: prompt.to_string(),
            value: String::new(),
            submit,
        });
    }

    fn open_confirm_for_current_tab(&mut self) {
        let confirm = match self.active_tab {
            Tab::Connections => Some((
                "Close All Connections",
                "Close every active connection?",
                ConfirmAction::CloseAllConnections,
            )),
            Tab::Logs => Some((
                "Clear Logs",
                "Clear current app and service logs?",
                ConfirmAction::ClearLogs,
            )),
            _ => None,
        };

        if let Some((title, message, action)) = confirm {
            self.overlay = Some(OverlayState::Confirm {
                title: title.to_string(),
                message: message.to_string(),
                action,
            });
        }
    }

    fn clamp_selection(&mut self) {
        let view = self.current_view();
        let (left_len, center_len, center_interactive) = pane_lengths(&view);
        let selection = &mut self.selections[self.active_tab.index()];

        if left_len == 0 {
            selection.primary = 0;
        } else {
            selection.primary = selection.primary.min(left_len.saturating_sub(1));
        }

        if center_len == 0 {
            selection.secondary = 0;
        } else {
            selection.secondary = selection.secondary.min(center_len.saturating_sub(1));
        }

        if !center_interactive {
            self.focus = Focus::Primary;
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let view = self.current_view();
        let (left_len, center_len, center_interactive) = pane_lengths(&view);
        let selection = &mut self.selections[self.active_tab.index()];

        match self.focus {
            Focus::Primary => {
                selection.primary = move_index(selection.primary, left_len, delta);
                selection.secondary = 0;
            }
            Focus::Secondary if center_interactive => {
                selection.secondary = move_index(selection.secondary, center_len, delta);
            }
            Focus::Secondary => self.focus = Focus::Primary,
        }
    }

    fn jump_selection(&mut self, to_end: bool) {
        let view = self.current_view();
        let (left_len, center_len, center_interactive) = pane_lengths(&view);
        let selection = &mut self.selections[self.active_tab.index()];

        let target = match self.focus {
            Focus::Primary => &mut selection.primary,
            Focus::Secondary if center_interactive => &mut selection.secondary,
            Focus::Secondary => {
                self.focus = Focus::Primary;
                &mut selection.primary
            }
        };

        let len = match self.focus {
            Focus::Primary => left_len,
            Focus::Secondary => center_len,
        };

        *target = if to_end && len > 0 { len - 1 } else { 0 };
    }

    fn proxy_switch_command(&self) -> Option<AppCommand> {
        if self.active_tab != Tab::Proxies || self.focus != Focus::Secondary {
            return None;
        }

        let selection = self.selection();
        let view = self.current_view();
        let group = view.left_items.get(selection.primary)?.label.clone();
        let candidate = view.center_items.get(selection.secondary)?.label.clone();
        Some(AppCommand::SwitchProxy { group, candidate })
    }

    fn proxy_delay_command(&self) -> Option<AppCommand> {
        if self.active_tab != Tab::Proxies || self.focus != Focus::Secondary {
            return None;
        }

        let selection = self.selection();
        let view = self.current_view();
        let name = view.center_items.get(selection.secondary)?.label.clone();
        Some(AppCommand::TestProxyDelay {
            name,
            url: DEFAULT_DELAY_TEST_URL.to_string(),
            timeout_ms: 5_000,
        })
    }

    fn proxy_mode_command(&self) -> Option<AppCommand> {
        if self.active_tab != Tab::Proxies {
            return None;
        }

        let current = self
            .snapshot
            .controller
            .live_config
            .as_ref()
            .map(|config| config.mode.as_str())
            .or(self.snapshot.runtime_clash.mode.as_deref())
            .unwrap_or("rule");

        let next = match current {
            "rule" => "global",
            "global" => "direct",
            _ => "rule",
        };

        Some(AppCommand::SetProxyMode { mode: next.to_string() })
    }

    fn profile_activate_command(&self) -> Option<AppCommand> {
        if self.active_tab != Tab::Profiles || self.focus != Focus::Primary {
            return None;
        }

        let selection = self.selection();
        let profile = current_profile_items(&self.snapshot.profiles)
            .get(selection.primary)
            .copied()?;
        Some(AppCommand::ActivateProfile {
            uid: profile.uid.clone(),
        })
    }

    fn profile_update_command(&self) -> Option<AppCommand> {
        if self.active_tab != Tab::Profiles || self.focus != Focus::Primary {
            return None;
        }

        let selection = self.selection();
        let profile = current_profile_items(&self.snapshot.profiles)
            .get(selection.primary)
            .copied()?;
        if profile.kind != "remote" {
            return None;
        }

        Some(AppCommand::UpdateProfile {
            uid: profile.uid.clone(),
        })
    }

    fn settings_command(&mut self) -> Option<AppCommand> {
        if self.active_tab != Tab::Settings || self.focus != Focus::Secondary {
            return None;
        }

        let selection = self.selection();
        let view = self.current_view();
        let item = view.center_items.get(selection.secondary)?;
        match item.label.as_str() {
            "system proxy" => Some(AppCommand::ToggleSystemProxy {
                enabled: !self.snapshot.verge.enable_system_proxy.unwrap_or(false),
            }),
            "tun mode" => Some(AppCommand::ToggleTun {
                enabled: !self.snapshot.verge.enable_tun_mode.unwrap_or(false),
            }),
            "auto launch" => Some(AppCommand::SetAutoLaunch {
                enabled: !self.snapshot.verge.enable_auto_launch.unwrap_or(false),
            }),
            "silent start" => Some(AppCommand::SetSilentStart {
                enabled: !self.snapshot.verge.enable_silent_start.unwrap_or(false),
            }),
            "restart core" => {
                if !self.snapshot.capabilities.core_restart_write {
                    return None;
                }
                self.overlay = Some(OverlayState::Confirm {
                    title: "Restart Core".to_string(),
                    message: "Restart the current mihomo core?".to_string(),
                    action: ConfirmAction::RestartCore,
                });
                None
            }
            "start core" => self
                .snapshot
                .capabilities
                .core_lifecycle_write
                .then_some(AppCommand::StartCore),
            "stop core" => self
                .snapshot
                .capabilities
                .core_stop_write
                .then_some(AppCommand::StopCore),
            _ => None,
        }
    }

    fn current_view(&self) -> crate::view::TabView {
        let selection = self.selection();
        build_tab_view(&self.snapshot, self.active_tab, selection.primary, selection.secondary)
    }

    pub fn status_level(&self) -> Option<StatusLevel> {
        self.status.as_ref().map(|status| status.message.level)
    }

    pub fn status_text(&self) -> Option<&str> {
        self.status.as_ref().map(|status| status.message.text.as_str())
    }
}

fn move_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }

    let next = current as isize + delta;
    if next <= 0 {
        0
    } else {
        (next as usize).min(len.saturating_sub(1))
    }
}
