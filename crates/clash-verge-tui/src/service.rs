use anyhow::{Context as _, Result, anyhow, bail};
use chrono::Local;
use nanoid::nanoid;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
#[cfg(not(target_os = "macos"))]
use sysproxy::{Autoproxy, Sysproxy};

use crate::controller::{ControllerClient, LiveBundle};
use crate::daemon::{DaemonClient, ensure_daemon_running};
use crate::model::{
    ClashConfig, ControllerState, LiveConnection, LogEntry, ProfileItem, ProfileOption, ProfileSelected, ProfilesFile,
    ProxyCollection, ProxyGroupView, ProxyNodeView, RawFiles, RuleView, Snapshot, StatusLevel, StatusMessage,
    SystemProxyState, VergeConfig, WorkspaceSummary,
};
use crate::runtime_probe::probe_runtime;

const DEFAULT_PAC_PORT: u16 = 33331;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub enum WorkerCommand {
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
    Quit,
}

#[allow(clippy::large_enum_variant)]
pub enum WorkerOutput {
    Snapshot(Snapshot),
    Status(StatusMessage),
}

pub fn spawn_worker(
    workspace: WorkspaceSummary,
) -> (Sender<WorkerCommand>, Receiver<WorkerOutput>, thread::JoinHandle<()>) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
    let (out_tx, out_rx) = mpsc::channel::<WorkerOutput>();

    let handle = thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = out_tx.send(WorkerOutput::Status(StatusMessage {
                    level: StatusLevel::Error,
                    text: format!("failed to start tokio runtime: {error}"),
                }));
                return;
            }
        };

        let client = DaemonClient::new(workspace.clone());

        if let Err(error) = runtime.block_on(ensure_daemon_running(&workspace)) {
            let _ = out_tx.send(WorkerOutput::Status(StatusMessage {
                level: StatusLevel::Error,
                text: format!("failed to start runtime daemon: {error}"),
            }));
        }

        refresh_snapshot_from_daemon(&runtime, &client, &out_tx);

        loop {
            match cmd_rx.recv_timeout(Duration::from_millis(1400)) {
                Ok(WorkerCommand::Refresh) => {
                    refresh_snapshot_from_daemon(&runtime, &client, &out_tx);
                }
                Ok(WorkerCommand::Quit) => break,
                Ok(command) => execute_command_via_daemon(&runtime, &client, &out_tx, command),
                Err(RecvTimeoutError::Timeout) => {
                    refresh_snapshot_from_daemon(&runtime, &client, &out_tx);
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    (cmd_tx, out_rx, handle)
}

fn refresh_snapshot_from_daemon(
    runtime: &tokio::runtime::Runtime,
    client: &DaemonClient,
    out_tx: &Sender<WorkerOutput>,
) {
    match runtime.block_on(client.snapshot()) {
        Ok(snapshot) => {
            let _ = out_tx.send(WorkerOutput::Snapshot(snapshot));
        }
        Err(error) => {
            let _ = out_tx.send(WorkerOutput::Status(StatusMessage {
                level: StatusLevel::Error,
                text: format!("failed to refresh runtime snapshot: {error}"),
            }));
        }
    }
}

fn execute_command_via_daemon(
    runtime: &tokio::runtime::Runtime,
    client: &DaemonClient,
    out_tx: &Sender<WorkerOutput>,
    command: WorkerCommand,
) {
    match runtime.block_on(client.execute(command)) {
        Ok(response) => {
            let _ = out_tx.send(WorkerOutput::Status(response.status));
            let _ = out_tx.send(WorkerOutput::Snapshot(response.snapshot));
        }
        Err(error) => {
            let _ = out_tx.send(WorkerOutput::Status(StatusMessage {
                level: StatusLevel::Error,
                text: format!("runtime command failed: {error}"),
            }));
            refresh_snapshot_from_daemon(runtime, client, out_tx);
        }
    }
}

pub(crate) struct DataService {
    workspace: WorkspaceSummary,
    controller: ControllerClient,
    downloader: Client,
}

impl DataService {
    pub(crate) fn new(workspace: WorkspaceSummary) -> Self {
        Self {
            workspace,
            controller: ControllerClient::new(),
            downloader: Client::builder()
                .user_agent("clash-verge-rev-tui")
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    pub(crate) async fn collect_snapshot(&self) -> Snapshot {
        let (verge, verge_raw) = read_yaml_file::<VergeConfig>(&self.workspace.verge_config_path);
        let (base_clash, base_raw) = read_yaml_file::<ClashConfig>(&self.workspace.base_config_path);
        let (runtime_clash, runtime_raw) = read_yaml_file::<ClashConfig>(&self.workspace.runtime_config_path);
        let (profiles, profiles_raw) = read_yaml_file::<ProfilesFile>(&self.workspace.profiles_path);

        let live_source = if runtime_clash.proxies.is_empty() && runtime_clash.proxy_groups.is_empty() {
            &base_clash
        } else {
            &runtime_clash
        };

        let controller_targets = ControllerClient::preferred_targets(self.workspace.socket_path.clone(), live_source);

        let mut live_bundle = None;
        let mut controller_error = None;

        for target in controller_targets {
            match self.controller.collect_live(&target).await {
                Ok(bundle) => {
                    live_bundle = Some(bundle);
                    controller_error = None;
                    break;
                }
                Err(error) => {
                    controller_error = Some(error.to_string());
                }
            }
        }

        let runtime_probe = probe_runtime(&self.workspace, live_source, live_bundle.is_some()).await;
        let controller = build_controller_state(live_bundle.as_ref(), controller_error);
        let system_proxy = build_system_proxy_state(&verge, live_source);
        let proxies = build_proxy_collection(live_bundle.as_ref(), live_source);
        let rules = build_rules(live_bundle.as_ref(), live_source);
        let logs = load_logs(&self.workspace.logs_dir);
        let backup_count = count_backups(&self.workspace.backups_dir);

        Snapshot {
            collected_at: Local::now(),
            workspace: self.workspace.clone(),
            verge,
            base_clash,
            runtime_clash,
            profiles,
            raw_files: RawFiles {
                verge: verge_raw,
                base_clash: base_raw,
                runtime_clash: runtime_raw,
                profiles: profiles_raw,
            },
            logs,
            backup_count,
            controller,
            runtime_probe,
            system_proxy,
            proxies,
            rules,
            runtime_owner: crate::model::RuntimeOwner::Unavailable,
            core_state: crate::model::CoreState::Stopped,
            daemon_pid: None,
            capabilities: crate::model::RuntimeCapabilities::default(),
            last_error: None,
        }
    }

    pub(crate) async fn switch_proxy(&self, group: &str, candidate: &str) -> Result<()> {
        let target = self.primary_controller_target()?;
        self.controller.switch_proxy(&target, group, candidate).await?;
        self.persist_proxy_selection(group, candidate)?;
        Ok(())
    }

    pub(crate) async fn set_proxy_mode(&self, mode: &str) -> Result<()> {
        let target = self.primary_controller_target()?;
        self.controller.patch_mode(&target, mode).await?;
        self.patch_clash_mode_files(mode)?;
        Ok(())
    }

    pub(crate) async fn test_proxy_delay(&self, name: &str, url: &str, timeout_ms: u32) -> Result<u32> {
        let target = self.primary_controller_target()?;
        self.controller.test_proxy_delay(&target, name, url, timeout_ms).await
    }

    pub(crate) fn toggle_system_proxy(&self, enabled: bool) -> Result<()> {
        let (mut verge, _) = read_yaml_file::<VergeConfig>(&self.workspace.verge_config_path);
        verge.enable_system_proxy = Some(enabled);
        write_yaml_file(&self.workspace.verge_config_path, "# Clash Verge Config", &verge)?;

        let host = verge
            .proxy_host
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let port = verge
            .verge_mixed_port
            .or_else(|| {
                let (runtime_clash, _) = read_yaml_file::<ClashConfig>(&self.workspace.runtime_config_path);
                runtime_clash.mixed_port
            })
            .unwrap_or(7897);
        let bypass = system_proxy_bypass(&verge);
        let pac_enabled = verge.proxy_auto_config.unwrap_or(false);
        apply_system_proxy(enabled, &host, port, &bypass, pac_enabled)
    }

    pub(crate) async fn toggle_tun(&self, enabled: bool) -> Result<()> {
        let target = self.primary_controller_target()?;
        self.controller.patch_tun(&target, enabled).await?;

        let (mut verge, _) = read_yaml_file::<VergeConfig>(&self.workspace.verge_config_path);
        verge.enable_tun_mode = Some(enabled);
        write_yaml_file(&self.workspace.verge_config_path, "# Clash Verge Config", &verge)?;

        patch_yaml_bool(&self.workspace.runtime_config_path, "tun", "enable", enabled)?;
        Ok(())
    }

    pub(crate) fn set_auto_launch(&self, enabled: bool) -> Result<()> {
        let (mut verge, _) = read_yaml_file::<VergeConfig>(&self.workspace.verge_config_path);
        verge.enable_auto_launch = Some(enabled);
        write_yaml_file(&self.workspace.verge_config_path, "# Clash Verge Config", &verge)?;
        Ok(())
    }

    pub(crate) fn set_silent_start(&self, enabled: bool) -> Result<()> {
        let (mut verge, _) = read_yaml_file::<VergeConfig>(&self.workspace.verge_config_path);
        verge.enable_silent_start = Some(enabled);
        write_yaml_file(&self.workspace.verge_config_path, "# Clash Verge Config", &verge)?;
        Ok(())
    }

    pub(crate) async fn import_profile_url(&self, url: &str) -> Result<String> {
        let content = self
            .downloader
            .get(url)
            .send()
            .await
            .context("failed to download profile")?
            .error_for_status()
            .context("profile request was rejected")?
            .text()
            .await
            .context("failed to read profile body")?;

        validate_yaml(&content)?;
        let uid = nanoid!(12);
        let file_name = format!("{uid}.yaml");
        let name = derive_profile_name(url, &uid);
        fs::write(self.workspace.profiles_dir.join(&file_name), content).context("failed to save imported profile")?;

        let mut profiles = load_profiles(&self.workspace.profiles_path);
        profiles.items.push(ProfileItem {
            uid: uid.clone(),
            kind: "remote".to_string(),
            name: Some(name.clone()),
            file: Some(file_name),
            url: Some(url.to_string()),
            selected: Vec::new(),
            extra: None,
            updated: Some(now_epoch_seconds()),
            option: Some(ProfileOption {
                update_interval: Some(1440),
                allow_auto_update: Some(true),
                ..ProfileOption::default()
            }),
            home: None,
        });
        if profiles.current.is_none() {
            profiles.current = Some(uid);
        }
        save_profiles(&self.workspace.profiles_path, &profiles)?;
        Ok(name)
    }

    pub(crate) fn import_profile_file(&self, path: &Path) -> Result<String> {
        let content = fs::read_to_string(path).context("failed to read local profile file")?;
        validate_yaml(&content)?;

        let uid = nanoid!(12);
        let file_name = format!("{uid}.yaml");
        let name = path
            .file_stem()
            .and_then(|value| value.to_str())
            .map(str::to_string)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| uid.clone());

        fs::write(self.workspace.profiles_dir.join(&file_name), content)
            .context("failed to copy local profile into workspace")?;

        let mut profiles = load_profiles(&self.workspace.profiles_path);
        profiles.items.push(ProfileItem {
            uid: uid.clone(),
            kind: "local".to_string(),
            name: Some(name.clone()),
            file: Some(file_name),
            url: None,
            selected: Vec::new(),
            extra: None,
            updated: Some(now_epoch_seconds()),
            option: Some(ProfileOption::default()),
            home: None,
        });
        if profiles.current.is_none() {
            profiles.current = Some(uid);
        }
        save_profiles(&self.workspace.profiles_path, &profiles)?;
        Ok(name)
    }

    pub(crate) async fn activate_profile(&self, uid: &str) -> Result<()> {
        let mut profiles = load_profiles(&self.workspace.profiles_path);
        let previous_current = profiles.current.clone();
        let item = profile_item_by_uid(&profiles, uid)?.clone();

        let previous_runtime = fs::read_to_string(&self.workspace.runtime_config_path).unwrap_or_default();
        let synthesized = self.synthesize_runtime_config(&item)?;

        profiles.current = Some(uid.to_string());
        save_profiles(&self.workspace.profiles_path, &profiles)?;
        fs::write(&self.workspace.runtime_config_path, synthesized.as_bytes())
            .context("failed to write synthesized runtime config")?;

        let target = self.primary_controller_target()?;
        if let Err(error) = self
            .controller
            .reload_config(&target, self.workspace.runtime_config_path.to_string_lossy().as_ref())
            .await
        {
            fs::write(&self.workspace.runtime_config_path, previous_runtime).ok();
            profiles.current = previous_current;
            save_profiles(&self.workspace.profiles_path, &profiles).ok();
            return Err(error);
        }

        for selected in &item.selected {
            if let (Some(group), Some(candidate)) = (&selected.name, &selected.now) {
                let _ = self.controller.switch_proxy(&target, group, candidate).await;
            }
        }

        Ok(())
    }

    pub(crate) async fn update_profile(&self, uid: &str) -> Result<()> {
        let mut profiles = load_profiles(&self.workspace.profiles_path);
        let item = profile_item_mut_by_uid(&mut profiles, uid)?;
        let url = item
            .url
            .clone()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("selected profile is not a remote profile"))?;

        let content = self
            .downloader
            .get(url.as_str())
            .send()
            .await
            .context("failed to update profile")?
            .error_for_status()
            .context("profile update request was rejected")?
            .text()
            .await
            .context("failed to read updated profile body")?;
        validate_yaml(&content)?;

        let file_name = item
            .file
            .clone()
            .ok_or_else(|| anyhow!("profile is missing its file mapping"))?;
        fs::write(self.workspace.profiles_dir.join(file_name), content).context("failed to overwrite profile file")?;
        item.updated = Some(now_epoch_seconds());
        let is_current = profiles.current.as_deref() == Some(uid);
        save_profiles(&self.workspace.profiles_path, &profiles)?;
        if is_current {
            self.activate_profile(uid).await?;
        }
        Ok(())
    }

    pub(crate) async fn close_all_connections(&self) -> Result<()> {
        let target = self.primary_controller_target()?;
        self.controller.close_all_connections(&target).await
    }

    pub(crate) fn clear_logs(&self) -> Result<()> {
        clear_log_path(&self.workspace.logs_dir.join("latest.log"))?;
        clear_log_path(&self.workspace.logs_dir.join("service").join("service_latest.log"))?;
        Ok(())
    }

    pub(crate) async fn restart_core(&self) -> Result<()> {
        let target = self.primary_controller_target()?;
        self.controller.restart_core(&target).await
    }

    fn primary_controller_target(&self) -> Result<crate::controller::ControllerTarget> {
        let (runtime_clash, _) = read_yaml_file::<ClashConfig>(&self.workspace.runtime_config_path);
        let (base_clash, _) = read_yaml_file::<ClashConfig>(&self.workspace.base_config_path);
        let source = if has_explicit_controller_config(&runtime_clash) || self.workspace.socket_path.exists() {
            runtime_clash
        } else {
            base_clash
        };
        ControllerClient::preferred_targets(self.workspace.socket_path.clone(), &source)
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("no controller endpoint available"))
    }

    fn persist_proxy_selection(&self, group: &str, candidate: &str) -> Result<()> {
        let mut profiles = load_profiles(&self.workspace.profiles_path);
        let current_uid = profiles
            .current
            .clone()
            .ok_or_else(|| anyhow!("there is no active profile"))?;
        let current = profile_item_mut_by_uid(&mut profiles, &current_uid)?;
        if let Some(existing) = current
            .selected
            .iter_mut()
            .find(|entry| entry.name.as_deref() == Some(group))
        {
            existing.now = Some(candidate.to_string());
        } else {
            current.selected.push(ProfileSelected {
                name: Some(group.to_string()),
                now: Some(candidate.to_string()),
            });
        }
        save_profiles(&self.workspace.profiles_path, &profiles)
    }

    fn patch_clash_mode_files(&self, mode: &str) -> Result<()> {
        patch_yaml_scalar(
            &self.workspace.base_config_path,
            "mode",
            Value::String(mode.to_string()),
        )?;
        patch_yaml_scalar(
            &self.workspace.runtime_config_path,
            "mode",
            Value::String(mode.to_string()),
        )?;
        Ok(())
    }

    fn synthesize_runtime_config(&self, profile: &ProfileItem) -> Result<String> {
        let profile_file = profile.file.as_ref().ok_or_else(|| anyhow!("profile has no file"))?;
        let profile_path = self.workspace.profiles_dir.join(profile_file);
        let profile_value = read_yaml_value(&profile_path)?;
        let runtime_value = read_yaml_value(&self.workspace.runtime_config_path)
            .or_else(|_| read_yaml_value(&self.workspace.base_config_path))?;

        let mut profile_mapping = match profile_value {
            Value::Mapping(mapping) => mapping,
            _ => return Err(anyhow!("profile config is not a yaml mapping")),
        };
        let runtime_mapping = match runtime_value {
            Value::Mapping(mapping) => mapping,
            _ => Mapping::new(),
        };

        for key in [
            "mode",
            "mixed-port",
            "socks-port",
            "port",
            "allow-lan",
            "bind-address",
            "ipv6",
            "log-level",
            "secret",
            "unified-delay",
            "profile",
            "external-controller",
            "external-controller-unix",
            "external-controller-cors",
            "tcp-concurrent",
            "tun",
            "dns",
        ] {
            if let Some(value) = runtime_mapping.get(Value::String(key.to_string())) {
                profile_mapping.insert(Value::String(key.to_string()), value.clone());
            }
        }

        serde_yaml_ng::to_string(&Value::Mapping(profile_mapping))
            .map_err(|error| anyhow!("failed to build runtime config: {error}"))
    }
}

fn build_system_proxy_state(verge: &VergeConfig, clash: &ClashConfig) -> SystemProxyState {
    let host = verge
        .proxy_host
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let port = verge.verge_mixed_port.or(clash.mixed_port).unwrap_or(7897);
    let expected_enabled = verge.enable_system_proxy.unwrap_or(false);
    let pac_enabled = verge.proxy_auto_config.unwrap_or(false);
    let expected_pac_url = format!("http://{host}:{DEFAULT_PAC_PORT}/commands/pac");
    let observed = observe_system_proxy();
    let actual_enabled = if pac_enabled {
        observed
            .as_ref()
            .is_some_and(|entry| entry.pac_enabled && entry.pac_url.as_deref() == Some(expected_pac_url.as_str()))
    } else {
        observed.as_ref().is_some_and(|entry| {
            entry.manual_enabled() && entry.host.as_deref() == Some(host.as_str()) && entry.port == Some(port)
        })
    };

    SystemProxyState {
        expected_enabled,
        actual_enabled,
        pac_enabled,
        server: observed
            .as_ref()
            .and_then(|entry| match (entry.host.as_ref(), entry.port) {
                (Some(host), Some(port)) => Some(format!("{host}:{port}")),
                _ => None,
            }),
        pac_url: observed.as_ref().and_then(|entry| entry.pac_url.clone()),
        bypass: observed.as_ref().and_then(|entry| entry.bypass.clone()),
    }
}

#[derive(Debug, Clone, Default)]
struct ObservedSystemProxy {
    http_enabled: bool,
    https_enabled: bool,
    socks_enabled: bool,
    host: Option<String>,
    port: Option<u16>,
    pac_enabled: bool,
    pac_url: Option<String>,
    bypass: Option<String>,
}

impl ObservedSystemProxy {
    const fn manual_enabled(&self) -> bool {
        self.http_enabled || self.https_enabled || self.socks_enabled
    }
}

fn observe_system_proxy() -> Option<ObservedSystemProxy> {
    #[cfg(target_os = "macos")]
    {
        return observe_system_proxy_macos();
    }

    #[cfg(target_os = "linux")]
    {
        return observe_system_proxy_linux();
    }

    #[cfg(target_os = "windows")]
    {
        return observe_system_proxy_windows();
    }

    #[allow(unreachable_code)]
    None
}

#[cfg(target_os = "macos")]
fn apply_system_proxy(enabled: bool, host: &str, port: u16, bypass: &str, pac_enabled: bool) -> Result<()> {
    apply_system_proxy_macos(enabled, host, port, bypass, pac_enabled)
}

#[cfg(target_os = "linux")]
fn apply_system_proxy(enabled: bool, host: &str, port: u16, bypass: &str, pac_enabled: bool) -> Result<()> {
    apply_system_proxy_linux(enabled, host, port, bypass, pac_enabled)
        .or_else(|_| apply_system_proxy_sysproxy(enabled, host, port, bypass, pac_enabled))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn apply_system_proxy(enabled: bool, host: &str, port: u16, bypass: &str, pac_enabled: bool) -> Result<()> {
    apply_system_proxy_sysproxy(enabled, host, port, bypass, pac_enabled)
}

#[cfg(target_os = "macos")]
fn apply_system_proxy_macos(enabled: bool, host: &str, port: u16, bypass: &str, pac_enabled: bool) -> Result<()> {
    let services = macos_network_services()?;
    let bypass_domains = bypass
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();

    for service in services {
        run_command("networksetup", &["-setautoproxystate", &service, "off"])?;
        run_command("networksetup", &["-setwebproxystate", &service, "off"])?;
        run_command("networksetup", &["-setsecurewebproxystate", &service, "off"])?;
        run_command("networksetup", &["-setsocksfirewallproxystate", &service, "off"])?;

        if enabled && !bypass_domains.is_empty() {
            let mut args = vec!["-setproxybypassdomains".to_string(), service.clone()];
            args.extend(bypass_domains.iter().cloned());
            run_owned_command("networksetup", args)?;
        }

        if !enabled {
            continue;
        }

        if pac_enabled {
            run_command(
                "networksetup",
                &[
                    "-setautoproxyurl",
                    &service,
                    &format!("http://{host}:{DEFAULT_PAC_PORT}/commands/pac"),
                ],
            )?;
            run_command("networksetup", &["-setautoproxystate", &service, "on"])?;
        } else {
            let port = port.to_string();
            run_command("networksetup", &["-setwebproxy", &service, host, &port])?;
            run_command("networksetup", &["-setwebproxystate", &service, "on"])?;
            run_command("networksetup", &["-setsecurewebproxy", &service, host, &port])?;
            run_command("networksetup", &["-setsecurewebproxystate", &service, "on"])?;
            run_command("networksetup", &["-setsocksfirewallproxy", &service, host, &port])?;
            run_command("networksetup", &["-setsocksfirewallproxystate", &service, "on"])?;
        }
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_network_services() -> Result<Vec<String>> {
    let output = Command::new("networksetup")
        .arg("-listallnetworkservices")
        .output()
        .context("failed to list macOS network services")?;
    if !output.status.success() {
        bail!(command_error("networksetup", &["-listallnetworkservices"], &output));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("An asterisk") && !line.starts_with('*'))
        .map(str::to_string)
        .collect())
}

#[cfg(target_os = "linux")]
fn apply_system_proxy_linux(enabled: bool, host: &str, port: u16, bypass: &str, pac_enabled: bool) -> Result<()> {
    if pac_enabled && enabled {
        run_command("gsettings", &["set", "org.gnome.system.proxy", "mode", "auto"])?;
        run_command(
            "gsettings",
            &[
                "set",
                "org.gnome.system.proxy",
                "autoconfig-url",
                &format!("'http://{host}:{DEFAULT_PAC_PORT}/commands/pac'"),
            ],
        )?;
        return Ok(());
    }

    if !enabled {
        run_command("gsettings", &["set", "org.gnome.system.proxy", "mode", "none"])?;
        return Ok(());
    }

    let port = port.to_string();
    run_command("gsettings", &["set", "org.gnome.system.proxy", "mode", "manual"])?;
    for schema in [
        "org.gnome.system.proxy.http",
        "org.gnome.system.proxy.https",
        "org.gnome.system.proxy.socks",
    ] {
        run_command("gsettings", &["set", schema, "host", &format!("'{host}'")])?;
        run_command("gsettings", &["set", schema, "port", &port])?;
    }
    let bypass_list = bypass
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>();
    if !bypass_list.is_empty() {
        run_command(
            "gsettings",
            &[
                "set",
                "org.gnome.system.proxy",
                "ignore-hosts",
                &format!("[{}]", bypass_list.join(", ")),
            ],
        )?;
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn apply_system_proxy_sysproxy(enabled: bool, host: &str, port: u16, bypass: &str, pac_enabled: bool) -> Result<()> {
    if pac_enabled {
        let mut auto_proxy = Autoproxy::default();
        auto_proxy.enable = enabled;
        auto_proxy.url = format!("http://{host}:{DEFAULT_PAC_PORT}/commands/pac");
        auto_proxy.set_auto_proxy().map_err(|error| anyhow!(error))?;

        let mut sys_proxy = Sysproxy::default();
        sys_proxy.enable = false;
        sys_proxy.set_system_proxy().map_err(|error| anyhow!(error))?;
    } else {
        let mut auto_proxy = Autoproxy::default();
        auto_proxy.enable = false;
        auto_proxy.set_auto_proxy().map_err(|error| anyhow!(error))?;

        let mut sys_proxy = Sysproxy::default();
        sys_proxy.enable = enabled;
        sys_proxy.host = host.into();
        sys_proxy.port = port;
        sys_proxy.bypass = bypass.into();
        sys_proxy.set_system_proxy().map_err(|error| anyhow!(error))?;
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn observe_system_proxy_macos() -> Option<ObservedSystemProxy> {
    let output = Command::new("scutil").arg("--proxy").output().ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8(output.stdout).ok()?;
    let mut values = BTreeMap::<String, String>::new();
    let mut exceptions = Vec::new();
    let mut in_exceptions = false;

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line == "<dictionary> {" {
            continue;
        }

        if in_exceptions {
            if line == "}" {
                in_exceptions = false;
                continue;
            }
            if let Some((_, value)) = line.split_once(':') {
                let value = value.trim();
                if !value.is_empty() {
                    exceptions.push(value.to_string());
                }
            }
            continue;
        }

        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if key == "ExceptionsList" && value.starts_with("<array>") {
                in_exceptions = true;
                continue;
            }
            values.insert(key.to_string(), value.to_string());
        }
    }

    let http_enabled = parse_enabled(values.get("HTTPEnable"));
    let https_enabled = parse_enabled(values.get("HTTPSEnable"));
    let socks_enabled = parse_enabled(values.get("SOCKSEnable"));
    let pac_enabled = parse_enabled(values.get("ProxyAutoConfigEnable"));
    let (host, port) = pick_manual_endpoint(
        [
            (
                http_enabled,
                values.get("HTTPProxy").cloned(),
                parse_port(values.get("HTTPPort")),
            ),
            (
                https_enabled,
                values.get("HTTPSProxy").cloned(),
                parse_port(values.get("HTTPSPort")),
            ),
            (
                socks_enabled,
                values.get("SOCKSProxy").cloned(),
                parse_port(values.get("SOCKSPort")),
            ),
        ]
        .into_iter(),
    );

    Some(ObservedSystemProxy {
        http_enabled,
        https_enabled,
        socks_enabled,
        host,
        port,
        pac_enabled,
        pac_url: values
            .get("ProxyAutoConfigURLString")
            .cloned()
            .filter(|value| !value.is_empty()),
        bypass: if exceptions.is_empty() {
            None
        } else {
            Some(exceptions.join(","))
        },
    })
}

#[cfg(target_os = "linux")]
fn observe_system_proxy_linux() -> Option<ObservedSystemProxy> {
    let mode = linux_gsettings("org.gnome.system.proxy", "mode")?;
    let mode = strip_shell_quotes(mode.trim());

    let pac_url = linux_gsettings("org.gnome.system.proxy", "autoconfig-url")
        .map(|value| strip_shell_quotes(value.trim()))
        .filter(|value| !value.is_empty());

    let http_host = linux_gsettings("org.gnome.system.proxy.http", "host")
        .map(|value| strip_shell_quotes(value.trim()))
        .filter(|value| !value.is_empty());
    let http_port =
        linux_gsettings("org.gnome.system.proxy.http", "port").and_then(|value| value.trim().parse::<u16>().ok());
    let https_host = linux_gsettings("org.gnome.system.proxy.https", "host")
        .map(|value| strip_shell_quotes(value.trim()))
        .filter(|value| !value.is_empty());
    let https_port =
        linux_gsettings("org.gnome.system.proxy.https", "port").and_then(|value| value.trim().parse::<u16>().ok());
    let socks_host = linux_gsettings("org.gnome.system.proxy.socks", "host")
        .map(|value| strip_shell_quotes(value.trim()))
        .filter(|value| !value.is_empty());
    let socks_port =
        linux_gsettings("org.gnome.system.proxy.socks", "port").and_then(|value| value.trim().parse::<u16>().ok());
    let bypass = linux_gsettings("org.gnome.system.proxy", "ignore-hosts")
        .map(|value| value.trim().trim_start_matches('[').trim_end_matches(']').to_string())
        .filter(|value| !value.is_empty());

    let manual = mode == "manual";
    let pac_enabled = mode == "auto";
    let (host, port) = pick_manual_endpoint(
        [
            (manual && http_host.is_some(), http_host, http_port),
            (manual && https_host.is_some(), https_host, https_port),
            (manual && socks_host.is_some(), socks_host, socks_port),
        ]
        .into_iter(),
    );

    Some(ObservedSystemProxy {
        http_enabled: manual && host.is_some(),
        https_enabled: manual && port.is_some(),
        socks_enabled: manual && host.is_some(),
        host,
        port,
        pac_enabled,
        pac_url,
        bypass,
    })
}

#[cfg(target_os = "windows")]
fn observe_system_proxy_windows() -> Option<ObservedSystemProxy> {
    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8(output.stdout).ok()?;
    let mut values = BTreeMap::<String, String>::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("HKEY_") {
            continue;
        }
        let parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.len() >= 3 {
            values.insert(parts[0].to_string(), parts[2..].join(" "));
        }
    }

    let pac_url = values.get("AutoConfigURL").cloned().filter(|value| !value.is_empty());
    let proxy_enable = values
        .get("ProxyEnable")
        .and_then(|value| value.strip_prefix("0x"))
        .and_then(|value| u32::from_str_radix(value, 16).ok())
        .is_some_and(|value| value == 1);
    let (host, port) = values
        .get("ProxyServer")
        .and_then(|value| parse_windows_proxy_server(value));

    Some(ObservedSystemProxy {
        http_enabled: proxy_enable && host.is_some(),
        https_enabled: proxy_enable && host.is_some(),
        socks_enabled: proxy_enable && host.is_some(),
        host,
        port,
        pac_enabled: pac_url.is_some(),
        pac_url,
        bypass: values.get("ProxyOverride").cloned().filter(|value| !value.is_empty()),
    })
}

fn parse_enabled(value: Option<&String>) -> bool {
    value.is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

fn parse_port(value: Option<&String>) -> Option<u16> {
    value.and_then(|value| value.parse::<u16>().ok())
}

fn pick_manual_endpoint<I>(candidates: I) -> (Option<String>, Option<u16>)
where
    I: Iterator<Item = (bool, Option<String>, Option<u16>)>,
{
    for (enabled, host, port) in candidates {
        if enabled && host.as_ref().is_some_and(|value| !value.is_empty()) {
            return (host, port);
        }
    }

    (None, None)
}

fn run_command(program: &str, args: &[&str]) -> Result<()> {
    run_owned_command(program, args.iter().map(|value| (*value).to_string()).collect())
}

fn run_owned_command(program: &str, args: Vec<String>) -> Result<()> {
    let output = Command::new(program)
        .args(&args)
        .output()
        .with_context(|| format!("failed to execute `{program}`"))?;

    if !output.status.success() {
        bail!(command_error(program, &args, &output));
    }

    Ok(())
}

fn command_error(program: &str, args: &[impl AsRef<str>], output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", output.status)
    };

    format!(
        "`{program} {}` failed: {detail}",
        args.iter().map(|value| value.as_ref()).collect::<Vec<_>>().join(" ")
    )
}

#[cfg(target_os = "linux")]
fn linux_gsettings(schema: &str, key: &str) -> Option<String> {
    let output = Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8(output.stdout).ok()?.trim().to_string())
}

#[cfg(target_os = "linux")]
fn strip_shell_quotes(value: &str) -> String {
    value.trim_matches('\'').trim_matches('"').to_string()
}

#[cfg(target_os = "windows")]
fn parse_windows_proxy_server(value: &str) -> Option<(String, u16)> {
    let candidate = value
        .split(';')
        .find(|entry| entry.contains('='))
        .map(|entry| entry.split_once('=').map(|(_, value)| value).unwrap_or(entry))
        .unwrap_or(value)
        .trim();

    let (host, port) = candidate.rsplit_once(':')?;
    Some((host.trim().to_string(), port.trim().parse::<u16>().ok()?))
}

fn load_profiles(path: &Path) -> ProfilesFile {
    read_yaml_file::<ProfilesFile>(path).0
}

fn save_profiles(path: &Path, profiles: &ProfilesFile) -> Result<()> {
    write_yaml_file(path, "# Profiles Config for Clash Verge", profiles)
}

fn write_yaml_file<T>(path: &Path, header: &str, value: &T) -> Result<()>
where
    T: serde::Serialize,
{
    let mut serialized = serde_yaml_ng::to_string(value).context("failed to serialize yaml file")?;
    if !serialized.ends_with('\n') {
        serialized.push('\n');
    }
    fs::write(path, format!("{header}\n\n{serialized}")).with_context(|| format!("failed to write {}", path.display()))
}

fn read_yaml_value(path: &Path) -> Result<Value> {
    let raw = fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_yaml_ng::from_str::<Value>(&raw).with_context(|| format!("failed to parse {}", path.display()))
}

fn patch_yaml_bool(path: &Path, parent_key: &str, field_key: &str, enabled: bool) -> Result<()> {
    let mut value = read_yaml_value(path)?;
    let mapping = value
        .as_mapping_mut()
        .ok_or_else(|| anyhow!("{} is not a yaml mapping", path.display()))?;

    let parent = mapping
        .entry(Value::String(parent_key.to_string()))
        .or_insert_with(|| Value::Mapping(Mapping::new()));
    let parent_mapping = parent
        .as_mapping_mut()
        .ok_or_else(|| anyhow!("`{parent_key}` in {} is not a mapping", path.display()))?;
    parent_mapping.insert(Value::String(field_key.to_string()), Value::Bool(enabled));

    fs::write(path, serde_yaml_ng::to_string(&value)?).with_context(|| format!("failed to update {}", path.display()))
}

fn patch_yaml_scalar(path: &Path, key: &str, value: Value) -> Result<()> {
    let mut root = read_yaml_value(path)?;
    let mapping = root
        .as_mapping_mut()
        .ok_or_else(|| anyhow!("{} is not a yaml mapping", path.display()))?;
    mapping.insert(Value::String(key.to_string()), value);
    fs::write(path, serde_yaml_ng::to_string(&root)?).with_context(|| format!("failed to update {}", path.display()))
}

fn clear_log_path(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).ok();
    }
    fs::write(path, "").with_context(|| format!("failed to clear {}", path.display()))
}

fn derive_profile_name(url: &str, fallback: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    let tail = trimmed.rsplit('/').next().unwrap_or(fallback);
    let normalized = tail.split('?').next().unwrap_or(fallback).trim();
    if normalized.is_empty() {
        fallback.to_string()
    } else {
        normalized.to_string()
    }
}

fn validate_yaml(raw: &str) -> Result<()> {
    serde_yaml_ng::from_str::<Value>(raw).context("invalid yaml profile content")?;
    Ok(())
}

fn now_epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn profile_item_by_uid<'a>(profiles: &'a ProfilesFile, uid: &str) -> Result<&'a ProfileItem> {
    profiles
        .items
        .iter()
        .find(|item| item.uid == uid)
        .ok_or_else(|| anyhow!("profile `{uid}` was not found"))
}

