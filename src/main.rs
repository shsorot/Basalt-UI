#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod config_mgr;
mod hf;
mod icon_art;
mod process;
mod theme;

use api::{post_control_async, spawn_poller, TelemetryState};
use config_mgr::{
    create_backup, install_model_into_config, list_backups, load_basalt_config_raw, load_prefs,
    restore_backup, save_basalt_config_raw, save_prefs, BackupEntry, UiPrefs,
    OFFICIAL_BASALT_REPO,
};
use eframe::egui::{self, Color32, CornerRadius, FontId, RichText, Stroke, Vec2};
use hf::{list_local_basalt_files, HfManager};
use process::ProcessManager;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::{Duration, Instant};
use theme::{
    accent_button, apply_basalt_theme, draw_area_chart, draw_bar4, draw_basalt_mark,
    draw_hex_expert_map, draw_hex_swatch, heat_at, HexCell, ACCENT, ACCENT_LINE, BASALT_700,
    BASALT_900, BASALT_950, ERR, FG, FG_2, FG_3, LINE, LINE_SOFT, OK, T_CPU, T_PEER, T_SSD,
    T_VRAM, WARN,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Monitor,
    Logs,
    ModelsHf,
    BuildGit,
    Settings,
}

struct BasaltUiApp {
    prefs: UiPrefs,
    base_url_shared: Arc<Mutex<String>>,
    port_shared: Arc<Mutex<u16>>,
    telemetry: Arc<Mutex<TelemetryState>>,
    proc_mgr: ProcessManager,
    hf: HfManager,

    active_tab: Tab,
    toast: Option<(String, Color32, Instant)>,

    // Logs tab
    log_warnings_only: bool,
    log_filter: String,
    log_follow: bool,

    // HF / Models tab
    hf_query: String,
    hf_basalt_only: bool,
    hf_sort: String,
    local_models: Vec<(String, u64)>,
    install_filename: String,
    install_alias: String,
    install_max_ctx: u64,
    install_max_running: u64,
    install_kv: String,
    install_ple_io: String,
    install_ram_budget_gib: u64,

    // Settings & Backups tab
    config_editor: String,
    config_dirty: bool,
    backup_label: String,
    backup_include_companions: bool,
    restore_companions: bool,
    backups: Vec<BackupEntry>,

    // Timing
    last_local_scan: Instant,
    initial_hf_loaded: bool,
}

