use anyhow::{Context, Result, anyhow, bail};
use clash_verge_service_ipc::{
    ClashConfig as ServiceClashConfig, CoreConfig as ServiceCoreConfig, WriterConfig as ServiceWriterConfig,
};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};

use crate::controller::configured_socket_path;
use crate::model::{
    ClashConfig, CoreState, RuntimeCapabilities, RuntimeOwner, Snapshot, StatusLevel, StatusMessage, WorkspaceSource,
    WorkspaceSummary,
};
use crate::runtime_probe::configure_service_ipc;
use crate::service::{DataService, WorkerCommand};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DaemonHealth {
    pub daemon_pid: u32,
    pub runtime_owner: RuntimeOwner,
    pub core_state: CoreState,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CommandResponse {
    pub status: StatusMessage,
    pub snapshot: Snapshot,
}

#[derive(Debug, Deserialize, Serialize)]
enum DaemonRequest {
    Health,
    Snapshot,
    Execute(WorkerCommand),
    Shutdown,
}

#[derive(Debug, Deserialize, Serialize)]
enum DaemonResponse {
    Health(DaemonHealth),
    Snapshot(Snapshot),
    Command(CommandResponse),
    Ack,
    Error(String),
}

pub async fn ensure_daemon_running(workspace: &WorkspaceSummary) -> Result<()> {
    let client = DaemonClient::new(workspace.clone());
    if client.health().await.is_ok() {
        return Ok(());
    }

    spawn_daemon_process(workspace)?;

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if client.health().await.is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out waiting for runtime daemon at {}",
                workspace.daemon_socket_path.display()
            );
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

pub fn run_daemon(workspace: WorkspaceSummary) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async move {
        #[cfg(unix)]
        {
            if let Some(parent) = workspace.daemon_socket_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create daemon socket dir {}", parent.display()))?;
            }

            if workspace.daemon_socket_path.exists() {
                fs::remove_file(&workspace.daemon_socket_path).ok();
            }

            let listener = UnixListener::bind(&workspace.daemon_socket_path)
                .with_context(|| format!("failed to bind {}", workspace.daemon_socket_path.display()))?;

            let mut runtime = HeadlessRuntime::new(workspace);
            runtime.bootstrap().await?;

            loop {
                let (mut stream, _) = listener.accept().await?;
                let request = read_request(&mut stream).await?;
                let shutdown = matches!(request, DaemonRequest::Shutdown);
                let response = runtime.handle(request).await;
                write_response(&mut stream, &response).await?;
                if shutdown {
                    runtime.shutdown().await?;
                    break;
                }
            }

            fs::remove_file(&runtime.workspace.daemon_socket_path).ok();
            Ok(())
        }

        #[cfg(windows)]
        {
            let _ = workspace;
            bail!("windows daemon transport is not implemented yet");
        }
    })
}

#[derive(Debug, Clone)]
pub struct DaemonClient {
    workspace: WorkspaceSummary,
}

impl DaemonClient {
    pub fn new(workspace: WorkspaceSummary) -> Self {
        Self { workspace }
    }

    pub async fn health(&self) -> Result<DaemonHealth> {
        match self.send(DaemonRequest::Health).await? {
            DaemonResponse::Health(health) => Ok(health),
            DaemonResponse::Error(error) => Err(anyhow!(error)),
            _ => bail!("daemon returned an invalid health response"),
        }
    }

    pub async fn snapshot(&self) -> Result<Snapshot> {
        match self.send(DaemonRequest::Snapshot).await? {
            DaemonResponse::Snapshot(snapshot) => Ok(snapshot),
            DaemonResponse::Error(error) => Err(anyhow!(error)),
            _ => bail!("daemon returned an invalid snapshot response"),
        }
    }

    pub async fn execute(&self, command: WorkerCommand) -> Result<CommandResponse> {
        match self.send(DaemonRequest::Execute(command)).await? {
            DaemonResponse::Command(response) => Ok(response),
            DaemonResponse::Error(error) => Err(anyhow!(error)),
            _ => bail!("daemon returned an invalid command response"),
        }
    }

    #[allow(dead_code)]
    pub async fn shutdown(&self) -> Result<()> {
        match self.send(DaemonRequest::Shutdown).await? {
            DaemonResponse::Ack => Ok(()),
            DaemonResponse::Error(error) => Err(anyhow!(error)),
            _ => bail!("daemon returned an invalid shutdown response"),
        }
    }