fn profile_item_mut_by_uid<'a>(profiles: &'a mut ProfilesFile, uid: &str) -> Result<&'a mut ProfileItem> {
    profiles
        .items
        .iter_mut()
        .find(|item| item.uid == uid)
        .ok_or_else(|| anyhow!("profile `{uid}` was not found"))
}

fn system_proxy_bypass(verge: &VergeConfig) -> String {
    let default_bypass = if cfg!(target_os = "macos") {
        "127.0.0.1,192.168.0.0/16,10.0.0.0/8,172.16.0.0/12,localhost,*.local,*.crashlytics.com,<local>"
    } else if cfg!(target_os = "linux") {
        "localhost,127.0.0.1,192.168.0.0/16,10.0.0.0/8,172.16.0.0/12,::1"
    } else {
        "localhost"
    };

    match (
        verge.use_default_bypass.unwrap_or(true),
        verge.system_proxy_bypass.clone().unwrap_or_default(),
    ) {
        (_, value) if value.trim().is_empty() => default_bypass.to_string(),
        (true, custom) => format!("{default_bypass},{custom}"),
        (false, custom) => custom,
    }
}

fn build_controller_state(live_bundle: Option<&LiveBundle>, error: Option<String>) -> ControllerState {
    match live_bundle {
        Some(bundle) => ControllerState {
            online: true,
            transport: Some(bundle.transport.clone()),
            version: if bundle.version.version.is_empty() {
                None
            } else {
                Some(bundle.version.version.clone())
            },
            error: None,
            live_config: if bundle.configs.mode.is_empty()
                && bundle.configs.mixed_port == 0
                && bundle.configs.socks_port == 0
                && bundle.configs.port == 0
            {
                None
            } else {
                Some(bundle.configs.clone())
            },
            upload_total: bundle.connections.upload_total,
            download_total: bundle.connections.download_total,
            memory: bundle.connections.memory,
            connections: bundle.connections.connections.clone(),
        },
        None => ControllerState {
            error,
            ..ControllerState::default()
        },
    }
}

