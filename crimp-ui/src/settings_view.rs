use crate::autostart::AutostartState;
use crate::client::CrimpClient;
use crate::theme;
use crimp_proto::config::Config;
use crimp_proto::graph::{GraphSnapshot, PwRuntimeState};
use crimp_proto::ipc::{
    DaemonStatus, DefaultDeviceKind, DspOverrideChange, IpcRequest, MetadataTarget,
};
use egui::{CornerRadius, Grid, ScrollArea, Stroke};

#[derive(Default)]
pub struct SettingsViewState {
    min_quantum_input: String,
    max_quantum_input: String,
    quantum_limit_input: String,
    allowed_rates_input: String,
    min_quantum_dirty: bool,
    max_quantum_dirty: bool,
    quantum_limit_dirty: bool,
    allowed_rates_dirty: bool,
}

impl SettingsViewState {
    pub fn reset_dirty_inputs(&mut self) {
        self.min_quantum_dirty = false;
        self.max_quantum_dirty = false;
        self.quantum_limit_dirty = false;
        self.allowed_rates_dirty = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        status: Option<&DaemonStatus>,
        runtime: Option<&PwRuntimeState>,
        graph: Option<&GraphSnapshot>,
        config: Option<&Config>,
        autostart: &AutostartState,
        client: &CrimpClient,
    ) -> bool {
        let mut reload_all_clicked = false;

        if config.is_some() || runtime.is_some() {
            let desired_min = config
                .and_then(|c| c.pw_settings.min_quantum.map(|v| v.to_string()))
                .or_else(|| runtime.and_then(|r| r.clock_min_quantum.clone()));
            let desired_max = config
                .and_then(|c| c.pw_settings.max_quantum.map(|v| v.to_string()))
                .or_else(|| runtime.and_then(|r| r.clock_max_quantum.clone()));
            let desired_limit = config
                .and_then(|c| c.pw_settings.quantum_limit.map(|v| v.to_string()))
                .or_else(|| runtime.and_then(|r| r.clock_quantum_limit.clone()));
            let desired_rates = config
                .and_then(|c| {
                    c.pw_settings
                        .allowed_rates
                        .as_deref()
                        .map(crimp_proto::config::format_allowed_rates)
                })
                .or_else(|| runtime.and_then(|r| r.clock_allowed_rates.clone()));

            sync_input_field(
                &mut self.min_quantum_input,
                self.min_quantum_dirty,
                desired_min,
            );
            sync_input_field(
                &mut self.max_quantum_input,
                self.max_quantum_dirty,
                desired_max,
            );
            sync_input_field(
                &mut self.quantum_limit_input,
                self.quantum_limit_dirty,
                desired_limit,
            );
            sync_input_field(
                &mut self.allowed_rates_input,
                self.allowed_rates_dirty,
                desired_rates,
            );
        }

        ScrollArea::vertical().show(ui, |ui| {
            let content_w = ui.available_width().min(1040.0).max(520.0);
            let side_pad = ((ui.available_width() - content_w) * 0.5).max(0.0);

            ui.horizontal(|ui| {
                if side_pad > 0.0 {
                    ui.add_space(side_pad);
                }
                ui.vertical(|ui| {
                    ui.set_width(content_w);

                    // 1. Compact live telemetry & system control strip
                    reload_all_clicked |=
                        draw_summary_strip(ui, status, runtime, config, autostart, client);
                    ui.add_space(12.0);

                    // 2. Primary Bento Row: Audio Clock (DSP) + Default Devices
                    if content_w >= 780.0 {
                        ui.columns(2, |cols| {
                            draw_dsp_card(&mut cols[0], status, config, client);
                            draw_default_devices_card(
                                &mut cols[1],
                                graph,
                                runtime,
                                config,
                                client,
                            );
                        });
                    } else {
                        draw_dsp_card(ui, status, config, client);
                        ui.add_space(12.0);
                        draw_default_devices_card(ui, graph, runtime, config, client);
                    }
                    ui.add_space(12.0);

                    // 3. Collapsible Advanced PipeWire Limits
                    theme::wide_card(ui, |ui| {
                        egui::CollapsingHeader::new(
                            egui::RichText::new("ADVANCED PIPEWIRE LIMITS")
                                .size(11.5)
                                .strong()
                                .color(theme::TEXT_MUTED),
                        )
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.add_space(8.0);
                            Grid::new("pw_limits_grid")
                                .num_columns(3)
                                .spacing([16.0, 8.0])
                                .show(ui, |ui| {
                                    setting_row(
                                        ui,
                                        "clock.min-quantum",
                                        &mut self.min_quantum_input,
                                        &mut self.min_quantum_dirty,
                                        "32",
                                        "Lowest buffer size any app may request. Raise to 128 or 256 if audio crackles.",
                                        MetadataTarget::Settings,
                                        client,
                                    );
                                    setting_row(
                                        ui,
                                        "clock.max-quantum",
                                        &mut self.max_quantum_input,
                                        &mut self.max_quantum_dirty,
                                        "2048",
                                        "Largest buffer size PipeWire may scale up to for power saving.",
                                        MetadataTarget::Settings,
                                        client,
                                    );
                                    setting_row(
                                        ui,
                                        "clock.quantum-limit",
                                        &mut self.quantum_limit_input,
                                        &mut self.quantum_limit_dirty,
                                        "8192",
                                        "Hard upper cap on PipeWire buffer size.",
                                        MetadataTarget::Settings,
                                        client,
                                    );
                                    setting_row(
                                        ui,
                                        "clock.allowed-rates",
                                        &mut self.allowed_rates_input,
                                        &mut self.allowed_rates_dirty,
                                        "[ 44100 48000 96000 ]",
                                        "Allowed sample rates in brackets. Use [ 48000 ] to prevent rate switching.",
                                        MetadataTarget::Settings,
                                        client,
                                    );
                                });

                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                let saved_pow2 =
                                    config.and_then(|c| c.pw_settings.power_of_two_quantum);
                                let live_pow2 = runtime
                                    .and_then(|rt| rt.clock_power_of_two.as_deref())
                                    .and_then(|v| match v.trim() {
                                        "true" | "1" => Some(true),
                                        "false" | "0" => Some(false),
                                        _ => None,
                                    });
                                let effective_pow2 = saved_pow2.or(live_pow2);

                                ui.label(
                                    egui::RichText::new("power-of-two quantum:")
                                        .size(12.0)
                                        .color(theme::TEXT_MUTED),
                                )
                                .on_hover_text(
                                    "Require buffer sizes to be powers of two (64, 128, 256, 512...). Recommended: true.",
                                );
                                if ui
                                    .selectable_label(effective_pow2 == Some(true), "true")
                                    .clicked()
                                {
                                    client.send_command(IpcRequest::SetPwSetting {
                                        target: MetadataTarget::Settings,
                                        key: "clock.power-of-two-quantum".into(),
                                        value: Some("true".into()),
                                    });
                                }
                                if ui
                                    .selectable_label(effective_pow2 == Some(false), "false")
                                    .clicked()
                                {
                                    client.send_command(IpcRequest::SetPwSetting {
                                        target: MetadataTarget::Settings,
                                        key: "clock.power-of-two-quantum".into(),
                                        value: Some("false".into()),
                                    });
                                }
                                if ui
                                    .selectable_label(saved_pow2.is_none(), "Auto")
                                    .on_hover_text("Reset power-of-two-quantum to PipeWire default")
                                    .clicked()
                                {
                                    client.send_command(IpcRequest::SetPwSetting {
                                        target: MetadataTarget::Settings,
                                        key: "clock.power-of-two-quantum".into(),
                                        value: None,
                                    });
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new("Save Limits")
                                                        .color(egui::Color32::WHITE)
                                                        .size(12.5),
                                                )
                                                .fill(theme::ACCENT_BLUE)
                                                .stroke(Stroke::NONE)
                                                .corner_radius(CornerRadius::same(7))
                                                .min_size(egui::vec2(106.0, 28.0)),
                                            )
                                            .on_hover_text(
                                                "Persist min/max/limit quantum and allowed-rates to rules.toml",
                                            )
                                            .clicked()
                                        {
                                            match (
                                                parse_opt_u32_limit(
                                                    "clock.min-quantum",
                                                    &self.min_quantum_input,
                                                ),
                                                parse_opt_u32_limit(
                                                    "clock.max-quantum",
                                                    &self.max_quantum_input,
                                                ),
                                                parse_opt_u32_limit(
                                                    "clock.quantum-limit",
                                                    &self.quantum_limit_input,
                                                ),
                                                parse_opt_allowed_rates(&self.allowed_rates_input),
                                            ) {
                                                (Ok(min_q), Ok(max_q), Ok(lim_q), Ok(rates)) => {
                                                    if let (Some(min_v), Some(max_v)) =
                                                        (min_q, max_q)
                                                        && min_v > max_v
                                                    {
                                                        client.push_feedback(
                                                            true,
                                                            format!(
                                                                "clock.min-quantum ({min_v}) cannot exceed clock.max-quantum ({max_v})"
                                                            ),
                                                        );
                                                    } else {
                                                        client.send_command(
                                                            IpcRequest::SavePwLimits {
                                                                min_quantum: min_q,
                                                                max_quantum: max_q,
                                                                quantum_limit: lim_q,
                                                                allowed_rates: rates,
                                                            },
                                                        );
                                                        self.reset_dirty_inputs();
                                                    }
                                                }
                                                (Err(e), _, _, _)
                                                | (_, Err(e), _, _)
                                                | (_, _, Err(e), _)
                                                | (_, _, _, Err(e)) => {
                                                    client.push_feedback(true, e);
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    });

                    ui.add_space(12.0);

                    // 4. Collapsible Raw PipeWire Metadata Inspector
                    if let Some(rt) = runtime {
                        theme::wide_card(ui, |ui| {
                            egui::CollapsingHeader::new(
                                egui::RichText::new("RAW PIPEWIRE METADATA & CORE PROPERTIES")
                                    .size(11.5)
                                    .strong()
                                    .color(theme::TEXT_MUTED),
                            )
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.add_space(6.0);
                                Grid::new("raw_pw_table")
                                    .num_columns(3)
                                    .striped(true)
                                    .spacing([18.0, 5.0])
                                    .show(ui, |ui| {
                                        for (k, v) in &rt.raw_settings_metadata {
                                            ui.label(
                                                egui::RichText::new("settings")
                                                    .color(theme::ACCENT_BLUE)
                                                    .size(11.5),
                                            );
                                            ui.label(egui::RichText::new(k).monospace());
                                            ui.label(
                                                egui::RichText::new(v)
                                                    .monospace()
                                                    .color(theme::TEXT_MUTED),
                                            );
                                            ui.end_row();
                                        }
                                        for (k, v) in &rt.raw_default_metadata {
                                            ui.label(
                                                egui::RichText::new("default")
                                                    .color(theme::ECONOMY_GREEN)
                                                    .size(11.5),
                                            );
                                            ui.label(egui::RichText::new(k).monospace());
                                            ui.label(
                                                egui::RichText::new(v)
                                                    .monospace()
                                                    .color(theme::TEXT_MUTED),
                                            );
                                            ui.end_row();
                                        }
                                        for (k, v) in &rt.raw_core_props {
                                            ui.label(
                                                egui::RichText::new("core")
                                                    .color(theme::TEXT_MUTED)
                                                    .size(11.5),
                                            );
                                            ui.label(egui::RichText::new(k).monospace());
                                            ui.label(
                                                egui::RichText::new(v)
                                                    .monospace()
                                                    .color(theme::TEXT_MUTED),
                                            );
                                            ui.end_row();
                                        }
                                    });
                            });
                        });
                    }
                });
            });
        });

        reload_all_clicked
    }
}

