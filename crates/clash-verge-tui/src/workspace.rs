use crate::model::{WorkspaceSource, WorkspaceSummary};
use anyhow::{Context as _, Result, anyhow};
use clap::ValueEnum;
use directories::BaseDirs;
use std::path::{Path, PathBuf};

pub const OFFICIAL_APP_ID: &str = "io.github.clash-verge-rev.clash-verge-rev";
pub const TUI_APP_ID: &str = "io.github.clash-verge-rev.clash-verge-rev-tui";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum WorkspaceMode {
    #[default]
    Auto,
    Shared,
    Standalone,
}

pub fn resolve_workspace(mode: WorkspaceMode, override_data_dir: Option<PathBuf>) -> Result<WorkspaceSummary> {
    let official_home = app_data_dir(OFFICIAL_APP_ID)?;
    let standalone_home = app_data_dir(TUI_APP_ID)?;

    let (source, home_dir) = if let Some(path) = override_data_dir {
        let source = if path == official_home {
            WorkspaceSource::Shared
        } else {
            WorkspaceSource::Standalone
        };
        (source, path)
    } else {
        match mode {
            WorkspaceMode::Auto => {
                if official_home.exists() {
                    (WorkspaceSource::Shared, official_home)
                } else {
                    (WorkspaceSource::Standalone, standalone_home)
                }
            }
            WorkspaceMode::Shared => (WorkspaceSource::Shared, official_home),
            WorkspaceMode::Standalone => (WorkspaceSource::Standalone, standalone_home),
        }
    };

    Ok(WorkspaceSummary {
        source,
        profiles_dir: home_dir.join("profiles"),
        logs_dir: home_dir.join("logs"),
        backups_dir: home_dir.join("tui-backups"),
        verge_config_path: home_dir.join("verge.yaml"),
        base_config_path: home_dir.join("config.yaml"),
        runtime_config_path: home_dir.join("clash-verge.yaml"),
        profiles_path: home_dir.join("profiles.yaml"),
        socket_path: controller_socket_path(source, &home_dir)?,
        daemon_socket_path: default_daemon_socket_path(&home_dir)?,
        daemon_state_path: home_dir.join("tui-daemon-state.json"),
        home_dir,
    })
}

fn app_data_dir(app_id: &str) -> Result<PathBuf> {
    let base = BaseDirs::new().ok_or_else(|| anyhow!("failed to resolve platform data directory"))?;
    Ok(base.data_local_dir().join(app_id))
}

fn controller_socket_path(source: WorkspaceSource, home_dir: &Path) -> Result<PathBuf> {
    if source == WorkspaceSource::Shared {
        return default_shared_socket_path();
    }

    let hash = stable_hash(home_dir.to_string_lossy().as_ref());

    #[cfg(unix)]
    {
        let tmp_dir = Path::new("/tmp");
        if tmp_dir.exists() {
            return Ok(tmp_dir.join(format!("clash-verge-rev-tui-core-{hash:016x}.sock")));
        }

        let base = BaseDirs::new().ok_or_else(|| anyhow!("failed to resolve standalone socket path"))?;
        return Ok(base
            .home_dir()
            .join(".config")
            .join(format!("clash-verge-rev-tui-core-{hash:016x}.sock")));
    }

    #[cfg(windows)]
    {
        return Ok(PathBuf::from(format!(r"\\.\pipe\clash-verge-rev-tui-core-{hash:016x}")));
    }

    #[allow(unreachable_code)]
    Err(anyhow!("unsupported platform")).context("unable to resolve controller socket path")
}

fn default_shared_socket_path() -> Result<PathBuf> {
    #[cfg(unix)]
    {
        let tmp_dir = Path::new("/tmp");
        if tmp_dir.exists() {
            return Ok(PathBuf::from("/tmp/verge/verge-mihomo.sock"));
        }

        let base = BaseDirs::new().ok_or_else(|| anyhow!("failed to resolve unix socket path"))?;
        return Ok(base.home_dir().join(".config").join("verge").join("verge-mihomo.sock"));
    }

    #[cfg(windows)]
    {
        return Ok(PathBuf::from(r"\\.\pipe\verge-mihomo"));
    }

    #[allow(unreachable_code)]
    Err(anyhow!("unsupported platform")).context("unable to resolve default controller socket path")
}

fn default_daemon_socket_path(home_dir: &Path) -> Result<PathBuf> {
    let hash = stable_hash(home_dir.to_string_lossy().as_ref());

    #[cfg(unix)]
    {
        let tmp_dir = Path::new("/tmp");
        if tmp_dir.exists() {
            return Ok(tmp_dir.join(format!("clash-verge-rev-tui-{hash:016x}.sock")));
        }

        let base = BaseDirs::new().ok_or_else(|| anyhow!("failed to resolve daemon socket path"))?;
        return Ok(base
            .home_dir()
            .join(".config")
            .join(format!("clash-verge-rev-tui-{hash:016x}.sock")));
    }

    #[cfg(windows)]
    {
        return Ok(PathBuf::from(format!(r"\\.\pipe\clash-verge-rev-tui-{hash:016x}")));
    }

    #[allow(unreachable_code)]
    Err(anyhow!("unsupported platform")).context("unable to resolve daemon socket path")
}

fn stable_hash(value: &str) -> u64 {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x00000100000001b3;

    let mut hash = OFFSET;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}