fn has_explicit_controller_config(clash: &ClashConfig) -> bool {
    clash
        .external_controller
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
        || clash
            .external_controller_unix
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
}

fn build_proxy_collection(live_bundle: Option<&LiveBundle>, fallback: &ClashConfig) -> ProxyCollection {
    let mut nodes = BTreeMap::<String, ProxyNodeView>::new();
    for proxy in &fallback.proxies {
        if proxy.name.is_empty() {
            continue;
        }
        nodes.insert(
            proxy.name.clone(),
            ProxyNodeView {
                name: proxy.name.clone(),
                kind: proxy.kind.clone().unwrap_or_else(|| "proxy".to_string()),
                server: proxy.server.clone(),
                port: proxy.port,
                alive: None,
                udp: proxy.udp,
            },
        );
    }

    let mut group_order = Vec::new();
    for group in &fallback.proxy_groups {
        if group.name.is_empty() {
            continue;
        }
        group_order.push(group.name.clone());
    }

    let mut groups_by_name = BTreeMap::<String, ProxyGroupView>::new();

    if let Some(bundle) = live_bundle {
        for (key, proxy) in &bundle.proxies.proxies {
            let name = if proxy.name.is_empty() {
                key.to_string()
            } else {
                proxy.name.clone()
            };

            if proxy.all.is_empty() {
                let entry = nodes.entry(name.clone()).or_default();
                entry.name = name;
                entry.kind = proxy.kind.clone();
                entry.alive = proxy.alive;
                entry.udp = proxy.udp;
            } else {
                groups_by_name.insert(
                    name.clone(),
                    ProxyGroupView {
                        name,
                        kind: proxy.kind.clone(),
                        current: proxy.now.clone(),
                        members: proxy.all.clone(),
                        live: true,
                    },
                );
            }
        }
    }

    for group in &fallback.proxy_groups {
        groups_by_name
            .entry(group.name.clone())
            .or_insert_with(|| ProxyGroupView {
                name: group.name.clone(),
                kind: group.kind.clone().unwrap_or_else(|| "group".to_string()),
                current: None,
                members: if group.proxies.is_empty() {
                    group.use_providers.clone()
                } else {
                    group.proxies.clone()
                },
                live: false,
            });
    }

    let mut groups = Vec::new();
    for name in &group_order {
        if let Some(group) = groups_by_name.remove(name) {
            groups.push(group);
        }
    }
    groups.extend(groups_by_name.into_values());

    ProxyCollection { groups, nodes }
}

