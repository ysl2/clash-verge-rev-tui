use std::collections::BTreeMap;

use crate::model::{CoreState, LogEntry, ProfileItem, RuntimeOwner, Snapshot, Tab, WorkspaceSource};
use crate::service::{connection_bucket_name, current_profile_items};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Good,
    Warn,
    Error,
    Muted,
}

#[derive(Debug, Clone)]
pub struct ItemLine {
    pub label: String,
    pub meta: String,
    pub label_tone: Tone,
    pub meta_tone: Tone,
}

#[derive(Debug, Clone)]
pub struct DetailRow {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

#[derive(Debug, Clone)]
pub struct TabView {
    pub left_title: String,
    pub left_items: Vec<ItemLine>,
    pub center_title: String,
    pub center_items: Vec<ItemLine>,
    pub center_interactive: bool,
    pub right_title: String,
    pub right_rows: Vec<DetailRow>,
    pub right_notes: Vec<String>,
}

pub fn build_tab_view(snapshot: &Snapshot, tab: Tab, primary_index: usize, secondary_index: usize) -> TabView {
    match tab {
        Tab::Home => build_home_view(snapshot, primary_index),
        Tab::Proxies => build_proxies_view(snapshot, primary_index, secondary_index),
        Tab::Profiles => build_profiles_view(snapshot, primary_index, secondary_index),
        Tab::Connections => build_connections_view(snapshot, primary_index, secondary_index),
        Tab::Rules => build_rules_view(snapshot, primary_index, secondary_index),
        Tab::Logs => build_logs_view(snapshot, primary_index, secondary_index),
        Tab::Unlock => build_unlock_view(snapshot, primary_index),
        Tab::Settings => build_settings_view(snapshot, primary_index, secondary_index),
    }
}

pub fn pane_lengths(view: &TabView) -> (usize, usize, bool) {
    (view.left_items.len(), view.center_items.len(), view.center_interactive)
}

pub fn help_lines() -> Vec<String> {
    vec![
        "Tabs: 1-8 or Tab/Shift-Tab".to_string(),
        "Move: j/k or Up/Down".to_string(),
        "Focus child: l, Right, Enter".to_string(),
        "Back to parent: h, Left, Esc".to_string(),
        "Refresh snapshot: r".to_string(),
        "Apply action: space/s, or Enter in a child pane".to_string(),
        "Proxy mode: m in Proxies".to_string(),
        "Delay test: t in Proxies > members".to_string(),
        "Profile activate/update: space or u in Profiles".to_string(),
        "Profile import: i for remote URL, I for local file".to_string(),
        "Dangerous actions: x, then y/n confirm".to_string(),
        "Help: ?".to_string(),
        "Quit: q".to_string(),
    ]
}

pub fn format_bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = value as f64;
    let mut unit_index = 0usize;
    while size >= 1024.0 && unit_index < UNITS.len() - 1 {
        size /= 1024.0;
        unit_index += 1;
    }

    if unit_index == 0 {
        format!("{value} {}", UNITS[unit_index])
    } else {
        format!("{size:.2} {}", UNITS[unit_index])
    }
}

