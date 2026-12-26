use crate::config_mgr::{
    create_backup, load_basalt_config_raw, restore_backup, save_basalt_config_raw, save_prefs,
};
use crate::model_probe::{engine_args, PackReport};
use crate::schema::{
    self, validate_config_with_basalt, DiscoveredSchema, SettingKind, SettingSpec,
};
use crate::theme::{
    accent_button, ACCENT, ACCENT_LINE, BASALT_900, ERR, FG, FG_2, FG_3, GLASS, LINE_SOFT, OK, WARN,
};
use crate::{parse_port, BasaltUiApp, SettingsSubTab};
use eframe::egui::{self, Color32, CornerRadius, FontId, RichText, Stroke, Vec2};
use serde_json::{json, Map, Value};
use std::time::Duration;

impl BasaltUiApp {
    pub(crate) fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        let schema = self.schema_mgr.state.lock().unwrap().clone();

        // Top sub-tab bar + schema status + Validate / Save / Save & Restart actions
        ui.horizontal_wrapped(|ui| {
            let subtabs = [
                (SettingsSubTab::EngineShared, "Engine (Shared)"),
                (SettingsSubTab::Models, "Models"),
                (SettingsSubTab::Server, "Server"),
                (SettingsSubTab::RawJson, "Raw JSON"),
                (SettingsSubTab::PrefsBackups, "Prefs & Backups"),
            ];
            for (st, label) in subtabs {
                let active = self.settings_subtab == st;
                let btn = egui::Button::new(
                    RichText::new(label)
                        .monospace()
                        .size(12.0)
                        .strong()
                        .color(if active { FG } else { FG_3 }),
                )
                .fill(if active { BASALT_900 } else { Color32::TRANSPARENT })
                .stroke(Stroke::new(1.0_f32, if active { ACCENT_LINE } else { LINE_SOFT }))
                .corner_radius(CornerRadius::same(4));
                if ui.add(btn).clicked() {
                    self.settings_subtab = st;
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if accent_button(ui, "Save & Restart", ACCENT).clicked() {
                    let root = self.root_path();
                    match validate_config_with_basalt(&root, &self.config_editor) {
                        Ok(_) => match save_basalt_config_raw(&root, &self.config_editor) {
                            Ok(parsed) => {
                                let pretty = serde_json::to_string_pretty(&parsed).unwrap_or_default() + "\n";
                                self.load_editor_text(pretty);
                                self.proc_mgr.stop_basalt(self.server_port());
                                let cfg = root.join("basalt_config.json");
                                std::thread::sleep(Duration::from_millis(600));
                                match self.proc_mgr.start_basalt(&root, &cfg, self.prefs.open_visible_console) {
                                    Ok(()) => self.notify("Validated, saved & restarted Basalt.", OK),
                                    Err(e) => self.notify(format!("Saved config, start error: {e}"), ERR),
                                }
                            }
                            Err(e) => self.notify(e, ERR),
                        },
                        Err(e) => self.notify(format!("Validation failed: {e}"), ERR),
                    }
                }
                if ui.button("Save").clicked() {
                    let root = self.root_path();
                    match validate_config_with_basalt(&root, &self.config_editor) {
                        Ok(ok_msg) => match save_basalt_config_raw(&root, &self.config_editor) {
                            Ok(parsed) => {
                                let pretty = serde_json::to_string_pretty(&parsed).unwrap_or_default() + "\n";
                                self.load_editor_text(pretty);
                                self.notify(format!("Saved basalt_config.json ({ok_msg})"), OK);
                            }
                            Err(e) => self.notify(e, ERR),
                        },
                        Err(e) => self.notify(format!("Validation failed: {e}"), ERR),
                    }
                }
                if ui.button("Validate").clicked() {
                    match validate_config_with_basalt(&self.root_path(), &self.config_editor) {
                        Ok(msg) => self.notify(msg, OK),
                        Err(e) => self.notify(format!("Invalid config: {e}"), ERR),
                    }
                }
                if ui.button("Reload").clicked() {
                    match load_basalt_config_raw(&self.root_path()) {
                        Ok(raw) => {
                            self.load_editor_text(raw);
                            self.notify("Reloaded basalt_config.json from disk.", FG_2);
                        }
                        Err(e) => self.notify(e, ERR),
                    }
                }
            });
        });