    async fn send(&self, request: DaemonRequest) -> Result<DaemonResponse> {
        #[cfg(unix)]
        {
            let mut stream = UnixStream::connect(&self.workspace.daemon_socket_path)
                .await
                .with_context(|| format!("failed to connect {}", self.workspace.daemon_socket_path.display()))?;
            let payload = serde_json::to_vec(&request).context("failed to encode daemon request")?;
            stream
                .write_all(&payload)
                .await
                .context("failed to write daemon request")?;
            stream.shutdown().await.context("failed to finalize daemon request")?;

            let mut response = Vec::new();
            stream
                .read_to_end(&mut response)
                .await
                .context("failed to read daemon response")?;
            serde_json::from_slice(&response).context("failed to decode daemon response")
        }

        #[cfg(windows)]
        {
            let _ = request;
            bail!("windows daemon transport is not implemented yet")
        }
    }
}

struct HeadlessRuntime {
    workspace: WorkspaceSummary,
    backend: DataService,
    owned_child: Option<Child>,
    runtime_owner: RuntimeOwner,
    core_state: CoreState,
    last_error: Option<String>,
    last_start_attempt: Option<Instant>,
}

impl HeadlessRuntime {
    fn new(workspace: WorkspaceSummary) -> Self {
        Self {
            backend: DataService::new(workspace.clone()),
            workspace,
            owned_child: None,
            runtime_owner: RuntimeOwner::Unavailable,
            core_state: CoreState::Stopped,
            last_error: None,
            last_start_attempt: None,
        }
    }

    async fn bootstrap(&mut self) -> Result<()> {
        self.ensure_workspace_layout()?;
        let _ = self.reconcile_runtime(self.passive_auto_start()).await;
        self.persist_state()?;
        Ok(())
    }

    async fn handle(&mut self, request: DaemonRequest) -> DaemonResponse {
        let response = match request {
            DaemonRequest::Health => {
                let _ = self.reconcile_runtime(false).await;
                DaemonResponse::Health(self.health_state())
            }
            DaemonRequest::Snapshot => match self.snapshot().await {
                Ok(snapshot) => DaemonResponse::Snapshot(snapshot),
                Err(error) => DaemonResponse::Error(error.to_string()),
            },
            DaemonRequest::Execute(command) => match self.execute(command).await {
                Ok(response) => DaemonResponse::Command(response),
                Err(error) => DaemonResponse::Error(error.to_string()),
            },
            DaemonRequest::Shutdown => DaemonResponse::Ack,
        };

        let _ = self.persist_state();
        response
    }

    async fn snapshot(&mut self) -> Result<Snapshot> {
        let _ = self.reconcile_runtime(self.passive_auto_start()).await;
        let mut snapshot = self.backend.collect_snapshot().await;
        self.decorate_snapshot(&mut snapshot);
        Ok(snapshot)
    }