fn build_rules(live_bundle: Option<&LiveBundle>, fallback: &ClashConfig) -> Vec<RuleView> {
    if let Some(bundle) = live_bundle
        && !bundle.rules.rules.is_empty()
    {
        return bundle
            .rules
            .rules
            .iter()
            .map(|rule| RuleView {
                index: rule.index,
                kind: rule.kind.clone(),
                payload: rule.payload.clone(),
                proxy: rule.proxy.clone(),
                live: true,
            })
            .collect();
    }

    fallback
        .rules
        .iter()
        .enumerate()
        .map(|(index, rule)| parse_rule(index, rule))
        .collect()
}

fn parse_rule(index: usize, raw_rule: &str) -> RuleView {
    let parts = raw_rule
        .split(',')
        .map(|part| part.trim().to_string())
        .collect::<Vec<_>>();

    if parts.is_empty() {
        return RuleView {
            index,
            kind: "Unknown".to_string(),
            payload: raw_rule.to_string(),
            proxy: "-".to_string(),
            live: false,
        };
    }

    let kind = parts.first().cloned().unwrap_or_else(|| "Unknown".to_string());
    let proxy = parts.last().cloned().unwrap_or_else(|| "-".to_string());
    let payload = if parts.len() > 2 {
        parts[1..parts.len() - 1].join(", ")
    } else {
        parts.get(1).cloned().unwrap_or_else(|| "-".to_string())
    };

    RuleView {
        index,
        kind,
        payload,
        proxy,
        live: false,
    }
}