        ui.add_space(4.0);

        match self.settings_subtab {
            SettingsSubTab::EngineShared => {
                self.render_dynamic_settings_view(ui, &schema, DynamicTarget::EngineShared);
            }
            SettingsSubTab::Models => {
                self.render_dynamic_settings_view(ui, &schema, DynamicTarget::ModelOverride);
            }
            SettingsSubTab::Server => {
                self.render_dynamic_settings_view(ui, &schema, DynamicTarget::Server);
            }
            SettingsSubTab::RawJson => {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("basalt_config.json (2-way synced with Visual Editor)").monospace().size(11.5).strong().color(FG_2));
                        if self.config_value.is_none() {
                            ui.label(RichText::new("JSON syntax error — fix before switching to visual tabs").monospace().size(11.0).color(ERR));
                        }
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().id_salt("cfg_editor_scroll").show(ui, |ui| {
                        let edit = egui::TextEdit::multiline(&mut self.config_editor)
                            .font(FontId::monospace(11.5))
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(24);
                        if ui.add(edit).changed() {
                            self.config_dirty = true;
                            self.config_value = serde_json::from_str::<Value>(&self.config_editor).ok();
                        }
                    });
                });
            }
            SettingsSubTab::PrefsBackups => {
                self.render_prefs_and_backups_view(ui);
            }
        }
    }

    fn render_dynamic_settings_view(
        &mut self,
        ui: &mut egui::Ui,
        schema: &DiscoveredSchema,
        target: DynamicTarget,
    ) {
        // Schema status + filter strip
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                if schema.loading {
                    ui.spinner();
                    ui.label(RichText::new("Discovering Basalt flags from bin/basalt.exe + serve/config.py...").monospace().size(11.0).color(WARN));
                } else if let Some(err) = &schema.error {
                    ui.label(RichText::new(format!("Schema discovery error: {err}")).monospace().size(11.0).color(ERR));
                } else {
                    ui.label(
                        RichText::new(format!(
                            "Auto-discovered {} engine flags + {} server/model options ({} configurable)",
                            schema.engine_flag_count,
                            schema.server_option_count,
                            schema.settings.len()
                        ))
                        .monospace()
                        .size(11.0)
                        .color(OK),
                    );
                }
                if ui.small_button("Re-scan Schema").on_hover_text("Re-probe bin/basalt.exe --list-flags, --help, and serve/config.py").clicked() {
                    self.schema_mgr.refresh(self.root_path());
                }
            });

            ui.add_space(4.0);

            // Model selector bar when editing per-model overrides
            if target == DynamicTarget::ModelOverride {
                let model_labels: Vec<String> = self
                    .config_value
                    .as_ref()
                    .and_then(|v| v.get("models"))
                    .and_then(|m| m.as_array())
                    .map(|arr| {
                        arr.iter()
                            .enumerate()
                            .map(|(i, m)| {
                                m.get("alias")
                                    .and_then(|a| a.as_str())
                                    .or_else(|| m.get("model").and_then(|p| p.as_str()))
                                    .map(|s| format!("#{i}  {s}"))
                                    .unwrap_or_else(|| format!("Model #{i}"))
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                if model_labels.is_empty() {
                    ui.label(RichText::new("No models found in basalt_config.json.").color(WARN));
                    return;
                }
                if self.selected_model_idx >= model_labels.len() {
                    self.selected_model_idx = 0;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Target Model:").monospace().strong().color(FG_2));
                    egui::ComboBox::from_id_salt("dyn_model_picker")
                        .selected_text(RichText::new(&model_labels[self.selected_model_idx]).monospace().color(FG))
                        .width(340.0)
                        .show_ui(ui, |ui| {
                            for (idx, lbl) in model_labels.iter().enumerate() {
                                ui.selectable_value(&mut self.selected_model_idx, idx, RichText::new(lbl).monospace());
                            }
                        });
                    ui.label(
                        RichText::new("Overrides beat shared [engine] values; click x to inherit.")
                            .size(11.0)
                            .color(FG_3),
                    );
                });
                ui.add_space(4.0);
            }

            // Search, category & visibility filters
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Search:").color(FG_3));
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings_search)
                        .hint_text("e.g. kv, vram, draft, cache, context...")
                        .desired_width(210.0),
                );
                if !self.settings_search.is_empty() && ui.small_button("x").clicked() {
                    self.settings_search.clear();
                }

                ui.label(RichText::new("Category:").color(FG_3));
                egui::ComboBox::from_id_salt("dyn_cat_filter")
                    .selected_text(&self.settings_category)
                    .width(165.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.settings_category, "All".into(), "All");
                        for c in &schema.categories {
                            ui.selectable_value(&mut self.settings_category, c.clone(), c);
                        }
                    });

                ui.checkbox(&mut self.settings_modified_only, "Active / set only");
                ui.checkbox(&mut self.settings_show_advanced, "Show advanced & diag");
                if target == DynamicTarget::ModelOverride {
                    ui.checkbox(&mut self.settings_show_other_models, "Options for other models")
                        .on_hover_text("Also list flags that Basalt's flag table (data/flags.toml) reserves for other architectures.");
                }
            });
        });

        ui.add_space(6.0);

        if self.config_value.is_none() {
            ui.label(RichText::new("basalt_config.json currently has invalid JSON syntax. Fix it in Raw JSON or click Reload.").color(ERR));
            return;
        }

        // Snapshot shared engine map for inheritance display on per-model view
        let shared_engine_map: Map<String, Value> = self
            .config_value
            .as_ref()
            .and_then(|v| v.get("engine"))
            .and_then(|e| e.as_object())
            .cloned()
            .unwrap_or_default();

        // Ensure target JSON object exists and clone its current map for reading
        let current_map: Map<String, Value> = match target {
            DynamicTarget::EngineShared => shared_engine_map.clone(),
            DynamicTarget::Server => self
                .config_value
                .as_ref()
                .and_then(|v| v.get("server"))
                .and_then(|s| s.as_object())
                .cloned()
                .unwrap_or_default(),
            DynamicTarget::ModelOverride => self
                .config_value
                .as_ref()
                .and_then(|v| v.get("models"))
                .and_then(|m| m.as_array())
                .and_then(|a| a.get(self.selected_model_idx))
                .and_then(|m| m.as_object())
                .cloned()
                .unwrap_or_default(),
        };

        let needle = self.settings_search.trim().to_ascii_lowercase();
        let cat_filter = self.settings_category.clone();
        let mod_only = self.settings_modified_only;
        let show_adv = self.settings_show_advanced;
        let show_other = self.settings_show_other_models || !schema.has_flag_table;

        // Per-model view: which architecture the pack is and what the installed engine says about this entry
        let mut model_arch: Option<String> = None;
        let mut report: Option<PackReport> = None;
        if target == DynamicTarget::ModelOverride {
            if let Some(rel) = current_map.get("model").and_then(Value::as_str).map(String::from) {
                model_arch = self.pack_arch(&rel);
                let args = engine_args(schema, &shared_engine_map, &current_map);
                let (r, checking) = self.probe_mgr.request(ui.ctx(), &self.root_path(), &rel, &args);
                if model_arch.is_none() {
                    model_arch = r.as_ref().map(|r| r.arch.clone()).filter(|a| !a.is_empty());
                }
                render_model_check(ui, model_arch.as_deref(), r.as_ref(), checking, self.server_up());
                report = r;
                ui.add_space(4.0);
            }
        }
        let arch_filter = if show_other { None } else { model_arch.clone() };

        // Collect visible specs + any custom/unknown keys already present in JSON so nothing is ever hidden
        let mut visible: Vec<SettingSpec> = schema
            .settings
            .iter()
            .filter(|s| match target {
                DynamicTarget::EngineShared => s.scope.applies_to_shared_engine(),
                DynamicTarget::ModelOverride => s.scope.applies_to_model(),
                DynamicTarget::Server => s.scope.applies_to_server(),
            })
            .filter(|s| {
                let is_set = current_map.contains_key(&s.key);
                if mod_only && !is_set {
                    return false;
                }
                if s.advanced && !show_adv && !is_set {
                    return false;
                }
                if let Some(a) = &arch_filter {
                    if !is_set && !s.applies_to_arch(a) {
                        return false;
                    }
                }
                if cat_filter != "All" && s.category != cat_filter {
                    return false;
                }
                if !needle.is_empty()
                    && !s.key.to_ascii_lowercase().contains(&needle)
                    && !s.help.to_ascii_lowercase().contains(&needle)
                    && !s.category.to_ascii_lowercase().contains(&needle)
                {
                    return false;
                }
                true
            })
            .cloned()
            .collect();

        // Include any existing JSON keys not in schema (e.g. custom fork flag)
        let known_keys: std::collections::HashSet<String> = visible.iter().map(|s| s.key.clone()).collect();
        let schema_keys: std::collections::HashSet<String> = schema.settings.iter().map(|s| s.key.clone()).collect();
        for (k, v) in &current_map {
            if !known_keys.contains(k) && !schema_keys.contains(k) {
                if !needle.is_empty() && !k.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let inferred_kind = kind_of_value(v);
                visible.push(SettingSpec {
                    help: "Present in basalt_config.json (not listed by current binary schema).".into(),
                    ..SettingSpec::new(
                        k.clone(),
                        match target {
                            DynamicTarget::Server => schema::SettingScope::Server,
                            DynamicTarget::EngineShared => schema::SettingScope::Engine,
                            DynamicTarget::ModelOverride => schema::SettingScope::ModelOrEngine,
                        },
                        inferred_kind,
                        "Custom / Fork Keys",
                    )
                });
            }
        }
        if let Some(r) = report.as_ref().filter(|r| !r.kv_supported.is_empty()) {
            if let Some(kv) = visible.iter_mut().find(|s| s.key == "kv") {
                kv.kind = SettingKind::Enum;
                kv.choices = r.kv_supported.clone();
                kv.default_hint = r.kv_default.clone();
            }
        }

        let mut pending_set: Vec<(String, Value)> = Vec::new();
        let mut pending_unset: Vec<String> = Vec::new();

        egui::ScrollArea::vertical()
            .id_salt(("dyn_settings_scroll", target as u8, self.selected_model_idx))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if visible.is_empty() {
                    ui.label(RichText::new("No settings match the current filter.").color(FG_3));
                    return;
                }

                let mut last_cat = String::new();
                for spec in &visible {
                    if spec.category != last_cat {
                        if !last_cat.is_empty() {
                            ui.add_space(6.0);
                        }
                        ui.label(
                            RichText::new(spec.category.to_ascii_uppercase())
                                .monospace()
                                .size(11.0)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.separator();
                        last_cat = spec.category.clone();
                    }

                    let cur_val = current_map.get(&spec.key);
                    let inherited_val = if target == DynamicTarget::ModelOverride && cur_val.is_none() {
                        shared_engine_map.get(&spec.key)
                    } else {
                        None
                    };

                    render_dynamic_setting_row(
                        ui,
                        spec,
                        cur_val,
                        inherited_val,
                        target,
                        row_note(spec, cur_val.is_some(), model_arch.as_deref(), report.as_ref()),
                        &mut pending_set,
                        &mut pending_unset,
                    );
                }
            });

        if !pending_set.is_empty() || !pending_unset.is_empty() {
            if let Some(root_val) = self.config_value.as_mut() {
                let map_opt: Option<&mut Map<String, Value>> = match target {
                    DynamicTarget::EngineShared => {
                        if root_val.get("engine").is_none() {
                            root_val.as_object_mut().map(|o| o.insert("engine".into(), json!({})));
                        }
                        root_val.get_mut("engine").and_then(|v| v.as_object_mut())
                    }
                    DynamicTarget::Server => {
                        if root_val.get("server").is_none() {
                            root_val.as_object_mut().map(|o| o.insert("server".into(), json!({})));
                        }
                        root_val.get_mut("server").and_then(|v| v.as_object_mut())
                    }
                    DynamicTarget::ModelOverride => root_val
                        .get_mut("models")
                        .and_then(|v| v.as_array_mut())
                        .and_then(|arr| arr.get_mut(self.selected_model_idx))
                        .and_then(|v| v.as_object_mut()),
                };

                if let Some(map) = map_opt {
                    for (k, v) in pending_set {
                        map.insert(k, v);
                    }
                    for k in pending_unset {
                        map.remove(&k);
                    }
                }
            }
            self.sync_editor_from_value();
        }
    }

    fn render_prefs_and_backups_view(&mut self, ui: &mut egui::Ui) {
        ui.columns(2, |cols| {
            cols[0].group(|ui| {
                ui.label(RichText::new("LAUNCHER PREFERENCES").monospace().size(11.5).strong().color(FG_2));
                ui.add_space(4.0);
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.label("Basalt folder:");
                    let r = ui.add(egui::TextEdit::singleline(&mut self.prefs.basalt_root).desired_width(220.0));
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
                    if ui.add(egui::TextEdit::singleline(&mut self.prefs.server_url).desired_width(250.0)).changed() {
                        *self.base_url_shared.lock().unwrap() = self.prefs.server_url.clone();
                        *self.port_shared.lock().unwrap() = parse_port(&self.prefs.server_url);
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("HF Token:    ");
                    if ui.add(egui::TextEdit::singleline(&mut self.prefs.hf_token).password(true).hint_text("optional (gated repos)").desired_width(250.0)).changed() {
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

            cols[1].group(|ui| {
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
                                        self.load_editor_text(raw);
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
                let backups_h = (ui.available_height() - 4.0).max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt("backups_scroll")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .max_height(backups_h)
                    .show(ui, |ui| {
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
                                                self.load_editor_text(raw);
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
    }

}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DynamicTarget {
    EngineShared,
    ModelOverride,
    Server,
}

/// Editor kind for a config value whose key the schema does not know.
pub(crate) fn kind_of_value(v: &Value) -> SettingKind {
    match v {
        Value::Bool(_) => SettingKind::Bool,
        Value::Number(n) if n.is_i64() || n.is_u64() => SettingKind::Int,
        Value::Number(_) => SettingKind::Float,
        Value::Array(_) => SettingKind::StringList,
        _ => SettingKind::String,
    }
}

/// Badge beside a per-model row: the engine refused it, the flag table says this model ignores it,
/// or (when listing other models' options) which models take it.
pub(crate) fn row_note(spec: &SettingSpec, is_set: bool, arch: Option<&str>, report: Option<&PackReport>) -> Option<(String, Color32)> {
    if let Some(reason) = report.and_then(|r| r.rejected.get(&spec.key)) {
        return Some((format!("engine refuses: {reason}"), ERR));
    }
    let a = arch?;
    if spec.applies_to_arch(a) {
        return None;
    }
    if is_set {
        Some((format!("not used by {a}: remove"), WARN))
    } else {
        Some((spec.models_note(), FG_3))
    }
}

/// One line under the model picker: architecture, KV formats, and whether the planner thinks it starts.
pub(crate) fn render_model_check(ui: &mut egui::Ui, arch: Option<&str>, report: Option<&PackReport>, checking: bool, server_up: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("Architecture: {}", arch.unwrap_or("unknown"))).monospace().size(11.0).color(GLASS));
        if let Some(r) = report {
            if !r.kv_supported.is_empty() {
                let exp = if r.kv_experimental.is_empty() {
                    String::new()
                } else {
                    format!(", experimental {}", r.kv_experimental.join(", "))
                };
                ui.label(
                    RichText::new(format!("· KV {} (default {}{exp})", r.kv_supported.join(", "), r.kv_default))
                        .monospace()
                        .size(11.0)
                        .color(FG_2),
                );
            }
            if !r.error.is_empty() {
                ui.label(RichText::new(format!("· Engine check failed: {}", r.error)).size(11.0).color(ERR));
            } else if r.verdict == "no" {
                let tip = if server_up {
                    "From basalt --gpu-plan with this entry's engine flags. It measures VRAM that is free now, and a running server holds some of it."
                } else {
                    "From basalt --gpu-plan with this entry's engine flags."
                };
                ui.label(RichText::new(format!("· Will not start: {}", r.why)).size(11.0).color(ERR)).on_hover_text(tip);
            } else if !r.verdict.is_empty() {
                let what = match r.verdict.as_str() {
                    "ram" => "fits (experts partly in RAM)".to_string(),
                    v => format!("fits ({v})"),
                };
                ui.label(RichText::new(format!("· {what}")).size(11.0).color(OK))
                    .on_hover_text("From basalt --gpu-plan with this entry's engine flags, measured against VRAM free now.");
            }
            if !r.rejected.is_empty() {
                ui.label(
                    RichText::new(format!("· {} option(s) refused by this engine build", r.rejected.len()))
                        .size(11.0)
                        .color(ERR),
                );
            }
            if !r.warning.is_empty() {
                ui.label(RichText::new(format!("· {}", r.warning)).size(11.0).color(WARN));
            }
        }
        if checking {
            ui.spinner();
            ui.label(RichText::new("checking with engine…").size(10.5).color(FG_3));
        }
    });
}

fn format_json_compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(arr) => arr.iter().map(format_json_compact).collect::<Vec<_>>().join(", "),
        _ => v.to_string(),
    }
}

fn default_seed_value(spec: &SettingSpec, inherited: Option<&Value>) -> Value {
    if let Some(iv) = inherited {
        return iv.clone();
    }
    let hint = spec.default_hint.trim();
    match spec.kind {
        SettingKind::Bool => Value::Bool(true),
        SettingKind::Enum => {
            if !hint.is_empty() && spec.choices.iter().any(|c| c.eq_ignore_ascii_case(hint)) {
                Value::String(hint.to_string())
            } else {
                Value::String(spec.choices.first().cloned().unwrap_or_default())
            }
        }
        SettingKind::Int => {
            let digits: String = hint.chars().filter(|c| c.is_ascii_digit() || *c == '-').collect();
            Value::from(digits.parse::<i64>().unwrap_or(0))
        }
        SettingKind::Float => {
            let token = hint.split_whitespace().next().unwrap_or("");
            Value::from(token.parse::<f64>().unwrap_or(0.0))
        }
        SettingKind::StringList => Value::Array(Vec::new()),
        SettingKind::Pair => json!([1, 40]),
        SettingKind::Path | SettingKind::Dir | SettingKind::String => {
            let cleaned = if hint.eq_ignore_ascii_case("none") || hint.eq_ignore_ascii_case("off") || hint.eq_ignore_ascii_case("unset") {
                ""
            } else {
                hint
            };
            Value::String(cleaned.to_string())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_dynamic_setting_row(
    ui: &mut egui::Ui,
    spec: &SettingSpec,
    cur_val: Option<&Value>,
    inherited_val: Option<&Value>,
    target: DynamicTarget,
    note: Option<(String, Color32)>,
    pending_set: &mut Vec<(String, Value)>,
    pending_unset: &mut Vec<String>,
) {
    let is_set = cur_val.is_some();
    let mut tooltip = format!("[{}] {}", spec.scope.badge(), spec.help);
    if !spec.default_hint.is_empty() {
        tooltip.push_str(&format!("\nDefault: {}", spec.default_hint));
    }
    let models = spec.models_note();
    if !models.is_empty() {
        tooltip.push_str(&format!("\nModels: {models}"));
    }
    if !spec.doc.is_empty() {
        tooltip.push_str(&format!("\n\n{}", spec.doc));
    }

    ui.horizontal(|ui| {
        // Left label column (fixed width for clean alignment)
        let key_col = if is_set {
            ACCENT
        } else if inherited_val.is_some() {
            FG_2
        } else {
            FG_3
        };
        let lbl_resp = ui.add_sized(
            Vec2::new(235.0, 22.0),
            egui::Label::new(RichText::new(&spec.key).monospace().size(12.0).color(key_col)).truncate(),
        );
        if !spec.help.is_empty() || !spec.default_hint.is_empty() {
            lbl_resp.on_hover_text(&tooltip);
        }
        if let Some((text, col)) = &note {
            ui.label(RichText::new(text).monospace().size(10.0).color(*col)).on_hover_text(text);
        }

        // Inheritance / override status badge
        if target == DynamicTarget::ModelOverride {
            if is_set {
                ui.label(RichText::new("override").monospace().size(10.0).color(ACCENT));
            } else if let Some(iv) = inherited_val {
                ui.label(
                    RichText::new(format!("inherited: {}", format_json_compact(iv)))
                        .monospace()
                        .size(10.5)
                        .color(OK),
                );
            }
        }

        // Value editor widget
        if let Some(val) = cur_val {
            match spec.kind {
                SettingKind::Bool => {
                    let mut b = val.as_bool().unwrap_or(false);
                    let lbl = if b { "true" } else { "false" };
                    if ui.checkbox(&mut b, lbl).changed() {
                        pending_set.push((spec.key.clone(), Value::Bool(b)));
                    }
                }
                SettingKind::Enum => {
                    let mut s = format_json_compact(val);
                    let mut choices = spec.choices.clone();
                    if !s.is_empty() && !choices.contains(&s) {
                        choices.push(s.clone());
                    }
                    let mut changed = false;
                    egui::ComboBox::from_id_salt(("dyn_enum", target as u8, &spec.key))
                        .selected_text(RichText::new(&s).monospace())
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for ch in &choices {
                                if ui.selectable_value(&mut s, ch.clone(), ch).changed() {
                                    changed = true;
                                }
                            }
                        });
                    if changed {
                        pending_set.push((spec.key.clone(), Value::String(s)));
                    }
                }
                SettingKind::Int => {
                    if let Some(mut n) = val.as_i64() {
                        let step = if spec.key.contains("context") {
                            8192.0
                        } else if spec.key.ends_with("-mib") {
                            64.0
                        } else {
                            1.0
                        };
                        if ui.add(egui::DragValue::new(&mut n).speed(step)).changed() {
                            pending_set.push((spec.key.clone(), Value::from(n)));
                        }
                    } else {
                        let mut s = format_json_compact(val);
                        if ui.add(egui::TextEdit::singleline(&mut s).desired_width(140.0)).changed() {
                            if let Ok(n) = s.trim().parse::<i64>() {
                                pending_set.push((spec.key.clone(), Value::from(n)));
                            } else {
                                pending_set.push((spec.key.clone(), Value::String(s)));
                            }
                        }
                    }
                }
                SettingKind::Float => {
                    let mut f = val.as_f64().unwrap_or(0.0);
                    if ui.add(egui::DragValue::new(&mut f).speed(0.05).max_decimals(4)).changed() {
                        let rounded = (f * 10000.0).round() / 10000.0;
                        pending_set.push((spec.key.clone(), Value::from(rounded)));
                    }
                }
                SettingKind::Path | SettingKind::Dir => {
                    let mut s = format_json_compact(val);
                    let mut te = egui::TextEdit::singleline(&mut s).desired_width(280.0);
                    if spec.key == "control-vector-scaled" {
                        te = te.hint_text("path\\to\\vector.gguf:1.0[,...]");
                    } else if spec.key == "control-vector" {
                        te = te.hint_text("path\\to\\vector.gguf");
                    }
                    if ui.add(te).changed() {
                        pending_set.push((spec.key.clone(), Value::String(s.clone())));
                    }
                    if ui.small_button("Browse").clicked() {
                        let picked = if spec.kind == SettingKind::Dir {
                            rfd::FileDialog::new().pick_folder()
                        } else if spec.key == "control-vector" || spec.key == "control-vector-scaled" {
                            rfd::FileDialog::new()
                                .add_filter("Control Vector GGUF", &["gguf"])
                                .pick_file()
                        } else {
                            rfd::FileDialog::new().pick_file()
                        };
                        if let Some(p) = picked {
                            let val_str = if spec.key == "control-vector-scaled" {
                                format!("{}:1.0", p.display())
                            } else {
                                p.display().to_string()
                            };
                            pending_set.push((spec.key.clone(), Value::String(val_str)));
                        }
                    }
                }
                SettingKind::StringList => {
                    let mut s = format_json_compact(val);
                    if ui
                        .add(egui::TextEdit::singleline(&mut s).hint_text("comma-separated").desired_width(260.0))
                        .changed()
                    {
                        let items: Vec<Value> = s
                            .split(',')
                            .map(|x| x.trim())
                            .filter(|x| !x.is_empty())
                            .map(|x| Value::String(x.to_string()))
                            .collect();
                        pending_set.push((spec.key.clone(), Value::Array(items)));
                    }
                }
                SettingKind::Pair => {
                    let mut a = val.as_array().and_then(|v| v.first()).and_then(|x| x.as_i64()).unwrap_or(1);
                    let mut b = val.as_array().and_then(|v| v.get(1)).and_then(|x| x.as_i64()).unwrap_or(40);
                    let mut ch = false;
                    ch |= ui.add(egui::DragValue::new(&mut a).prefix("from:")).changed();
                    ch |= ui.add(egui::DragValue::new(&mut b).prefix("to:")).changed();
                    if ch {
                        pending_set.push((spec.key.clone(), json!([a, b])));
                    }
                }
                SettingKind::String => {
                    let mut s = format_json_compact(val);
                    let mut te = egui::TextEdit::singleline(&mut s).desired_width(240.0);
                    if spec.key == "cvec-dir" {
                        te = te.hint_text("per-layer or single:L");
                    }
                    if ui.add(te).changed() {
                        pending_set.push((spec.key.clone(), Value::String(s)));
                    }
                }
            }

            // Unset / reset button (disabled for required "model" key on model entries)
            if !(target == DynamicTarget::ModelOverride && spec.key == "model") {
                if ui
                    .small_button(RichText::new("x").color(ERR))
                    .on_hover_text("Remove from basalt_config.json (revert to inherited / built-in default)")
                    .clicked()
                {
                    pending_unset.push(spec.key.clone());
                }
            }
        } else {
            // Unset row: show concise default hint + quick Set/Override button
            if inherited_val.is_none() && !spec.default_hint.is_empty() {
                let short_def = if spec.default_hint.chars().count() > 38 {
                    format!("{}...", spec.default_hint.chars().take(38).collect::<String>())
                } else {
                    spec.default_hint.clone()
                };
                ui.label(RichText::new(format!("default: {short_def}")).monospace().size(10.5).color(FG_3));
            }
            let btn_lbl = if target == DynamicTarget::ModelOverride { "+ Override" } else { "+ Set" };
            if ui.small_button(btn_lbl).on_hover_text(&tooltip).clicked() {
                pending_set.push((spec.key.clone(), default_seed_value(spec, inherited_val)));
            }
        }

        // Right-aligned condensed description for quick scanning
        if !spec.help.is_empty() {
            let max_chars = 72usize;
            let short_help: String = if spec.help.chars().count() > max_chars {
                format!("{}...", spec.help.chars().take(max_chars).collect::<String>())
            } else {
                spec.help.clone()
            };
            ui.add(egui::Label::new(RichText::new(short_help).size(11.0).color(FG_3)).truncate())
                .on_hover_text(&tooltip);
        }
    });
}