    async fn execute(&mut self, command: WorkerCommand) -> Result<CommandResponse> {
        let status = match command {
            WorkerCommand::Refresh => StatusMessage {
                level: StatusLevel::Info,
                text: "runtime snapshot refreshed".to_string(),
            },
            WorkerCommand::SwitchProxy { group, candidate } => {
                self.require_controller().await?;
                self.backend.switch_proxy(&group, &candidate).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("switched `{group}` to `{candidate}`"),
                }
            }
            WorkerCommand::SetProxyMode { mode } => {
                self.require_controller().await?;
                self.backend.set_proxy_mode(&mode).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("mode set to `{mode}`"),
                }
            }
            WorkerCommand::TestProxyDelay { name, url, timeout_ms } => {
                self.require_controller().await?;
                let delay = self.backend.test_proxy_delay(&name, &url, timeout_ms).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("delay `{name}` -> {delay} ms"),
                }
            }
            WorkerCommand::StartCore => {
                self.start_core().await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: "runtime core started".to_string(),
                }
            }
            WorkerCommand::StopCore => {
                self.stop_core().await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: "runtime core stopped".to_string(),
                }
            }
            WorkerCommand::ToggleSystemProxy { enabled } => {
                self.backend.toggle_system_proxy(enabled).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("system proxy {}", if enabled { "enabled" } else { "disabled" }),
                }
            }
            WorkerCommand::ToggleTun { enabled } => {
                self.reconcile_runtime(false).await?;
                let snapshot = self.backend.collect_snapshot().await;
                if !self.capabilities(&snapshot).tun_write {
                    bail!("TUN write is unavailable for the current runtime owner");
                }
                self.require_controller().await?;
                self.backend.toggle_tun(enabled).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("tun {}", if enabled { "enabled" } else { "disabled" }),
                }
            }
            WorkerCommand::SetAutoLaunch { enabled } => {
                self.backend.set_auto_launch(enabled).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("auto launch {}", if enabled { "enabled" } else { "disabled" }),
                }
            }
            WorkerCommand::SetSilentStart { enabled } => {
                self.backend.set_silent_start(enabled).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("silent start {}", if enabled { "enabled" } else { "disabled" }),
                }
            }
            WorkerCommand::ImportProfileUrl { url } => {
                let name = self.backend.import_profile_url(&url).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("imported remote profile `{name}`"),
                }
            }
            WorkerCommand::ImportProfileFile { path } => {
                let name = self.backend.import_profile_file(&path).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("imported local profile `{name}`"),
                }
            }
            WorkerCommand::ActivateProfile { uid } => {
                self.require_controller().await?;
                self.backend.activate_profile(&uid).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("activated profile `{uid}`"),
                }
            }
            WorkerCommand::UpdateProfile { uid } => {
                self.backend.update_profile(&uid).await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: format!("updated profile `{uid}`"),
                }
            }
            WorkerCommand::CloseAllConnections => {
                self.require_controller().await?;
                self.backend.close_all_connections().await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: "closed all connections".to_string(),
                }
            }
            WorkerCommand::ClearLogs => {
                self.backend.clear_logs().await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: "cleared logs".to_string(),
                }
            }
            WorkerCommand::RestartCore => {
                self.restart_core().await?;
                StatusMessage {
                    level: StatusLevel::Info,
                    text: "requested core restart".to_string(),
                }
            }
            WorkerCommand::Quit => StatusMessage {
                level: StatusLevel::Info,
                text: "worker exit acknowledged".to_string(),
            },
        };

        let snapshot = self.snapshot().await?;
        Ok(CommandResponse { status, snapshot })
    }

    async fn shutdown(&mut self) -> Result<()> {
        self.stop_owned_core()?;
        if self.workspace.daemon_state_path.exists() {
            fs::remove_file(&self.workspace.daemon_state_path).ok();
        }
        Ok(())
    }

    async fn start_core(&mut self) -> Result<()> {
        self.reconcile_runtime(false).await?;
        let snapshot = self.backend.collect_snapshot().await;
        if snapshot.controller.online {
            self.runtime_owner = if self.owned_child.is_some() {
                RuntimeOwner::SelfManaged
            } else {
                RuntimeOwner::External
            };
            self.core_state = CoreState::Running;
            self.last_error = None;
            return Ok(());
        }

        if self.workspace.source == WorkspaceSource::Shared {
            if snapshot.runtime_probe.official_core_detected {
                bail!(shared_runtime_message(
                    &snapshot,
                    "shared runtime is degraded; refusing to take over while the official core is still alive",
                ));
            }
            if snapshot.runtime_probe.service_ipc_available {
                return self.start_shared_via_service().await;
            }
        }

        self.start_owned_core().await
    }

    async fn stop_core(&mut self) -> Result<()> {
        self.reconcile_runtime(false).await?;
        if self.runtime_owner == RuntimeOwner::SelfManaged {
            self.stop_owned_core()?;
            self.runtime_owner = RuntimeOwner::Unavailable;
            self.core_state = CoreState::Stopped;
            self.last_error = None;
            return Ok(());
        }

        let snapshot = self.backend.collect_snapshot().await;
        if self.workspace.source == WorkspaceSource::Shared && snapshot.runtime_probe.service_ipc_available {
            self.stop_shared_via_service().await?;
            self.runtime_owner = RuntimeOwner::External;
            self.core_state = CoreState::Stopped;
            self.last_error = snapshot.runtime_probe.note.clone();
            return Ok(());
        }

        bail!("connected to an external runtime; refusing to stop the GUI-owned core")
    }

    async fn restart_core(&mut self) -> Result<()> {
        self.reconcile_runtime(false).await?;
        let snapshot = self.backend.collect_snapshot().await;
        if self.runtime_owner == RuntimeOwner::External {
            if snapshot.controller.online {
                self.backend.restart_core().await?;
                self.core_state = CoreState::Running;
                self.last_error = None;
                return Ok(());
            }
            if self.workspace.source == WorkspaceSource::Shared && snapshot.runtime_probe.service_ipc_available {
                self.stop_shared_via_service().await?;
                return self.start_shared_via_service().await;
            }
            bail!(shared_runtime_message(
                &snapshot,
                "shared runtime is offline and cannot be restarted from the current transport",
            ));
        }

        if self.workspace.source == WorkspaceSource::Shared
            && snapshot.runtime_probe.service_ipc_available
            && !snapshot.runtime_probe.official_core_detected
        {
            return self.start_shared_via_service().await;
        }

        self.stop_owned_core()?;
        self.start_owned_core().await
    }

    async fn require_controller(&mut self) -> Result<()> {
        self.reconcile_runtime(false).await?;
        let mut snapshot = self.backend.collect_snapshot().await;
        if snapshot.controller.online {
            self.runtime_owner = if self.owned_child.is_some() {
                RuntimeOwner::SelfManaged
            } else {
                RuntimeOwner::External
            };
            self.core_state = CoreState::Running;
            self.last_error = None;
            return Ok(());
        }

        if self.workspace.source == WorkspaceSource::Shared && snapshot.runtime_probe.takeover_allowed {
            if snapshot.runtime_probe.service_ipc_available {
                self.start_shared_via_service().await?;
            } else {
                self.start_owned_core().await?;
            }

            snapshot = self.backend.collect_snapshot().await;
            if snapshot.controller.online {
                self.runtime_owner = if self.owned_child.is_some() {
                    RuntimeOwner::SelfManaged
                } else {
                    RuntimeOwner::External
                };
                self.core_state = CoreState::Running;
                self.last_error = None;
                return Ok(());
            }
        }

        bail!(shared_runtime_message(&snapshot, "mihomo controller is offline"))
    }

    async fn reconcile_runtime(&mut self, auto_start: bool) -> Result<()> {
        self.sync_owned_child()?;

        let snapshot = self.backend.collect_snapshot().await;
        if snapshot.controller.online {
            self.runtime_owner = if self.owned_child.is_some() {
                RuntimeOwner::SelfManaged
            } else {
                RuntimeOwner::External
            };
            self.core_state = CoreState::Running;
            self.last_error = None;
            return Ok(());
        }

        if self.owned_child.is_some() {
            if self.core_state != CoreState::Error {
                self.core_state = CoreState::Starting;
            }
            self.runtime_owner = RuntimeOwner::SelfManaged;
            return Ok(());
        }

        if self.workspace.source == WorkspaceSource::Shared {
            if snapshot.runtime_probe.official_core_detected {
                self.runtime_owner = RuntimeOwner::External;
                self.core_state = CoreState::Error;
            } else if snapshot.runtime_probe.service_ipc_available {
                self.runtime_owner = RuntimeOwner::External;
                self.core_state = CoreState::Stopped;
            } else {
                self.runtime_owner = RuntimeOwner::Unavailable;
                self.core_state = CoreState::Stopped;
            }
            self.last_error = snapshot
                .runtime_probe
                .note
                .clone()
                .or_else(|| snapshot.controller.error.clone());
            return Ok(());
        }

        self.runtime_owner = RuntimeOwner::Unavailable;
        self.core_state = CoreState::Stopped;
        self.last_error = snapshot.controller.error.clone();

        if auto_start && self.should_attempt_start() {
            if let Err(error) = self.start_owned_core().await {
                self.last_error = Some(error.to_string());
                self.core_state = CoreState::Error;
            }
        }

        Ok(())
    }

    async fn start_owned_core(&mut self) -> Result<()> {
        self.ensure_workspace_layout()?;
        self.prepare_runtime_config()?;

        self.last_start_attempt = Some(Instant::now());
        self.runtime_owner = RuntimeOwner::SelfManaged;
        self.core_state = CoreState::Starting;
        self.last_error = None;

        if self.workspace.socket_path.exists() {
            fs::remove_file(&self.workspace.socket_path).ok();
        }

        if let Some(parent) = self.workspace.socket_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create controller socket dir {}", parent.display()))?;
        }

        let binary = self
            .detect_core_binary()
            .ok_or_else(|| anyhow!("unable to find a usable mihomo core binary"))?;

        let log_path = self.workspace.logs_dir.join("service").join("service_latest.log");
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent).ok();
        }
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("failed to open {}", log_path.display()))?;
        let stdout = Stdio::from(log_file.try_clone().context("failed to clone daemon log writer")?);
        let stderr = Stdio::from(log_file);

        let mut command = Command::new(&binary);
        command
            .arg("-d")
            .arg(&self.workspace.home_dir)
            .arg("-f")
            .arg(&self.workspace.runtime_config_path)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);

        #[cfg(unix)]
        {
            command.arg("-ext-ctl-unix").arg(&self.workspace.socket_path);
        }

        let child = command
            .spawn()
            .with_context(|| format!("failed to start `{}`", binary.display()))?;
        self.owned_child = Some(child);

        self.wait_for_controller_ready(
            RuntimeOwner::SelfManaged,
            "mihomo core started but controller did not become ready",
        )
        .await
    }

    fn stop_owned_core(&mut self) -> Result<()> {
        if let Some(mut child) = self.owned_child.take() {
            child.kill().ok();
            let _ = child.wait();
        }
        if self.workspace.socket_path.exists() {
            fs::remove_file(&self.workspace.socket_path).ok();
        }
        Ok(())
    }

    fn sync_owned_child(&mut self) -> Result<()> {
        let mut exited = None;
        if let Some(child) = self.owned_child.as_mut()
            && let Some(status) = child.try_wait().context("failed to inspect owned core status")?
        {
            exited = Some(status);
        }

        if let Some(status) = exited {
            self.owned_child = None;
            self.runtime_owner = RuntimeOwner::Unavailable;
            self.core_state = if status.success() {
                CoreState::Stopped
            } else {
                CoreState::Error
            };
            self.last_error = if status.success() {
                None
            } else {
                Some(format!("owned mihomo core exited with {status}"))
            };
        }

        Ok(())
    }

    fn should_attempt_start(&self) -> bool {
        self.last_start_attempt
            .map(|attempt| attempt.elapsed() >= Duration::from_secs(3))
            .unwrap_or(true)
    }

    fn passive_auto_start(&self) -> bool {
        self.workspace.source != WorkspaceSource::Shared
    }

    fn ensure_workspace_layout(&self) -> Result<()> {
        fs::create_dir_all(&self.workspace.home_dir)
            .with_context(|| format!("failed to create {}", self.workspace.home_dir.display()))?;
        fs::create_dir_all(&self.workspace.profiles_dir)
            .with_context(|| format!("failed to create {}", self.workspace.profiles_dir.display()))?;
        fs::create_dir_all(&self.workspace.logs_dir)
            .with_context(|| format!("failed to create {}", self.workspace.logs_dir.display()))?;
        fs::create_dir_all(&self.workspace.backups_dir)
            .with_context(|| format!("failed to create {}", self.workspace.backups_dir.display()))?;

        if !self.workspace.verge_config_path.exists() {
            write_yaml_file(
                &self.workspace.verge_config_path,
                "# Clash Verge Config",
                &default_verge_config(),
            )?;
        }

        if !self.workspace.base_config_path.exists() {
            write_yaml_mapping(
                &self.workspace.base_config_path,
                "# Clash Verge Runtime",
                &default_base_config(),
            )?;
        }

        if !self.workspace.profiles_path.exists() {
            let empty_profiles = serde_yaml_ng::Mapping::from_iter([
                (Value::String("current".to_string()), Value::Null),
                (Value::String("items".to_string()), Value::Sequence(Vec::new())),
            ]);
            write_yaml_mapping(
                &self.workspace.profiles_path,
                "# Profiles Config for Clash Verge",
                &empty_profiles,
            )?;
        }

        Ok(())
    }

    fn prepare_runtime_config(&self) -> Result<()> {
        let source_path = if file_has_yaml_content(&self.workspace.runtime_config_path) {
            self.workspace.runtime_config_path.clone()
        } else {
            self.workspace.base_config_path.clone()
        };

        let mut root = read_yaml_mapping(&source_path).unwrap_or_else(|_| default_base_config());
        root.insert(
            Value::String("external-controller-unix".to_string()),
            Value::String(self.workspace.socket_path.to_string_lossy().to_string()),
        );
        write_yaml_mapping(&self.workspace.runtime_config_path, "# Clash Verge Runtime", &root)
    }

    async fn start_shared_via_service(&mut self) -> Result<()> {
        self.ensure_workspace_layout()?;
        let config_path = self.controller_config_path();
        let controller_socket = self.controller_socket_for_source();
        let binary = self
            .detect_core_binary()
            .ok_or_else(|| anyhow!("unable to find a usable mihomo core binary"))?;

        configure_service_ipc().await;

        let service_log_dir = self.workspace.logs_dir.join("service");
        fs::create_dir_all(&service_log_dir).ok();

        let payload = ServiceClashConfig {
            core_config: ServiceCoreConfig {
                config_path: config_path.to_string_lossy().to_string(),
                core_path: binary.to_string_lossy().to_string(),
                core_ipc_path: controller_socket.to_string_lossy().to_string(),
                config_dir: self.workspace.home_dir.to_string_lossy().to_string(),
            },
            log_config: ServiceWriterConfig {
                directory: service_log_dir.to_string_lossy().to_string(),
                max_log_size: 10 * 1024 * 1024,
                max_log_files: 8,
            },
        };

        let response = clash_verge_service_ipc::start_clash(&payload)
            .await
            .context("failed to connect clash-verge service")?;
        if response.code > 0 {
            bail!(response.message);
        }

        self.last_start_attempt = Some(Instant::now());
        self.runtime_owner = RuntimeOwner::External;
        self.core_state = CoreState::Starting;
        self.last_error = None;
        self.wait_for_controller_ready(
            RuntimeOwner::External,
            "shared runtime started but controller did not become ready",
        )
        .await
    }

    async fn stop_shared_via_service(&mut self) -> Result<()> {
        configure_service_ipc().await;
        let response = clash_verge_service_ipc::stop_clash()
            .await
            .context("failed to connect clash-verge service")?;
        if response.code > 0 {
            bail!(response.message);
        }
        Ok(())
    }

    async fn wait_for_controller_ready(&mut self, expected_owner: RuntimeOwner, timeout_message: &str) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            self.sync_owned_child()?;
            let snapshot = self.backend.collect_snapshot().await;
            if snapshot.controller.online {
                self.runtime_owner = if self.owned_child.is_some() {
                    RuntimeOwner::SelfManaged
                } else {
                    expected_owner
                };
                self.core_state = CoreState::Running;
                self.last_error = None;
                return Ok(());
            }
            if expected_owner == RuntimeOwner::SelfManaged && self.owned_child.is_none() {
                bail!(
                    self.last_error
                        .clone()
                        .unwrap_or_else(|| "mihomo core exited before controller became ready".to_string())
                );
            }
            if Instant::now() >= deadline {
                let message = timeout_message.to_string();
                self.last_error = Some(message.clone());
                self.core_state = CoreState::Error;
                bail!(message);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    fn controller_config_path(&self) -> PathBuf {
        if file_has_yaml_content(&self.workspace.runtime_config_path) {
            self.workspace.runtime_config_path.clone()
        } else {
            self.workspace.base_config_path.clone()
        }
    }

    fn controller_socket_for_source(&self) -> PathBuf {
        let clash = read_clash_config(&self.controller_config_path()).unwrap_or_default();
        configured_socket_path(&self.workspace.socket_path, &clash)
            .unwrap_or_else(|| self.workspace.socket_path.clone())
    }

    fn detect_core_binary(&self) -> Option<PathBuf> {
        for key in ["CLASH_VERGE_TUI_CORE_BIN", "MIHOMO_CORE_BIN"] {
            if let Some(path) = env::var_os(key) {
                let candidate = PathBuf::from(path);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }

        let mut candidates = Vec::new();
        if let Ok(current_exe) = env::current_exe() {
            if let Some(dir) = current_exe.parent() {
                for name in candidate_binary_names() {
                    candidates.push(dir.join(&name));
                    candidates.push(dir.join("resources").join(&name));
                    candidates.push(dir.join("../Resources").join(&name));
                }
            }
            candidates.extend(repo_sidecar_candidates(current_exe.parent()));
        }

        candidates.extend(repo_sidecar_candidates(env::current_dir().ok().as_deref()));

        #[cfg(target_os = "macos")]
        {
            let home = env::var_os("HOME").map(PathBuf::from);
            for app_root in [
                PathBuf::from("/Applications/Clash Verge.app/Contents/Resources"),
                PathBuf::from("/Applications/Clash Verge Rev.app/Contents/Resources"),
                PathBuf::from("/Applications/clash-verge-rev.app/Contents/Resources"),
            ] {
                for name in candidate_binary_names() {
                    candidates.push(app_root.join(name));
                }
            }
            if let Some(home) = home {
                for app_root in [
                    home.join("Applications/Clash Verge.app/Contents/Resources"),
                    home.join("Applications/Clash Verge Rev.app/Contents/Resources"),
                ] {
                    for name in candidate_binary_names() {
                        candidates.push(app_root.join(name));
                    }
                }
            }
        }

        candidates
            .into_iter()
            .find(|candidate| is_executable_file(candidate))
            .or_else(|| find_binary_on_path())
    }

    fn decorate_snapshot(&self, snapshot: &mut Snapshot) {
        snapshot.runtime_owner = self.runtime_owner;
        snapshot.core_state = self.core_state;
        snapshot.daemon_pid = Some(std::process::id());
        snapshot.capabilities = self.capabilities(snapshot);
        snapshot.last_error = self
            .last_error
            .clone()
            .or_else(|| snapshot.runtime_probe.note.clone())
            .or_else(|| snapshot.controller.error.clone());
    }

    fn capabilities(&self, snapshot: &Snapshot) -> RuntimeCapabilities {
        let core_lifecycle_write = match snapshot.workspace.source {
            WorkspaceSource::Shared => snapshot.controller.online || snapshot.runtime_probe.takeover_allowed,
            WorkspaceSource::Standalone => {
                self.runtime_owner == RuntimeOwner::SelfManaged
                    || snapshot.controller.online
                    || self.runtime_owner == RuntimeOwner::Unavailable
            }
        };
        RuntimeCapabilities {
            core_lifecycle_write,
            core_stop_write: self.runtime_owner == RuntimeOwner::SelfManaged
                || (snapshot.workspace.source == WorkspaceSource::Shared
                    && snapshot.runtime_probe.service_ipc_available),
            core_restart_write: self.runtime_owner == RuntimeOwner::SelfManaged
                || snapshot.controller.online
                || (snapshot.workspace.source == WorkspaceSource::Shared
                    && snapshot.runtime_probe.service_ipc_available),
            system_proxy_write: true,
            tun_write: match self.runtime_owner {
                RuntimeOwner::External => snapshot.controller.online,
                RuntimeOwner::SelfManaged => current_process_is_privileged(),
                RuntimeOwner::Unavailable => false,
            },
            profile_write: true,
        }
    }

    fn health_state(&self) -> DaemonHealth {
        DaemonHealth {
            daemon_pid: std::process::id(),
            runtime_owner: self.runtime_owner,
            core_state: self.core_state,
            last_error: self.last_error.clone(),
        }
    }

    fn persist_state(&self) -> Result<()> {
        let state = serde_json::json!({
            "daemon_pid": std::process::id(),
            "runtime_owner": self.runtime_owner,
            "core_state": self.core_state,
            "last_error": self.last_error,
            "home_dir": self.workspace.home_dir,
            "socket_path": self.workspace.socket_path,
            "daemon_socket_path": self.workspace.daemon_socket_path,
        });
        let serialized = serde_json::to_vec_pretty(&state).context("failed to encode daemon state")?;
        fs::write(&self.workspace.daemon_state_path, serialized)
            .with_context(|| format!("failed to write {}", self.workspace.daemon_state_path.display()))
    }
}

fn shared_runtime_message(snapshot: &Snapshot, fallback: &str) -> String {
    snapshot
        .runtime_probe
        .note
        .clone()
        .or_else(|| snapshot.controller.error.clone())
        .unwrap_or_else(|| fallback.to_string())
}

fn read_clash_config(path: &Path) -> Option<ClashConfig> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_yaml_ng::from_str::<ClashConfig>(&raw).ok())
}