impl BasaltUiApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_basalt_theme(&cc.egui_ctx);

        let prefs = load_prefs();
        let initial_port = parse_port(&prefs.server_url);
        let base_url_shared = Arc::new(Mutex::new(prefs.server_url.clone()));
        let port_shared = Arc::new(Mutex::new(initial_port));
        let telemetry = Arc::new(Mutex::new(TelemetryState::default()));
        let proc_mgr = ProcessManager::default();
        spawn_poller(base_url_shared.clone(), telemetry.clone(), proc_mgr.service_verified.clone());
        proc_mgr.spawn_instance_scanner(port_shared.clone(), base_url_shared.clone());
        let root = PathBuf::from(&prefs.basalt_root);
        proc_mgr.refresh_git_and_toolchain(root.clone(), false);

        let config_editor = load_basalt_config_raw(&root).unwrap_or_else(|e| format!("// {e}"));
        let backups = list_backups(&root);
        let local_models = list_local_basalt_files(&root.join("models"));

        Self {
            prefs,
            base_url_shared,
            port_shared,
            telemetry,
            proc_mgr,
            hf: HfManager::default(),
            active_tab: Tab::Monitor,
            toast: None,
            log_warnings_only: false,
            log_filter: String::new(),
            log_follow: true,
            hf_query: String::new(),
            hf_basalt_only: true,
            hf_sort: "downloads".to_string(),
            local_models,
            install_filename: String::new(),
            install_alias: String::new(),
            install_max_ctx: 262_144,
            install_max_running: 4,
            install_kv: "int8".to_string(),
            install_ple_io: "direct".to_string(),
            install_ram_budget_gib: 0,
            config_editor,
            config_dirty: false,
            backup_label: String::new(),
            backup_include_companions: true,
            restore_companions: false,
            backups,
            last_local_scan: Instant::now(),
            initial_hf_loaded: false,
        }
    }

    fn root_path(&self) -> PathBuf {
        PathBuf::from(self.prefs.basalt_root.trim())
    }

    fn server_port(&self) -> u16 {
        parse_port(&self.prefs.server_url)
    }

    fn notify(&mut self, msg: impl Into<String>, color: Color32) {
        self.toast = Some((msg.into(), color, Instant::now()));
    }

    fn refresh_local_files(&mut self) {
        let root = self.root_path();
        self.local_models = list_local_basalt_files(&root.join("models"));
        self.backups = list_backups(&root);
        self.last_local_scan = Instant::now();
    }

    fn apply_new_basalt_root(&mut self, new_root: PathBuf) {
        self.prefs.basalt_root = new_root.display().to_string();
        save_prefs(&self.prefs);
        self.config_editor = load_basalt_config_raw(&new_root).unwrap_or_else(|e| format!("// {e}"));
        self.config_dirty = false;
        self.refresh_local_files();
        self.proc_mgr.refresh_git_and_toolchain(new_root.clone(), false);
        self.notify(format!("Basalt path set to {}", new_root.display()), OK);
    }

    fn prefill_install_form(&mut self, filename: &str, size_bytes: u64) {
        self.install_filename = filename.to_string();
        let stem = filename.strip_suffix(".basalt").unwrap_or(filename);
        self.install_alias = stem.to_string();
        let gib = size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        if gib > 55.0 {
            // Large MoE (e.g., 125B Flash-Next): safe 256K + direct NVMe PLE + partial RAM budget
            self.install_max_ctx = 262_144;
            self.install_max_running = 2;
            self.install_ple_io = "direct".to_string();
            self.install_ram_budget_gib = 28;
        } else if stem.to_ascii_lowercase().contains("qwen4-35b") {
            self.install_max_ctx = 1_048_576;
            self.install_max_running = 8;
            self.install_ple_io = "ram".to_string();
            self.install_ram_budget_gib = 0;
        } else {
            self.install_max_ctx = 262_144;
            self.install_max_running = 4;
            self.install_ple_io = "direct".to_string();
            self.install_ram_budget_gib = 0;
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        egui::Frame::new()
            .fill(BASALT_950)
            .inner_margin(egui::Margin::symmetric(18, 10))
            .stroke(Stroke::new(1.0_f32, LINE_SOFT))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Brand
                    draw_basalt_mark(ui, 26.0);
                    ui.label(RichText::new("Basalt").size(20.0).strong().color(FG));
                    ui.label(RichText::new("/").size(20.0).color(BASALT_700));

                    // Active model picker dropdown (mirrors Basalt web header)
                    let active_model = snap
                        .status
                        .as_ref()
                        .and_then(|s| s.model.clone())
                        .unwrap_or_else(|| if snap.online { "No model loaded".into() } else { "Server offline".into() });

                    let models = snap.status.as_ref().map(|s| s.models.clone()).unwrap_or_default();
                    if snap.online && !models.is_empty() {
                        egui::ComboBox::from_id_salt("header_model_picker")
                            .selected_text(RichText::new(&active_model).monospace().color(FG))
                            .width(245.0)
                            .show_ui(ui, |ui| {
                                for m in &models {
                                    let is_loaded = m.status.value == "loaded";
                                    let ctx_k = if m.meta.n_ctx >= 1_048_576 {
                                        format!("{}M", m.meta.n_ctx / 1_048_576)
                                    } else {
                                        format!("{}K", m.meta.n_ctx / 1024)
                                    };
                                    let tag = if is_loaded { "loaded" } else { "load" };
                                    let label = format!("{}  ({ctx_k} · {tag})", m.id);
                                    if ui.selectable_label(is_loaded, RichText::new(label).monospace().color(if is_loaded { OK } else { FG_2 })).clicked() && !is_loaded {
                                        post_control_async(
                                            self.prefs.server_url.clone(),
                                            "/v1/load",
                                            json!({ "model": m.id }),
                                            self.telemetry.clone(),
                                            format!("Loading {}", m.id),
                                        );
                                    }
                                }
                            });

                        let is_loaded = snap.status.as_ref().map(|s| s.loaded).unwrap_or(false);
                        if is_loaded && !snap.action_busy {
                            if accent_button(ui, "Unload", ACCENT).clicked() {
                                post_control_async(
                                    self.prefs.server_url.clone(),
                                    "/v1/unload",
                                    json!({}),
                                    self.telemetry.clone(),
                                    "Unloading VRAM".into(),
                                );
                            }
                        }
                    } else {
                        ui.label(RichText::new(&active_model).monospace().color(FG_3));
                    }

                    ui.add_space(6.0);

                    // Explicit Start / Stop controls (zero hidden watchdogs; auto-attaches to existing instances)
                    let managed = self.proc_mgr.managed_running.load(Ordering::SeqCst);
                    let attached_pid = self.proc_mgr.attached_pid.load(Ordering::SeqCst);
                    let is_up = snap.online || managed || attached_pid != 0;
                    if !is_up {
                        if accent_button(ui, "Start Basalt", OK).clicked() {
                            let root = self.root_path();
                            let cfg = root.join("basalt_config.json");
                            match self.proc_mgr.start_basalt(&root, &cfg, self.prefs.open_visible_console) {
                                Ok(()) => self.notify("Basalt starting...", OK),
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                        if ui
                            .checkbox(&mut self.prefs.open_visible_console, RichText::new("Console window").size(12.0).color(FG_2))
                            .on_hover_text("Launch Basalt in a separate visible Windows console window (unchecked = stream logs in this UI)")
                            .changed()
                        {
                            save_prefs(&self.prefs);
                        }
                    } else {
                        if accent_button(ui, "Stop Basalt", ERR).clicked() {
                            self.proc_mgr.stop_basalt(self.server_port());
                            self.notify("Stopped Basalt (VRAM freed).", WARN);
                        }
                        if !managed && attached_pid != 0 {
                            ui.label(
                                RichText::new(format!("Attached (PID {attached_pid})"))
                                    .monospace()
                                    .size(11.5)
                                    .color(WARN),
                            )
                            .on_hover_text("Linked to a running background Basalt process tree. Click 'Stop Basalt' to stop it, or 'Detach' to leave it running.");
                            if ui.small_button("Detach").clicked() {
                                self.proc_mgr.detach();
                                self.notify("Detached from background Basalt (process left running).", FG_2);
                            }
                        }
                    }

                    // Right-aligned live state badge + host
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let host = self.prefs.server_url.trim_start_matches("http://").trim_start_matches("https://");
                        ui.label(RichText::new(host).monospace().size(12.0).color(FG_3));
                        ui.add_space(10.0);

                        let (state_text, state_col, load_pct) = compute_state_badge(snap, managed, attached_pid);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(state_text).monospace().size(13.0).strong().color(state_col));
                            if let Some(pct) = load_pct {
                                ui.allocate_ui(Vec2::new(100.0, 4.0), |ui| {
                                    draw_bar4(ui, (pct / 100.0) as f32, WARN);
                                });
                            }
                        });
                    });
                });
            });
    }

    fn render_hero(&self, ui: &mut egui::Ui, snap: &TelemetryState) {
        let metrics = snap.metrics.as_ref();
        let status = snap.status.as_ref();

        egui::Frame::new()
            .fill(BASALT_950)
            .inner_margin(egui::Margin::symmetric(20, 14))
            .show(ui, |ui| {
                ui.columns(3, |cols| {
                    // Column 1: DECODE
                    cols[0].vertical(|ui| {
                        let live_state = metrics.map(|m| m.live.state.as_str()).unwrap_or("");
                        let generating = live_state == "generating";
                        let live_tok = metrics.and_then(|m| m.live.tok_s);
                        let last_req_tok = metrics
                            .and_then(|m| m.requests.iter().find_map(|r| r.decode_tok_s))
                            .or_else(|| status.and_then(|s| s.last_timings.as_ref()).map(|t| t.predicted_per_second).filter(|&v| v > 0.0));
                        let shown = if generating { live_tok.or(last_req_tok) } else { last_req_tok };

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("DECODE").monospace().size(11.5).strong().color(FG_2));
                            if !generating && shown.is_some() {
                                ui.label(RichText::new("last request").monospace().size(11.0).color(FG_3));
                            }
                        });

                        let val_col = if generating {
                            let v = shown.unwrap_or(0.0) as f32;
                            heat_at((v / 350.0).clamp(0.56, 1.0))
                        } else {
                            FG
                        };

                        ui.horizontal_wrapped(|ui| {
                            let big_num = shown.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into());
                            ui.label(RichText::new(big_num).monospace().size(52.0).strong().color(val_col));
                            ui.label(RichText::new("tok/s").monospace().size(13.0).color(FG_3));
                        });

                        let active_slots = snap.slots.iter().filter(|s| s.is_processing).count();
                        let total_slots = snap.slots.len();
                        let sub = if !snap.online {
                            "offline · click Start Basalt".to_string()
                        } else if total_slots > 0 {
                            format!("{total_slots} slots · {}", if active_slots > 0 { format!("{active_slots} busy") } else { "idle".into() })
                        } else {
                            "idle".to_string()
                        };
                        ui.label(RichText::new(sub).monospace().size(11.5).color(FG_3));
                        ui.add_space(6.0);

                        let series = pad_tail(metrics.map(|m| m.history.tok_s.as_slice()).unwrap_or(&[]), 60);
                        draw_area_chart(
                            ui,
                            &series,
                            72.0,
                            if generating { ACCENT } else { FG_2 },
                            if generating { 36 } else { 20 },
                            shown.unwrap_or(40.0) as f32,
                        );
                    });

                    // Column 2: PREFILL
                    cols[1].vertical(|ui| {
                        let live_state = metrics.map(|m| m.live.state.as_str()).unwrap_or("");
                        let reading = live_state == "reading";
                        let live_pre = metrics.and_then(|m| m.live.prefill_tok_s_mean).filter(|&v| v > 0.0);
                        let last_pre = status
                            .and_then(|s| s.last_timings.as_ref())
                            .map(|t| t.prompt_per_second)
                            .filter(|&v| v > 0.0);
                        let shown = if reading { live_pre.or(last_pre) } else { last_pre };

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("PREFILL").monospace().size(11.5).strong().color(FG_2));
                            if !reading && shown.is_some() {
                                ui.label(RichText::new("last read").monospace().size(11.0).color(FG_3));
                            }
                        });

                        let val_col = if reading {
                            let v = shown.unwrap_or(0.0) as f32;
                            heat_at((v / 4000.0).clamp(0.56, 1.0))
                        } else {
                            FG
                        };

                        ui.horizontal_wrapped(|ui| {
                            let mid_num = shown.map(|v| format!("{v:.0}")).unwrap_or_else(|| "-".into());
                            ui.label(RichText::new(mid_num).monospace().size(38.0).strong().color(val_col));
                            ui.label(RichText::new("tok/s").monospace().size(13.0).color(FG_3));
                        });

                        let pre_sub = if let Some(lt) = status.and_then(|s| s.last_timings.as_ref()) {
                            let total_p = lt.prompt_n + lt.cache_n;
                            if total_p > 0 {
                                let hit = ((lt.cache_n as f64 / total_p as f64) * 100.0).round() as u64;
                                format!("last prompt {} tok in {:.2}s · {hit}% cached", total_p, lt.prompt_ms / 1000.0)
                            } else {
                                "no prompt yet".into()
                            }
                        } else {
                            "no prompt yet".into()
                        };
                        ui.label(RichText::new(pre_sub).monospace().size(11.5).color(FG_3));
                        ui.add_space(18.0);

                        let series = pad_tail(metrics.map(|m| m.history.prefill_tok_s_mean.as_slice()).unwrap_or(&[]), 60);
                        draw_area_chart(
                            ui,
                            &series,
                            72.0,
                            if reading { ACCENT } else { FG_2 },
                            20,
                            shown.unwrap_or(100.0) as f32,
                        );
                    });

                    // Column 3: EXPERTS HEX MAP
                    cols[2].vertical(|ui| {
                        let spill = metrics.and_then(|m| m.engine.spill.as_ref());
                        let header_col = if spill.is_some() { WARN } else { FG_2 };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("EXPERTS").monospace().size(11.5).strong().color(header_col));
                            if let (Some(slots), Some(tot)) = (
                                metrics.and_then(|m| m.engine.expert_slots),
                                metrics.and_then(|m| m.engine.expert_total),
                            ) {
                                ui.label(RichText::new(format!("{slots} / {tot} in VRAM")).monospace().size(11.0).color(FG_3));
                            }
                        });

                        // Legend row with hex swatches
                        let (vram_pct, cpu_pct, ssd_pct, cells) = build_expert_cells(metrics);
                        ui.horizontal(|ui| {
                            draw_hex_swatch(ui, T_VRAM);
                            ui.label(RichText::new(format!("VRAM {}", fmt_pct(vram_pct))).monospace().size(11.5).color(FG));
                            ui.add_space(8.0);
                            draw_hex_swatch(ui, T_CPU);
                            ui.label(RichText::new(format!("RAM {}", fmt_pct(cpu_pct))).monospace().size(11.5).color(FG_2));
                            if ssd_pct.is_some() || spill.is_some() {
                                ui.add_space(8.0);
                                draw_hex_swatch(ui, T_SSD);
                                ui.label(RichText::new(format!("SSD {}", fmt_pct(ssd_pct))).monospace().size(11.5).color(WARN));
                            }
                        });

                        ui.add_space(4.0);
                        draw_hex_expert_map(ui, &cells, 118.0);

                        if let Some(sp) = spill {
                            let gib = sp.bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                            ui.label(
                                RichText::new(format!("{} cold experts on SSD ({gib:.1} GiB, read-only)", sp.experts))
                                    .monospace()
                                    .size(11.0)
                                    .color(WARN),
                            );
                        } else if metrics.and_then(|m| m.experts_map.as_ref()).is_some() {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Bright: recent").monospace().size(10.5).color(FG_3));
                                ui.label(RichText::new("·").color(FG_3));
                                ui.label(RichText::new("Ember edge: RAM lookup").monospace().size(10.5).color(ACCENT));
                            });
                        } else {
                            ui.label(
                                RichText::new(if snap.online { "Awaiting traffic or model load" } else { "Basalt offline — start server above" })
                                    .monospace()
                                    .size(10.5)
                                    .color(FG_3),
                            );
                        }
                    });
                });
            });
    }

    fn render_tabs_bar(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        let log_count = snap.server_logs.len() + self.proc_mgr.local_logs.lock().unwrap().len();
        let build_busy = self.proc_mgr.build_running.load(Ordering::SeqCst);
        let dl_active = self.hf.download.lock().unwrap().active;

        egui::Frame::new()
            .fill(BASALT_950)
            .inner_margin(egui::Margin::symmetric(18, 0))
            .stroke(Stroke::new(1.0_f32, LINE))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let tabs = [
                        (Tab::Monitor, "Monitor".to_string(), None),
                        (Tab::Logs, format!("Logs ({log_count})"), None),
                        (Tab::ModelsHf, if dl_active { "Models · HF (DL)".into() } else { "Models · HF".into() }, if dl_active { Some(ACCENT) } else { None }),
                        (Tab::BuildGit, if build_busy { "Build & Git (Running)".into() } else { "Build & Git".into() }, if build_busy { Some(WARN) } else { None }),
                        (Tab::Settings, if self.config_dirty { "Settings & Backups *".into() } else { "Settings & Backups".into() }, None),
                    ];
                    for (t, label, badge_col) in tabs {
                        let selected = self.active_tab == t;
                        let txt_col = badge_col.unwrap_or(if selected { FG } else { FG_2 });
                        let resp = ui.add(
                            egui::Button::new(RichText::new(label).size(13.5).strong().color(txt_col))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(0.0, 34.0)),
                        );
                        if selected {
                            let r = resp.rect;
                            ui.painter().line_segment(
                                [egui::pos2(r.left() + 6.0, r.bottom() - 1.0), egui::pos2(r.right() - 6.0, r.bottom() - 1.0)],
                                Stroke::new(2.0_f32, ACCENT),
                            );
                        }
                        if resp.clicked() {
                            self.active_tab = t;
                            if t == Tab::ModelsHf && !self.initial_hf_loaded {
                                self.initial_hf_loaded = true;
                                self.hf.search(self.hf_query.clone(), self.hf_basalt_only, &self.hf_sort);
                                self.refresh_local_files();
                            }
                            if t == Tab::Settings {
                                self.refresh_local_files();
                            }
                        }
                    }

                    // Action / toast message on right side of tab bar
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(msg) = &snap.action_message {
                            ui.label(RichText::new(msg).monospace().size(11.5).color(if snap.action_busy { WARN } else { FG_2 }));
                        }
                        if let Some((msg, col, at)) = &self.toast {
                            if at.elapsed() < Duration::from_secs(8) {
                                ui.label(RichText::new(msg).monospace().size(11.5).color(*col));
                            }
                        }
                    });
                });
            });
    }

    fn render_monitor_tab(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            if let Some(svc) = &snap.foreign_service {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(WARN.r(), WARN.g(), WARN.b(), 26))
                    .stroke(Stroke::new(1.0_f32, WARN))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Port {} is serving '{svc}' (not Basalt). Basalt-UI will not attach to or stop it.",
                                self.server_port()
                            ))
                            .monospace()
                            .size(11.5)
                            .color(WARN),
                        );
                    });
                ui.add_space(6.0);
            }
            ui.columns(2, |cols| {
                // Hardware card
                cols[0].group(|ui| {
                    ui.label(RichText::new("HARDWARE").monospace().size(11.5).strong().color(FG_2));
                    ui.add_space(4.0);
                    if let Some(mach) = snap.status.as_ref().and_then(|s| s.machine.as_ref()) {
                        if let Some(g) = &mach.gpu {
                            let frac = if g.total_mib > 0.0 { (g.used_mib / g.total_mib) as f32 } else { 0.0 };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&g.name).strong().color(FG));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(format!("{:.0}°C · {:.0}W · {:.0}% util", g.temp_c, g.power_w, g.util_pct)).monospace().size(12.0).color(FG_2));
                                });
                            });
                            ui.label(RichText::new(format!("VRAM  {:.0} / {:.0} MiB ({:.0}%)", g.used_mib, g.total_mib, frac * 100.0)).monospace().size(12.0).color(FG_2));
                            draw_bar4(ui, frac, if frac > 0.92 { ACCENT } else { T_VRAM });
                            ui.add_space(6.0);
                        }
                        if let Some(r) = &mach.ram {
                            let frac = if r.total_gib > 0.0 { (r.used_gib / r.total_gib) as f32 } else { 0.0 };
                            ui.label(RichText::new(format!("RAM   {:.1} / {:.1} GiB ({:.0}%)", r.used_gib, r.total_gib, frac * 100.0)).monospace().size(12.0).color(FG_2));
                            draw_bar4(ui, frac, if frac > 0.90 { WARN } else { glass_or_cpu() });
                        }
                    } else {
                        ui.label(RichText::new("Start Basalt to view live GPU / RAM telemetry.").color(FG_3));
                    }

                    if let Some(ctx) = snap.status.as_ref().and_then(|s| s.context.as_ref()) {
                        ui.add_space(8.0);
                        let ceil = ctx.elastic_kv_ceiling.map(|c| format!(" · elastic ceiling {}K", c / 1024)).unwrap_or_default();
                        ui.label(RichText::new(format!("Context: {}K native{ceil}", ctx.max_positions / 1024)).monospace().size(12.0).color(FG_3));
                    }
                });

                // Slots card
                cols[1].group(|ui| {
                    ui.label(RichText::new(format!("SLOTS ({})", snap.slots.len())).monospace().size(11.5).strong().color(FG_2));
                    ui.add_space(4.0);
                    if snap.slots.is_empty() {
                        ui.label(RichText::new("No active slots.").color(FG_3));
                    } else {
                        for s in snap.slots.iter().take(8) {
                            let state = if !s.is_processing { "idle" } else if s.state.as_deref() == Some("prefill") { "reading" } else { "decoding" };
                            let col = if s.is_processing { ACCENT } else { FG_3 };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Slot {}", s.id + 1)).monospace().strong().color(FG));
                                ui.label(RichText::new(state).monospace().size(11.5).color(col));
                                if let Some(tok_s) = s.tok_s.filter(|&v| v > 0.0) {
                                    ui.label(RichText::new(format!("{tok_s:.1} tok/s")).monospace().size(11.5).color(FG_2));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let acc = if s.drafts_offered > 0 {
                                        format!(" · acc {}%", (s.drafts_accepted * 100) / s.drafts_offered)
                                    } else {
                                        String::new()
                                    };
                                    ui.label(RichText::new(format!("{}k / {}k{acc}", s.ctx_used / 1024, s.n_ctx / 1024)).monospace().size(11.5).color(FG_3));
                                });
                            });
                            let frac = if s.n_ctx > 0 { s.ctx_used as f32 / s.n_ctx as f32 } else { 0.0 };
                            draw_bar4(ui, frac, if s.is_processing { ACCENT } else { BASALT_700 });
                            ui.add_space(3.0);
                        }
                    }
                });
            });

            ui.add_space(8.0);

            // Active & Background Basalt Process Trees (attach/detach/kill stray background engines)
            let instances = self.proc_mgr.detected_instances.lock().unwrap().clone();
            let attached_pid = self.proc_mgr.attached_pid.load(Ordering::SeqCst);
            let orphan_count = instances.iter().filter(|i| i.is_orphan()).count();
            let mut pending_attach: Option<u32> = None;
            let mut pending_detach = false;
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("BASALT PROCESS TREES ({})", instances.len()))
                            .monospace()
                            .size(11.5)
                            .strong()
                            .color(if orphan_count > 0 { WARN } else { FG_2 }),
                    );
                    if orphan_count > 0 {
                        ui.label(
                            RichText::new(format!("{orphan_count} unattached"))
                                .monospace()
                                .size(11.0)
                                .color(WARN),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if accent_button(ui, "Kill All Unattached", ERR).clicked() {
                                self.proc_mgr.kill_all_orphans();
                            }
                        });
                    }
                });
                ui.add_space(4.0);
                if instances.is_empty() {
                    ui.label(RichText::new("No active basalt.exe or Basalt serve.server processes detected.").color(FG_3));
                } else {
                    for inst in &instances {
                        let indent = match inst.tree_depth {
                            0 => "".to_string(),
                            d => format!("{}└─ ", "  ".repeat((d - 1) as usize)),
                        };
                        let kind = if inst.is_port_listener {
                            "Server"
                        } else if inst.tree_depth == 0 && inst.mem_kib < 128 * 1024 {
                            "CLI"
                        } else {
                            "Engine"
                        };
                        let (role_lbl, role_col) = if inst.is_managed {
                            (format!("Managed ({kind})"), OK)
                        } else if inst.is_attached_tree {
                            (format!("Attached ({kind})"), WARN)
                        } else if inst.is_port_listener {
                            ("Background Server".into(), ACCENT)
                        } else {
                            (format!("Unattached ({kind})"), ACCENT)
                        };
                        let ram_str = if inst.mem_kib >= 1024 * 1024 {
                            format!("{:.2} GiB", inst.mem_kib as f64 / (1024.0 * 1024.0))
                        } else if inst.mem_kib > 0 {
                            format!("{:.0} MiB", inst.mem_kib as f64 / 1024.0)
                        } else {
                            "active".to_string()
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{indent}PID {:<6} {}", inst.pid, inst.name)).monospace().strong().color(FG));
                            ui.label(RichText::new(&role_lbl).monospace().size(11.5).color(role_col));
                            ui.label(RichText::new(format!("· {ram_str}")).monospace().size(11.5).color(FG_3));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button(RichText::new("Kill").color(ERR)).clicked() {
                                    self.proc_mgr.kill_specific_pid(inst.pid);
                                }
                                if inst.is_orphan() {
                                    if ui.small_button(RichText::new("Attach").color(OK)).clicked() {
                                        pending_attach = Some(inst.pid);
                                    }
                                } else if inst.is_attached_tree && inst.tree_depth == 0 && attached_pid != 0 {
                                    if ui.small_button("Detach").clicked() {
                                        pending_detach = true;
                                    }
                                }
                            });
                        });
                    }
                }
            });
            if let Some(pid) = pending_attach {
                let linked_port = self.proc_mgr.attach_to_pid(pid);
                if let Some(p) = linked_port {
                    let new_url = format!("http://127.0.0.1:{p}");
                    self.prefs.server_url = new_url.clone();
                    *self.base_url_shared.lock().unwrap() = new_url;
                    *self.port_shared.lock().unwrap() = p;
                    save_prefs(&self.prefs);
                    self.notify(format!("Attached to Basalt tree (PID {pid}) on port {p}."), OK);
                } else {
                    self.notify(format!("Attached to Basalt process tree (PID {pid})."), OK);
                }
            } else if pending_detach {
                self.proc_mgr.detach();
                self.notify("Detached from background Basalt (process left running).", FG_2);
            }

            ui.add_space(8.0);

            // Recent Requests table
            ui.group(|ui| {
                ui.label(RichText::new("RECENT REQUESTS").monospace().size(11.5).strong().color(FG_2));
                ui.add_space(4.0);
                let reqs = snap.metrics.as_ref().map(|m| m.requests.as_slice()).unwrap_or(&[]);
                if reqs.is_empty() {
                    ui.label(RichText::new("No completed requests yet.").color(FG_3));
                } else {
                    egui::Grid::new("recent_reqs_grid")
                        .num_columns(7)
                        .striped(true)
                        .spacing([18.0, 4.0])
                        .show(ui, |ui| {
                            for h in ["ID", "Endpoint", "Prompt", "Cached", "Output", "Decode", "Hit %"] {
                                ui.label(RichText::new(h).monospace().size(11.5).color(FG_3));
                            }
                            ui.end_row();
                            for r in reqs.iter().take(12) {
                                ui.label(RichText::new(&r.id).monospace().size(11.5).color(FG_2));
                                ui.label(RichText::new(r.path.as_deref().unwrap_or("-")).monospace().size(11.5).color(FG_3));
                                ui.label(RichText::new(format!("{}", r.prompt_tokens.unwrap_or(0))).monospace().size(11.5));
                                ui.label(RichText::new(format!("{}", r.reused.unwrap_or(0))).monospace().size(11.5).color(FG_2));
                                ui.label(RichText::new(format!("{}", r.output_tokens.unwrap_or(0))).monospace().size(11.5));
                                ui.label(RichText::new(r.decode_tok_s.map(|v| format!("{v:.1} t/s")).unwrap_or_else(|| "-".into())).monospace().size(11.5).color(ACCENT));
                                ui.label(RichText::new(r.hit_rate.map(|v| format!("{:.1}%", v * 100.0)).unwrap_or_else(|| "-".into())).monospace().size(11.5).color(OK));
                                ui.end_row();
                            }
                        });
                }
            });
        });
    }

    fn render_logs_tab(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.log_warnings_only, "Warnings / Errors only");
            ui.checkbox(&mut self.log_follow, "Auto-scroll");
            ui.label(RichText::new("Filter:").color(FG_3));
            ui.add(egui::TextEdit::singleline(&mut self.log_filter).desired_width(220.0));
            if ui.button("Clear local logs").clicked() {
                self.proc_mgr.local_logs.lock().unwrap().clear();
            }
        });
        ui.add_space(4.0);

        let local_lines: Vec<String> = self.proc_mgr.local_logs.lock().unwrap().iter().cloned().collect();
        let needle = self.log_filter.to_ascii_lowercase();

        egui::Frame::new()
            .fill(Color32::from_rgb(0x0A, 0x0C, 0x0E))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0_f32, LINE_SOFT))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .stick_to_bottom(self.log_follow)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for line in &local_lines {
                            let is_warn = line.contains("WARN") || line.contains("warn") || line.contains("ERROR") || line.contains("error") || line.contains("[err]");
                            if self.log_warnings_only && !is_warn {
                                continue;
                            }
                            if !needle.is_empty() && !line.to_ascii_lowercase().contains(&needle) {
                                continue;
                            }
                            let col = if line.contains("ERROR") || line.contains("error") { ERR } else if is_warn { WARN } else { FG_2 };
                            ui.label(RichText::new(line).monospace().size(11.5).color(col));
                        }
                        for line in &snap.server_logs {
                            let lvl = line.level.as_deref().unwrap_or("");
                            let is_warn = lvl.eq_ignore_ascii_case("warn") || lvl.eq_ignore_ascii_case("error") || line.text.contains("warning:");
                            if self.log_warnings_only && !is_warn {
                                continue;
                            }
                            if !needle.is_empty() && !line.text.to_ascii_lowercase().contains(&needle) {
                                continue;
                            }
                            let col = if lvl.eq_ignore_ascii_case("error") { ERR } else if is_warn { WARN } else { FG };
                            ui.label(RichText::new(&line.text).monospace().size(11.5).color(col));
                        }
                    });
            });
    }

    fn render_models_hf_tab(&mut self, ui: &mut egui::Ui) {
        if self.last_local_scan.elapsed() > Duration::from_secs(5) {
            self.refresh_local_files();
        }

        // Active download banner (if downloading or just finished)
        let dl = self.hf.download.lock().unwrap().clone();
        if dl.active || dl.finished_path.is_some() || dl.error.is_some() {
            egui::Frame::new()
                .fill(BASALT_900)
                .inner_margin(egui::Margin::same(10))
                .corner_radius(CornerRadius::same(6))
                .stroke(Stroke::new(1.0_f32, if dl.error.is_some() { ERR } else if dl.active { ACCENT_LINE } else { OK }))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}  ·  {}", dl.filename, dl.phase)).monospace().strong().color(FG));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if dl.active {
                                if accent_button(ui, "Cancel Download", ERR).clicked() {
                                    self.hf.cancel_active_download();
                                }
                            } else if let Some(path) = &dl.finished_path {
                                let leaf = path.file_name().unwrap_or_default().to_string_lossy().to_string();
                                if accent_button(ui, "Configure & Install into basalt_config.json", OK).clicked() {
                                    self.prefill_install_form(&leaf, dl.total_bytes);
                                    self.refresh_local_files();
                                }
                            }
                        });
                    });

                    if dl.total_bytes > 0 {
                        let frac = (dl.downloaded_bytes as f64 / dl.total_bytes as f64).clamp(0.0, 1.0) as f32;
                        let done_g = dl.downloaded_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                        let tot_g = dl.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                        let eta = if dl.speed_mib_s > 0.1 && dl.downloaded_bytes < dl.total_bytes {
                            let rem_mb = (dl.total_bytes - dl.downloaded_bytes) as f64 / (1024.0 * 1024.0);
                            format!(" · ETA {:.1} min", rem_mb / dl.speed_mib_s / 60.0)
                        } else {
                            String::new()
                        };
                        ui.label(RichText::new(format!("{done_g:.2} / {tot_g:.2} GiB ({:.1}%) · {:.1} MiB/s{eta}", frac * 100.0, dl.speed_mib_s)).monospace().size(11.5).color(FG_2));
                        draw_bar4(ui, frac, if dl.active { ACCENT } else { OK });
                    }
                    if let Some(err) = &dl.error {
                        ui.label(RichText::new(err).monospace().size(11.5).color(ERR));
                    }
                });
            ui.add_space(6.0);
        }

        // Top search bar
        ui.horizontal(|ui| {
            ui.label(RichText::new("Hugging Face Search:").strong().color(FG_2));
            let resp = ui.add(egui::TextEdit::singleline(&mut self.hf_query).hint_text("e.g. Qwen4, Heretic, Flash-Next, Gemma...").desired_width(260.0));
            ui.checkbox(&mut self.hf_basalt_only, "Basalt packs only");
            egui::ComboBox::from_id_salt("hf_sort")
                .selected_text(&self.hf_sort)
                .width(110.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.hf_sort, "downloads".into(), "downloads");
                    ui.selectable_value(&mut self.hf_sort, "lastModified".into(), "lastModified");
                    ui.selectable_value(&mut self.hf_sort, "likes".into(), "likes");
                });
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if accent_button(ui, "Search HF", ACCENT).clicked() || enter {
                self.hf.search(self.hf_query.clone(), self.hf_basalt_only, &self.hf_sort);
            }
            if self.hf.searching.load(Ordering::SeqCst) {
                ui.spinner();
            }
        });
        if let Some(err) = self.hf.search_error.lock().unwrap().clone() {
            ui.label(RichText::new(err).monospace().size(11.5).color(ERR));
        }

        ui.add_space(6.0);

        ui.columns(2, |cols| {
            // Left: HF Repos list
            cols[0].group(|ui| {
                ui.label(RichText::new("HUGGING FACE REPOSITORIES").monospace().size(11.5).strong().color(FG_2));
                ui.add_space(4.0);
                let repos = self.hf.repos.lock().unwrap().clone();
                let selected = self.hf.selected_repo.lock().unwrap().clone();
                egui::ScrollArea::vertical().id_salt("hf_repos_scroll").max_height(290.0).show(ui, |ui| {
                    if repos.is_empty() {
                        ui.label(RichText::new("Click 'Search HF' to browse .basalt model packs.").color(FG_3));
                    }
                    for r in &repos {
                        let is_sel = selected.as_deref() == Some(r.id.as_str());
                        let label = format!("{}   ↓{}  ♥{}", r.id, r.downloads, r.likes);
                        if ui.selectable_label(is_sel, RichText::new(label).monospace().size(11.5).color(if is_sel { ACCENT } else { FG })).clicked() {
                            self.hf.inspect_repo(r.id.clone());
                        }
                    }
                });
            });

            // Right: Selected repo `.basalt` files + Download button
            cols[1].group(|ui| {
                let sel_name = self.hf.selected_repo.lock().unwrap().clone().unwrap_or_else(|| "Select a repository".into());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("PACK FILES · {sel_name}")).monospace().size(11.5).strong().color(FG_2));
                    if self.hf.inspecting.load(Ordering::SeqCst) {
                        ui.spinner();
                    }
                });
                ui.add_space(4.0);
                let files = self.hf.repo_files.lock().unwrap().clone();
                let models_dir = self.root_path().join("models");
                let token_opt = if self.prefs.hf_token.trim().is_empty() { None } else { Some(self.prefs.hf_token.clone()) };
                let dl_busy = dl.active;

                egui::ScrollArea::vertical().id_salt("hf_files_scroll").max_height(155.0).show(ui, |ui| {
                    if files.is_empty() {
                        ui.label(RichText::new("No .basalt files shown yet — select a repository on the left.").color(FG_3));
                    }
                    for f in &files {
                        let gib = f.size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                        let leaf = Path::new(&f.filename).file_name().unwrap_or_default().to_string_lossy().to_string();
                        let already = models_dir.join(&leaf).exists();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&leaf).monospace().size(11.5).color(if already { OK } else { FG }));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if already {
                                    if ui.button("Install to Config").clicked() {
                                        self.prefill_install_form(&leaf, f.size_bytes);
                                    }
                                } else {
                                    ui.add_enabled_ui(!dl_busy, |ui| {
                                        if accent_button(ui, "Download", ACCENT).clicked() {
                                            self.hf.start_download(f.clone(), models_dir.clone(), token_opt.clone());
                                        }
                                    });
                                }
                                ui.label(RichText::new(format!("{gib:.2} GiB")).monospace().size(11.5).color(FG_3));
                            });
                        });
                    }
                });

                ui.separator();
                ui.label(RichText::new("LOCAL MODELS & QUICK INSTALL").monospace().size(11.5).strong().color(FG_2));
                egui::ScrollArea::vertical().id_salt("local_models_scroll").max_height(70.0).show(ui, |ui| {
                    let locals = self.local_models.clone();
                    for (name, sz) in locals {
                        let gib = sz as f64 / (1024.0 * 1024.0 * 1024.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&name).monospace().size(11.0).color(FG_2));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Configure").clicked() {
                                    self.prefill_install_form(&name, sz);
                                }
                                ui.label(RichText::new(format!("{gib:.2} GiB")).monospace().size(11.0).color(FG_3));
                            });
                        });
                    }
                });

                if !self.install_filename.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(format!("Install: {}", self.install_filename)).monospace().size(11.5).color(ACCENT));
                    ui.horizontal(|ui| {
                        ui.label("Alias:");
                        ui.add(egui::TextEdit::singleline(&mut self.install_alias).desired_width(170.0));
                        ui.label("Ctx:");
                        ui.add(egui::DragValue::new(&mut self.install_max_ctx).speed(8192).range(8192..=1_048_576));
                        ui.label("Slots:");
                        ui.add(egui::DragValue::new(&mut self.install_max_running).range(1..=64));
                    });
                    ui.horizontal(|ui| {
                        ui.label("KV:");
                        egui::ComboBox::from_id_salt("inst_kv").selected_text(&self.install_kv).width(68.0).show_ui(ui, |ui| {
                            for k in ["int8", "fp16", "k8v4", "nvfp4", "q4_0"] {
                                ui.selectable_value(&mut self.install_kv, k.into(), k);
                            }
                        });
                        ui.label("PLE:");
                        egui::ComboBox::from_id_salt("inst_ple").selected_text(&self.install_ple_io).width(68.0).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.install_ple_io, "direct".into(), "direct");
                            ui.selectable_value(&mut self.install_ple_io, "ram".into(), "ram");
                        });
                        ui.label("RAM GiB (0=auto):");
                        ui.add(egui::DragValue::new(&mut self.install_ram_budget_gib).range(0..=128));
                        if accent_button(ui, "Add to basalt_config.json", OK).clicked() {
                            let budget = if self.install_ram_budget_gib > 0 { Some(self.install_ram_budget_gib) } else { None };
                            match install_model_into_config(
                                &self.root_path(),
                                &self.install_filename,
                                &self.install_alias,
                                self.install_max_ctx,
                                self.install_max_running,
                                &self.install_kv,
                                &self.install_ple_io,
                                budget,
                            ) {
                                Ok(new_json) => {
                                    self.config_editor = new_json;
                                    self.config_dirty = false;
                                    self.refresh_local_files();
                                    self.notify(format!("Added '{}' to basalt_config.json (auto-backup created). Restart Basalt to load.", self.install_alias), OK);
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                    });
                }
            });
        });
    }

    fn render_build_git_tab(&mut self, ui: &mut egui::Ui) {
        let gi = self.proc_mgr.git_info.lock().unwrap().clone();
        let busy = self.proc_mgr.build_running.load(Ordering::SeqCst);
        let status_txt = self.proc_mgr.build_status.lock().unwrap().clone();

        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("SOURCE REPOSITORY & TOOLCHAIN").monospace().size(11.5).strong().color(FG_2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("Status: {status_txt}")).monospace().size(11.5).color(if busy { WARN } else { FG_2 }));
                });
            });
            ui.add_space(4.0);

            // Basalt install path (use existing setup OR pick a folder to clone into)
            ui.horizontal(|ui| {
                ui.label(RichText::new("Basalt Folder:").monospace().color(FG_2));
                let root_edit = ui.add(
                    egui::TextEdit::singleline(&mut self.prefs.basalt_root)
                        .hint_text(r"F:\Basalt")
                        .desired_width(300.0),
                );
                if root_edit.lost_focus() {
                    let p = self.root_path();
                    self.apply_new_basalt_root(p);
                }
                if ui.button("Browse Existing...").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.apply_new_basalt_root(dir);
                    }
                }
            });

            // Git repository URL (official or any fork) + branch
            ui.horizontal(|ui| {
                ui.label(RichText::new("Git Repo URL: ").monospace().color(FG_2));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.prefs.git_repo_url)
                            .hint_text(OFFICIAL_BASALT_REPO)
                            .desired_width(340.0),
                    )
                    .changed()
                {
                    save_prefs(&self.prefs);
                }
                ui.label(RichText::new("Branch:").monospace().color(FG_2));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.prefs.git_branch)
                            .hint_text("main")
                            .desired_width(90.0),
                    )
                    .changed()
                {
                    save_prefs(&self.prefs);
                }
                if ui
                    .small_button("Official")
                    .on_hover_text(OFFICIAL_BASALT_REPO)
                    .clicked()
                {
                    self.prefs.git_repo_url = OFFICIAL_BASALT_REPO.to_string();
                    self.prefs.git_branch = "main".to_string();
                    save_prefs(&self.prefs);
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if gi.is_repo {
                    let behind = gi.behind.map(|n| if n == 0 { "up to date".into() } else { format!("{n} commit(s) behind origin") }).unwrap_or_else(|| "fetch to check".into());
                    ui.label(RichText::new(format!("Branch: {} @ {} ({behind})", gi.branch, gi.commit)).monospace().color(FG));
                    if !gi.binary_version.is_empty() {
                        ui.label(RichText::new(format!("· Binary: {}", gi.binary_version)).monospace().color(OK));
                    }
                    if !gi.remote_url.is_empty() {
                        ui.label(RichText::new(format!("· Origin: {}", gi.remote_url)).monospace().size(11.0).color(FG_3));
                    }
                } else {
                    ui.label(RichText::new("Folder is not a git repo — pick an existing Basalt repo above or click 'Clone Repo' to download from official/fork.").color(WARN));
                }
            });
            if !gi.subject.is_empty() {
                ui.label(RichText::new(format!("HEAD: {}", gi.subject)).monospace().size(11.0).color(FG_3));
            }

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let badge = |ui: &mut egui::Ui, name: &str, ok: bool, detail: &Option<String>| {
                    let col = if ok { OK } else { ERR };
                    let icon = if ok { "OK" } else { "MISSING" };
                    let resp = ui.label(RichText::new(format!("[{icon}] {name}")).monospace().size(11.5).color(col));
                    if let Some(d) = detail {
                        resp.on_hover_text(d);
                    }
                };
                badge(ui, "CUDA 13.x nvcc", gi.cuda13_path.is_some(), &gi.cuda13_path);
                ui.add_space(10.0);
                badge(ui, "VS 2022 Build Tools", gi.vs2022_vcvars.is_some(), &gi.vs2022_vcvars);
                ui.add_space(10.0);
                badge(ui, "Ninja", gi.ninja_path.is_some(), &gi.ninja_path);
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("-DBASALT_MODELS:").monospace().color(FG_2));
                if ui.add(egui::TextEdit::singleline(&mut self.prefs.build_models).desired_width(180.0)).changed() {
                    save_prefs(&self.prefs);
                }
                if ui.small_button("Qwen4 + Flash-Next").clicked() {
                    self.prefs.build_models = "qwen4exp;qwen35moe".into();
                    save_prefs(&self.prefs);
                }
                if ui.small_button("all").clicked() {
                    self.prefs.build_models = "all".into();
                    save_prefs(&self.prefs);
                }
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if !gi.is_repo {
                        if accent_button(ui, "Clone Repo", OK).clicked() {
                            self.proc_mgr.clone_only(
                                self.root_path(),
                                self.prefs.git_repo_url.clone(),
                                self.prefs.git_branch.clone(),
                            );
                        }
                    } else {
                        if ui.button("Check Updates (git fetch)").clicked() {
                            self.proc_mgr.refresh_git_and_toolchain(self.root_path(), true);
                        }
                        if ui.button("Git Pull").clicked() {
                            self.proc_mgr.git_pull(self.root_path());
                        }
                        let url_trimmed = self.prefs.git_repo_url.trim();
                        if !url_trimmed.is_empty() && !gi.remote_url.eq_ignore_ascii_case(url_trimmed) {
                            if accent_button(ui, "Switch Origin URL", WARN).clicked() {
                                self.proc_mgr.set_remote_url(self.root_path(), self.prefs.git_repo_url.clone());
                            }
                        }
                    }
                    let build_label = if gi.is_repo { "Pull & Build from Source" } else { "Clone & Build from Source" };
                    if accent_button(ui, build_label, ACCENT).clicked() {
                        self.proc_mgr.clone_or_build(
                            self.root_path(),
                            self.prefs.git_repo_url.clone(),
                            self.prefs.git_branch.clone(),
                            self.prefs.build_models.clone(),
                            true,
                        );
                    }
                    if gi.is_repo && ui.button("Build (No Pull)").clicked() {
                        self.proc_mgr.clone_or_build(
                            self.root_path(),
                            self.prefs.git_repo_url.clone(),
                            self.prefs.git_branch.clone(),
                            self.prefs.build_models.clone(),
                            false,
                        );
                    }
                });
                if busy && accent_button(ui, "Cancel", ERR).clicked() {
                    self.proc_mgr.cancel_build();
                }
                if ui.button("Clear Output").clicked() {
                    self.proc_mgr.build_logs.lock().unwrap().clear();
                }
            });
        });

        ui.add_space(6.0);

        let lines: Vec<String> = self.proc_mgr.build_logs.lock().unwrap().iter().cloned().collect();
        egui::Frame::new()
            .fill(Color32::from_rgb(0x0A, 0x0C, 0x0E))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0_f32, LINE_SOFT))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if lines.is_empty() {
                            ui.label(RichText::new("Build & git output will stream here.").monospace().size(11.5).color(FG_3));
                        }
                        for l in &lines {
                            let col = if l.contains("ERROR") || l.contains("FAILED") || l.contains("error:") {
                                ERR
                            } else if l.contains("===") || l.contains("succeeded") {
                                ACCENT
                            } else {
                                FG_2
                            };
                            ui.label(RichText::new(l).monospace().size(11.5).color(col));
                        }
                    });
            });
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.columns(2, |cols| {
            // Left: App Preferences & Backup / Restore
            cols[0].vertical(|ui| {
                ui.group(|ui| {
                    ui.label(RichText::new("LAUNCHER PREFERENCES").monospace().size(11.5).strong().color(FG_2));
                    ui.add_space(4.0);
                    let mut changed = false;
                    ui.horizontal(|ui| {
                        ui.label("Basalt folder:");
                        let r = ui.add(egui::TextEdit::singleline(&mut self.prefs.basalt_root).desired_width(210.0));
                        if r.lost_focus() {
                            let p = self.root_path();
                            self.apply_new_basalt_root(p);
                        }
                        if ui.button("Browse...").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                self.apply_new_basalt_root(dir);
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Server URL:  ");
                        if ui.add(egui::TextEdit::singleline(&mut self.prefs.server_url).desired_width(240.0)).changed() {
                            *self.base_url_shared.lock().unwrap() = self.prefs.server_url.clone();
                            *self.port_shared.lock().unwrap() = parse_port(&self.prefs.server_url);
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("HF Token:    ");
                        if ui.add(egui::TextEdit::singleline(&mut self.prefs.hf_token).password(true).hint_text("optional (gated repos)").desired_width(240.0)).changed() {
                            changed = true;
                        }
                    });
                    if ui.checkbox(&mut self.prefs.stop_on_exit, "Stop managed Basalt when closing this window").changed() {
                        changed = true;
                    }
                    if changed {
                        save_prefs(&self.prefs);
                    }
                });

                ui.add_space(6.0);

                ui.group(|ui| {
                    ui.label(RichText::new("BACKUP & RESTORE SETTINGS").monospace().size(11.5).strong().color(FG_2));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Label:");
                        ui.add(egui::TextEdit::singleline(&mut self.backup_label).hint_text("e.g. 1m-ctx-tuned").desired_width(180.0));
                        if accent_button(ui, "Save Backup", ACCENT).clicked() {
                            match create_backup(&self.root_path(), &self.backup_label, self.backup_include_companions) {
                                Ok(p) => {
                                    self.backup_label.clear();
                                    self.refresh_local_files();
                                    self.notify(format!("Saved backup: {}", p.file_name().unwrap_or_default().to_string_lossy()), OK);
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                    });
                    ui.checkbox(&mut self.backup_include_companions, "Include Hermes + Zed + OpenCode configs in backup bundle");
                    ui.checkbox(&mut self.restore_companions, "Also restore companion configs when loading a bundle");

                    ui.horizontal(|ui| {
                        if ui.button("Export Config to File...").clicked() {
                            if let Some(dest) = rfd::FileDialog::new()
                                .set_file_name("basalt-settings-backup.json")
                                .add_filter("JSON", &["json"])
                                .save_file()
                            {
                                match create_backup(&self.root_path(), "export-tmp", self.backup_include_companions)
                                    .and_then(|tmp| {
                                        let r = std::fs::copy(&tmp, &dest).map_err(|e| e.to_string());
                                        let _ = std::fs::remove_file(&tmp);
                                        r
                                    }) {
                                    Ok(_) => self.notify(format!("Exported to {}", dest.display()), OK),
                                    Err(e) => self.notify(e, ERR),
                                }
                            }
                        }
                        if ui.button("Load Custom Config File...").clicked() {
                            if let Some(src) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                                match restore_backup(&self.root_path(), &src, self.restore_companions) {
                                    Ok(msg) => {
                                        if let Ok(raw) = load_basalt_config_raw(&self.root_path()) {
                                            self.config_editor = raw;
                                            self.config_dirty = false;
                                        }
                                        self.refresh_local_files();
                                        self.notify(msg, OK);
                                    }
                                    Err(e) => self.notify(e, ERR),
                                }
                            }
                        }
                    });

                    ui.separator();
                    ui.label(RichText::new(format!("Saved Snapshots ({})", self.backups.len())).monospace().size(11.0).color(FG_3));
                    let snaps = self.backups.clone();
                    egui::ScrollArea::vertical().id_salt("backups_scroll").max_height(145.0).show(ui, |ui| {
                        if snaps.is_empty() {
                            ui.label(RichText::new("No backups yet.").color(FG_3));
                        }
                        for b in snaps {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&b.name).monospace().size(11.0).color(FG_2));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("Restore").clicked() {
                                        match restore_backup(&self.root_path(), &b.path, self.restore_companions) {
                                            Ok(msg) => {
                                                if let Ok(raw) = load_basalt_config_raw(&self.root_path()) {
                                                    self.config_editor = raw;
                                                    self.config_dirty = false;
                                                }
                                                self.refresh_local_files();
                                                self.notify(msg, OK);
                                            }
                                            Err(e) => self.notify(e, ERR),
                                        }
                                    }
                                    ui.label(RichText::new(format!("{} KB", (b.size_bytes + 1023) / 1024)).monospace().size(10.5).color(FG_3));
                                });
                            });
                        }
                    });
                });
            });

            // Right: Live basalt_config.json editor
            cols[1].group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("basalt_config.json").monospace().size(11.5).strong().color(FG_2));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if accent_button(ui, "Save & Restart", ACCENT).clicked() {
                            match save_basalt_config_raw(&self.root_path(), &self.config_editor) {
                                Ok(parsed) => {
                                    self.config_editor = serde_json::to_string_pretty(&parsed).unwrap_or_default() + "\n";
                                    self.config_dirty = false;
                                    self.proc_mgr.stop_basalt(self.server_port());
                                    let root = self.root_path();
                                    let cfg = root.join("basalt_config.json");
                                    std::thread::sleep(Duration::from_millis(600));
                                    match self.proc_mgr.start_basalt(&root, &cfg, self.prefs.open_visible_console) {
                                        Ok(()) => self.notify("Saved config & restarted Basalt.", OK),
                                        Err(e) => self.notify(format!("Saved config, start error: {e}"), ERR),
                                    }
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                        if ui.button("Save").clicked() {
                            match save_basalt_config_raw(&self.root_path(), &self.config_editor) {
                                Ok(parsed) => {
                                    self.config_editor = serde_json::to_string_pretty(&parsed).unwrap_or_default() + "\n";
                                    self.config_dirty = false;
                                    self.notify("Saved basalt_config.json.", OK);
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                        if ui.button("Reload").clicked() {
                            match load_basalt_config_raw(&self.root_path()) {
                                Ok(raw) => {
                                    self.config_editor = raw;
                                    self.config_dirty = false;
                                    self.notify("Reloaded from disk.", FG_2);
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_salt("cfg_editor_scroll").show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut self.config_editor)
                        .font(FontId::monospace(11.5))
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(22);
                    if ui.add(edit).changed() {
                        self.config_dirty = true;
                    }
                });
            });
        });
    }

    fn render_footer(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        egui::Frame::new()
            .fill(BASALT_950)
            .inner_margin(egui::Margin::symmetric(18, 6))
            .stroke(Stroke::new(1.0_f32, LINE_SOFT))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let latest = snap
                        .server_logs
                        .back()
                        .map(|l| l.text.clone())
                        .or_else(|| self.proc_mgr.local_logs.lock().unwrap().back().cloned())
                        .unwrap_or_else(|| "Ready — start Basalt to monitor live inference.".into());
                    let short = if latest.len() > 95 { format!("{}…", &latest[..95]) } else { latest };
                    if ui.add(egui::Label::new(RichText::new(short).monospace().size(11.0).color(FG_3)).sense(egui::Sense::click())).clicked() {
                        self.active_tab = Tab::Logs;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.link(RichText::new("Web UI").monospace().size(11.5).color(ACCENT)).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(self.prefs.server_url.clone()));
                        }
                        if let Some(t) = snap.metrics.as_ref().and_then(|m| m.totals.as_ref()) {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} req · {} prompt · {} out",
                                    t.requests,
                                    fmt_tokens(t.prompt),
                                    fmt_tokens(t.written)
                                ))
                                .monospace()
                                .size(11.5)
                                .color(FG_2),
                            );
                        }
                    });
                });
            });
    }
}