fn draw_summary_strip(
    ui: &mut egui::Ui,
    status: Option<&DaemonStatus>,
    runtime: Option<&PwRuntimeState>,
    config: Option<&Config>,
    autostart: &AutostartState,
    client: &CrimpClient,
) -> bool {
    let mut reload_clicked = false;
    let auto_on = autostart.is_fully_enabled();

    theme::wide_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if let Some(rt) = runtime {
                if let Some((q, r, ms)) = rt.effective_latency() {
                    ui.label(
                        egui::RichText::new(format!("{ms:.2} ms"))
                            .size(22.0)
                            .strong()
                            .color(theme::ECONOMY_GREEN),
                    )
                    .on_hover_text(
                        "One-buffer processing latency (quantum / sample rate). <= 5 ms is low-latency.",
                    );
                    theme::spec_divider(ui);
                    ui.label(
                        egui::RichText::new(format!("{q} @ {r} Hz"))
                            .size(12.5)
                            .color(theme::TEXT_PRIMARY),
                    );
                }
                if let Some(ver) = &rt.core_version {
                    theme::spec_divider(ui);
                    ui.label(
                        egui::RichText::new(format!("PipeWire {ver}"))
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                    );
                }
                let saved_pref = config.is_some_and(|c| {
                    c.dsp.default_quantum.is_some() || c.dsp.default_rate.is_some()
                });
                let profile = status
                    .and_then(|s| s.dsp_active_profile.as_deref())
                    .unwrap_or(if saved_pref { "rules.toml" } else { "auto" });
                theme::spec_divider(ui);
                ui.label(
                    egui::RichText::new(format!("Profile: {profile}"))
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                );
                if let Some(sink) = rt.default_audio_sink.as_deref() {
                    let short = sink.rsplit('.').next().unwrap_or(sink);
                    theme::spec_divider(ui);
                    ui.label(
                        egui::RichText::new(format!("Output: {short}"))
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                    )
                    .on_hover_text(format!("Default sink: {sink}"));
                }
            } else {
                ui.label(
                    egui::RichText::new("PipeWire runtime unavailable")
                        .size(13.0)
                        .color(theme::TEXT_MUTED),
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new("Reload")
                            .min_size(egui::vec2(68.0, 28.0))
                            .corner_radius(CornerRadius::same(7)),
                    )
                    .on_hover_text("Reload rules.toml and saved layout from disk")
                    .clicked()
                {
                    reload_clicked = true;
                }

                let auto_tip = format!(
                    "Start daemon & tray icon automatically on login.\ncrimp.service: {}\ntray autostart: {}",
                    if autostart.daemon_enabled { "on" } else { "off" },
                    if autostart.tray_enabled { "on" } else { "off" }
                );
                let auto_btn = if auto_on {
                    egui::Button::new(
                        egui::RichText::new("Autostart: ON")
                            .size(12.5)
                            .color(theme::ECONOMY_GREEN),
                    )
                    .fill(egui::Color32::from_rgb(16, 36, 18))
                    .stroke(Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(33, 222, 0, 110)))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(egui::vec2(108.0, 28.0))
                } else {
                    egui::Button::new(
                        egui::RichText::new("Autostart: OFF")
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                    )
                    .fill(theme::SURFACE_HOVER)
                    .stroke(Stroke::new(1.0, theme::BORDER_STRONG))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(egui::vec2(108.0, 28.0))
                };
                if ui.add(auto_btn).on_hover_text(auto_tip).clicked() {
                    client.set_autostart(!auto_on);
                }
            });
        });
    });

    reload_clicked
}