fn load_logs(logs_dir: &Path) -> Vec<LogEntry> {
    let mut entries = Vec::new();
    entries.extend(load_log_file(&logs_dir.join("latest.log"), "app", 120));
    entries.extend(load_log_file(
        &logs_dir.join("service").join("service_latest.log"),
        "service",
        240,
    ));
    if entries.len() > 300 {
        entries.drain(0..entries.len().saturating_sub(300));
    }
    entries
}

fn load_log_file(path: &Path, source: &str, max_lines: usize) -> Vec<LogEntry> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };

    let mut tail = VecDeque::with_capacity(max_lines);
    for line in content.lines() {
        if tail.len() == max_lines {
            tail.pop_front();
        }
        tail.push_back(parse_log_line(line, source));
    }

    tail.into_iter().collect()
}

fn parse_log_line(raw: &str, source: &str) -> LogEntry {
    let line = raw.trim().to_string();
    let lower = line.to_lowercase();
    let level = if lower.contains("level=error") || lower.contains("] error ") || lower.contains(" error ") {
        "error"
    } else if lower.contains("level=warning") || lower.contains("] warn") || lower.contains(" warning ") {
        "warning"
    } else if lower.contains("level=debug") || lower.contains("] debug") {
        "debug"
    } else {
        "info"
    };

    let timestamp = line
        .strip_prefix('[')
        .and_then(|rest| rest.split(']').next())
        .unwrap_or_default()
        .to_string();

    let message = if let Some(index) = line.find(" msg=\"") {
        line[index + 6..].trim_end_matches('"').to_string()
    } else {
        line.clone()
    };

    LogEntry {
        source: source.to_string(),
        timestamp,
        level: level.to_string(),
        message,
        raw: line,
    }
}