impl eframe::App for BasaltUiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        // Keep UI server_url synced if the background auto-attacher linked to a running Basalt port
        let shared_url = self.base_url_shared.lock().unwrap().clone();
        if shared_url != self.prefs.server_url {
            self.prefs.server_url = shared_url;
        }
        let snap = self.telemetry.lock().unwrap().clone();

        egui::TopBottomPanel::top("basalt_header")
            .frame(egui::Frame::NONE.fill(BASALT_950))
            .show(ctx, |ui| self.render_header(ui, &snap));

        egui::TopBottomPanel::bottom("basalt_footer")
            .frame(egui::Frame::NONE.fill(BASALT_950))
            .show(ctx, |ui| self.render_footer(ui, &snap));

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BASALT_950))
            .show(ctx, |ui| {
                self.render_hero(ui, &snap);
                self.render_tabs_bar(ui, &snap);
                egui::Frame::new()
                    .fill(BASALT_950)
                    .inner_margin(egui::Margin::symmetric(18, 10))
                    .show(ui, |ui| match self.active_tab {
                        Tab::Monitor => self.render_monitor_tab(ui, &snap),
                        Tab::Logs => self.render_logs_tab(ui, &snap),
                        Tab::ModelsHf => self.render_models_hf_tab(ui),
                        Tab::BuildGit => self.render_build_git_tab(ui),
                        Tab::Settings => self.render_settings_tab(ui),
                    });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        save_prefs(&self.prefs);
        if self.prefs.stop_on_exit && self.proc_mgr.managed_running.load(Ordering::SeqCst) {
            self.proc_mgr.stop_basalt(self.server_port());
        }
    }
}