fn spawn_daemon_process(workspace: &WorkspaceSummary) -> Result<()> {
    let current_exe = env::current_exe().context("failed to resolve current executable")?;
    let mut command = Command::new(current_exe);
    command
        .arg("--daemon")
        .arg("--data-dir")
        .arg(&workspace.home_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn().context("failed to spawn runtime daemon")?;
    Ok(())
}

#[cfg(unix)]
async fn read_request(stream: &mut UnixStream) -> Result<DaemonRequest> {
    let mut payload = Vec::new();
    stream
        .read_to_end(&mut payload)
        .await
        .context("failed to read daemon request body")?;
    serde_json::from_slice(&payload).context("failed to parse daemon request")
}

#[cfg(unix)]
async fn write_response(stream: &mut UnixStream, response: &DaemonResponse) -> Result<()> {
    let payload = serde_json::to_vec(response).context("failed to encode daemon response")?;
    stream
        .write_all(&payload)
        .await
        .context("failed to write daemon response")
}

fn default_verge_config() -> Value {
    Value::Mapping(Mapping::from_iter([
        (
            Value::String("clash_core".to_string()),
            Value::String("verge-mihomo".to_string()),
        ),
        (
            Value::String("proxy_host".to_string()),
            Value::String("127.0.0.1".to_string()),
        ),
        (Value::String("enable_tun_mode".to_string()), Value::Bool(false)),
        (Value::String("enable_system_proxy".to_string()), Value::Bool(false)),
        (Value::String("enable_auto_launch".to_string()), Value::Bool(false)),
        (Value::String("enable_silent_start".to_string()), Value::Bool(false)),
        (Value::String("use_default_bypass".to_string()), Value::Bool(true)),
        (
            Value::String("verge_mixed_port".to_string()),
            Value::Number(7897.into()),
        ),
        (
            Value::String("verge_socks_port".to_string()),
            Value::Number(7898.into()),
        ),
        (Value::String("verge_port".to_string()), Value::Number(7890.into())),
    ]))
}

fn default_base_config() -> Mapping {
    Mapping::from_iter([
        (Value::String("mixed-port".to_string()), Value::Number(7897.into())),
        (Value::String("socks-port".to_string()), Value::Number(7898.into())),
        (Value::String("port".to_string()), Value::Number(7890.into())),
        (Value::String("allow-lan".to_string()), Value::Bool(false)),
        (Value::String("ipv6".to_string()), Value::Bool(false)),
        (Value::String("mode".to_string()), Value::String("rule".to_string())),
        (
            Value::String("log-level".to_string()),
            Value::String("info".to_string()),
        ),
    ])
}

fn file_has_yaml_content(path: &Path) -> bool {
    fs::read_to_string(path)
        .map(|raw| !raw.trim().is_empty())
        .unwrap_or(false)
}

fn read_yaml_mapping(path: &Path) -> Result<Mapping> {
    let raw = fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    match serde_yaml_ng::from_str::<Value>(&raw).with_context(|| format!("failed to parse {}", path.display()))? {
        Value::Mapping(mapping) => Ok(mapping),
        _ => bail!("{} is not a yaml mapping", path.display()),
    }
}

fn write_yaml_file(path: &Path, header: &str, value: &Value) -> Result<()> {
    let mut serialized = serde_yaml_ng::to_string(value).context("failed to serialize yaml")?;
    if !serialized.ends_with('\n') {
        serialized.push('\n');
    }
    fs::write(path, format!("{header}\n\n{serialized}")).with_context(|| format!("failed to write {}", path.display()))
}

fn write_yaml_mapping(path: &Path, header: &str, value: &Mapping) -> Result<()> {
    write_yaml_file(path, header, &Value::Mapping(value.clone()))
}

fn candidate_binary_names() -> Vec<String> {
    let mut names = vec![
        "verge-mihomo".to_string(),
        "mihomo".to_string(),
        "verge-mihomo-alpha".to_string(),
    ];

    #[cfg(target_os = "macos")]
    {
        names.push(format!("verge-mihomo-{}-apple-darwin", env::consts::ARCH));
        names.push(format!("verge-mihomo-alpha-{}-apple-darwin", env::consts::ARCH));
    }

    #[cfg(target_os = "linux")]
    {
        names.push(format!("verge-mihomo-{}-unknown-linux-gnu", env::consts::ARCH));
        names.push(format!("verge-mihomo-alpha-{}-unknown-linux-gnu", env::consts::ARCH));
    }

    names
}

fn repo_sidecar_candidates(start: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let Some(start) = start else {
        return candidates;
    };

    for ancestor in start.ancestors() {
        let sidecar_dir = ancestor.join("src-tauri").join("sidecar");
        if !sidecar_dir.exists() {
            continue;
        }
        for name in candidate_binary_names() {
            candidates.push(sidecar_dir.join(name));
        }
    }

    candidates
}

fn find_binary_on_path() -> Option<PathBuf> {
    for name in ["verge-mihomo", "mihomo", "verge-mihomo-alpha"] {
        let output = Command::new("sh")
            .arg("-lc")
            .arg(format!("command -v {name}"))
            .output()
            .ok()?;
        if !output.status.success() {
            continue;
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !path.is_empty() {
            let candidate = PathBuf::from(path);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn current_process_is_privileged() -> bool {
    #[cfg(unix)]
    {
        return Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .is_some_and(|value| value.trim() == "0");
    }

    #[cfg(windows)]
    {
        return false;
    }

    #[allow(unreachable_code)]
    false
}