fn count_backups(path: &Path) -> usize {
    fs::read_dir(path)
        .map(|entries| entries.filter_map(Result::ok).count())
        .unwrap_or_default()
}

fn read_yaml_file<T>(path: &Path) -> (T, String)
where
    T: for<'de> serde::Deserialize<'de> + Default,
{
    let raw = fs::read_to_string(path).unwrap_or_default();
    if raw.trim().is_empty() {
        return (T::default(), raw);
    }

    let parsed = serde_yaml_ng::from_str::<T>(&raw).unwrap_or_default();
    (parsed, raw)
}

pub fn current_profile_items(profiles: &ProfilesFile) -> Vec<&ProfileItem> {
    let mut items = profiles
        .items
        .iter()
        .filter(|item| matches!(item.kind.as_str(), "remote" | "local"))
        .collect::<Vec<_>>();

    if items.is_empty() {
        items = profiles.items.iter().collect();
    }

    items
}

pub fn connection_bucket_name(connection: &LiveConnection) -> String {
    connection
        .chains
        .first()
        .cloned()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            if !connection.metadata.host.is_empty() {
                Some(connection.metadata.host.clone())
            } else if !connection.metadata.remote_destination.is_empty() {
                Some(connection.metadata.remote_destination.clone())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "Unknown".to_string())
}