fn parse_port(url: &str) -> u16 {
    url.rsplit(':')
        .next()
        .and_then(|s| s.split('/').next())
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(8080)
}

fn glass_or_cpu() -> Color32 {
    T_PEER
}

fn compute_state_badge(snap: &TelemetryState, managed: bool, attached_pid: u32) -> (String, Color32, Option<f64>) {
    if let Some(svc) = &snap.foreign_service {
        return (format!("Port busy ({svc})"), WARN, None);
    }
    if !snap.online {
        return if managed {
            ("Starting...".into(), WARN, None)
        } else if attached_pid != 0 {
            (format!("Starting · PID {attached_pid}"), WARN, None)
        } else {
            ("Offline".into(), FG_3, None)
        };
    }
    if let Some(st) = &snap.status {
        if st.loading {
            let pct = st.load.as_ref().and_then(|l| l.percent);
            let label = pct.map(|p| format!("Loading {p:.0}%")).unwrap_or_else(|| "Loading...".into());
            return (label, WARN, pct);
        }
        if !st.loaded {
            return ("Unloaded".into(), FG_2, None);
        }
    }
    if let Some(m) = &snap.metrics {
        match m.live.state.as_str() {
            "generating" => {
                let phase = m.live.phase.as_deref().unwrap_or("Generating");
                let label = match phase {
                    "thinking" => "Thinking",
                    "answering" => "Answering",
                    p if p.starts_with("writing a tool call") => "Tool call",
                    _ => "Generating",
                };
                return (label.into(), ACCENT, None);
            }
            "reading" => return ("Reading prompt".into(), ACCENT, None),
            _ => {}
        }
    }
    if !managed && attached_pid != 0 {
        (format!("Ready · Attached {attached_pid}"), OK, None)
    } else {
        ("Ready".into(), OK, None)
    }
}