fn draw_dsp_card(
    ui: &mut egui::Ui,
    status: Option<&DaemonStatus>,
    config: Option<&Config>,
    client: &CrimpClient,
) {
    let selected_quantum = status
        .and_then(|s| s.manual_quantum_override)
        .or_else(|| config.and_then(|c| c.dsp.default_quantum));
    let selected_rate = status
        .and_then(|s| s.manual_rate_override)
        .or_else(|| config.and_then(|c| c.dsp.default_rate));

    theme::wide_card(ui, |ui| {
        theme::section_label(ui, "Audio Clock (DSP)");
        ui.add_space(10.0);

        ui.label(
            egui::RichText::new("Quantum (buffer size)")
                .size(12.0)
                .color(theme::TEXT_MUTED),
        )
        .on_hover_text(
            "64-128: low latency for DAWs / competitive games.\n256-512: balanced.\n1024-2048: lowest CPU usage.",
        );
        ui.add_space(5.0);
        ui.horizontal_wrapped(|ui| {
            for (q, hint) in [
                (64u32, "~1.3 ms @ 48 kHz"),
                (128, "~2.7 ms @ 48 kHz"),
                (256, "~5.3 ms @ 48 kHz"),
                (512, "~10.7 ms @ 48 kHz"),
                (1024, "~21.3 ms @ 48 kHz"),
                (2048, "Maximum stability under heavy load"),
            ] {
                let active = selected_quantum == Some(q);
                if ui
                    .selectable_label(active, format!("{q}"))
                    .on_hover_text(hint)
                    .clicked()
                {
                    client.send_command(IpcRequest::SetDsp {
                        quantum: DspOverrideChange::Set(q),
                        rate: DspOverrideChange::Keep,
                    });
                }
            }
            if ui
                .selectable_label(selected_quantum.is_none(), "Auto")
                .on_hover_text("Let PipeWire manage buffer size automatically")
                .clicked()
            {
                client.send_command(IpcRequest::SetDsp {
                    quantum: DspOverrideChange::Clear,
                    rate: DspOverrideChange::Keep,
                });
            }
        });

        ui.add_space(12.0);
        ui.label(
            egui::RichText::new("Sample Rate")
                .size(12.0)
                .color(theme::TEXT_MUTED),
        )
        .on_hover_text("48 kHz is standard for games & video. 44.1 kHz for music. 96+ kHz for studio DACs.");
        ui.add_space(5.0);
        ui.horizontal_wrapped(|ui| {
            for (r, label) in [
                (44100u32, "44.1k"),
                (48000, "48k"),
                (88200, "88.2k"),
                (96000, "96k"),
                (192000, "192k"),
            ] {
                let active = selected_rate == Some(r);
                if ui
                    .selectable_label(active, label)
                    .on_hover_text(format!("{r} Hz"))
                    .clicked()
                {
                    client.send_command(IpcRequest::SetDsp {
                        quantum: DspOverrideChange::Keep,
                        rate: DspOverrideChange::Set(r),
                    });
                }
            }
            if ui
                .selectable_label(selected_rate.is_none(), "Auto")
                .on_hover_text("Let PipeWire choose sample rate automatically")
                .clicked()
            {
                client.send_command(IpcRequest::SetDsp {
                    quantum: DspOverrideChange::Keep,
                    rate: DspOverrideChange::Clear,
                });
            }
        });

        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("Applies live without restarting apps and saves to rules.toml.")
                .size(11.5)
                .color(theme::TEXT_SUBTLE),
        );
    });
}

