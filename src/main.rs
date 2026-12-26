#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod config_mgr;
mod convert;
mod editors;
mod hf;
mod icon_art;
mod markdown;
mod model_probe;
mod prereqs;
mod process;
mod schema;
mod theme;
mod ui_convert;
mod ui_editors;
mod ui_models_hf;
mod ui_monitor;
mod ui_prereqs;
mod ui_settings;

use api::{post_control_async, spawn_poller, TelemetryState};
use config_mgr::{
    arch_default_kv, inspect_basalt_pack, list_backups, load_basalt_config_raw, load_prefs,
    model_entry_matches, read_compiled_basalt_models, read_source_builtin_models, save_prefs,
    BackupEntry, BasaltPackMeta, UiPrefs, UninstallPlan,
};
use convert::{
    inspect_checkpoint_dir, inspect_gguf_file, ConvertManager, ConvertMode, ConvertRequest,
    DetectedArch, SourceInspection,
};
use editors::{
    detect_editors, extract_basalt_models, resolve_unsloth_exports_dir, BasaltModelInfo,
    ConfigureOptions, DetectedEditor, EditorSyncStatus,
};
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use hf::{list_local_basalt_files, HfManager, LocalPack};
use prereqs::PrereqManager;
use process::ProcessManager;
use schema::SchemaManager;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::{Duration, Instant};
use theme::{
    accent_button, apply_basalt_theme, draw_area_chart, draw_bar4, draw_basalt_mark,
    draw_hex_expert_map, draw_hex_swatch, heat_at, HexCell, ACCENT, BASALT_700, BASALT_950, ERR,
    FG, FG_2, FG_3, LINE, LINE_SOFT, OK, T_CPU, T_PEER, T_SSD, T_VRAM, WARN,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Monitor,
    Logs,
    ModelsHf,
    Convert,
    Editors,
    BuildGit,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HfRightView {
    Files,
    ModelCard,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsSubTab {
    EngineShared,
    Models,
    Server,
    RawJson,
    PrefsBackups,
}

pub(crate) struct BasaltUiApp {
    pub(crate) prefs: UiPrefs,
    pub(crate) base_url_shared: Arc<Mutex<String>>,
    pub(crate) port_shared: Arc<Mutex<u16>>,
    pub(crate) telemetry: Arc<Mutex<TelemetryState>>,
    pub(crate) proc_mgr: ProcessManager,
    pub(crate) hf: HfManager,
    pub(crate) schema_mgr: SchemaManager,
    pub(crate) probe_mgr: model_probe::ProbeManager,
    /// Architecture of each pack path (header read once per path).
    pub(crate) pack_arch_cache: std::collections::HashMap<PathBuf, Option<String>>,

    pub(crate) active_tab: Tab,
    pub(crate) toast: Option<(String, Color32, Instant)>,
    pub(crate) status_copied_at: Option<Instant>,

    // Logs tab
    pub(crate) log_warnings_only: bool,
    pub(crate) log_filter: String,
    pub(crate) log_follow: bool,

    // HF / Models tab
    pub(crate) hf_query: String,
    pub(crate) hf_basalt_only: bool,
    pub(crate) hf_sort: String,
    pub(crate) hf_right_view: HfRightView,
    pub(crate) hf_card_popout_open: bool,
    pub(crate) hf_card_show_raw: bool,
    pub(crate) hf_card_copied_code: Option<(usize, Instant)>,
    pub(crate) local_models: Vec<LocalPack>,
    pub(crate) pending_uninstall: Option<UninstallPlan>,
    pub(crate) compiled_models: Option<Vec<String>>,
    pub(crate) source_builtin_models: Vec<String>,
    pub(crate) install_filename: String,
    pub(crate) install_pack_meta: Option<BasaltPackMeta>,
    pub(crate) install_alias: String,
    pub(crate) install_max_ctx: u64,
    pub(crate) install_max_running: u64,
    pub(crate) install_kv: String,
    pub(crate) install_ple_io: String,
    pub(crate) install_ram_budget_gib: u64,
    /// Options outside the dedicated install controls that the user set in "More options".
    pub(crate) install_extra: serde_json::Map<String, Value>,
    /// Keys the user removed in "More options"; they are deleted from the entry on save.
    pub(crate) install_removed: std::collections::BTreeSet<String>,
    pub(crate) install_more_open: bool,
    pub(crate) install_more_search: String,
    // Settings tab (dynamic programmatic schema + Raw JSON)
    pub(crate) settings_subtab: SettingsSubTab,
    pub(crate) settings_search: String,
    pub(crate) settings_category: String,
    pub(crate) settings_modified_only: bool,
    pub(crate) settings_show_advanced: bool,
    pub(crate) settings_show_other_models: bool,
    pub(crate) selected_model_idx: usize,
    pub(crate) config_editor: String,
    pub(crate) config_value: Option<Value>,
    pub(crate) config_dirty: bool,
    pub(crate) backup_label: String,
    pub(crate) backup_include_companions: bool,
    pub(crate) restore_companions: bool,
    pub(crate) backups: Vec<BackupEntry>,

    // Timing & background transition tracking
    pub(crate) last_local_scan: Instant,
    pub(crate) initial_hf_loaded: bool,
    pub(crate) prev_build_running: bool,

    // Editors & Agents tab
    pub(crate) editor_models: Vec<BasaltModelInfo>,
    pub(crate) editor_known_model_ids: HashSet<String>,
    pub(crate) editor_selected_models: HashSet<String>,
    pub(crate) editor_default_model: String,
    pub(crate) editor_set_as_default: bool,
    pub(crate) editor_show_undetected: bool,
    pub(crate) editor_api_key: String,
    pub(crate) detected_editors: Vec<DetectedEditor>,

    // Prerequisites checker (startup + Build & Git / Convert)
    pub(crate) prereqs: PrereqManager,
    pub(crate) prereq_banner_dismissed: bool,
    pub(crate) prereq_panel_expanded: bool,

    // SafeTensors / GGUF / EXL3 -> .basalt Converter tab
    pub(crate) converter: ConvertManager,
    pub(crate) conv_req: ConvertRequest,
    pub(crate) conv_insp: SourceInspection,
    pub(crate) unsloth_exports_dir: Option<PathBuf>,
}

impl BasaltUiApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_basalt_theme(&cc.egui_ctx);

        let mut app = Self::with_prefs(load_prefs());
        let root = app.root_path();
        app.load_editor_text(load_basalt_config_raw(&root).unwrap_or_else(|e| format!("// {e}")));
        app.refresh_local_files();
        spawn_poller(app.base_url_shared.clone(), app.telemetry.clone(), app.proc_mgr.service_verified.clone());
        app.proc_mgr.spawn_instance_scanner(app.port_shared.clone(), app.base_url_shared.clone());
        app.proc_mgr.refresh_git_and_toolchain(root.clone(), false);
        app.schema_mgr.refresh(root.clone());
        app.prereqs.refresh(root);
        app
    }

    fn with_prefs(prefs: UiPrefs) -> Self {
        let initial_port = parse_port(&prefs.server_url);
        let base_url_shared = Arc::new(Mutex::new(prefs.server_url.clone()));
        Self {
            prefs,
            base_url_shared,
            port_shared: Arc::new(Mutex::new(initial_port)),
            telemetry: Arc::new(Mutex::new(TelemetryState::default())),
            proc_mgr: ProcessManager::default(),
            hf: HfManager::default(),
            schema_mgr: SchemaManager::default(),
            probe_mgr: model_probe::ProbeManager::default(),
            pack_arch_cache: std::collections::HashMap::new(),
            active_tab: Tab::Monitor,
            toast: None,
            status_copied_at: None,
            log_warnings_only: false,
            log_filter: String::new(),
            log_follow: true,
            hf_query: String::new(),
            hf_basalt_only: true,
            hf_sort: "downloads".to_string(),
            hf_right_view: HfRightView::Files,
            hf_card_popout_open: false,
            hf_card_show_raw: false,
            hf_card_copied_code: None,
            local_models: Vec::new(),
            pending_uninstall: None,
            compiled_models: None,
            source_builtin_models: Vec::new(),
            install_filename: String::new(),
            install_pack_meta: None,
            install_alias: String::new(),
            install_max_ctx: 262_144,
            install_max_running: 4,
            install_kv: "int8".to_string(),
            install_ple_io: "direct".to_string(),
            install_ram_budget_gib: 0,
            install_extra: serde_json::Map::new(),
            install_removed: std::collections::BTreeSet::new(),
            install_more_open: false,
            install_more_search: String::new(),
            settings_subtab: SettingsSubTab::EngineShared,
            settings_search: String::new(),
            settings_category: "All".to_string(),
            settings_modified_only: false,
            settings_show_advanced: false,
            settings_show_other_models: false,
            selected_model_idx: 0,
            config_editor: String::new(),
            config_value: None,
            config_dirty: false,
            backup_label: String::new(),
            backup_include_companions: true,
            restore_companions: false,
            backups: Vec::new(),
            last_local_scan: Instant::now(),
            initial_hf_loaded: false,
            prev_build_running: false,
            editor_models: Vec::new(),
            editor_known_model_ids: HashSet::new(),
            editor_selected_models: HashSet::new(),
            editor_default_model: String::new(),
            editor_set_as_default: false,
            editor_show_undetected: false,
            editor_api_key: "basalt-local".to_string(),
            detected_editors: Vec::new(),
            prereqs: PrereqManager::default(),
            prereq_banner_dismissed: false,
            prereq_panel_expanded: false,
            converter: ConvertManager::default(),
            conv_req: ConvertRequest::default(),
            conv_insp: SourceInspection::default(),
            unsloth_exports_dir: None,
        }
    }

    pub(crate) fn sync_editor_from_value(&mut self) {
        if let Some(val) = &self.config_value {
            if let Ok(pretty) = serde_json::to_string_pretty(val) {
                self.config_editor = pretty + "\n";
                self.config_dirty = true;
            }
        }
    }

    pub(crate) fn load_editor_text(&mut self, raw: String) {
        self.config_value = serde_json::from_str::<Value>(&raw).ok();
        self.config_editor = raw;
        self.config_dirty = false;
        let status = self.telemetry.lock().ok().and_then(|t| t.status.clone());
        self.refresh_editors(status.as_ref());
    }

    pub(crate) fn refresh_editors(&mut self, status: Option<&api::V1Status>) {
        let root = self.root_path();
        self.editor_models = extract_basalt_models(self.config_value.as_ref(), status);
        // Auto-select newly added models while respecting manual unchecks
        let current_ids: HashSet<String> = self.editor_models.iter().map(|m| m.id.clone()).collect();
        for id in &current_ids {
            if !self.editor_known_model_ids.contains(id) {
                self.editor_selected_models.insert(id.clone());
            }
        }
        self.editor_selected_models.retain(|id| current_ids.contains(id));
        self.editor_known_model_ids = current_ids;
        if self.editor_default_model.is_empty()
            || !self.editor_models.iter().any(|m| m.id == self.editor_default_model)
        {
            self.editor_default_model = self
                .editor_models
                .first()
                .map(|m| m.id.clone())
                .unwrap_or_default();
        }
        self.detected_editors = detect_editors(&root, &self.prefs.server_url, &self.editor_models);
    }

    pub(crate) fn current_configure_options(&self) -> ConfigureOptions {
        let selected: Vec<BasaltModelInfo> = self
            .editor_models
            .iter()
            .filter(|m| self.editor_selected_models.contains(&m.id))
            .cloned()
            .collect();
        let default_model = if !self.editor_default_model.is_empty()
            && selected.iter().any(|m| m.id == self.editor_default_model)
        {
            Some(self.editor_default_model.clone())
        } else {
            selected.first().map(|m| m.id.clone())
        };
        ConfigureOptions {
            base_url: self.prefs.server_url.clone(),
            models: selected,
            default_model,
            set_as_default: self.editor_set_as_default,
            api_key: self.editor_api_key.clone(),
        }
    }

    pub(crate) fn root_path(&self) -> PathBuf {
        PathBuf::from(self.prefs.basalt_root.trim())
    }

    pub(crate) fn server_port(&self) -> u16 {
        parse_port(&self.prefs.server_url)
    }

    pub(crate) fn notify(&mut self, msg: impl Into<String>, color: Color32) {
        self.toast = Some((msg.into(), color, Instant::now()));
    }

    pub(crate) fn refresh_local_files(&mut self) {
        let root = self.root_path();
        let models_dir = root.join("models");
        self.pack_arch_cache.clear();
        match list_local_basalt_files(&models_dir, &self.local_models) {
            Ok(packs) => self.local_models = packs,
            Err(e) => {
                self.local_models.clear();
                self.notify(e, ERR);
            }
        }
        self.compiled_models = read_compiled_basalt_models(&root);
        self.source_builtin_models = read_source_builtin_models(&root);
        self.backups = list_backups(&root);
        self.unsloth_exports_dir = resolve_unsloth_exports_dir();
        self.last_local_scan = Instant::now();
    }

    pub(crate) fn apply_new_basalt_root(&mut self, new_root: PathBuf) {
        self.pending_uninstall = None;
        self.install_filename.clear();
        self.install_pack_meta = None;
        self.pack_arch_cache.clear();
        self.prefs.basalt_root = new_root.display().to_string();
        save_prefs(&self.prefs);
        let raw = load_basalt_config_raw(&new_root).unwrap_or_else(|e| format!("// {e}"));
        self.load_editor_text(raw);
        self.refresh_local_files();
        self.proc_mgr.refresh_git_and_toolchain(new_root.clone(), false);
        self.schema_mgr.refresh(new_root.clone());
        self.prereqs.refresh(new_root.clone());
        self.prereq_banner_dismissed = false;
        self.notify(format!("Basalt path set to {}", new_root.display()), OK);
    }

    pub(crate) fn inspect_convert_source(&mut self) {
        let p = PathBuf::from(self.conv_req.source_path.trim());
        self.conv_insp = match self.conv_req.mode {
            ConvertMode::Checkpoint | ConvertMode::Exl3 => inspect_checkpoint_dir(&p),
            ConvertMode::Gguf => inspect_gguf_file(&p),
            ConvertMode::Utility => SourceInspection::default(),
        };
        self.conv_req.detected_arch = self.conv_insp.arch.unwrap_or(DetectedArch::Unknown);
        if self.conv_insp.precision_hint == "EXL3" && self.conv_req.mode == ConvertMode::Checkpoint {
            self.conv_req.mode = ConvertMode::Exl3;
        }
        // Auto-suggest output filename inside <Basalt>\models\ when empty or default
        let stem = p
            .file_stem()
            .or_else(|| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim()
            .trim_end_matches("-00001-of-00002")
            .trim_end_matches("-00001-of-00003")
            .trim_end_matches("-00001-of-00004")
            .to_string();
        if !stem.is_empty() {
            if self.conv_req.out_path.trim().is_empty() {
                let out = self.root_path().join("models").join(format!("{stem}.basalt"));
                self.conv_req.out_path = out.display().to_string();
            }
            if self.conv_req.model_name.trim().is_empty() {
                self.conv_req.model_name = stem;
            }
        }
    }

    /// Architecture of the pack a config entry points at, read from its header once per path.
    pub(crate) fn pack_arch(&mut self, model_rel: &str) -> Option<String> {
        let p = self.root_path().join(model_rel);
        self.pack_arch_cache
            .entry(p.clone())
            .or_insert_with(|| inspect_basalt_pack(&p).ok().map(|m| m.arch))
            .clone()
    }

    pub(crate) fn server_up(&self) -> bool {
        self.proc_mgr.managed_running.load(Ordering::SeqCst) || self.proc_mgr.attached_pid.load(Ordering::SeqCst) != 0
    }

    pub(crate) fn prefill_install_form(&mut self, filename: &str, size_bytes: u64) {
        let root = self.root_path();
        let meta = match inspect_basalt_pack(&root.join("models").join(filename)) {
            Ok(meta) => meta,
            Err(e) => {
                self.install_filename.clear();
                self.install_pack_meta = None;
                self.notify(format!("{filename}: {e}"), ERR);
                return;
            }
        };
        self.install_filename = filename.to_string();
        self.install_extra.clear();
        self.install_removed.clear();
        self.install_more_search.clear();
        let stem = filename.strip_suffix(".basalt").unwrap_or(filename);
        self.install_pack_meta = Some(meta);
        let arch = self.install_pack_meta.as_ref().map(|m| m.arch.as_str());

        // If this model is already in basalt_config.json, prefill its current alias & settings
        let existing = self
            .config_value
            .as_ref()
            .and_then(|v| v.get("models"))
            .and_then(|m| m.as_array())
            .and_then(|arr| arr.iter().find(|entry| model_entry_matches(&root, entry, filename)));

        self.install_alias = existing
            .and_then(|e| e.get("alias").and_then(|v| v.as_str()))
            .map(String::from)
            .unwrap_or_else(|| stem.to_string());

        let gib = size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let default_kv = arch_default_kv(arch);
        self.install_kv = existing
            .and_then(|e| e.get("kv").and_then(|v| v.as_str()))
            .map(String::from)
            .unwrap_or_else(|| default_kv.to_string());

        if let Some(ex) = existing {
            self.install_max_ctx = ex
                .get("max-context")
                .and_then(|v| v.as_u64())
                .unwrap_or(262_144);
            self.install_max_running = ex
                .get("max-running")
                .and_then(|v| v.as_u64())
                .unwrap_or(4);
            self.install_ple_io = ex
                .get("ple-io")
                .and_then(|v| v.as_str())
                .unwrap_or("direct")
                .to_string();
            self.install_ram_budget_gib = ex
                .get("resident-budget-gib")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            return;
        }

        if arch == Some("mistral5") {
            self.install_max_ctx = 262_144;
            self.install_max_running = 2;
            self.install_ple_io = String::new();
            self.install_ram_budget_gib = if gib > 45.0 { 38 } else { 0 };
        } else if gib > 55.0 {
            // Large MoE (e.g., 125B Flash-Next): safe 256K + direct NVMe PLE + partial RAM budget
            self.install_max_ctx = 262_144;
            self.install_max_running = 2;
            self.install_ple_io = "direct".to_string();
            self.install_ram_budget_gib = 28;
        } else if stem.to_ascii_lowercase().contains("qwen4-35b") {
            self.install_max_ctx = 1_048_576;
            self.install_max_running = 3;
            self.install_ple_io = "ram".to_string();
            self.install_ram_budget_gib = 0;
        } else {
            self.install_max_ctx = 262_144;
            self.install_max_running = 4;
            self.install_ple_io = "direct".to_string();
            self.install_ram_budget_gib = 0;
        }
    }

    fn local_pack_error(&self, alias: &str) -> Option<&str> {
        // An attached server can have a different root and different files for the same aliases.
        if !self.proc_mgr.managed_running.load(Ordering::SeqCst) || self.config_dirty {
            return None;
        }
        let entry = self.config_value.as_ref()?.get("models")?.as_array()?.iter()
            .find(|m| m.get("alias").and_then(Value::as_str) == Some(alias))?;
        let root = self.root_path();
        let pack = self.local_models.iter().find(|p| model_entry_matches(&root, entry, &p.name))?;
        pack.meta.as_ref().err().map(String::as_str)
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
                                    let st_val = m.status.value.as_str();
                                    let is_loaded = st_val == "loaded";
                                    let is_failed = st_val == "failed";
                                    let is_starting = st_val == "starting" || st_val == "loading";
                                    let pack_error = self.local_pack_error(&m.id);
                                    let ctx_k = if m.meta.n_ctx >= 1_048_576 {
                                        format!("{}M", m.meta.n_ctx / 1_048_576)
                                    } else if m.meta.n_ctx >= 1024 {
                                        format!("{}K", m.meta.n_ctx / 1024)
                                    } else {
                                        "?".into()
                                    };
                                    let (tag, col) = if is_loaded {
                                        ("loaded", OK)
                                    } else if pack_error.is_some() {
                                        ("pack error", ERR)
                                    } else if is_failed {
                                        ("failed", ERR)
                                    } else if is_starting {
                                        (st_val, WARN)
                                    } else {
                                        ("load", FG_2)
                                    };
                                    let label = format!("{}  ({ctx_k} · {tag})", m.id);
                                    let resp = ui.selectable_label(
                                        is_loaded,
                                        RichText::new(label).monospace().color(col),
                                    );
                                    let error = pack_error.or(m.status.error.as_deref());
                                    let resp = if let Some(detail) = error {
                                        resp.on_hover_text(detail)
                                    } else {
                                        resp
                                    };
                                    if resp.clicked() && !is_loaded {
                                        if is_failed || pack_error.is_some() {
                                            let detail = error.unwrap_or("Model failed to load (see Logs).");
                                            self.notify(format!("{}: {detail}", m.id), ERR);
                                        } else if !is_starting && !snap.action_busy {
                                            post_control_async(
                                                self.prefs.server_url.clone(),
                                                "/v1/load",
                                                json!({ "model": m.id }),
                                                self.telemetry.clone(),
                                                format!("Loading {}", m.id),
                                            );
                                        }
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
                        if let Some(pct) = load_pct {
                            ui.allocate_ui(Vec2::new(84.0, 6.0), |ui| {
                                draw_bar4(ui, (pct / 100.0) as f32, WARN);
                            });
                            ui.add_space(6.0);
                        }
                        ui.label(RichText::new(state_text).monospace().size(13.0).strong().color(state_col));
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
                ui.horizontal_wrapped(|ui| {
                    let out_of_sync_editors = self
                        .detected_editors
                        .iter()
                        .filter(|e| e.detected && e.status == EditorSyncStatus::OutOfSync)
                        .count();
                    let editors_label = if out_of_sync_editors > 0 {
                        format!("Editors ({out_of_sync_editors} sync)")
                    } else {
                        "Editors".to_string()
                    };
                    let conv_busy = self.converter.running.load(Ordering::SeqCst);
                    let missing_prereqs = self.prereqs.report.lock().unwrap().total_missing_required();
                    let build_label = if build_busy {
                        "Build & Git (Running)".into()
                    } else if missing_prereqs > 0 {
                        format!("Build & Git ({missing_prereqs} missing)")
                    } else {
                        "Build & Git".into()
                    };
                    let tabs = [
                        (Tab::Monitor, "Monitor".to_string(), None),
                        (Tab::Logs, format!("Logs ({log_count})"), None),
                        (Tab::ModelsHf, if dl_active { "Models · HF (DL)".into() } else { "Models · HF".into() }, if dl_active { Some(ACCENT) } else { None }),
                        (Tab::Convert, if conv_busy { "Convert (Running)".into() } else { "Convert".into() }, if conv_busy { Some(ACCENT) } else { None }),
                        (Tab::Editors, editors_label, if out_of_sync_editors > 0 { Some(WARN) } else { None }),
                        (Tab::BuildGit, build_label, if build_busy || missing_prereqs > 0 { Some(WARN) } else { None }),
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
                            if t == Tab::Convert {
                                self.refresh_local_files();
                            }
                            if t == Tab::Editors {
                                self.refresh_editors(snap.status.as_ref());
                            }
                            if t == Tab::Settings {
                                self.refresh_local_files();
                            }
                        }
                    }
                });
            });
    }

    fn render_footer(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        enum FooterBanner {
            Action { text: String, color: Color32, is_error: bool, busy: bool },
            Toast { text: String, color: Color32, is_error: bool },
            Log { text: String },
        }

        let active_toast = self.toast.as_ref().and_then(|(msg, col, at)| {
            let is_err = *col == ERR;
            if is_err || at.elapsed() < Duration::from_secs(8) {
                Some((msg.clone(), *col, is_err, *at))
            } else {
                None
            }
        });
        let active_action = snap.action_message.as_ref().and_then(|msg| {
            let keep = snap.action_busy
                || snap.action_is_error
                || snap
                    .action_updated_at
                    .map(|at| at.elapsed() < Duration::from_secs(10))
                    .unwrap_or(true);
            if keep {
                let col = if snap.action_busy {
                    WARN
                } else if snap.action_is_error {
                    ERR
                } else {
                    OK
                };
                Some((msg.clone(), col, snap.action_is_error, snap.action_busy, snap.action_updated_at))
            } else {
                None
            }
        });

        let banner = match (active_toast, active_action) {
            (_, Some((text, color, is_error, true, _))) => {
                FooterBanner::Action { text, color, is_error, busy: true }
            }
            (Some((t_msg, t_col, t_err, t_at)), Some((a_msg, a_col, a_err, false, a_at))) => {
                if a_at.map(|at| at >= t_at).unwrap_or(false) {
                    FooterBanner::Action { text: a_msg, color: a_col, is_error: a_err, busy: false }
                } else {
                    FooterBanner::Toast { text: t_msg, color: t_col, is_error: t_err }
                }
            }
            (Some((t_msg, t_col, t_err, _)), None) => {
                FooterBanner::Toast { text: t_msg, color: t_col, is_error: t_err }
            }
            (None, Some((a_msg, a_col, a_err, busy, _))) => {
                FooterBanner::Action { text: a_msg, color: a_col, is_error: a_err, busy }
            }
            (None, None) => {
                let latest = snap
                    .server_logs
                    .back()
                    .map(|l| l.text.clone())
                    .or_else(|| self.proc_mgr.local_logs.lock().unwrap().back().cloned())
                    .unwrap_or_else(|| "Ready — start Basalt to monitor live inference.".into());
                FooterBanner::Log { text: latest }
            }
        };

        let is_error_banner = matches!(
            &banner,
            FooterBanner::Action { is_error: true, .. } | FooterBanner::Toast { is_error: true, .. }
        );
        let dismissible = matches!(
            &banner,
            FooterBanner::Action { busy: false, .. } | FooterBanner::Toast { .. }
        );

        egui::Frame::new()
            .fill(BASALT_950)
            .inner_margin(egui::Margin::symmetric(18, 6))
            .stroke(Stroke::new(1.0_f32, if is_error_banner { ERR } else { LINE_SOFT }))
            .show(ui, |ui| {
                let row_h = ui.spacing().interact_size.y.max(20.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), row_h),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        // Right-pinned controls laid out first so the left status message
                        // truncates cleanly into the exact remaining width without overlapping.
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

                        if dismissible {
                            ui.add_space(10.0);
                            if ui
                                .small_button(RichText::new("×").monospace().color(FG_2))
                                .on_hover_text("Dismiss message")
                                .clicked()
                            {
                                match &banner {
                                    FooterBanner::Action { .. } => {
                                        if let Ok(mut st) = self.telemetry.lock() {
                                            st.action_message = None;
                                            st.action_model = None;
                                            st.action_is_error = false;
                                            st.action_updated_at = None;
                                        }
                                    }
                                    FooterBanner::Toast { .. } => {
                                        self.toast = None;
                                    }
                                    FooterBanner::Log { .. } => {}
                                }
                            }
                            let copied_recent = self
                                .status_copied_at
                                .map(|at| at.elapsed() < Duration::from_secs(2))
                                .unwrap_or(false);
                            let copy_label = if copied_recent { "Copied" } else { "Copy" };
                            if ui
                                .small_button(
                                    RichText::new(copy_label)
                                        .monospace()
                                        .size(10.5)
                                        .color(if copied_recent { OK } else { FG_2 }),
                                )
                                .on_hover_text("Copy full status message to clipboard")
                                .clicked()
                            {
                                let full_text = match &banner {
                                    FooterBanner::Action { text, .. }
                                    | FooterBanner::Toast { text, .. }
                                    | FooterBanner::Log { text } => text.clone(),
                                };
                                ui.ctx().copy_text(full_text);
                                self.status_copied_at = Some(Instant::now());
                            }
                        }

                        ui.add_space(10.0);

                        // Left-aligned truncated status / error / log message constrained to remaining width
                        let rem_w = ui.available_width().max(0.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(rem_w, row_h),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                let (text, color, is_log, is_err) = match &banner {
                                    FooterBanner::Action { text, color, is_error, .. } => {
                                        (text.as_str(), *color, false, *is_error)
                                    }
                                    FooterBanner::Toast { text, color, is_error } => {
                                        (text.as_str(), *color, false, *is_error)
                                    }
                                    FooterBanner::Log { text } => (text.as_str(), FG_3, true, false),
                                };
                                if is_err {
                                    ui.label(RichText::new("ERROR").monospace().size(10.5).strong().color(ERR));
                                    ui.add_space(6.0);
                                }
                                let resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(text)
                                            .monospace()
                                            .size(if is_log { 11.0 } else { 11.5 })
                                            .color(color),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::click()),
                                );
                                let hover = if is_log {
                                    format!("{text}\n\nClick to open Logs")
                                } else {
                                    format!("{text}\n\nClick to open Logs · Use Copy or × on the right")
                                };
                                if resp.on_hover_text(hover).clicked() {
                                    self.active_tab = Tab::Logs;
                                }
                            },
                        );
                    },
                );
            });
    }
}

