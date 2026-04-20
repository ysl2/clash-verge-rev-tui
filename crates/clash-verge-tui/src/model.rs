#![allow(clippy::use_self)]

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const TAB_COUNT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Proxies,
    Profiles,
    Connections,
    Rules,
    Logs,
    Unlock,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; TAB_COUNT] = [
        Tab::Home,
        Tab::Proxies,
        Tab::Profiles,
        Tab::Connections,
        Tab::Rules,
        Tab::Logs,
        Tab::Unlock,
        Tab::Settings,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Tab::Home => "Home",
            Tab::Proxies => "Proxies",
            Tab::Profiles => "Profiles",
            Tab::Connections => "Connections",
            Tab::Rules => "Rules",
            Tab::Logs => "Logs",
            Tab::Unlock => "Unlock",
            Tab::Settings => "Settings",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Tab::Home => 0,
            Tab::Proxies => 1,
            Tab::Profiles => 2,
            Tab::Connections => 3,
            Tab::Rules => 4,
            Tab::Logs => 5,
            Tab::Unlock => 6,
            Tab::Settings => 7,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        Self::ALL[index % TAB_COUNT]
    }

    pub const fn next(self) -> Self {
        Self::from_index(self.index() + 1)
    }

    pub const fn prev(self) -> Self {
        Self::from_index((self.index() + TAB_COUNT - 1) % TAB_COUNT)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Primary,
    Secondary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum WorkspaceSource {
    Shared,
    #[default]
    Standalone,
}

impl WorkspaceSource {
    pub const fn label(self) -> &'static str {
        match self {
            WorkspaceSource::Shared => "shared",
            WorkspaceSource::Standalone => "standalone",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum StatusLevel {
    #[default]
    Info,
    Error,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct StatusMessage {
    pub level: StatusLevel,
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct WorkspaceSummary {
    pub source: WorkspaceSource,
    pub home_dir: PathBuf,
    pub profiles_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub verge_config_path: PathBuf,
    pub base_config_path: PathBuf,
    pub runtime_config_path: PathBuf,
    pub profiles_path: PathBuf,
    pub socket_path: PathBuf,
    pub daemon_socket_path: PathBuf,
    pub daemon_state_path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum RuntimeOwner {
    External,
    SelfManaged,
    #[default]
    Unavailable,
}

impl RuntimeOwner {
    pub const fn label(self) -> &'static str {
        match self {
            RuntimeOwner::External => "external",
            RuntimeOwner::SelfManaged => "self",
            RuntimeOwner::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum CoreState {
    Running,
    Starting,
    #[default]
    Stopped,
    Error,
}

impl CoreState {
    pub const fn label(self) -> &'static str {
        match self {
            CoreState::Running => "running",
            CoreState::Starting => "starting",
            CoreState::Stopped => "stopped",
            CoreState::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RuntimeCapabilities {
    pub core_lifecycle_write: bool,
    pub core_stop_write: bool,
    pub core_restart_write: bool,
    pub system_proxy_write: bool,
    pub tun_write: bool,
    pub profile_write: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct VergeConfig {
    pub language: Option<String>,
    pub theme_mode: Option<String>,
    pub start_page: Option<String>,
    pub proxy_host: Option<String>,
    pub clash_core: Option<String>,
    pub enable_tun_mode: Option<bool>,
    pub enable_system_proxy: Option<bool>,
    pub enable_auto_launch: Option<bool>,
    pub enable_silent_start: Option<bool>,
    pub enable_dns_settings: Option<bool>,
    pub auto_close_connection: Option<bool>,
    pub auto_check_update: Option<bool>,
    pub enable_builtin_enhanced: Option<bool>,
    pub enable_external_controller: Option<bool>,
    pub proxy_auto_config: Option<bool>,
    pub tray_proxy_groups_display_mode: Option<String>,
    pub app_log_max_count: Option<usize>,
    pub auto_backup_on_change: Option<bool>,
    pub use_default_bypass: Option<bool>,
    pub system_proxy_bypass: Option<String>,
    pub pac_file_content: Option<String>,
    pub verge_mixed_port: Option<u16>,
    pub verge_socks_port: Option<u16>,
    pub verge_port: Option<u16>,
    #[cfg(not(target_os = "windows"))]
    pub verge_redir_port: Option<u16>,
    #[cfg(not(target_os = "windows"))]
    pub verge_redir_enabled: Option<bool>,
    pub test_list: Option<Vec<UnlockTest>>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct UnlockTest {
    pub uid: Option<String>,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ClashConfig {
    #[serde(rename = "mixed-port")]
    pub mixed_port: Option<u16>,
    #[serde(rename = "socks-port")]
    pub socks_port: Option<u16>,
    pub port: Option<u16>,
    #[serde(rename = "allow-lan")]
    pub allow_lan: Option<bool>,
    pub ipv6: Option<bool>,
    pub mode: Option<String>,
    #[serde(rename = "log-level")]
    pub log_level: Option<String>,
    #[serde(rename = "bind-address")]
    pub bind_address: Option<String>,
    #[serde(rename = "unified-delay")]
    pub unified_delay: Option<bool>,
    #[serde(rename = "tcp-concurrent")]
    pub tcp_concurrent: Option<bool>,
    pub secret: Option<String>,
    #[serde(rename = "external-controller")]
    pub external_controller: Option<String>,
    #[serde(rename = "external-controller-unix")]
    pub external_controller_unix: Option<String>,
    #[serde(rename = "external-controller-cors")]
    pub external_controller_cors: Option<serde_yaml_ng::Value>,
    pub profile: Option<serde_yaml_ng::Value>,
    pub tun: Option<serde_yaml_ng::Value>,
    pub dns: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    pub proxies: Vec<ConfigProxy>,
    #[serde(rename = "proxy-groups", default)]
    pub proxy_groups: Vec<ConfigProxyGroup>,
    #[serde(default)]
    pub rules: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ConfigProxy {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub server: Option<String>,
    pub port: Option<u16>,
    pub udp: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ConfigProxyGroup {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub proxies: Vec<String>,
    #[serde(rename = "use", default)]
    pub use_providers: Vec<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfilesFile {
    pub current: Option<String>,
    #[serde(default)]
    pub items: Vec<ProfileItem>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfileItem {
    pub uid: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: Option<String>,
    pub file: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub selected: Vec<ProfileSelected>,
    pub extra: Option<ProfileExtra>,
    pub updated: Option<u64>,
    pub option: Option<ProfileOption>,
    pub home: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfileSelected {
    pub name: Option<String>,
    pub now: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfileExtra {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expire: u64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProfileOption {
    pub merge: Option<String>,
    pub script: Option<String>,
    pub rules: Option<String>,
    pub proxies: Option<String>,
    pub groups: Option<String>,
    pub update_interval: Option<u64>,
    pub allow_auto_update: Option<bool>,
    pub with_proxy: Option<bool>,
    pub self_proxy: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveVersion {
    pub meta: bool,
    pub version: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveConfigs {
    #[serde(rename = "mixed-port")]
    pub mixed_port: u16,
    #[serde(rename = "socks-port")]
    pub socks_port: u16,
    pub port: u16,
    #[serde(rename = "allow-lan")]
    pub allow_lan: bool,
    pub ipv6: bool,
    pub mode: String,
    #[serde(rename = "log-level")]
    pub log_level: String,
    pub tun: LiveTun,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveTun {
    pub enable: bool,
    pub device: String,
    pub stack: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveProxyEnvelope {
    pub proxies: BTreeMap<String, LiveProxy>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveProxy {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub now: Option<String>,
    #[serde(default)]
    pub all: Vec<String>,
    pub alive: Option<bool>,
    pub hidden: bool,
    pub udp: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveRulesEnvelope {
    #[serde(default)]
    pub rules: Vec<LiveRule>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveRule {
    pub index: usize,
    #[serde(rename = "type")]
    pub kind: String,
    pub payload: String,
    pub proxy: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveConnectionsEnvelope {
    #[serde(rename = "uploadTotal")]
    pub upload_total: u64,
    #[serde(rename = "downloadTotal")]
    pub download_total: u64,
    #[serde(default)]
    pub connections: Vec<LiveConnection>,
    pub memory: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveConnection {
    pub id: String,
    pub metadata: LiveConnectionMeta,
    pub upload: u64,
    pub download: u64,
    pub start: String,
    #[serde(default)]
    pub chains: Vec<String>,
    pub rule: String,
    #[serde(rename = "rulePayload")]
    pub rule_payload: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LiveConnectionMeta {
    pub network: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "sourceIP")]
    pub source_ip: String,
    #[serde(rename = "destinationIP")]
    pub destination_ip: String,
    #[serde(rename = "sourcePort")]
    pub source_port: String,
    #[serde(rename = "destinationPort")]
    pub destination_port: String,
    pub host: String,
    pub process: String,
    #[serde(rename = "processPath")]
    pub process_path: String,
    #[serde(rename = "remoteDestination")]
    pub remote_destination: String,
    #[serde(rename = "inboundName")]
    pub inbound_name: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ProxyGroupView {
    pub name: String,
    pub kind: String,
    pub current: Option<String>,
    pub members: Vec<String>,
    pub live: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ProxyNodeView {
    pub name: String,
    pub kind: String,
    pub server: Option<String>,
    pub port: Option<u16>,
    pub alive: Option<bool>,
    pub udp: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ProxyCollection {
    pub groups: Vec<ProxyGroupView>,
    pub nodes: BTreeMap<String, ProxyNodeView>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RuleView {
    pub index: usize,
    pub kind: String,
    pub payload: String,
    pub proxy: String,
    pub live: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct LogEntry {
    pub source: String,
    pub timestamp: String,
    pub level: String,
    pub message: String,
    pub raw: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RawFiles {
    pub verge: String,
    pub base_clash: String,
    pub runtime_clash: String,
    pub profiles: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ControllerState {
    pub online: bool,
    pub transport: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
    pub live_config: Option<LiveConfigs>,
    pub upload_total: u64,
    pub download_total: u64,
    pub memory: Option<u64>,
    pub connections: Vec<LiveConnection>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RuntimeProbe {
    pub configured_controller_socket: Option<PathBuf>,
    pub controller_socket_exists: bool,
    pub service_ipc_available: bool,
    pub official_core_detected: bool,
    pub takeover_allowed: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SystemProxyState {
    pub expected_enabled: bool,
    pub actual_enabled: bool,
    pub pac_enabled: bool,
    pub server: Option<String>,
    pub pac_url: Option<String>,
    pub bypass: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Snapshot {
    pub collected_at: DateTime<Local>,
    pub workspace: WorkspaceSummary,
    pub verge: VergeConfig,
    pub base_clash: ClashConfig,
    pub runtime_clash: ClashConfig,
    pub profiles: ProfilesFile,
    pub raw_files: RawFiles,
    pub logs: Vec<LogEntry>,
    pub backup_count: usize,
    pub controller: ControllerState,
    pub runtime_probe: RuntimeProbe,
    pub system_proxy: SystemProxyState,
    pub proxies: ProxyCollection,
    pub rules: Vec<RuleView>,
    pub runtime_owner: RuntimeOwner,
    pub core_state: CoreState,
    pub daemon_pid: Option<u32>,
    pub capabilities: RuntimeCapabilities,
    pub last_error: Option<String>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            collected_at: Local::now(),
            workspace: WorkspaceSummary::default(),
            verge: VergeConfig::default(),
            base_clash: ClashConfig::default(),
            runtime_clash: ClashConfig::default(),
            profiles: ProfilesFile::default(),
            raw_files: RawFiles::default(),
            logs: Vec::new(),
            backup_count: 0,
            controller: ControllerState::default(),
            runtime_probe: RuntimeProbe::default(),
            system_proxy: SystemProxyState::default(),
            proxies: ProxyCollection::default(),
            rules: Vec::new(),
            runtime_owner: RuntimeOwner::default(),
            core_state: CoreState::default(),
            daemon_pid: None,
            capabilities: RuntimeCapabilities::default(),
            last_error: None,
        }
    }
}