fn draw_default_devices_card(
    ui: &mut egui::Ui,
    graph: Option<&GraphSnapshot>,
    runtime: Option<&PwRuntimeState>,
    config: Option<&Config>,
    client: &CrimpClient,
) {
    theme::wide_card(ui, |ui| {
        theme::section_label(ui, "Default Devices");
        ui.add_space(10.0);

        let Some(graph) = graph else {
            ui.label(
                egui::RichText::new("Waiting for PipeWire graph...")
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
            );
            return;
        };

        let saved_sink = config.and_then(|c| c.pw_settings.default_audio_sink.as_deref());
        let saved_src = config.and_then(|c| c.pw_settings.default_audio_source.as_deref());
        let cur_sink =
            runtime.and_then(|r| r.default_audio_sink.as_deref()).or(saved_sink);
        let cur_src =
            runtime.and_then(|r| r.default_audio_source.as_deref()).or(saved_src);

        ui.label(
            egui::RichText::new("Output")
                .size(12.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for node in graph.nodes.iter().filter(|n| {
                n.media_class
                    .as_deref()
                    .is_some_and(|c| c.starts_with("Audio/Sink") || c == "Audio/Duplex")
            }) {
                if let Some(name) = &node.node_name {
                    let is_cur = cur_sink == Some(name.as_str());
                    if ui
                        .selectable_label(is_cur, &node.label)
                        .on_hover_text(format!("node.name: {name}"))
                        .clicked()
                    {
                        client.send_command(IpcRequest::SetDefaultDevice {
                            kind: DefaultDeviceKind::Sink,
                            node_name: Some(name.clone()),
                        });
                    }
                }
            }
            if saved_sink.is_some()
                && ui
                    .small_button("Auto")
                    .on_hover_text("Clear pinned default output from rules.toml")
                    .clicked()
            {
                client.send_command(IpcRequest::SetDefaultDevice {
                    kind: DefaultDeviceKind::Sink,
                    node_name: None,
                });
            }
        });
        if let Some(cfg) = config {
            let mut enforce_sink = cfg.pw_settings.enforce_default_sink;
            if ui
                .checkbox(&mut enforce_sink, "Lock default output")
                .on_hover_text(
                    "Off (default): respect KDE Plasma / wpctl changes. On: re-apply rules.toml output.",
                )
                .changed()
            {
                let mut next = cfg.clone();
                next.pw_settings.enforce_default_sink = enforce_sink;
                client.send_command(IpcRequest::SaveConfig { config: next });
            }
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        ui.label(
            egui::RichText::new("Input")
                .size(12.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for node in graph.nodes.iter().filter(|n| {
                n.media_class
                    .as_deref()
                    .is_some_and(|c| c.starts_with("Audio/Source") || c == "Audio/Duplex")
            }) {
                if let Some(name) = &node.node_name {
                    let is_cur = cur_src == Some(name.as_str());
                    if ui
                        .selectable_label(is_cur, &node.label)
                        .on_hover_text(format!("node.name: {name}"))
                        .clicked()
                    {
                        client.send_command(IpcRequest::SetDefaultDevice {
                            kind: DefaultDeviceKind::Source,
                            node_name: Some(name.clone()),
                        });
                    }
                }
            }
            if saved_src.is_some()
                && ui
                    .small_button("Auto")
                    .on_hover_text("Clear pinned default input from rules.toml")
                    .clicked()
            {
                client.send_command(IpcRequest::SetDefaultDevice {
                    kind: DefaultDeviceKind::Source,
                    node_name: None,
                });
            }
        });
        if let Some(cfg) = config {
            let mut enforce_source = cfg.pw_settings.enforce_default_source;
            if ui
                .checkbox(&mut enforce_source, "Lock default input")
                .on_hover_text(
                    "Off (default): respect KDE Plasma / wpctl changes. On: re-apply rules.toml input.",
                )
                .changed()
            {
                let mut next = cfg.clone();
                next.pw_settings.enforce_default_source = enforce_source;
                client.send_command(IpcRequest::SaveConfig { config: next });
            }
        }
    });
}

fn sync_input_field(buf: &mut String, dirty: bool, desired: Option<String>) {
    if !dirty {
        *buf = desired.unwrap_or_default();
    }
}

fn parse_opt_u32_limit(key: &str, raw: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<u32>()
        .map_err(|_| format!("Invalid number for {key}: '{trimmed}'"))?;
    if val == 0 {
        return Err(format!("{key} must be positive (or empty for Auto)"));
    }
    Ok(Some(val))
}

fn parse_opt_allowed_rates(raw: &str) -> Result<Option<Vec<u32>>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    crimp_proto::config::parse_allowed_rates_list(trimmed).map(Some)
}

#[allow(clippy::too_many_arguments)]
fn setting_row(
    ui: &mut egui::Ui,
    key: &str,
    buf: &mut String,
    dirty: &mut bool,
    hint: &str,
    tooltip: &str,
    target: MetadataTarget,
    client: &CrimpClient,
) {
    ui.label(egui::RichText::new(key).monospace())
        .on_hover_text(tooltip);
    let edit = ui
        .add(
            egui::TextEdit::singleline(buf)
                .desired_width(220.0)
                .hint_text(hint),
        )
        .on_hover_text(tooltip);
    if edit.changed() {
        *dirty = true;
    }
    ui.horizontal(|ui| {
        if ui.button("Apply").clicked() {
            let trimmed = buf.trim();
            let val = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
            *dirty = false;
            client.send_command(IpcRequest::SetPwSetting {
                target,
                key: key.to_string(),
                value: val,
            });
        }
        if ui.button("Auto").clicked() {
            buf.clear();
            *dirty = false;
            client.send_command(IpcRequest::SetPwSetting {
                target,
                key: key.to_string(),
                value: None,
            });
        }
    });
    ui.end_row();
}