impl eframe::App for BasaltUiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        // Auto-refresh discovered Basalt config schema & compiled model list whenever a Git Pull / Build completes
        let now_building = self.proc_mgr.build_running.load(Ordering::SeqCst);
        if self.prev_build_running && !now_building {
            self.schema_mgr.refresh(self.root_path());
            self.refresh_local_files();
        }
        self.prev_build_running = now_building;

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
                self.render_prereq_startup_banner(ui);
                egui::Frame::new()
                    .fill(BASALT_950)
                    .inner_margin(egui::Margin::symmetric(18, 10))
                    .show(ui, |ui| match self.active_tab {
                        Tab::Monitor => self.render_monitor_tab(ui, &snap),
                        Tab::Logs => self.render_logs_tab(ui, &snap),
                        Tab::ModelsHf => self.render_models_hf_tab(ui),
                        Tab::Convert => self.render_convert_tab(ui),
                        Tab::Editors => self.render_editors_tab(ui, &snap),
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

pub(crate) fn parse_port(url: &str) -> u16 {
    url.rsplit(':')
        .next()
        .and_then(|s| s.split('/').next())
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(8080)
}

pub(crate) fn glass_or_cpu() -> Color32 {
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

pub(crate) fn fmt_pct(v: Option<f32>) -> String {
    v.map(|x| format!("{:.1}%", x * 100.0)).unwrap_or_else(|| "-".into())
}

pub(crate) fn fmt_tokens(n: u64) -> String {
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
            .with_min_inner_size([680.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Basalt Control",
        options,
        Box::new(|cc| Ok(Box::new(BasaltUiApp::new(cc)))),
    )
}
