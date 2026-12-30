mod pw_thread;

use crimp_proto::config::{self, VirtualSinkRule};
use crimp_proto::detect::{HostEnvironment, analyze_topology, apply_suggested_rules};
use crimp_proto::ipc::{
    DefaultDeviceKind, DspOverrideChange, IpcRequest, IpcResponse, MetadataTarget,
    resolve_socket_path, send_request, start_ipc_server,
};
use crimp_proto::rules::cleanup_rules_with_nodes;
use crimp_proto::update;
use pw_thread::{PwCommand, spawn_pw_thread};
use serde_json::json;
use std::collections::HashSet;
use std::env;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::Arc;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Clone, PartialEq, Eq)]
enum VirtualSinkCmd {
    List,
    Add {
        name: String,
        description: Option<String>,
        channels: u32,
    },
    Remove {
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Daemon {
        config_path: Option<PathBuf>,
        socket_path: Option<String>,
    },
    Ui,
    Doctor {
        socket_path: Option<String>,
        json: bool,
    },
    Auto {
        socket_path: Option<String>,
        apply: bool,
        json: bool,
    },
    Update {
        check_only: bool,
        force: bool,
    },
    Check {
        config_path: Option<PathBuf>,
        json: bool,
    },
    Status {
        socket_path: Option<String>,
        json: bool,
    },
    Config {
        socket_path: Option<String>,
        json: bool,
    },
    Settings {
        socket_path: Option<String>,
        json: bool,
    },
    SetSetting {
        socket_path: Option<String>,
        key: String,
        value: Option<String>,
        json: bool,
    },
    SetDefaultDevice {
        socket_path: Option<String>,
        kind: DefaultDeviceKind,
        node_name: Option<String>,
        json: bool,
    },
    EnforceDefault {
        socket_path: Option<String>,
        kind: DefaultDeviceKind,
        enabled: bool,
        json: bool,
    },
    Graph {
        socket_path: Option<String>,
        json: bool,
    },
    BlockList {
        socket_path: Option<String>,
        json: bool,
    },
    Link {
        socket_path: Option<String>,
        output_node_id: u32,
        output_port_id: u32,
        input_node_id: u32,
        input_port_id: u32,
        replace_input: bool,
        persist: bool,
        json: bool,
    },
    Unlink {
        socket_path: Option<String>,
        link_id: u32,
        persist: bool,
        json: bool,
    },
    VirtualSink {
        socket_path: Option<String>,
        cmd: VirtualSinkCmd,
        json: bool,
    },
    Cleanup {
        socket_path: Option<String>,
        dry_run: bool,
        json: bool,
    },
    Ipc {
        socket_path: Option<String>,
        payload: String,
    },
    Reload {
        socket_path: Option<String>,
        json: bool,
    },
    SetQuantum {
        socket_path: Option<String>,
        change: DspOverrideChange,
        json: bool,
    },
    SetRate {
        socket_path: Option<String>,
        change: DspOverrideChange,
        json: bool,
    },
    Shutdown {
        socket_path: Option<String>,
        json: bool,
    },
    Help,
    Version,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let action = match parse_cli(&args) {
        Ok(action) => action,
        Err(msg) => {
            eprintln!("Argument error: {msg}\n");
            print_usage();
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help => {
            print_usage();
            ExitCode::SUCCESS
        }
        CliAction::Version => {
            println!("crimp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        CliAction::Ui => launch_gui(),
        CliAction::Doctor { socket_path, json } => run_doctor(socket_path, json),
        CliAction::Auto {
            socket_path,
            apply,
            json,
        } => run_auto(socket_path, apply, json),
        CliAction::Update { check_only, force } => run_update(check_only, force),
        CliAction::Check { config_path, json } => run_check(config_path, json),
        CliAction::Daemon {
            config_path,
            socket_path,
        } => {
            init_logging();
            run_daemon(config_path, socket_path)
        }
        CliAction::VirtualSink {
            socket_path,
            cmd,
            json,
        } => run_virtual_sink(socket_path, cmd, json),
        CliAction::Cleanup {
            socket_path,
            dry_run,
            json,
        } => run_cleanup(socket_path, dry_run, json),
        CliAction::EnforceDefault {
            socket_path,
            kind,
            enabled,
            json,
        } => run_enforce_default(socket_path, kind, enabled, json),
        CliAction::Ipc {
            socket_path,
            payload,
        } => run_raw_ipc(socket_path, payload),
        other => run_client_command(other),
    }
}

fn launch_gui() -> ExitCode {
    let binary = update::resolve_live_binary("crimp-ui");

    match Command::new(&binary).spawn() {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!(
                "Failed to launch GUI '{}': {err}",
                binary.display()
            );
            ExitCode::FAILURE
        }
    }
}

fn print_json(value: &impl serde::Serialize) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(pretty) => {
            println!("{pretty}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("JSON serialization error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn print_json_err(message: impl Into<String>) -> ExitCode {
    let msg = message.into();
    let _ = print_json(&json!({ "status": "error", "message": msg }));
    ExitCode::FAILURE
}

fn run_doctor(socket_override: Option<String>, json_output: bool) -> ExitCode {
    let env_info = HostEnvironment::probe();
    let sock_path = resolve_socket_path(socket_override.as_deref());
    let live_info = match (
        send_request(&sock_path, &IpcRequest::PwSettings),
        send_request(&sock_path, &IpcRequest::Graph),
    ) {
        (Ok(IpcResponse::PwSettings { data: rt }), Ok(IpcResponse::Graph { data: graph })) => {
            Some((rt, graph))
        }
        _ => None,
    };

    if json_output {
        let live_json = live_info.as_ref().map(|(rt, graph)| {
            let topo = analyze_topology(graph);
            let latency = rt
                .effective_latency()
                .map(|(q, r, ms)| json!({ "quantum": q, "rate": r, "latency_ms": ms }));
            json!({
                "core_name": rt.core_name,
                "core_version": rt.core_version,
                "effective_latency": latency,
                "preferred_sink": topo.preferred_sink.as_ref().map(|d| json!({ "label": d.label, "node_name": d.node_name })),
                "preferred_mic": topo.preferred_mic.as_ref().map(|d| json!({ "label": d.label, "node_name": d.node_name })),
                "hdmi_monitors": topo.hdmi_monitors.len(),
                "virtual_sinks": topo.virtual_sinks.len(),
            })
        });
        let compatible = env_info.is_compatible_for_binaries();
        let _ = print_json(&json!({
            "compatible": compatible,
            "os_pretty_name": env_info.os_pretty_name,
            "os_id": env_info.os_id,
            "family": format!("{:?}", env_info.family),
            "arch": env_info.arch,
            "display_session": env_info.display_session,
            "libpipewire_present": env_info.libpipewire_present,
            "pipewire_socket_present": env_info.pipewire_socket_present,
            "build_deps_hint": env_info.family.install_dev_deps_hint(),
            "socket_path": sock_path.display().to_string(),
            "live": live_json,
        }));
        return if compatible {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    println!("=== Crimp Environment & PipeWire Check ===");
    println!(
        "  Distro            : {} (id={}, family={:?})",
        env_info.os_pretty_name, env_info.os_id, env_info.family
    );
    println!("  Architecture      : {}", env_info.arch);
    println!("  Display server    : {}", env_info.display_session);
    println!(
        "  libpipewire-0.3   : {}",
        if env_info.libpipewire_present {
            "OK"
        } else {
            "MISSING"
        }
    );
    println!(
        "  pipewire-0 socket : {}",
        if env_info.pipewire_socket_present {
            "OK"
        } else {
            "NOT RUNNING"
        }
    );
    println!(
        "  Build deps        : {}",
        env_info.family.install_dev_deps_hint()
    );
    println!("  Crimp IPC socket  : {}", sock_path.display());

    if let Some((rt, graph)) = live_info {
        let topo = analyze_topology(&graph);
        println!("\n=== Live PipeWire & Auto-Detect ===");
        println!(
            "  PipeWire Server   : {} ({})",
            rt.core_name.as_deref().unwrap_or("-"),
            rt.core_version.as_deref().unwrap_or("-")
        );
        if let Some((q, r, ms)) = rt.effective_latency() {
            println!("  Effective Latency : {q} samples @ {r} Hz ({ms:.2} ms)");
        }
        println!(
            "  Preferred Sink    : {}",
            topo.preferred_sink.as_ref().map_or_else(
                || "not found".into(),
                |d| format!("{} ({})", d.label, d.node_name)
            )
        );
        println!(
            "  Detected Mic      : {}",
            topo.preferred_mic.as_ref().map_or_else(
                || "not found".into(),
                |d| format!("{} ({})", d.label, d.node_name)
            )
        );
        println!("  HDMI Monitors     : {}", topo.hdmi_monitors.len());
        println!("  Virtual Sinks     : {}", topo.virtual_sinks.len());
    } else {
        println!("\n  (Crimp daemon is not running; start it with `crimp daemon` for live diagnostics.)");
    }

    if env_info.is_compatible_for_binaries() {
        println!("\nResult: COMPATIBLE with prebuilt Crimp packages.");
        ExitCode::SUCCESS
    } else {
        println!(
            "\nResult: Requires `libpipewire-0.3` or Linux x86_64/aarch64."
        );
        ExitCode::FAILURE
    }
}

fn run_auto(socket_override: Option<String>, apply: bool, json_output: bool) -> ExitCode {
    let sock_path = resolve_socket_path(socket_override.as_deref());
    let graph = match send_request(&sock_path, &IpcRequest::Graph) {
        Ok(IpcResponse::Graph { data }) => data,
        Ok(IpcResponse::Error { message }) => {
            return if json_output {
                print_json_err(message)
            } else {
                eprintln!("Daemon error: {message}");
                ExitCode::FAILURE
            };
        }
        Err(err) => {
            let msg = format!("Daemon must be running for PipeWire auto-detection: {err}");
            return if json_output {
                print_json_err(msg)
            } else {
                eprintln!("{msg}");
                ExitCode::FAILURE
            };
        }
        _ => return ExitCode::FAILURE,
    };

    let topo = analyze_topology(&graph);
    if !apply {
        if json_output {
            return print_json(&json!({
                "status": "ok",
                "applied": false,
                "preferred_sink": topo.preferred_sink.as_ref().map(|d| &d.node_name),
                "preferred_mic": topo.preferred_mic.as_ref().map(|d| &d.node_name),
                "hdmi_monitors": topo.hdmi_monitors.len(),
            }));
        }
        println!(
            "Preferred output : {:?}",
            topo.preferred_sink.as_ref().map(|d| &d.node_name)
        );
        println!(
            "Detected mic     : {:?}",
            topo.preferred_mic.as_ref().map(|d| &d.node_name)
        );
        println!("HDMI monitors    : {}", topo.hdmi_monitors.len());
        println!("\nRun `crimp auto --apply` to save safe recommended rules.");
        return ExitCode::SUCCESS;
    }

    let mut cfg = match send_request(&sock_path, &IpcRequest::GetConfig) {
        Ok(IpcResponse::Config { data }) => data,
        _ => {
            return if json_output {
                print_json_err("Failed to fetch current config from daemon")
            } else {
                eprintln!("Failed to fetch current config from daemon");
                ExitCode::FAILURE
            };
        }
    };

    let added = apply_suggested_rules(&mut cfg, &topo);
    if added == 0 {
        return if json_output {
            print_json(&json!({
                "status": "ok",
                "applied": true,
                "added": 0,
                "message": "All recommended rules are already present."
            }))
        } else {
            println!("All recommended rules are already present.");
            ExitCode::SUCCESS
        };
    }

    match send_request(&sock_path, &IpcRequest::SaveConfig { config: cfg }) {
        Ok(IpcResponse::Ok { message }) => {
            if json_output {
                print_json(&json!({
                    "status": "ok",
                    "applied": true,
                    "added": added,
                    "message": message
                }))
            } else {
                println!("Added {added} recommended rule(s): {message}");
                ExitCode::SUCCESS
            }
        }
        Ok(IpcResponse::Error { message }) => {
            if json_output {
                print_json_err(message)
            } else {
                eprintln!("Save failed: {message}");
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            if json_output {
                print_json_err(format!("IPC error: {err}"))
            } else {
                eprintln!("IPC error: {err}");
                ExitCode::FAILURE
            }
        }
        _ => ExitCode::FAILURE,
    }
}

fn run_virtual_sink(
    socket_override: Option<String>,
    cmd: VirtualSinkCmd,
    json_output: bool,
) -> ExitCode {
    let sock_path = resolve_socket_path(socket_override.as_deref());
    let mut cfg = match send_request(&sock_path, &IpcRequest::GetConfig) {
        Ok(IpcResponse::Config { data }) => data,
        Ok(IpcResponse::Error { message }) => {
            return if json_output {
                print_json_err(message)
            } else {
                eprintln!("Daemon error: {message}");
                ExitCode::FAILURE
            };
        }
        Err(err) => {
            return if json_output {
                print_json_err(format!("IPC error: {err}"))
            } else {
                eprintln!("IPC error: {err}");
                ExitCode::FAILURE
            };
        }
        _ => return ExitCode::FAILURE,
    };

    match cmd {
        VirtualSinkCmd::List => {
            if json_output {
                print_json(&json!({ "status": "ok", "virtual_sinks": cfg.virtual_sink }))
            } else if cfg.virtual_sink.is_empty() {
                println!("No virtual sinks configured.");
                ExitCode::SUCCESS
            } else {
                for sink in &cfg.virtual_sink {
                    println!(
                        "{} (enabled={}, {} ch, desc={:?})",
                        sink.name, sink.enabled, sink.channels, sink.description
                    );
                }
                ExitCode::SUCCESS
            }
        }
        VirtualSinkCmd::Add {
            name,
            description,
            channels,
        } => {
            if cfg.virtual_sink.iter().any(|s| s.name == name) {
                let msg = format!("Virtual sink '{name}' already exists");
                return if json_output {
                    print_json_err(msg)
                } else {
                    eprintln!("{msg}");
                    ExitCode::FAILURE
                };
            }
            let positions = match channels {
                1 => vec!["MONO".to_string()],
                2 => vec!["FL".to_string(), "FR".to_string()],
                _ => Vec::new(),
            };
            cfg.virtual_sink.push(VirtualSinkRule {
                name: name.clone(),
                enabled: true,
                description,
                media_class: "Audio/Sink".to_string(),
                channels,
                positions,
            });
            match send_request(&sock_path, &IpcRequest::SaveConfig { config: cfg }) {
                Ok(IpcResponse::Ok { message }) => {
                    if json_output {
                        print_json(&json!({
                            "status": "ok",
                            "added": name,
                            "message": message
                        }))
                    } else {
                        println!("Created virtual sink '{name}': {message}");
                        ExitCode::SUCCESS
                    }
                }
                Ok(IpcResponse::Error { message }) => {
                    if json_output {
                        print_json_err(message)
                    } else {
                        eprintln!("Save failed: {message}");
                        ExitCode::FAILURE
                    }
                }
                Err(err) => {
                    if json_output {
                        print_json_err(format!("IPC error: {err}"))
                    } else {
                        eprintln!("IPC error: {err}");
                        ExitCode::FAILURE
                    }
                }
                _ => ExitCode::FAILURE,
            }
        }
        VirtualSinkCmd::Remove { name } => {
            let before = cfg.virtual_sink.len();
            cfg.virtual_sink.retain(|s| s.name != name);
            if cfg.virtual_sink.len() == before {
                let msg = format!("Virtual sink '{name}' not found");
                return if json_output {
                    print_json_err(msg)
                } else {
                    eprintln!("{msg}");
                    ExitCode::FAILURE
                };
            }
            match send_request(&sock_path, &IpcRequest::SaveConfig { config: cfg }) {
                Ok(IpcResponse::Ok { message }) => {
                    if json_output {
                        print_json(&json!({
                            "status": "ok",
                            "removed": name,
                            "message": message
                        }))
                    } else {
                        println!("Removed virtual sink '{name}': {message}");
                        ExitCode::SUCCESS
                    }
                }
                Ok(IpcResponse::Error { message }) => {
                    if json_output {
                        print_json_err(message)
                    } else {
                        eprintln!("Save failed: {message}");
                        ExitCode::FAILURE
                    }
                }
                Err(err) => {
                    if json_output {
                        print_json_err(format!("IPC error: {err}"))
                    } else {
                        eprintln!("IPC error: {err}");
                        ExitCode::FAILURE
                    }
                }
                _ => ExitCode::FAILURE,
            }
        }
    }
}

fn run_cleanup(socket_override: Option<String>, dry_run: bool, json_output: bool) -> ExitCode {
    let sock_path = resolve_socket_path(socket_override.as_deref());
    let mut cfg = match send_request(&sock_path, &IpcRequest::GetConfig) {
        Ok(IpcResponse::Config { data }) => data,
        Ok(IpcResponse::Error { message }) => {
            return if json_output {
                print_json_err(message)
            } else {
                eprintln!("Daemon error: {message}");
                ExitCode::FAILURE
            };
        }
        Err(err) => {
            return if json_output {
                print_json_err(format!("IPC error: {err}"))
            } else {
                eprintln!("IPC error: {err}");
                ExitCode::FAILURE
            };
        }
        _ => return ExitCode::FAILURE,
    };

    let live_names: Option<HashSet<String>> = match send_request(&sock_path, &IpcRequest::Graph) {
        Ok(IpcResponse::Graph { data }) => Some(
            data.nodes
                .iter()
                .filter_map(|n| n.node_name.as_deref().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
        ),
        _ => None,
    };

    let summary = cleanup_rules_with_nodes(&mut cfg, live_names.as_ref());
    let total = summary.total_removed();
    if !dry_run && total > 0 {
        match send_request(&sock_path, &IpcRequest::SaveConfig { config: cfg }) {
            Ok(IpcResponse::Ok { .. }) => {}
            Ok(IpcResponse::Error { message }) => {
                return if json_output {
                    print_json_err(message)
                } else {
                    eprintln!("Save failed: {message}");
                    ExitCode::FAILURE
                };
            }
            Err(err) => {
                return if json_output {
                    print_json_err(format!("IPC error: {err}"))
                } else {
                    eprintln!("IPC error: {err}");
                    ExitCode::FAILURE
                };
            }
            _ => return ExitCode::FAILURE,
        }
    }

    if json_output {
        return print_json(&json!({
            "status": "ok",
            "dry_run": dry_run,
            "removed_duplicate_routes": summary.removed_duplicate_routes,
            "removed_duplicate_denies": summary.removed_duplicate_denies,
            "removed_disabled_auto_rules": summary.removed_disabled_auto_rules,
            "removed_stale_hardware_rules": summary.removed_stale_hardware_rules,
            "total_removed": total,
        }));
    }

    if total == 0 {
        println!("Rules are already clean.");
    } else {
        let prefix = if dry_run { "Would remove" } else { "Removed" };
        println!(
            "{prefix} {total} rule(s): {} duplicate routes, {} duplicate denies, {} disabled auto rules, {} stale hardware rules.",
            summary.removed_duplicate_routes,
            summary.removed_duplicate_denies,
            summary.removed_disabled_auto_rules,
            summary.removed_stale_hardware_rules
        );
    }
    ExitCode::SUCCESS
}

fn run_enforce_default(
    socket_override: Option<String>,
    kind: DefaultDeviceKind,
    enabled: bool,
    json_output: bool,
) -> ExitCode {
    let sock_path = resolve_socket_path(socket_override.as_deref());
    let mut cfg = match send_request(&sock_path, &IpcRequest::GetConfig) {
        Ok(IpcResponse::Config { data }) => data,
        Ok(IpcResponse::Error { message }) => {
            return if json_output {
                print_json_err(message)
            } else {
                eprintln!("Daemon error: {message}");
                ExitCode::FAILURE
            };
        }
        Err(err) => {
            return if json_output {
                print_json_err(format!("IPC error: {err}"))
            } else {
                eprintln!("IPC error: {err}");
                ExitCode::FAILURE
            };
        }
        _ => return ExitCode::FAILURE,
    };

    let field_name = match kind {
        DefaultDeviceKind::Sink => {
            cfg.pw_settings.enforce_default_sink = enabled;
            "enforce_default_sink"
        }
        DefaultDeviceKind::Source => {
            cfg.pw_settings.enforce_default_source = enabled;
            "enforce_default_source"
        }
    };

    match send_request(&sock_path, &IpcRequest::SaveConfig { config: cfg }) {
        Ok(IpcResponse::Ok { message }) => {
            if json_output {
                print_json(&json!({
                    "status": "ok",
                    "setting": field_name,
                    "enabled": enabled,
                    "message": message
                }))
            } else {
                println!("{field_name} = {enabled} ({message})");
                ExitCode::SUCCESS
            }
        }
        Ok(IpcResponse::Error { message }) => {
            if json_output {
                print_json_err(message)
            } else {
                eprintln!("Save failed: {message}");
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            if json_output {
                print_json_err(format!("IPC error: {err}"))
            } else {
                eprintln!("IPC error: {err}");
                ExitCode::FAILURE
            }
        }
        _ => ExitCode::FAILURE,
    }
}

fn run_raw_ipc(socket_override: Option<String>, payload: String) -> ExitCode {
    let raw_json = if payload == "-" {
        let mut buf = String::new();
        if let Err(err) = io::stdin().read_to_string(&mut buf) {
            return print_json_err(format!("Failed to read JSON from stdin: {err}"));
        }
        buf
    } else {
        payload
    };

    let req: IpcRequest = match serde_json::from_str(raw_json.trim()) {
        Ok(r) => r,
        Err(err) => return print_json_err(format!("Invalid IPC request JSON: {err}")),
    };

    let sock_path = resolve_socket_path(socket_override.as_deref());
    match send_request(&sock_path, &req) {
        Ok(resp) => {
            let is_err = matches!(resp, IpcResponse::Error { .. });
            let code = print_json(&resp);
            if is_err { ExitCode::FAILURE } else { code }
        }
        Err(err) => print_json_err(format!("IPC error: {err}")),
    }
}

fn format_ver_commit(ver: &str, commit: Option<&str>) -> String {
    match commit {
        Some(c) if !c.is_empty() => format!("{ver} ({c})"),
        _ => ver.to_string(),
    }
}

fn run_update(check_only: bool, force: bool) -> ExitCode {
    println!("Checking for Crimp updates on GitHub...");
    match update::check_for_updates() {
        Ok(info) => {
            println!(
                "  Current version   : {}\n  Available version : {} ({})",
                format_ver_commit(&info.current_version, info.current_commit.as_deref()),
                format_ver_commit(&info.latest_version, info.latest_commit.as_deref()),
                info.source_label
            );
            if !info.update_available && !force {
                println!("Crimp is up to date.");
                return ExitCode::SUCCESS;
            }
            if check_only {
                if info.update_available {
                    println!(
                        "Update available: v{}",
                        format_ver_commit(&info.latest_version, info.latest_commit.as_deref())
                    );
                }
                return ExitCode::SUCCESS;
            }
        }
        Err(err) if !force || check_only => {
            eprintln!("Update check failed: {err}");
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("Warning during version check ({err}), forcing update from GitHub...");
        }
    }

    println!("Downloading and installing latest version...");
    match update::run_self_update() {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn run_check(custom_config: Option<PathBuf>, json_output: bool) -> ExitCode {
    let path = match custom_config {
        Some(p) => p,
        None => match config::default_config_path() {
            Ok(p) => p,
            Err(err) => {
                return if json_output {
                    print_json_err(format!("Config path error: {err}"))
                } else {
                    eprintln!("Config path error: {err}");
                    ExitCode::FAILURE
                };
            }
        },
    };

    match config::load_existing(&path) {
        Ok(cfg) => {
            if json_output {
                print_json(&json!({
                    "status": "ok",
                    "path": path.display().to_string(),
                    "virtual_sink": cfg.virtual_sink.len(),
                    "deny": cfg.deny.len(),
                    "route": cfg.route.len(),
                    "dsp_profile": cfg.dsp_profile.len(),
                }))
            } else {
                println!(
                    "OK: {} (virtual_sink={}, deny={}, route={}, dsp_profile={})",
                    path.display(),
                    cfg.virtual_sink.len(),
                    cfg.deny.len(),
                    cfg.route.len(),
                    cfg.dsp_profile.len()
                );
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            if json_output {
                print_json_err(format!("Invalid config: {err}"))
            } else {
                eprintln!("Invalid config: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn run_daemon(custom_config: Option<PathBuf>, custom_socket: Option<String>) -> ExitCode {
    let config_path = match custom_config {
        Some(p) => p,
        None => match config::default_config_path() {
            Ok(p) => p,
            Err(err) => {
                error!(error = %err, "Failed to resolve config path");
                return ExitCode::FAILURE;
            }
        },
    };

    let cfg = match config::load_or_create_default(&config_path) {
        Ok(c) => c,
        Err(err) => {
            error!(path = %config_path.display(), error = %err, "Failed to load config");
            return ExitCode::FAILURE;
        }
    };

    let ipc_enabled = cfg.ipc.enabled;
    let resolved_socket = if ipc_enabled {
        Some(resolve_socket_path(
            custom_socket.as_deref().or(cfg.ipc.socket_path.as_deref()),
        ))
    } else {
        None
    };

    info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %config_path.display(),
        virtual_sinks = cfg.virtual_sink.iter().filter(|s| s.enabled).count(),
        deny_rules = cfg.deny.iter().filter(|r| r.enabled).count(),
        route_rules = cfg.route.iter().filter(|r| r.enabled).count(),
        dsp_profiles = cfg.dsp_profile.iter().filter(|d| d.enabled).count(),
        "Starting Crimp"
    );

    let pw_handle = match spawn_pw_thread(
        config_path,
        cfg,
        resolved_socket.as_ref().map(|p| p.display().to_string()),
    ) {
        Ok(handle) => Arc::new(handle),
        Err(err) => {
            error!(error = %err, "Failed to start PipeWire thread");
            return ExitCode::FAILURE;
        }
    };

    let ipc_handle = if let Some(sock_path) = resolved_socket {
        let pw_for_ipc = Arc::clone(&pw_handle);
        match start_ipc_server(sock_path.clone(), move |req| match req {
            IpcRequest::Ping => IpcResponse::Pong {
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            IpcRequest::Status => match pw_for_ipc.request_status() {
                Ok(data) => IpcResponse::Status { data },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::Graph => match pw_for_ipc.request_graph() {
                Ok(data) => IpcResponse::Graph { data },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::PwSettings => match pw_for_ipc.request_pw_settings() {
                Ok(data) => IpcResponse::PwSettings { data },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::GetConfig => match pw_for_ipc.request_config() {
                Ok(data) => IpcResponse::Config { data },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::SaveConfig { config } => match pw_for_ipc.save_config(config) {
                Ok(message) => IpcResponse::Ok { message },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::DeniedHistory => match pw_for_ipc.request_denied_history() {
                Ok(entries) => IpcResponse::DeniedHistory { entries },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::Reload => match pw_for_ipc.reload_config() {
                Ok(message) => IpcResponse::Ok { message },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::SetDsp { quantum, rate } => {
                match pw_for_ipc.set_dsp_override(quantum, rate) {
                    Ok(target) => IpcResponse::Ok {
                        message: format!(
                            "DSP updated: quantum={:?}, rate={:?}, profile={:?}",
                            target.quantum, target.rate, target.active_profile
                        ),
                    },
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::SetPwSetting { target, key, value } => {
                match pw_for_ipc.set_pw_setting(target, key, value) {
                    Ok(message) => IpcResponse::Ok { message },
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::SavePwLimits {
                min_quantum,
                max_quantum,
                quantum_limit,
                allowed_rates,
            } => {
                match pw_for_ipc.save_pw_limits(
                    min_quantum,
                    max_quantum,
                    quantum_limit,
                    allowed_rates,
                ) {
                    Ok(message) => IpcResponse::Ok { message },
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::SetDefaultDevice { kind, node_name } => {
                match pw_for_ipc.set_default_device(kind, node_name) {
                    Ok(message) => IpcResponse::Ok { message },
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::CreateLink {
                output_node_id,
                output_port_id,
                input_node_id,
                input_port_id,
                replace_input,
                persist,
            } => match pw_for_ipc.create_manual_link(
                output_node_id,
                output_port_id,
                input_node_id,
                input_port_id,
                replace_input,
                persist,
            ) {
                Ok(message) => IpcResponse::Ok { message },
                Err(message) => IpcResponse::Error { message },
            },
            IpcRequest::DestroyLink { link_id, persist } => {
                match pw_for_ipc.destroy_manual_link(link_id, persist) {
                    Ok(message) => IpcResponse::Ok { message },
                    Err(message) => IpcResponse::Error { message },
                }
            }
            IpcRequest::Shutdown => {
                let _ = pw_for_ipc.send_command(PwCommand::Shutdown);
                IpcResponse::Ok {
                    message: "Crimp daemon shutting down".to_string(),
                }
            }
        }) {
            Ok(server) => {
                info!(socket = %server.socket_path().display(), "IPC server active");
                Some(server)
            }
            Err(err) => {
                if matches!(err, crimp_proto::ipc::IpcError::AlreadyRunning(_)) {
                    error!(
                        error = %err,
                        "Another Crimp daemon is already running on this IPC socket; exiting"
                    );
                    pw_handle.shutdown();
                    let _ = pw_handle.join();
                    return ExitCode::FAILURE;
                }
                warn!(error = %err, "Failed to start IPC server; continuing without IPC");
                None
            }
        }
    } else {
        None
    };

    let pw_for_signal = Arc::clone(&pw_handle);
    if let Err(err) = ctrlc::set_handler(move || {
        info!("Shutdown signal received, stopping Crimp...");
        pw_for_signal.shutdown();
    }) {
        error!(error = %err, "Failed to register signal handler");
    }

    let join_result = pw_handle.join();
    drop(ipc_handle);

    match join_result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            error!(error = %err, "Crimp exited with error");
            ExitCode::FAILURE
        }
    }
}

fn run_client_command(action: CliAction) -> ExitCode {
    let (socket_override, req, json_output) = match action {
        CliAction::Status { socket_path, json } => (socket_path, IpcRequest::Status, json),
        CliAction::Config { socket_path, json } => (socket_path, IpcRequest::GetConfig, json),
        CliAction::Settings { socket_path, json } => (socket_path, IpcRequest::PwSettings, json),
        CliAction::SetSetting {
            socket_path,
            key,
            value,
            json,
        } => (
            socket_path,
            IpcRequest::SetPwSetting {
                target: MetadataTarget::Settings,
                key,
                value,
            },
            json,
        ),
        CliAction::SetDefaultDevice {
            socket_path,
            kind,
            node_name,
            json,
        } => (
            socket_path,
            IpcRequest::SetDefaultDevice { kind, node_name },
            json,
        ),
        CliAction::Graph { socket_path, json } => (socket_path, IpcRequest::Graph, json),
        CliAction::BlockList { socket_path, json } => {
            (socket_path, IpcRequest::DeniedHistory, json)
        }
        CliAction::Link {
            socket_path,
            output_node_id,
            output_port_id,
            input_node_id,
            input_port_id,
            replace_input,
            persist,
            json,
        } => (
            socket_path,
            IpcRequest::CreateLink {
                output_node_id,
                output_port_id,
                input_node_id,
                input_port_id,
                replace_input,
                persist,
            },
            json,
        ),
        CliAction::Unlink {
            socket_path,
            link_id,
            persist,
            json,
        } => (
            socket_path,
            IpcRequest::DestroyLink { link_id, persist },
            json,
        ),
        CliAction::Reload { socket_path, json } => (socket_path, IpcRequest::Reload, json),
        CliAction::SetQuantum {
            socket_path,
            change,
            json,
        } => (
            socket_path,
            IpcRequest::SetDsp {
                quantum: change,
                rate: DspOverrideChange::Keep,
            },
            json,
        ),
        CliAction::SetRate {
            socket_path,
            change,
            json,
        } => (
            socket_path,
            IpcRequest::SetDsp {
                quantum: DspOverrideChange::Keep,
                rate: change,
            },
            json,
        ),
        CliAction::Shutdown { socket_path, json } => (socket_path, IpcRequest::Shutdown, json),
        _ => unreachable!(),
    };

    let sock_path = resolve_socket_path(socket_override.as_deref());
    let resp = match send_request(&sock_path, &req) {
        Ok(r) => r,
        Err(err) => {
            return if json_output {
                print_json_err(format!("Failed to communicate with daemon: {err}"))
            } else {
                eprintln!("Failed to communicate with daemon: {err}");
                ExitCode::FAILURE
            };
        }
    };

    if json_output {
        let is_err = matches!(resp, IpcResponse::Error { .. });
        let code = print_json(&resp);
        return if is_err { ExitCode::FAILURE } else { code };
    }

    match resp {
        IpcResponse::Status { data } => {
            println!("Crimp v{}", data.version);
            println!("  Config      : {}", data.config_path);
            println!(
                "  IPC socket  : {}",
                data.socket_path.as_deref().unwrap_or("disabled")
            );
            println!(
                "  Graph       : {} nodes, {} ports, {} links",
                data.node_count, data.port_count, data.link_count
            );
            println!(
                "  Rules       : {} deny, {} route, {} active virtual_sink ({})",
                data.deny_rule_count,
                data.route_rule_count,
                data.virtual_sinks_active.len(),
                if data.virtual_sinks_active.is_empty() {
                    "none".to_string()
                } else {
                    data.virtual_sinks_active.join(", ")
                }
            );
            println!(
                "  DSP         : quantum={:?}, rate={:?}, profile={:?}",
                data.dsp_quantum, data.dsp_rate, data.dsp_active_profile
            );
            println!(
                "  Stats       : {} blocked links, {} routes applied",
                data.blocked_total, data.routes_applied_total
            );
            ExitCode::SUCCESS
        }
        IpcResponse::PwSettings { data } => {
            println!("=== PipeWire Server ===");
            println!(
                "  Core        : {} (version {})",
                data.core_name.as_deref().unwrap_or("-"),
                data.core_version.as_deref().unwrap_or("-")
            );
            println!(
                "  Host / User : {}@{}",
                data.user_name.as_deref().unwrap_or("-"),
                data.host_name.as_deref().unwrap_or("-")
            );
            if let Some((q, r, ms)) = data.effective_latency() {
                println!("  Latency     : {q} samples @ {r} Hz ({ms:.2} ms)");
            }
            println!("\n=== PipeWire Clock & Settings ===");
            println!(
                "  clock.rate              : {}",
                data.clock_rate.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.force-rate        : {}",
                data.clock_force_rate.as_deref().unwrap_or("auto")
            );
            println!(
                "  clock.allowed-rates     : {}",
                data.clock_allowed_rates.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.quantum           : {}",
                data.clock_quantum.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.force-quantum     : {}",
                data.clock_force_quantum.as_deref().unwrap_or("auto")
            );
            println!(
                "  clock.min-quantum       : {}",
                data.clock_min_quantum.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.max-quantum       : {}",
                data.clock_max_quantum.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.quantum-limit     : {}",
                data.clock_quantum_limit.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.quantum-floor     : {}",
                data.clock_quantum_floor.as_deref().unwrap_or("-")
            );
            println!(
                "  clock.power-of-two      : {}",
                data.clock_power_of_two.as_deref().unwrap_or("-")
            );
            println!(
                "  log.level               : {}",
                data.log_level.as_deref().unwrap_or("-")
            );
            println!("\n=== Default Devices ===");
            println!(
                "  default.audio.sink      : {}",
                data.default_audio_sink.as_deref().unwrap_or("-")
            );
            println!(
                "  default.audio.source    : {}",
                data.default_audio_source.as_deref().unwrap_or("-")
            );
            ExitCode::SUCCESS
        }
        IpcResponse::Graph { data } => {
            println!("=== Nodes ({}) ===", data.nodes.len());
            for node in data.nodes {
                let virt = if node.is_virtual_crimp {
                    " [VIRTUAL]"
                } else {
                    ""
                };
                println!(
                    "  #{:<4} {}{} [class={}] (out={}, in={})",
                    node.id,
                    node.label,
                    virt,
                    node.media_class.as_deref().unwrap_or("-"),
                    node.output_ports.len(),
                    node.input_ports.len()
                );
            }
            println!("\n=== Links ({}) ===", data.links.len());
            for link in data.links {
                let tag = link
                    .enforced_by_rule
                    .as_deref()
                    .map(|r| format!(" [route: {r}]"))
                    .unwrap_or_default();
                println!(
                    "  #{:<4} {} (port {}) -> {} (port {}){}",
                    link.id,
                    link.output_label,
                    link.output_port_id,
                    link.input_label,
                    link.input_port_id,
                    tag
                );
            }
            ExitCode::SUCCESS
        }
        IpcResponse::DeniedHistory { entries } => {
            if entries.is_empty() {
                println!("No links have been blocked yet.");
            } else {
                for e in entries {
                    println!(
                        "[{}] rule='{}' link#{} {} -> {}",
                        e.timestamp_epoch_ms,
                        e.rule_name,
                        e.link_id,
                        e.source_label,
                        e.target_label
                    );
                }
            }
            ExitCode::SUCCESS
        }
        IpcResponse::Config { data } => match toml::to_string_pretty(&data) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("TOML serialization error: {err}");
                ExitCode::FAILURE
            }
        },
        IpcResponse::Ok { message } => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        IpcResponse::Pong { version } => {
            println!("pong ({version})");
            ExitCode::SUCCESS
        }
        IpcResponse::Error { message } => {
            eprintln!("Daemon error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn parse_endpoint_pair(raw: &str) -> Result<(u32, u32), String> {
    let (node_s, port_s) = raw
        .split_once(':')
        .ok_or_else(|| format!("Expected <NODE_ID>:<PORT_ID>, got '{raw}'"))?;
    let node_id = node_s
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("Invalid node ID in '{raw}'"))?;
    let port_id = port_s
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("Invalid port ID in '{raw}'"))?;
    Ok((node_id, port_id))
}

fn parse_bool_flag(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        other => Err(format!("Expected on/off or true/false, got '{other}'")),
    }
}

fn parse_cli(args: &[String]) -> Result<CliAction, String> {
    let mut config_path: Option<PathBuf> = None;
    let mut socket_path: Option<String> = None;
    let mut desc: Option<String> = None;
    let mut channels: u32 = 2;
    let mut json = false;
    let mut apply = false;
    let mut force = false;
    let mut check_only = false;
    let mut dry_run = false;
    let mut no_persist = false;
    let mut no_replace = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--json" => json = true,
            "--apply" => apply = true,
            "--force" => force = true,
            "--check" => check_only = true,
            "--dry-run" => dry_run = true,
            "--no-persist" => no_persist = true,
            "--no-replace" => no_replace = true,
            "--desc" => {
                i += 1;
                desc = Some(args.get(i).ok_or("--desc requires a value")?.clone());
            }
            "--channels" => {
                i += 1;
                let val = args.get(i).ok_or("--channels requires a number")?;
                channels = val
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid channel count '{val}'"))?;
            }
            "-c" | "--config" => {
                i += 1;
                let val = args.get(i).ok_or("--config requires a path")?;
                config_path = Some(PathBuf::from(val));
            }
            "-s" | "--socket" => {
                i += 1;
                let val = args.get(i).ok_or("--socket requires a path")?;
                socket_path = Some(val.clone());
            }
            flag if flag == "-" => positional.push(flag.to_string()),
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{flag}'"));
            }
            arg => positional.push(arg.to_string()),
        }
        i += 1;
    }

    let cmd = positional.first().map(String::as_str).unwrap_or("daemon");
    match cmd {
        "help" => Ok(CliAction::Help),
        "ui" | "gui" => Ok(CliAction::Ui),
        "doctor" => Ok(CliAction::Doctor { socket_path, json }),
        "auto" => Ok(CliAction::Auto {
            socket_path,
            apply,
            json,
        }),
        "update" => Ok(CliAction::Update { check_only, force }),
        "daemon" => Ok(CliAction::Daemon {
            config_path,
            socket_path,
        }),
        "check" => Ok(CliAction::Check { config_path, json }),
        "status" => Ok(CliAction::Status { socket_path, json }),
        "config" => Ok(CliAction::Config { socket_path, json }),
        "settings" => Ok(CliAction::Settings { socket_path, json }),
        "set-setting" => {
            let key = positional
                .get(1)
                .ok_or("`set-setting` requires a key and value (e.g. clock.min-quantum 64)")?
                .clone();
            let raw_val = positional
                .get(2)
                .ok_or("`set-setting` requires a value (or `auto`)")?;
            let value = if matches!(
                raw_val.to_ascii_lowercase().as_str(),
                "auto" | "clear" | "reset"
            ) {
                None
            } else {
                Some(raw_val.clone())
            };
            Ok(CliAction::SetSetting {
                socket_path,
                key,
                value,
                json,
            })
        }
        "set-default-sink" => {
            let val = positional
                .get(1)
                .ok_or("`set-default-sink` requires a node.name or `auto`")?;
            let node_name = if matches!(
                val.to_ascii_lowercase().as_str(),
                "auto" | "clear" | "reset"
            ) {
                None
            } else {
                Some(val.clone())
            };
            Ok(CliAction::SetDefaultDevice {
                socket_path,
                kind: DefaultDeviceKind::Sink,
                node_name,
                json,
            })
        }
        "set-default-source" => {
            let val = positional
                .get(1)
                .ok_or("`set-default-source` requires a node.name or `auto`")?;
            let node_name = if matches!(
                val.to_ascii_lowercase().as_str(),
                "auto" | "clear" | "reset"
            ) {
                None
            } else {
                Some(val.clone())
            };
            Ok(CliAction::SetDefaultDevice {
                socket_path,
                kind: DefaultDeviceKind::Source,
                node_name,
                json,
            })
        }
        "enforce-default" => {
            let kind = match positional
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .as_deref()
            {
                Some("sink" | "output") => DefaultDeviceKind::Sink,
                Some("source" | "input" | "mic") => DefaultDeviceKind::Source,
                _ => return Err("`enforce-default` requires `sink` or `source`".into()),
            };
            let raw_state = positional
                .get(2)
                .ok_or("`enforce-default` requires `on` or `off`")?;
            Ok(CliAction::EnforceDefault {
                socket_path,
                kind,
                enabled: parse_bool_flag(raw_state)?,
                json,
            })
        }
        "graph" => Ok(CliAction::Graph { socket_path, json }),
        "block-list" => Ok(CliAction::BlockList { socket_path, json }),
        "link" => {
            let out_raw = positional
                .get(1)
                .ok_or("`link` requires <OUT_NODE:OUT_PORT> <IN_NODE:IN_PORT>")?;
            let in_raw = positional
                .get(2)
                .ok_or("`link` requires <OUT_NODE:OUT_PORT> <IN_NODE:IN_PORT>")?;
            let (output_node_id, output_port_id) = parse_endpoint_pair(out_raw)?;
            let (input_node_id, input_port_id) = parse_endpoint_pair(in_raw)?;
            Ok(CliAction::Link {
                socket_path,
                output_node_id,
                output_port_id,
                input_node_id,
                input_port_id,
                replace_input: !no_replace,
                persist: !no_persist,
                json,
            })
        }
        "unlink" => {
            let raw_id = positional.get(1).ok_or("`unlink` requires <LINK_ID>")?;
            let link_id = raw_id
                .parse::<u32>()
                .map_err(|_| format!("Invalid link ID '{raw_id}'"))?;
            Ok(CliAction::Unlink {
                socket_path,
                link_id,
                persist: !no_persist,
                json,
            })
        }
        "virtual-sink" => {
            let sub = positional
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "list".to_string());
            let sub_cmd = match sub.as_str() {
                "list" => VirtualSinkCmd::List,
                "add" | "create" => {
                    let name = positional
                        .get(2)
                        .ok_or("`virtual-sink add` requires <NAME>")?
                        .trim()
                        .to_string();
                    if name.is_empty() {
                        return Err("Virtual sink name cannot be empty".into());
                    }
                    VirtualSinkCmd::Add {
                        name,
                        description: desc,
                        channels,
                    }
                }
                "remove" | "rm" | "delete" => {
                    let name = positional
                        .get(2)
                        .ok_or("`virtual-sink remove` requires <NAME>")?
                        .trim()
                        .to_string();
                    VirtualSinkCmd::Remove { name }
                }
                other => {
                    return Err(format!(
                        "Unknown `virtual-sink` subcommand '{other}' (expected list, add, remove)"
                    ));
                }
            };
            Ok(CliAction::VirtualSink {
                socket_path,
                cmd: sub_cmd,
                json,
            })
        }
        "cleanup" => Ok(CliAction::Cleanup {
            socket_path,
            dry_run,
            json,
        }),
        "ipc" => {
            let payload = positional
                .get(1)
                .ok_or("`ipc` requires a JSON request string or `-` for stdin")?
                .clone();
            Ok(CliAction::Ipc {
                socket_path,
                payload,
            })
        }
        "reload" => Ok(CliAction::Reload { socket_path, json }),
        "shutdown" => Ok(CliAction::Shutdown { socket_path, json }),
        "set-quantum" => {
            let val = positional
                .get(1)
                .ok_or("`set-quantum` requires a number or `auto`")?;
            Ok(CliAction::SetQuantum {
                socket_path,
                change: parse_dsp_override(val)?,
                json,
            })
        }
        "set-rate" => {
            let val = positional
                .get(1)
                .ok_or("`set-rate` requires a number or `auto`")?;
            Ok(CliAction::SetRate {
                socket_path,
                change: parse_dsp_override(val)?,
                json,
            })
        }
        other => Err(format!("Unknown command '{other}'")),
    }
}

fn parse_dsp_override(raw: &str) -> Result<DspOverrideChange, String> {
    if matches!(
        raw.to_ascii_lowercase().as_str(),
        "auto" | "clear" | "reset"
    ) {
        return Ok(DspOverrideChange::Clear);
    }
    let val: u32 = raw.parse().map_err(|_| {
        format!("Invalid DSP value '{raw}' (expected positive integer or 'auto')")
    })?;
    Ok(DspOverrideChange::Set(val))
}

fn print_usage() {
    println!(
        "crimp {} - PipeWire patchbay, routing, virtual-sink & blocklist daemon\n\n\
        USAGE:\n  \
          crimp [COMMAND] [OPTIONS]\n\n\
        COMMANDS:\n  \
          daemon                              Run the PipeWire daemon (default when no command is given)\n  \
          ui                                  Open the native desktop GUI (crimp-ui)\n  \
          doctor                              Check OS, PipeWire, display server and detected audio hardware\n  \
          auto [--apply]                      Detect output/mic/HDMI and suggest (or save) safe rules\n  \
          update [--check] [--force]          Check and install the latest release from GitHub\n  \
          check                               Validate rules.toml offline without PipeWire\n  \
          status                              Show running daemon status via IPC\n  \
          config                              Print active daemon configuration (TOML or --json)\n  \
          settings                            Show live PipeWire clock, metadata and default devices\n  \
          set-setting <KEY> <VAL|auto>        Update a PipeWire settings key (e.g. clock.min-quantum 64)\n  \
          set-default-sink <NAME|auto>        Switch default audio output\n  \
          set-default-source <NAME|auto>      Switch default microphone / input\n  \
          enforce-default <sink|source> <on|off>  Toggle overriding external system default changes\n  \
          graph                               Dump live PipeWire nodes, ports and links\n  \
          link <OUT_N:OUT_P> <IN_N:IN_P>      Create a link (--no-persist, --no-replace)\n  \
          unlink <LINK_ID>                    Destroy a link (--no-persist)\n  \
          virtual-sink <list|add|remove>      Manage null audio buses (--desc, --channels)\n  \
          cleanup [--dry-run]                 Remove duplicates, disabled auto rules & stale HW rules\n  \
          block-list                          Show links blocked by [[deny]] rules\n  \
          ipc <JSON|->                        Send a raw IpcRequest JSON payload and print JSON response\n  \
          reload                              Hot-reload rules.toml immediately\n  \
          set-quantum <N|auto>                Set live clock.force-quantum (or reset to auto)\n  \
          set-rate <N|auto>                   Set live clock.force-rate (or reset to auto)\n  \
          shutdown                            Cleanly stop the running daemon\n\n\
        OPTIONS:\n  \
          -c, --config <PATH>                 Custom path to rules.toml\n  \
          -s, --socket <PATH>                 Custom path to the Unix IPC socket\n  \
              --json                          Machine-readable JSON output for scripts & AI agents\n  \
          -h, --help                          Show this help message\n  \
          -V, --version                       Print version",
        env!("CARGO_PKG_VERSION")
    );
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .init();
}
