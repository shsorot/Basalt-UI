use crate::api::TelemetryState;
use crate::editors::{
    configure_editor, install_openvsx_extension, install_vscode_extension, normalize_base_url,
    openai_v1_url, reload_opencode, remove_basalt_from_editor, reveal_in_explorer, DetectedEditor,
    EditorKind, EditorSyncStatus,
};
use crate::theme::{
    accent_button, ACCENT, BASALT_900, BASALT_950, ERR, FG, FG_2, FG_3, GLASS, LINE, LINE_SOFT,
    OK, WARN,
};
use crate::BasaltUiApp;
use eframe::egui::{self, CornerRadius, FontId, RichText, Stroke};
use std::path::PathBuf;

impl BasaltUiApp {
    pub(crate) fn render_editors_tab(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
        let base_url = normalize_base_url(&self.prefs.server_url);
        let v1_url = openai_v1_url(&base_url);
        let detected_count = self.detected_editors.iter().filter(|e| e.detected).count();
        let configured_count = self
            .detected_editors
            .iter()
            .filter(|e| e.detected && matches!(e.status, EditorSyncStatus::Synced | EditorSyncStatus::OutOfSync))
            .count();
        let out_of_sync_count = self
            .detected_editors
            .iter()
            .filter(|e| e.detected && e.status == EditorSyncStatus::OutOfSync)
            .count();
        let hidden_undetected = self.detected_editors.iter().filter(|e| !e.detected).count();

        // Top toolbar
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("LOCAL EDITORS & CODING AGENTS")
                    .monospace()
                    .size(12.0)
                    .strong()
                    .color(FG_2),
            );
            ui.label(
                RichText::new(format!("{detected_count} detected · {configured_count} configured"))
                    .monospace()
                    .size(11.0)
                    .color(FG_3),
            );
            if out_of_sync_count > 0 {
                ui.label(
                    RichText::new(format!("({out_of_sync_count} need model sync)"))
                        .monospace()
                        .size(11.0)
                        .strong()
                        .color(WARN),
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Re-scan Editors").clicked() {
                    self.refresh_editors(snap.status.as_ref());
                    self.notify(format!("Scanned editors ({detected_count} detected)."), OK);
                }
                if configured_count > 0 {
                    let sync_lbl = if out_of_sync_count > 0 {
                        format!("Sync Configured ({out_of_sync_count} out of sync)")
                    } else {
                        format!("Re-sync All Configured ({configured_count})")
                    };
                    let btn_col = if out_of_sync_count > 0 { ACCENT } else { OK };
                    if accent_button(ui, &sync_lbl, btn_col).clicked() {
                        let root = self.root_path();
                        let opts = self.current_configure_options();
                        let targets: Vec<DetectedEditor> = self
                            .detected_editors
                            .iter()
                            .filter(|e| {
                                e.detected
                                    && matches!(
                                        e.status,
                                        EditorSyncStatus::Synced | EditorSyncStatus::OutOfSync
                                    )
                            })
                            .cloned()
                            .collect();
                        let mut ok_n = 0usize;
                        let mut errs = Vec::new();
                        for ed in &targets {
                            match configure_editor(&root, ed, &opts) {
                                Ok(_) => ok_n += 1,
                                Err(e) => errs.push(format!("{}: {e}", ed.kind.display_name())),
                            }
                        }
                        self.refresh_editors(snap.status.as_ref());
                        if errs.is_empty() {
                            self.notify(
                                format!(
                                    "Synced {ok_n} configured editor(s) with {} model(s).",
                                    opts.models.len()
                                ),
                                OK,
                            );
                        } else {
                            self.notify(format!("Synced {ok_n}, errors: {}", errs.join(" | ")), ERR);
                        }
                    }
                }
                ui.checkbox(
                    &mut self.editor_show_undetected,
                    RichText::new(format!("Show undetected ({hidden_undetected})"))
                        .size(11.5)
                        .color(FG_3),
                );
            });
        });

        ui.add_space(6.0);

        // Basalt models & endpoint card
        egui::Frame::new()
            .fill(BASALT_900)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("BASALT MODELS TO EXPOSE")
                            .monospace()
                            .size(11.0)
                            .strong()
                            .color(FG_2),
                    );
                    ui.label(
                        RichText::new(format!("Base: {base_url}   ·   OpenAI: {v1_url}"))
                            .monospace()
                            .size(11.0)
                            .color(GLASS),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new("Auto-backups -> <Basalt>\\backups\\editors\\")
                                .monospace()
                                .size(10.5)
                                .color(FG_3),
                        );
                    });
                });

                ui.add_space(4.0);

                if self.editor_models.is_empty() {
                    ui.label(
                        RichText::new(
                            "No models found in basalt_config.json. Add models in Models · HF or Settings first.",
                        )
                        .color(WARN),
                    );
                } else {
                    egui::Grid::new("editor_basalt_models_grid")
                        .num_columns(5)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            for m in &self.editor_models {
                                let mut checked = self.editor_selected_models.contains(&m.id);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        self.editor_selected_models.insert(m.id.clone());
                                    } else {
                                        self.editor_selected_models.remove(&m.id);
                                    }
                                }
                                ui.label(RichText::new(&m.id).monospace().size(12.0).strong().color(FG))
                                    .on_hover_text(&m.model_path);
                                ui.label(
                                    RichText::new(format!("{} · kv:{}", m.ctx_label(), m.kv))
                                        .monospace()
                                        .size(11.0)
                                        .color(FG_2),
                                );
                                let effort_tag = m
                                    .reasoning_effort
                                    .as_deref()
                                    .map(|e| format!("reasoning:{e}"))
                                    .unwrap_or_else(|| "reasoning".into());
                                let caps = if m.supports_vision {
                                    format!("tools · vision · {effort_tag}")
                                } else {
                                    format!("tools · {effort_tag}")
                                };
                                ui.label(RichText::new(caps).monospace().size(10.5).color(FG_3));
                                if m.loaded {
                                    ui.label(RichText::new("LOADED").monospace().size(10.5).strong().color(OK));
                                } else {
                                    ui.label(RichText::new("configured").monospace().size(10.5).color(FG_3));
                                }
                                ui.end_row();
                            }
                        });

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);

                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Default model:").size(11.5).color(FG_2));
                        egui::ComboBox::from_id_salt("editor_default_model_combo")
                            .selected_text(RichText::new(&self.editor_default_model).monospace().size(11.5))
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                for m in &self.editor_models {
                                    ui.selectable_value(
                                        &mut self.editor_default_model,
                                        m.id.clone(),
                                        RichText::new(&m.id).monospace().size(11.5),
                                    );
                                }
                            });

                        ui.checkbox(
                            &mut self.editor_set_as_default,
                            RichText::new("Also set as editor's default model").size(11.5).color(FG_2),
                        )
                        .on_hover_text(
                            "When checked, updates the editor's active default model (e.g. Zed agent.default_model, OpenCode model, Hermes model.default, Claude Code model). Leave unchecked to only register/sync the Basalt provider & model list.",
                        );

                        ui.add_space(8.0);
                        ui.label(RichText::new("API Key:").size(11.5).color(FG_3));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.editor_api_key)
                                .desired_width(110.0)
                                .font(FontId::monospace(11.0)),
                        );
                    });
                }
            });

        ui.add_space(8.0);

        enum EditorAction {
            Configure(usize),
            Remove(usize),
            InstallVsix(usize),
            InstallOpenVsx(usize, &'static str, &'static str),
            ReloadOpenCode(usize),
            RevealConfig(PathBuf),
        }
        let mut pending_action: Option<EditorAction> = None;

        // Detected editors list
        egui::ScrollArea::vertical().id_salt("editors_list_scroll").show(ui, |ui| {
            for (idx, ed) in self.detected_editors.iter().enumerate() {
                if !ed.detected && !self.editor_show_undetected {
                    continue;
                }

                let border_col = match ed.status {
                    EditorSyncStatus::OutOfSync => WARN,
                    EditorSyncStatus::Synced => LINE,
                    _ => LINE_SOFT,
                };

                egui::Frame::new()
                    .fill(BASALT_900)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        // Header row
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(ed.kind.display_name())
                                    .size(13.5)
                                    .strong()
                                    .color(if ed.detected { FG } else { FG_3 }),
                            );
                            ui.label(
                                RichText::new(format!("[{}]", ed.kind.category()))
                                    .monospace()
                                    .size(10.5)
                                    .color(FG_3),
                            );
                            ui.label(
                                RichText::new(ed.kind.protocol_label())
                                    .monospace()
                                    .size(10.5)
                                    .color(GLASS),
                            );

                            let (status_txt, status_col) = match ed.status {
                                EditorSyncStatus::Synced => ("SYNCED", OK),
                                EditorSyncStatus::OutOfSync => ("NEEDS SYNC", WARN),
                                EditorSyncStatus::NotConfigured => ("NOT CONFIGURED", FG_3),
                                EditorSyncStatus::NotDetected => ("NOT DETECTED", FG_3),
                            };
                            ui.label(
                                RichText::new(format!("● {status_txt}"))
                                    .monospace()
                                    .size(11.0)
                                    .strong()
                                    .color(status_col),
                            );

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let reveal_lbl = if ed.config_exists { "Show Config" } else { "Open Folder" };
                                if ui.small_button(reveal_lbl).clicked() {
                                    pending_action = Some(EditorAction::RevealConfig(ed.config_path.clone()));
                                }

                                if ed.config_exists
                                    && matches!(ed.status, EditorSyncStatus::Synced | EditorSyncStatus::OutOfSync)
                                {
                                    if ui
                                        .small_button(RichText::new("Remove Basalt").color(ERR))
                                        .on_hover_text("Remove Basalt provider/settings from this editor (creates backup first)")
                                        .clicked()
                                    {
                                        pending_action = Some(EditorAction::Remove(idx));
                                    }
                                }

                                if let Some(ref web) = ed.web_url {
                                    if ui
                                        .small_button(RichText::new("Open Studio UI ↗").color(GLASS))
                                        .on_hover_text(format!("Open {web} in your browser"))
                                        .clicked()
                                    {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(web.clone()));
                                    }
                                }

                                if ed.kind == EditorKind::OpenCode
                                    && ed.cli_path.is_some()
                                    && matches!(ed.status, EditorSyncStatus::Synced | EditorSyncStatus::OutOfSync)
                                {
                                    if ui
                                        .small_button("Reload OpenCode")
                                        .on_hover_text("Run opencode-cli reload so OpenCode picks up changes immediately")
                                        .clicked()
                                    {
                                        pending_action = Some(EditorAction::ReloadOpenCode(idx));
                                    }
                                }

                                if ed.kind == EditorKind::VsCodium && ed.cli_path.is_some() {
                                    if ed.vscodium_exts.continue_ext.is_none() {
                                        if ui
                                            .small_button(RichText::new("Install Continue").color(ACCENT))
                                            .on_hover_text("Install Continue chat & autocomplete extension in VSCodium from Open VSX (Continue.continue)")
                                            .clicked()
                                        {
                                            pending_action = Some(EditorAction::InstallOpenVsx(
                                                idx,
                                                "Continue.continue",
                                                "Continue",
                                            ));
                                        }
                                    }
                                    if ed.vscodium_exts.opencode_chat.is_none()
                                        && ed.vscodium_exts.opencode_cli_path.is_some()
                                    {
                                        if ui
                                            .small_button(RichText::new("Install OpenCode Chat").color(ACCENT))
                                            .on_hover_text("Install OpenCode Chat sidebar extension in VSCodium from Open VSX (kwickramasekara.opencode-chat-unofficial)")
                                            .clicked()
                                        {
                                            pending_action = Some(EditorAction::InstallOpenVsx(
                                                idx,
                                                "kwickramasekara.opencode-chat-unofficial",
                                                "OpenCode Chat",
                                            ));
                                        }
                                    }
                                }

                                if matches!(
                                    ed.kind,
                                    EditorKind::VsCode
                                        | EditorKind::VsCodeInsiders
                                        | EditorKind::Cursor
                                        | EditorKind::Windsurf
                                ) && ed.extension_installed.is_none()
                                    && ed.vsix_available.is_some()
                                    && ed.cli_path.is_some()
                                {
                                    if ui
                                        .small_button(RichText::new("Install .vsix").color(ACCENT))
                                        .on_hover_text("Install local Basalt Copilot Provider extension from Basalt folder")
                                        .clicked()
                                    {
                                        pending_action = Some(EditorAction::InstallVsix(idx));
                                    }
                                }

                                let (btn_lbl, btn_col) = match ed.status {
                                    EditorSyncStatus::OutOfSync => ("Sync Models", ACCENT),
                                    EditorSyncStatus::Synced => ("Re-sync", OK),
                                    EditorSyncStatus::NotConfigured | EditorSyncStatus::NotDetected => {
                                        ("Configure Basalt", ACCENT)
                                    }
                                };
                                if accent_button(ui, btn_lbl, btn_col).clicked() {
                                    pending_action = Some(EditorAction::Configure(idx));
                                }
                            });
                        });

                        ui.add_space(3.0);

                        // Detection + config path + endpoint row
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Detected: {}", ed.detection_details))
                                    .monospace()
                                    .size(10.5)
                                    .color(FG_2),
                            );
                            ui.label(RichText::new("·").color(FG_3));
                            ui.label(
                                RichText::new(ed.config_path.display().to_string())
                                    .monospace()
                                    .size(10.5)
                                    .color(FG_3),
                            );
                            if let Some(ref url) = ed.configured_url {
                                ui.label(RichText::new("·").color(FG_3));
                                ui.label(
                                    RichText::new(format!("URL: {url}"))
                                        .monospace()
                                        .size(10.5)
                                        .color(GLASS),
                                );
                            }
                            if let Some(ref def) = ed.configured_default_model {
                                ui.label(RichText::new("·").color(FG_3));
                                ui.label(
                                    RichText::new(format!("Default: {def}"))
                                        .monospace()
                                        .size(10.5)
                                        .color(FG_2),
                                );
                            }
                        });

                        // Listed / Missing / Stale models row
                        if !ed.listed_models.is_empty()
                            || !ed.missing_models.is_empty()
                            || !ed.stale_models.is_empty()
                        {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let prefix = if ed.dynamic_model_discovery {
                                    format!("Dynamic models ({}):", ed.listed_models.len())
                                } else {
                                    format!("Configured models ({}):", ed.listed_models.len())
                                };
                                ui.label(RichText::new(prefix).monospace().size(10.5).color(FG_3));

                                for m in &ed.listed_models {
                                    let is_stale = ed.stale_models.contains(m);
                                    let col = if is_stale { ERR } else { OK };
                                    let txt = if is_stale {
                                        format!("{m} (stale)")
                                    } else {
                                        m.clone()
                                    };
                                    egui::Frame::new()
                                        .fill(BASALT_950)
                                        .stroke(Stroke::new(1.0_f32, col))
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(egui::Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
                                            ui.label(RichText::new(txt).monospace().size(10.5).color(col));
                                        });
                                }

                                if !ed.missing_models.is_empty()
                                    && matches!(ed.status, EditorSyncStatus::OutOfSync)
                                {
                                    ui.label(RichText::new("Missing:").monospace().size(10.5).color(WARN));
                                    for m in &ed.missing_models {
                                        egui::Frame::new()
                                            .fill(BASALT_950)
                                            .stroke(Stroke::new(1.0_f32, WARN))
                                            .corner_radius(CornerRadius::same(4))
                                            .inner_margin(egui::Margin::symmetric(6, 2))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(format!("+ {m}"))
                                                        .monospace()
                                                        .size(10.5)
                                                        .color(WARN),
                                                );
                                            });
                                    }
                                }
                            });
                        }

                        if let Some(ref note) = ed.note {
                            ui.add_space(2.0);
                            ui.label(RichText::new(note).size(10.5).color(FG_3));
                        }
                        if let Some(ref warn_txt) = ed.warning {
                            ui.label(RichText::new(warn_txt).size(10.5).color(WARN));
                        }
                    });

                ui.add_space(6.0);
            }
        });

        // Execute deferred editor action
        if let Some(action) = pending_action {
            let root = self.root_path();
            match action {
                EditorAction::Configure(idx) => {
                    if let Some(ed) = self.detected_editors.get(idx).cloned() {
                        let opts = self.current_configure_options();
                        match configure_editor(&root, &ed, &opts) {
                            Ok(msg) => {
                                self.refresh_editors(snap.status.as_ref());
                                self.notify(msg, OK);
                            }
                            Err(e) => self.notify(e, ERR),
                        }
                    }
                }
                EditorAction::Remove(idx) => {
                    if let Some(ed) = self.detected_editors.get(idx).cloned() {
                        match remove_basalt_from_editor(&root, &ed, &self.prefs.server_url) {
                            Ok(msg) => {
                                self.refresh_editors(snap.status.as_ref());
                                self.notify(msg, WARN);
                            }
                            Err(e) => self.notify(e, ERR),
                        }
                    }
                }
                EditorAction::InstallVsix(idx) => {
                    if let Some(ed) = self.detected_editors.get(idx).cloned() {
                        if let (Some(cli), Some(vsix)) = (&ed.cli_path, &ed.vsix_available) {
                            match install_vscode_extension(cli, vsix) {
                                Ok(msg) => {
                                    self.refresh_editors(snap.status.as_ref());
                                    self.notify(format!("Extension installed: {msg}"), OK);
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                    }
                }
                EditorAction::InstallOpenVsx(idx, ext_id, label) => {
                    if let Some(ed) = self.detected_editors.get(idx).cloned() {
                        if let Some(cli) = &ed.cli_path {
                            match install_openvsx_extension(cli, ext_id) {
                                Ok(msg) => {
                                    self.refresh_editors(snap.status.as_ref());
                                    self.notify(
                                        format!("Installed {label} in VSCodium ({msg}). Click Sync / Configure to wire Basalt."),
                                        OK,
                                    );
                                }
                                Err(e) => self.notify(e, ERR),
                            }
                        }
                    }
                }
                EditorAction::ReloadOpenCode(idx) => {
                    if let Some(ed) = self.detected_editors.get(idx).cloned() {
                        if let Some(cli) = &ed.cli_path {
                            match reload_opencode(cli) {
                                Ok(msg) => self.notify(msg, OK),
                                Err(e) => self.notify(format!("OpenCode reload failed: {e}"), ERR),
                            }
                        }
                    }
                }
                EditorAction::RevealConfig(path) => {
                    reveal_in_explorer(&path);
                }
            }
        }
    }

}