fn pad_tail(raw: &[Option<f32>], len: usize) -> Vec<Option<f32>> {
    let mut out: Vec<Option<f32>> = raw.iter().rev().take(len).copied().collect();
    out.reverse();
    while out.len() < len {
        out.insert(0, None);
    }
    out
}

fn fmt_pct(v: Option<f32>) -> String {
    v.map(|x| format!("{:.1}%", x * 100.0)).unwrap_or_else(|| "-".into())
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn build_expert_cells(metrics: Option<&api::MetricsSnapshot>) -> (Option<f32>, Option<f32>, Option<f32>, Vec<HexCell>) {
    const N_DEFAULT: usize = 320;
    let Some(m) = metrics else {
        let idle = vec![
            HexCell { tier: 255, opacity: 0.4, miss_edge: false };
            N_DEFAULT
        ];
        return (None, None, None, idle);
    };

    if let Some(map) = &m.experts_map {
        if !map.tier.is_empty() {
            let mut counts = [0usize; 4];
            let mut cells = Vec::with_capacity(map.tier.len().min(640));
            for (i, &t) in map.tier.iter().take(640).enumerate() {
                let idx = (t as usize).min(3);
                counts[idx] += 1;
                let rec = map.recent.get(i).copied().unwrap_or(0.0);
                let routed = map.routed.get(i).copied().unwrap_or(0.0);
                let op = 0.30 + 0.70 * (1.0 - (-rec / 8.0).exp());
                cells.push(HexCell {
                    tier: t.min(3),
                    opacity: op,
                    miss_edge: routed > 0.0 && t >= 2,
                });
            }
            let tot = cells.len().max(1) as f32;
            let vram = Some(counts[0] as f32 / tot);
            let ram = Some(counts[2] as f32 / tot);
            let ssd = if counts[3] > 0 { Some(counts[3] as f32 / tot) } else { None };
            return (vram, ram, ssd, cells);
        }
    }

    // Fallback: tier split from expert_slots / expert_total or last request
    let mut vram_share = None;
    let mut ram_share = None;
    let mut ssd_share = None;
    if let (Some(slots), Some(total)) = (m.engine.expert_slots, m.engine.expert_total) {
        if total > 0 {
            let v = (slots as f32 / total as f32).clamp(0.0, 1.0);
            let s = m.engine.spill.as_ref().map(|sp| (sp.experts as f32 / total as f32).clamp(0.0, 1.0 - v)).unwrap_or(0.0);
            let r = (1.0 - v - s).max(0.0);
            vram_share = Some(v);
            ram_share = Some(r);
            if s > 0.0 {
                ssd_share = Some(s);
            }
        }
    }

    let mut cells = Vec::with_capacity(N_DEFAULT);
    if let (Some(v), Some(_r)) = (vram_share, ram_share) {
        let s = ssd_share.unwrap_or(0.0);
        let nv = (v * N_DEFAULT as f32).round() as usize;
        let ns = (s * N_DEFAULT as f32).round() as usize;
        let nr = N_DEFAULT.saturating_sub(nv + ns);
        for _ in 0..nv {
            cells.push(HexCell { tier: 0, opacity: 0.85, miss_edge: false });
        }
        for _ in 0..nr {
            cells.push(HexCell { tier: 2, opacity: 0.85, miss_edge: false });
        }
        for _ in 0..ns {
            cells.push(HexCell { tier: 3, opacity: 0.85, miss_edge: false });
        }
    } else {
        cells.resize(N_DEFAULT, HexCell { tier: 255, opacity: 0.4, miss_edge: false });
    }
    (vram_share, ram_share, ssd_share, cells)
}

fn main() -> eframe::Result<()> {
    let icon = egui::IconData {
        rgba: icon_art::render_rgba(64),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(concat!("Basalt Control v", env!("CARGO_PKG_VERSION")))
            .with_icon(Arc::new(icon))
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([920.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Basalt Control",
        options,
        Box::new(|cc| Ok(Box::new(BasaltUiApp::new(cc)))),
    )
}