fn build_home_view(snapshot: &Snapshot, primary_index: usize) -> TabView {
    let current_profile = current_profile_name(snapshot);
    let total_profiles = current_profile_items(&snapshot.profiles).len();
    let proxy_groups = snapshot.proxies.groups.len();
    let proxy_nodes = snapshot.proxies.nodes.len();
    let connections = snapshot.controller.connections.len();

    let left_items = vec![
        item(
            "Runtime",
            online_text(snapshot),
            Tone::Accent,
            online_tone(snapshot.controller.online),
        ),
        item(
            "Network",
            snapshot
                .controller
                .live_config
                .as_ref()
                .map(|config| config.mode.clone())
                .or_else(|| snapshot.runtime_clash.mode.clone())
                .unwrap_or_else(|| "-".to_string()),
            Tone::Accent,
            Tone::Neutral,
        ),
        item("Profiles", total_profiles.to_string(), Tone::Accent, Tone::Neutral),
        item(
            "Controller",
            format!("{proxy_groups}g/{proxy_nodes}n"),
            Tone::Accent,
            Tone::Neutral,
        ),
        item(
            "Files",
            snapshot.workspace.source.label().to_string(),
            Tone::Accent,
            workspace_tone(snapshot.workspace.source),
        ),
        item("Logs", snapshot.logs.len().to_string(), Tone::Accent, Tone::Neutral),
        item(
            "Backups",
            format!("{}", snapshot.backup_count),
            Tone::Accent,
            Tone::Neutral,
        ),
    ];

    let section = primary_index.min(left_items.len().saturating_sub(1));
    let (center_title, center_items) = match section {
        0 => (
            "Runtime".to_string(),
            vec![
                item(
                    "status",
                    online_text(snapshot),
                    Tone::Muted,
                    online_tone(snapshot.controller.online),
                ),
                item(
                    "transport",
                    snapshot
                        .controller
                        .transport
                        .clone()
                        .unwrap_or_else(|| "offline".to_string()),
                    Tone::Muted,
                    Tone::Accent,
                ),
                item(
                    "owner",
                    snapshot.runtime_owner.label().to_string(),
                    Tone::Muted,
                    runtime_owner_tone(snapshot.runtime_owner),
                ),
                item(
                    "state",
                    snapshot.core_state.label().to_string(),
                    Tone::Muted,
                    core_state_tone(snapshot.core_state),
                ),
                item(
                    "core",
                    snapshot
                        .verge
                        .clash_core
                        .clone()
                        .unwrap_or_else(|| "verge-mihomo".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "version",
                    snapshot.controller.version.clone().unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "socket",
                    snapshot
                        .runtime_probe
                        .configured_controller_socket
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| snapshot.workspace.socket_path.display().to_string()),
                    Tone::Muted,
                    if snapshot.runtime_probe.controller_socket_exists {
                        Tone::Good
                    } else {
                        Tone::Warn
                    },
                ),
                item(
                    "service",
                    if snapshot.runtime_probe.service_ipc_available {
                        "ready".to_string()
                    } else {
                        "offline".to_string()
                    },
                    Tone::Muted,
                    if snapshot.runtime_probe.service_ipc_available {
                        Tone::Good
                    } else {
                        Tone::Muted
                    },
                ),
                item(
                    "synced",
                    snapshot.collected_at.format("%H:%M:%S").to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
        ),
        1 => (
            "Network".to_string(),
            vec![
                item(
                    "system proxy",
                    if snapshot.system_proxy.actual_enabled {
                        "active".to_string()
                    } else {
                        bool_text(snapshot.verge.enable_system_proxy)
                    },
                    Tone::Muted,
                    if snapshot.system_proxy.actual_enabled {
                        Tone::Good
                    } else {
                        bool_tone(snapshot.verge.enable_system_proxy)
                    },
                ),
                item(
                    "mixed",
                    port_text(snapshot.runtime_clash.mixed_port),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "socks",
                    port_text(snapshot.runtime_clash.socks_port),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "http",
                    port_text(snapshot.runtime_clash.port),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "allow-lan",
                    bool_text(snapshot.runtime_clash.allow_lan),
                    Tone::Muted,
                    bool_tone(snapshot.runtime_clash.allow_lan),
                ),
                item(
                    "ipv6",
                    bool_text(snapshot.runtime_clash.ipv6),
                    Tone::Muted,
                    bool_tone(snapshot.runtime_clash.ipv6),
                ),
                item(
                    "tun",
                    if snapshot
                        .controller
                        .live_config
                        .as_ref()
                        .is_some_and(|config| config.tun.enable)
                    {
                        "active".to_string()
                    } else {
                        bool_text(snapshot.verge.enable_tun_mode)
                    },
                    Tone::Muted,
                    if snapshot
                        .controller
                        .live_config
                        .as_ref()
                        .is_some_and(|config| config.tun.enable)
                    {
                        Tone::Good
                    } else {
                        bool_tone(snapshot.verge.enable_tun_mode)
                    },
                ),
            ],
        ),
        2 => (
            "Profiles".to_string(),
            vec![
                item("current", current_profile.clone(), Tone::Muted, Tone::Accent),
                item("profiles", total_profiles.to_string(), Tone::Muted, Tone::Neutral),
                item(
                    "selected",
                    current_profile_selected(snapshot).unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "update interval",
                    current_profile_update_interval(snapshot).unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
        ),
        3 => (
            "Controller".to_string(),
            vec![
                item("groups", proxy_groups.to_string(), Tone::Muted, Tone::Neutral),
                item("nodes", proxy_nodes.to_string(), Tone::Muted, Tone::Neutral),
                item("rules", snapshot.rules.len().to_string(), Tone::Muted, Tone::Neutral),
                item("connections", connections.to_string(), Tone::Muted, Tone::Neutral),
                item(
                    "upload",
                    format_bytes(snapshot.controller.upload_total),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "download",
                    format_bytes(snapshot.controller.download_total),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
        ),
        4 => (
            "Files".to_string(),
            vec![
                item(
                    "home",
                    snapshot.workspace.home_dir.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "verge.yaml",
                    snapshot.workspace.verge_config_path.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "config.yaml",
                    snapshot.workspace.base_config_path.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "clash-verge.yaml",
                    snapshot.workspace.runtime_config_path.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "profiles.yaml",
                    snapshot.workspace.profiles_path.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
        ),
        5 => (
            "Logs".to_string(),
            snapshot
                .logs
                .iter()
                .rev()
                .take(8)
                .map(|entry| item(entry.level.clone(), entry.message.clone(), Tone::Muted, log_tone(entry)))
                .collect(),
        ),
        _ => (
            "Backups".to_string(),
            vec![
                item(
                    "dir",
                    snapshot.workspace.backups_dir.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item("count", snapshot.backup_count.to_string(), Tone::Muted, Tone::Accent),
            ],
        ),
    };

    let right_rows = vec![
        detail(
            "workspace",
            snapshot.workspace.source.label().to_string(),
            workspace_tone(snapshot.workspace.source),
        ),
        detail(
            "controller",
            online_text(snapshot),
            online_tone(snapshot.controller.online),
        ),
        detail(
            "transport",
            snapshot.controller.transport.clone().unwrap_or_else(|| "-".to_string()),
            Tone::Accent,
        ),
        detail(
            "takeover",
            if snapshot.runtime_probe.takeover_allowed {
                "ready".to_string()
            } else {
                "blocked".to_string()
            },
            if snapshot.runtime_probe.takeover_allowed {
                Tone::Good
            } else {
                Tone::Warn
            },
        ),
        detail("profile", current_profile, Tone::Accent),
        detail("connections", connections.to_string(), Tone::Neutral),
        detail("rules", snapshot.rules.len().to_string(), Tone::Neutral),
    ];

    let mut right_notes = vec![
        format!("home: {}", snapshot.workspace.home_dir.display()),
        format!(
            "controller socket: {}",
            snapshot
                .runtime_probe
                .configured_controller_socket
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| snapshot.workspace.socket_path.display().to_string())
        ),
        format!(
            "controller socket exists: {}",
            if snapshot.runtime_probe.controller_socket_exists {
                "yes"
            } else {
                "no"
            }
        ),
        format!(
            "service ipc: {}",
            if snapshot.runtime_probe.service_ipc_available {
                "ready"
            } else {
                "offline"
            }
        ),
        format!(
            "official core: {}",
            if snapshot.runtime_probe.official_core_detected {
                "detected"
            } else {
                "missing"
            }
        ),
        format!(
            "takeover: {}",
            if snapshot.runtime_probe.takeover_allowed {
                "ready"
            } else {
                "blocked"
            }
        ),
    ];

    if let Some(note) = &snapshot.runtime_probe.note {
        right_notes.push(format!("runtime note: {note}"));
    }
    if let Some(error) = &snapshot.controller.error {
        right_notes.push(format!("controller error: {error}"));
    }

    TabView {
        left_title: "Dashboard".to_string(),
        left_items,
        center_title,
        center_items,
        center_interactive: false,
        right_title: "Overview".to_string(),
        right_rows,
        right_notes,
    }
}

fn build_proxies_view(snapshot: &Snapshot, primary_index: usize, secondary_index: usize) -> TabView {
    let left_items = snapshot
        .proxies
        .groups
        .iter()
        .map(|group| {
            item(
                group.name.clone(),
                group.current.clone().unwrap_or_else(|| group.kind.clone()),
                Tone::Accent,
                if group.live { Tone::Good } else { Tone::Muted },
            )
        })
        .collect::<Vec<_>>();

    let selected_group = snapshot
        .proxies
        .groups
        .get(primary_index.min(snapshot.proxies.groups.len().saturating_sub(1)));

    let center_items = selected_group
        .map(|group| {
            group
                .members
                .iter()
                .map(|member| {
                    let node = snapshot.proxies.nodes.get(member);
                    let is_current = group.current.as_deref() == Some(member.as_str());
                    item(
                        member.clone(),
                        if is_current {
                            "current".to_string()
                        } else {
                            node.and_then(|entry| Some(entry.kind.clone()))
                                .unwrap_or_else(|| "-".to_string())
                        },
                        if is_current { Tone::Good } else { Tone::Neutral },
                        node.and_then(|entry| entry.alive)
                            .map(alive_tone)
                            .unwrap_or(Tone::Muted),
                    )
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let selected_member = selected_group.and_then(|group| {
        group
            .members
            .get(secondary_index.min(group.members.len().saturating_sub(1)))
    });
    let selected_node = selected_member.and_then(|member| snapshot.proxies.nodes.get(member));

    let mut right_rows = Vec::new();
    if let Some(group) = selected_group {
        right_rows.push(detail("group", group.name.clone(), Tone::Accent));
        right_rows.push(detail("type", group.kind.clone(), Tone::Neutral));
        right_rows.push(detail(
            "selected",
            group.current.clone().unwrap_or_else(|| "-".to_string()),
            Tone::Good,
        ));
        right_rows.push(detail("members", group.members.len().to_string(), Tone::Neutral));
        right_rows.push(detail(
            "source",
            if group.live {
                "live controller"
            } else {
                "runtime config"
            }
            .to_string(),
            if group.live { Tone::Good } else { Tone::Muted },
        ));
    }
    if let Some(member) = selected_member {
        right_rows.push(detail("candidate", member.clone(), Tone::Accent));
    }
    if let Some(node) = selected_node {
        right_rows.push(detail("kind", node.kind.clone(), Tone::Neutral));
        right_rows.push(detail(
            "alive",
            node.alive
                .map(|alive| if alive { "yes" } else { "no" })
                .unwrap_or("-")
                .to_string(),
            node.alive.map(alive_tone).unwrap_or(Tone::Muted),
        ));
        right_rows.push(detail(
            "udp",
            node.udp
                .map(|value| if value { "yes" } else { "no" })
                .unwrap_or("-")
                .to_string(),
            node.udp
                .map(|value| if value { Tone::Good } else { Tone::Warn })
                .unwrap_or(Tone::Muted),
        ));
        right_rows.push(detail(
            "endpoint",
            match (&node.server, node.port) {
                (Some(server), Some(port)) => format!("{server}:{port}"),
                _ => "-".to_string(),
            },
            Tone::Neutral,
        ));
    }

    let mut right_notes = vec![if snapshot.controller.online {
        "space/s switches the selected group member through mihomo IPC".to_string()
    } else {
        "controller offline; proxy list falls back to clash-verge.yaml".to_string()
    }];
    if let Some(error) = &snapshot.controller.error {
        right_notes.push(error.clone());
    }

    TabView {
        left_title: "Groups".to_string(),
        left_items,
        center_title: selected_group
            .map(|group| group.name.clone())
            .unwrap_or_else(|| "Members".to_string()),
        center_items,
        center_interactive: selected_group.is_some(),
        right_title: "Selection".to_string(),
        right_rows,
        right_notes,
    }
}

fn build_profiles_view(snapshot: &Snapshot, primary_index: usize, secondary_index: usize) -> TabView {
    let profiles = current_profile_items(&snapshot.profiles);
    let left_items = profiles
        .iter()
        .map(|profile| {
            let name = profile_name(profile);
            let is_current = snapshot.profiles.current.as_deref() == Some(profile.uid.as_str());
            let meta = if is_current {
                "current".to_string()
            } else {
                profile.kind.clone()
            };
            item(
                name,
                meta,
                Tone::Accent,
                if is_current { Tone::Good } else { Tone::Muted },
            )
        })
        .collect::<Vec<_>>();

    let selected_profile = profiles
        .get(primary_index.min(profiles.len().saturating_sub(1)))
        .copied();
    let center_items = selected_profile
        .map(profile_entries)
        .unwrap_or_default()
        .into_iter()
        .map(|(label, meta)| item(label, meta, Tone::Muted, Tone::Neutral))
        .collect::<Vec<_>>();

    let selected_entry = center_items.get(secondary_index.min(center_items.len().saturating_sub(1)));

    let mut right_rows = Vec::new();
    if let Some(profile) = selected_profile {
        right_rows.push(detail("profile", profile_name(profile), Tone::Accent));
        right_rows.push(detail("uid", profile.uid.clone(), Tone::Muted));
        right_rows.push(detail("type", profile.kind.clone(), Tone::Neutral));
        right_rows.push(detail(
            "file",
            profile.file.clone().unwrap_or_else(|| "-".to_string()),
            Tone::Neutral,
        ));
        right_rows.push(detail(
            "url",
            profile.url.clone().unwrap_or_else(|| "-".to_string()),
            Tone::Neutral,
        ));
        if let Some(extra) = profile.extra {
            right_rows.push(detail(
                "usage",
                format!(
                    "{}/{}",
                    format_bytes(extra.upload + extra.download),
                    format_bytes(extra.total)
                ),
                Tone::Neutral,
            ));
            right_rows.push(detail("expire", format_epoch(extra.expire), Tone::Neutral));
        }
    }
    if let Some(entry) = selected_entry {
        right_rows.push(detail("entry", entry.label.clone(), Tone::Accent));
        right_rows.push(detail("value", entry.meta.clone(), Tone::Neutral));
    }

    TabView {
        left_title: "Profiles".to_string(),
        left_items,
        center_title: selected_profile
            .map(profile_name)
            .unwrap_or_else(|| "Profile".to_string()),
        center_items,
        center_interactive: selected_profile.is_some() && !snapshot.profiles.items.is_empty(),
        right_title: "Profile Detail".to_string(),
        right_rows,
        right_notes: vec![
            "profiles come from profiles.yaml in the shared clash-verge-rev workspace".to_string(),
            "this pane tracks remote/local subscriptions only; built-in merge/script assets stay visible as linked entries".to_string(),
        ],
    }
}

fn build_connections_view(snapshot: &Snapshot, primary_index: usize, secondary_index: usize) -> TabView {
    let mut buckets = vec![("All".to_string(), snapshot.controller.connections.len())];
    let mut counts = BTreeMap::<String, usize>::new();
    for connection in &snapshot.controller.connections {
        *counts.entry(connection_bucket_name(connection)).or_default() += 1;
    }
    buckets.extend(counts.into_iter().map(|(name, count)| (name, count)));

    let left_items = buckets
        .iter()
        .map(|(name, count)| item(name.clone(), count.to_string(), Tone::Accent, Tone::Neutral))
        .collect::<Vec<_>>();

    let selected_bucket = buckets
        .get(primary_index.min(buckets.len().saturating_sub(1)))
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| "All".to_string());

    let filtered_connections = snapshot
        .controller
        .connections
        .iter()
        .filter(|connection| {
            if selected_bucket == "All" {
                true
            } else {
                connection_bucket_name(connection) == selected_bucket
            }
        })
        .collect::<Vec<_>>();

    let center_items = filtered_connections
        .iter()
        .map(|connection| {
            item(
                connection_label(connection),
                format!(
                    "{}/{}",
                    format_bytes(connection.upload),
                    format_bytes(connection.download)
                ),
                Tone::Neutral,
                Tone::Accent,
            )
        })
        .collect::<Vec<_>>();

    let selected_connection = filtered_connections
        .get(secondary_index.min(filtered_connections.len().saturating_sub(1)))
        .copied();

    let mut right_rows = Vec::new();
    if let Some(connection) = selected_connection {
        right_rows.push(detail("host", connection_label(connection), Tone::Accent));
        right_rows.push(detail(
            "type",
            format!("{} / {}", connection.metadata.kind, connection.metadata.network),
            Tone::Neutral,
        ));
        right_rows.push(detail("rule", connection.rule.clone(), Tone::Neutral));
        right_rows.push(detail(
            "payload",
            empty_dash(connection.rule_payload.clone()),
            Tone::Neutral,
        ));
        right_rows.push(detail("chain", connection.chains.join(" -> "), Tone::Neutral));
        right_rows.push(detail(
            "source",
            format!("{}:{}", connection.metadata.source_ip, connection.metadata.source_port),
            Tone::Muted,
        ));
        right_rows.push(detail(
            "destination",
            format!(
                "{}:{}",
                empty_dash(connection.metadata.destination_ip.clone()),
                empty_dash(connection.metadata.destination_port.clone())
            ),
            Tone::Neutral,
        ));
        right_rows.push(detail(
            "remote",
            empty_dash(connection.metadata.remote_destination.clone()),
            Tone::Neutral,
        ));
        right_rows.push(detail("upload", format_bytes(connection.upload), Tone::Neutral));
        right_rows.push(detail("download", format_bytes(connection.download), Tone::Neutral));
    }

    let mut right_notes = vec![
        if snapshot.controller.online {
            "live connections come from /connections over mihomo IPC".to_string()
        } else {
            "controller offline; there is no live connection stream".to_string()
        },
        format!("total upload: {}", format_bytes(snapshot.controller.upload_total)),
        format!("total download: {}", format_bytes(snapshot.controller.download_total)),
    ];

    if let Some(memory) = snapshot.controller.memory {
        right_notes.push(format!("core memory: {}", format_bytes(memory)));
    }

    TabView {
        left_title: "Buckets".to_string(),
        left_items,
        center_title: selected_bucket,
        center_items,
        center_interactive: !filtered_connections.is_empty(),
        right_title: "Connection Detail".to_string(),
        right_rows,
        right_notes,
    }
}

fn build_rules_view(snapshot: &Snapshot, primary_index: usize, secondary_index: usize) -> TabView {
    let mut bucket_counts = BTreeMap::<String, usize>::new();
    for rule in &snapshot.rules {
        *bucket_counts.entry(rule.kind.clone()).or_default() += 1;
    }

    let mut buckets = vec![("All".to_string(), snapshot.rules.len())];
    buckets.extend(bucket_counts);

    let left_items = buckets
        .iter()
        .map(|(name, count)| item(name.clone(), count.to_string(), Tone::Accent, Tone::Neutral))
        .collect::<Vec<_>>();

    let selected_bucket = buckets
        .get(primary_index.min(buckets.len().saturating_sub(1)))
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| "All".to_string());

    let filtered_rules = snapshot
        .rules
        .iter()
        .filter(|rule| selected_bucket == "All" || rule.kind == selected_bucket)
        .collect::<Vec<_>>();

    let center_items = filtered_rules
        .iter()
        .map(|rule| item(rule.payload.clone(), rule.proxy.clone(), Tone::Neutral, Tone::Accent))
        .collect::<Vec<_>>();

    let selected_rule = filtered_rules
        .get(secondary_index.min(filtered_rules.len().saturating_sub(1)))
        .copied();

    let right_rows = selected_rule
        .map(|rule| {
            vec![
                detail("index", rule.index.to_string(), Tone::Muted),
                detail("type", rule.kind.clone(), Tone::Accent),
                detail("payload", rule.payload.clone(), Tone::Neutral),
                detail("proxy", rule.proxy.clone(), Tone::Neutral),
                detail(
                    "source",
                    if rule.live { "live controller" } else { "runtime config" }.to_string(),
                    if rule.live { Tone::Good } else { Tone::Muted },
                ),
            ]
        })
        .unwrap_or_default();

    TabView {
        left_title: "Rule Types".to_string(),
        left_items,
        center_title: selected_bucket,
        center_items,
        center_interactive: !filtered_rules.is_empty(),
        right_title: "Rule Detail".to_string(),
        right_rows,
        right_notes: vec![
            "rules mirror the same order as clash-verge-rev".to_string(),
            "offline mode falls back to clash-verge.yaml".to_string(),
        ],
    }
}

fn build_logs_view(snapshot: &Snapshot, primary_index: usize, secondary_index: usize) -> TabView {
    let log_levels = ["all", "info", "warning", "error"];
    let left_items = log_levels
        .iter()
        .map(|level| {
            let count = if *level == "all" {
                snapshot.logs.len()
            } else {
                snapshot.logs.iter().filter(|entry| entry.level == *level).count()
            };
            item(level.to_string(), count.to_string(), Tone::Accent, Tone::Neutral)
        })
        .collect::<Vec<_>>();

    let selected_level = log_levels
        .get(primary_index.min(log_levels.len().saturating_sub(1)))
        .copied()
        .unwrap_or("all");

    let filtered_logs = snapshot
        .logs
        .iter()
        .filter(|entry| selected_level == "all" || entry.level == selected_level)
        .collect::<Vec<_>>();

    let center_items = filtered_logs
        .iter()
        .map(|entry| {
            item(
                entry.message.clone(),
                format!("{} {}", empty_dash(entry.timestamp.clone()), entry.source),
                Tone::Neutral,
                log_tone(entry),
            )
        })
        .collect::<Vec<_>>();

    let selected_log = filtered_logs
        .get(secondary_index.min(filtered_logs.len().saturating_sub(1)))
        .copied();

    let right_rows = selected_log
        .map(|entry| {
            vec![
                detail("level", entry.level.clone(), log_tone(entry)),
                detail("time", empty_dash(entry.timestamp.clone()), Tone::Neutral),
                detail("source", entry.source.clone(), Tone::Accent),
                detail("message", entry.message.clone(), Tone::Neutral),
            ]
        })
        .unwrap_or_default();

    let mut notes = vec!["logs come from latest.log and service_latest.log".to_string()];
    if let Some(entry) = selected_log {
        notes.push(entry.raw.clone());
    }

    TabView {
        left_title: "Log Levels".to_string(),
        left_items,
        center_title: selected_level.to_string(),
        center_items,
        center_interactive: !filtered_logs.is_empty(),
        right_title: "Log Detail".to_string(),
        right_rows,
        right_notes: notes,
    }
}

fn build_unlock_view(snapshot: &Snapshot, primary_index: usize) -> TabView {
    let tests = snapshot.verge.test_list.clone().unwrap_or_default();

    let left_items = tests
        .iter()
        .map(|test| {
            item(
                test.name.clone().unwrap_or_else(|| "Unnamed".to_string()),
                test.url.clone().unwrap_or_else(|| "-".to_string()),
                Tone::Accent,
                Tone::Neutral,
            )
        })
        .collect::<Vec<_>>();

    let selected = tests.get(primary_index.min(tests.len().saturating_sub(1)));
    let center_items = selected
        .map(|test| {
            vec![
                item(
                    "url",
                    test.url.clone().unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "icon",
                    if test.icon.as_ref().is_some_and(|icon| !icon.is_empty()) {
                        "inline svg".to_string()
                    } else {
                        "-".to_string()
                    },
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ]
        })
        .unwrap_or_default();

    let right_rows = selected
        .map(|item| {
            vec![
                detail(
                    "name",
                    item.name.clone().unwrap_or_else(|| "Unnamed".to_string()),
                    Tone::Accent,
                ),
                detail(
                    "url",
                    item.url.clone().unwrap_or_else(|| "-".to_string()),
                    Tone::Neutral,
                ),
                detail(
                    "workspace",
                    snapshot.workspace.source.label().to_string(),
                    workspace_tone(snapshot.workspace.source),
                ),
            ]
        })
        .unwrap_or_default();

    TabView {
        left_title: "Unlock Tests".to_string(),
        left_items,
        center_title: selected
            .and_then(|item| item.name.clone())
            .unwrap_or_else(|| "Unlock".to_string()),
        center_items,
        center_interactive: false,
        right_title: "Test Detail".to_string(),
        right_rows,
        right_notes: vec![
            "this first TUI pass reads the same configured unlock targets as clash-verge-rev".to_string(),
            "active media unlock probing is still delegated to the GUI path for now.".to_string(),
        ],
    }
}

fn build_settings_view(snapshot: &Snapshot, primary_index: usize, secondary_index: usize) -> TabView {
    let categories = vec![
        ("System", "proxy + launch"),
        ("Clash", "mode + core"),
        ("Runtime", "live controller"),
        ("Paths", snapshot.workspace.source.label()),
        ("Flags", "behavior"),
    ];

    let left_items = categories
        .iter()
        .map(|(label, meta)| item((*label).to_string(), (*meta).to_string(), Tone::Accent, Tone::Muted))
        .collect::<Vec<_>>();

    let category = categories
        .get(primary_index.min(categories.len().saturating_sub(1)))
        .map(|(label, _)| *label)
        .unwrap_or("System");

    let (center_items, preview) = match category {
        "System" => (
            vec![
                item(
                    "system proxy",
                    if snapshot.system_proxy.actual_enabled {
                        "active".to_string()
                    } else {
                        bool_text(snapshot.verge.enable_system_proxy)
                    },
                    Tone::Muted,
                    if snapshot.system_proxy.actual_enabled {
                        Tone::Good
                    } else {
                        bool_tone(snapshot.verge.enable_system_proxy)
                    },
                ),
                item(
                    "tun mode",
                    if snapshot
                        .controller
                        .live_config
                        .as_ref()
                        .is_some_and(|config| config.tun.enable)
                    {
                        "active".to_string()
                    } else {
                        bool_text(snapshot.verge.enable_tun_mode)
                    },
                    Tone::Muted,
                    if snapshot
                        .controller
                        .live_config
                        .as_ref()
                        .is_some_and(|config| config.tun.enable)
                    {
                        Tone::Good
                    } else {
                        bool_tone(snapshot.verge.enable_tun_mode)
                    },
                ),
                item(
                    "auto launch",
                    bool_text(snapshot.verge.enable_auto_launch),
                    Tone::Muted,
                    bool_tone(snapshot.verge.enable_auto_launch),
                ),
                item(
                    "silent start",
                    bool_text(snapshot.verge.enable_silent_start),
                    Tone::Muted,
                    bool_tone(snapshot.verge.enable_silent_start),
                ),
            ],
            vec![
                format!(
                    "system proxy target: {}",
                    snapshot.system_proxy.server.clone().unwrap_or_else(|| "-".to_string())
                ),
                format!(
                    "pac mode: {}",
                    if snapshot.system_proxy.pac_enabled { "on" } else { "off" }
                ),
                format!(
                    "pac url: {}",
                    snapshot.system_proxy.pac_url.clone().unwrap_or_else(|| "-".to_string())
                ),
                format!(
                    "bypass: {}",
                    snapshot.system_proxy.bypass.clone().unwrap_or_else(|| "-".to_string())
                ),
            ],
        ),
        "Clash" => (
            vec![
                item(
                    "mode",
                    snapshot
                        .controller
                        .live_config
                        .as_ref()
                        .map(|config| config.mode.clone())
                        .or_else(|| snapshot.runtime_clash.mode.clone())
                        .unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "mixed",
                    port_text(snapshot.runtime_clash.mixed_port),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "socks",
                    port_text(snapshot.runtime_clash.socks_port),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "http",
                    port_text(snapshot.runtime_clash.port),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "allow-lan",
                    bool_text(snapshot.runtime_clash.allow_lan),
                    Tone::Muted,
                    bool_tone(snapshot.runtime_clash.allow_lan),
                ),
                item(
                    "ipv6",
                    bool_text(snapshot.runtime_clash.ipv6),
                    Tone::Muted,
                    bool_tone(snapshot.runtime_clash.ipv6),
                ),
                item(
                    "controller",
                    opt_text(snapshot.runtime_clash.external_controller.clone()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "log-level",
                    opt_text(snapshot.runtime_clash.log_level.clone()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "restart core",
                    if snapshot.capabilities.core_restart_write {
                        "execute".to_string()
                    } else {
                        "blocked".to_string()
                    },
                    Tone::Muted,
                    if snapshot.capabilities.core_restart_write {
                        Tone::Warn
                    } else {
                        Tone::Muted
                    },
                ),
                item(
                    "groups",
                    snapshot.proxies.groups.len().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item("rules", snapshot.rules.len().to_string(), Tone::Muted, Tone::Neutral),
            ],
            vec![
                "m in Proxies cycles rule/global/direct".to_string(),
                "Enter or space on `restart core` sends a controller restart".to_string(),
            ],
        ),
        "Runtime" => (
            vec![
                item(
                    "online",
                    online_text(snapshot),
                    Tone::Muted,
                    online_tone(snapshot.controller.online),
                ),
                item(
                    "transport",
                    snapshot.controller.transport.clone().unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Accent,
                ),
                item(
                    "owner",
                    snapshot.runtime_owner.label().to_string(),
                    Tone::Muted,
                    runtime_owner_tone(snapshot.runtime_owner),
                ),
                item(
                    "core state",
                    snapshot.core_state.label().to_string(),
                    Tone::Muted,
                    core_state_tone(snapshot.core_state),
                ),
                item(
                    "version",
                    snapshot.controller.version.clone().unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "configured socket",
                    snapshot
                        .runtime_probe
                        .configured_controller_socket
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| snapshot.workspace.socket_path.display().to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "socket exists",
                    if snapshot.runtime_probe.controller_socket_exists {
                        "yes".to_string()
                    } else {
                        "no".to_string()
                    },
                    Tone::Muted,
                    if snapshot.runtime_probe.controller_socket_exists {
                        Tone::Good
                    } else {
                        Tone::Warn
                    },
                ),
                item(
                    "service ipc",
                    if snapshot.runtime_probe.service_ipc_available {
                        "ready".to_string()
                    } else {
                        "offline".to_string()
                    },
                    Tone::Muted,
                    if snapshot.runtime_probe.service_ipc_available {
                        Tone::Good
                    } else {
                        Tone::Muted
                    },
                ),
                item(
                    "official core",
                    if snapshot.runtime_probe.official_core_detected {
                        "detected".to_string()
                    } else {
                        "missing".to_string()
                    },
                    Tone::Muted,
                    if snapshot.runtime_probe.official_core_detected {
                        Tone::Warn
                    } else {
                        Tone::Neutral
                    },
                ),
                item(
                    "takeover",
                    if snapshot.runtime_probe.takeover_allowed {
                        "ready".to_string()
                    } else {
                        "blocked".to_string()
                    },
                    Tone::Muted,
                    if snapshot.runtime_probe.takeover_allowed {
                        Tone::Good
                    } else {
                        Tone::Warn
                    },
                ),
                item(
                    "connections",
                    snapshot.controller.connections.len().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "upload",
                    format_bytes(snapshot.controller.upload_total),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "download",
                    format_bytes(snapshot.controller.download_total),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "memory",
                    snapshot
                        .controller
                        .memory
                        .map(format_bytes)
                        .unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "start core",
                    if snapshot.capabilities.core_lifecycle_write {
                        "execute".to_string()
                    } else {
                        "blocked".to_string()
                    },
                    Tone::Muted,
                    if snapshot.capabilities.core_lifecycle_write {
                        Tone::Good
                    } else {
                        Tone::Muted
                    },
                ),
                item(
                    "stop core",
                    if snapshot.capabilities.core_stop_write {
                        "execute".to_string()
                    } else {
                        "blocked".to_string()
                    },
                    Tone::Muted,
                    if snapshot.capabilities.core_stop_write {
                        Tone::Warn
                    } else {
                        Tone::Muted
                    },
                ),
                item(
                    "daemon pid",
                    snapshot
                        .daemon_pid
                        .map(|pid| pid.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
            runtime_notes(snapshot),
        ),
        "Paths" => (
            vec![
                item(
                    "home",
                    snapshot.workspace.home_dir.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "profiles",
                    snapshot.workspace.profiles_dir.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "logs",
                    snapshot.workspace.logs_dir.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "backups",
                    snapshot.workspace.backups_dir.display().to_string(),
                    Tone::Muted,
                    Tone::Neutral,
                ),
                item(
                    "socket",
                    snapshot
                        .runtime_probe
                        .configured_controller_socket
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| snapshot.workspace.socket_path.display().to_string()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
            preview_lines(&snapshot.raw_files.profiles, 10),
        ),
        _ => (
            vec![
                item(
                    "proxy auto config",
                    bool_text(snapshot.verge.proxy_auto_config),
                    Tone::Muted,
                    bool_tone(snapshot.verge.proxy_auto_config),
                ),
                item(
                    "dns settings",
                    bool_text(snapshot.verge.enable_dns_settings),
                    Tone::Muted,
                    bool_tone(snapshot.verge.enable_dns_settings),
                ),
                item(
                    "close on switch",
                    bool_text(snapshot.verge.auto_close_connection),
                    Tone::Muted,
                    bool_tone(snapshot.verge.auto_close_connection),
                ),
                item(
                    "check updates",
                    bool_text(snapshot.verge.auto_check_update),
                    Tone::Muted,
                    bool_tone(snapshot.verge.auto_check_update),
                ),
                item(
                    "builtin enhanced",
                    bool_text(snapshot.verge.enable_builtin_enhanced),
                    Tone::Muted,
                    bool_tone(snapshot.verge.enable_builtin_enhanced),
                ),
                item(
                    "backup on change",
                    bool_text(snapshot.verge.auto_backup_on_change),
                    Tone::Muted,
                    bool_tone(snapshot.verge.auto_backup_on_change),
                ),
                item(
                    "tray display",
                    opt_text(snapshot.verge.tray_proxy_groups_display_mode.clone()),
                    Tone::Muted,
                    Tone::Neutral,
                ),
            ],
            preview_lines(&snapshot.raw_files.verge, 10),
        ),
    };

    let selected_item = center_items.get(secondary_index.min(center_items.len().saturating_sub(1)));
    let mut right_rows = vec![detail("category", category.to_string(), Tone::Accent)];
    if let Some(item) = selected_item {
        right_rows.push(detail("key", item.label.clone(), Tone::Muted));
        right_rows.push(detail("value", item.meta.clone(), item.meta_tone));
    }
    if category == "System" {
        right_rows.push(detail(
            "expected proxy",
            if snapshot.system_proxy.expected_enabled {
                "on".to_string()
            } else {
                "off".to_string()
            },
            if snapshot.system_proxy.expected_enabled {
                Tone::Good
            } else {
                Tone::Warn
            },
        ));
    }
    right_rows.push(detail(
        "workspace",
        snapshot.workspace.source.label().to_string(),
        workspace_tone(snapshot.workspace.source),
    ));

    TabView {
        left_title: "Settings".to_string(),
        left_items,
        center_title: category.to_string(),
        center_items,
        center_interactive: true,
        right_title: "Setting Detail".to_string(),
        right_rows,
        right_notes: preview,
    }
}

fn item(label: impl Into<String>, meta: impl Into<String>, label_tone: Tone, meta_tone: Tone) -> ItemLine {
    ItemLine {
        label: label.into(),
        meta: meta.into(),
        label_tone,
        meta_tone,
    }
}

fn detail(label: impl Into<String>, value: impl Into<String>, tone: Tone) -> DetailRow {
    DetailRow {
        label: label.into(),
        value: value.into(),
        tone,
    }
}

fn current_profile_name(snapshot: &Snapshot) -> String {
    current_profile_items(&snapshot.profiles)
        .into_iter()
        .find(|item| snapshot.profiles.current.as_deref() == Some(item.uid.as_str()))
        .map(profile_name)
        .unwrap_or_else(|| "-".to_string())
}

fn current_profile_selected(snapshot: &Snapshot) -> Option<String> {
    current_profile_items(&snapshot.profiles)
        .into_iter()
        .find(|item| snapshot.profiles.current.as_deref() == Some(item.uid.as_str()))
        .and_then(|item| {
            item.selected.first().map(|selected| {
                format!(
                    "{} -> {}",
                    opt_text(selected.name.clone()),
                    opt_text(selected.now.clone())
                )
            })
        })
}

fn current_profile_update_interval(snapshot: &Snapshot) -> Option<String> {
    current_profile_items(&snapshot.profiles)
        .into_iter()
        .find(|item| snapshot.profiles.current.as_deref() == Some(item.uid.as_str()))
        .and_then(|item| item.option.as_ref().and_then(|option| option.update_interval))
        .map(|value| format!("{value} min"))
}

fn online_text(snapshot: &Snapshot) -> String {
    if snapshot.controller.online {
        "online".to_string()
    } else if snapshot.core_state == CoreState::Starting {
        "starting".to_string()
    } else if snapshot.runtime_owner == RuntimeOwner::SelfManaged
        || (snapshot.runtime_owner == RuntimeOwner::External && snapshot.runtime_probe.official_core_detected)
    {
        "degraded".to_string()
    } else {
        "offline".to_string()
    }
}

fn online_tone(online: bool) -> Tone {
    if online { Tone::Good } else { Tone::Warn }
}

fn alive_tone(alive: bool) -> Tone {
    if alive { Tone::Good } else { Tone::Warn }
}

fn workspace_tone(source: WorkspaceSource) -> Tone {
    match source {
        WorkspaceSource::Shared => Tone::Good,
        WorkspaceSource::Standalone => Tone::Accent,
    }
}

fn runtime_owner_tone(owner: RuntimeOwner) -> Tone {
    match owner {
        RuntimeOwner::External => Tone::Good,
        RuntimeOwner::SelfManaged => Tone::Accent,
        RuntimeOwner::Unavailable => Tone::Warn,
    }
}

fn core_state_tone(state: CoreState) -> Tone {
    match state {
        CoreState::Running => Tone::Good,
        CoreState::Starting => Tone::Accent,
        CoreState::Stopped => Tone::Warn,
        CoreState::Error => Tone::Error,
    }
}

fn bool_tone(value: Option<bool>) -> Tone {
    match value {
        Some(true) => Tone::Good,
        Some(false) => Tone::Warn,
        None => Tone::Muted,
    }
}

fn bool_text(value: Option<bool>) -> String {
    match value {
        Some(true) => "on".to_string(),
        Some(false) => "off".to_string(),
        None => "-".to_string(),
    }
}

fn runtime_notes(snapshot: &Snapshot) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(note) = &snapshot.runtime_probe.note {
        notes.push(note.clone());
    }
    if let Some(error) = &snapshot.controller.error
        && !notes.iter().any(|note| note == error)
    {
        notes.push(error.clone());
    }
    if notes.is_empty() {
        notes.push("shared mode stays read-only until a controller-requiring action needs takeover.".to_string());
        notes.push(
            "explicit `start core` or a write action can attach via service IPC or fallback self-managed core."
                .to_string(),
        );
    }
    notes
}

fn port_text(value: Option<u16>) -> String {
    value.map(|value| value.to_string()).unwrap_or_else(|| "-".to_string())
}

fn opt_text(value: Option<String>) -> String {
    value
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "-".to_string())
}

fn profile_name(profile: &ProfileItem) -> String {
    profile
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| profile.uid.clone())
}

fn profile_entries(profile: &ProfileItem) -> Vec<(String, String)> {
    let mut entries = profile
        .selected
        .iter()
        .map(|selected| {
            (
                selected.name.clone().unwrap_or_else(|| "selection".to_string()),
                selected.now.clone().unwrap_or_else(|| "-".to_string()),
            )
        })
        .collect::<Vec<_>>();

    if let Some(option) = &profile.option {
        for (label, value) in [
            ("merge", option.merge.clone()),
            ("script", option.script.clone()),
            ("rules", option.rules.clone()),
            ("proxies", option.proxies.clone()),
            ("groups", option.groups.clone()),
        ] {
            if let Some(value) = value {
                entries.push((label.to_string(), value));
            }
        }
    }

    if entries.is_empty() {
        entries.push((
            "file".to_string(),
            profile.file.clone().unwrap_or_else(|| "-".to_string()),
        ));
    }

    entries
}

fn connection_label(connection: &crate::model::LiveConnection) -> String {
    if !connection.metadata.host.is_empty() {
        connection.metadata.host.clone()
    } else if !connection.metadata.remote_destination.is_empty() {
        connection.metadata.remote_destination.clone()
    } else if !connection.metadata.destination_ip.is_empty() {
        connection.metadata.destination_ip.clone()
    } else {
        connection.id.clone()
    }
}

fn empty_dash(value: String) -> String {
    if value.is_empty() { "-".to_string() } else { value }
}

fn preview_lines(raw: &str, limit: usize) -> Vec<String> {
    raw.lines().take(limit).map(ToString::to_string).collect()
}

fn format_epoch(value: u64) -> String {
    if value == 0 {
        return "-".to_string();
    }

    chrono::DateTime::from_timestamp(value as i64, 0)
        .map(|timestamp| {
            timestamp
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "-".to_string())
}

fn log_tone(entry: &LogEntry) -> Tone {
    match entry.level.as_str() {
        "error" => Tone::Error,
        "warning" => Tone::Warn,
        "debug" => Tone::Muted,
        _ => Tone::Good,
    }
}
