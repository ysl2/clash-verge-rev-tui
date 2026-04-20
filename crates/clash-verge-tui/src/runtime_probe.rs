#![allow(clippy::missing_const_for_fn)]

use crate::controller::configured_socket_path;
use crate::model::{ClashConfig, RuntimeProbe, WorkspaceSource, WorkspaceSummary};
use clash_verge_service_ipc::IpcConfig as ServiceIpcConfig;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub async fn probe_runtime(workspace: &WorkspaceSummary, clash: &ClashConfig, controller_online: bool) -> RuntimeProbe {
    let configured_controller_socket = configured_socket_path(&workspace.socket_path, clash);
    let controller_socket_exists = configured_controller_socket.as_ref().is_some_and(|path| path.exists());

    if workspace.source != WorkspaceSource::Shared {
        return RuntimeProbe {
            configured_controller_socket,
            controller_socket_exists,
            note: None,
            ..RuntimeProbe::default()
        };
    }

    let service_ipc_available = service_ipc_available().await;
    let official_core_detected = detect_shared_core_process(workspace, configured_controller_socket.as_deref());
    let takeover_allowed = !controller_online && !official_core_detected;
    let note = build_shared_runtime_note(
        clash.external_controller.as_deref(),
        controller_online,
        controller_socket_exists,
        service_ipc_available,
        official_core_detected,
    );

    RuntimeProbe {
        configured_controller_socket,
        controller_socket_exists,
        service_ipc_available,
        official_core_detected,
        takeover_allowed,
        note,
    }
}

pub async fn service_ipc_available() -> bool {
    configure_service_ipc().await;
    clash_verge_service_ipc::connect().await.is_ok()
}

pub async fn configure_service_ipc() {
    clash_verge_service_ipc::set_config(Some(service_ipc_config())).await;
}

const fn service_ipc_config() -> ServiceIpcConfig {
    ServiceIpcConfig {
        default_timeout: Duration::from_millis(150),
        retry_delay: Duration::from_millis(250),
        max_retries: 20,
    }
}

fn detect_shared_core_process(workspace: &WorkspaceSummary, configured_socket: Option<&Path>) -> bool {
    let home_dir = workspace.home_dir.to_string_lossy().to_string();
    let runtime_config = workspace.runtime_config_path.to_string_lossy().to_string();
    let socket_path = configured_socket
        .unwrap_or(workspace.socket_path.as_path())
        .to_string_lossy()
        .to_string();

    detect_shared_core_process_via_sysinfo(&home_dir, &runtime_config, &socket_path)
        || detect_shared_core_process_via_ps(&home_dir, &runtime_config, &socket_path)
}

fn detect_shared_core_process_via_sysinfo(home_dir: &str, runtime_config: &str, socket_path: &str) -> bool {
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );

    system.processes().values().any(|process| {
        let name = process.name().to_string_lossy().to_lowercase();
        let exe = process
            .exe()
            .and_then(|path| path.file_name())
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !looks_like_mihomo_process(&name, &exe) {
            return false;
        }

        let cmdline = process
            .cmd()
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");

        matches_shared_runtime_command(&cmdline, home_dir, runtime_config, socket_path)
    })
}

#[cfg(unix)]
fn detect_shared_core_process_via_ps(home_dir: &str, runtime_config: &str, socket_path: &str) -> bool {
    let output = Command::new("ps").args(["axww", "-o", "command="]).output();

    let Ok(output) = output else {
        return false;
    };
    if !output.status.success() {
        return false;
    }

    String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let command = line.trim();
        looks_like_mihomo_command(command)
            && matches_shared_runtime_command(command, home_dir, runtime_config, socket_path)
    })
}

#[cfg(not(unix))]
fn detect_shared_core_process_via_ps(_home_dir: &str, _runtime_config: &str, _socket_path: &str) -> bool {
    false
}

fn looks_like_mihomo_process(name: &str, exe: &str) -> bool {
    name.contains("verge-mihomo") || exe.contains("verge-mihomo")
}

fn looks_like_mihomo_command(command: &str) -> bool {
    command.to_lowercase().contains("verge-mihomo")
}

fn matches_shared_runtime_command(command: &str, home_dir: &str, runtime_config: &str, socket_path: &str) -> bool {
    command.contains(home_dir) || command.contains(runtime_config) || command.contains(socket_path)
}

fn build_shared_runtime_note(
    external_controller: Option<&str>,
    controller_online: bool,
    controller_socket_exists: bool,
    service_ipc_available: bool,
    official_core_detected: bool,
) -> Option<String> {
    let blank_http_controller = external_controller.is_some_and(|value| value.trim().is_empty());
    let suffix = if blank_http_controller {
        "; blank external-controller ignored"
    } else {
        ""
    };

    if controller_online {
        return None;
    }

    if official_core_detected {
        if controller_socket_exists {
            return Some(format!(
                "official core is alive but the shared controller socket is not responding{suffix}"
            ));
        }
        return Some(format!(
            "official core is alive but the shared controller socket is missing{suffix}"
        ));
    }

    if service_ipc_available {
        return Some(format!(
            "official service is available; shared runtime can be started on demand{suffix}"
        ));
    }

    Some(format!(
        "shared controller socket missing and official runtime not detected; fallback takeover can start on demand{suffix}"
    ))
}

#[cfg(test)]
mod tests {
    use super::matches_shared_runtime_command;

    #[test]
    fn shared_runtime_match_accepts_home_dir() {
        let command = "/Applications/Clash Verge.app/Contents/MacOS/verge-mihomo -d /Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev";
        assert!(matches_shared_runtime_command(
            command,
            "/Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev",
            "/Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev/clash-verge.yaml",
            "/tmp/verge/verge-mihomo.sock",
        ));
    }

    #[test]
    fn shared_runtime_match_accepts_socket_path() {
        let command =
            "/Applications/Clash Verge.app/Contents/MacOS/verge-mihomo -ext-ctl-unix /tmp/verge/verge-mihomo.sock";
        assert!(matches_shared_runtime_command(
            command,
            "/Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev",
            "/Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev/clash-verge.yaml",
            "/tmp/verge/verge-mihomo.sock",
        ));
    }

    #[test]
    fn shared_runtime_match_rejects_unrelated_process() {
        let command = "/usr/local/bin/verge-mihomo -d /tmp/other-profile -f /tmp/other-profile/config.yaml";
        assert!(!matches_shared_runtime_command(
            command,
            "/Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev",
            "/Users/test/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev/clash-verge.yaml",
            "/tmp/verge/verge-mihomo.sock",
        ));
    }
}
