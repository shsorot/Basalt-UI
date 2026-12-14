use crate::convert::{
    build_convert_steps, format_steps_preview, ConvertMode, DetectedArch, Qwen4Preset,
    SourceInspection, UtilityAction,
};
use crate::editors::reveal_in_explorer;
use crate::theme::{
    accent_button, ACCENT, ACCENT_LINE, BASALT_900, BASALT_950, ERR, FG, FG_2, FG_3, GLASS,
    LINE_SOFT, OK, WARN,
};
use crate::{BasaltUiApp, Tab};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

impl BasaltUiApp {
    pub(crate) fn render_convert_tab(&mut self, ui: &mut egui::Ui) {
        let rep = self.prereqs.report.lock().unwrap().clone();
        let busy = self.converter.running.load(Ordering::SeqCst);
        let status_txt = self.converter.status.lock().unwrap().clone();
        let finished_out = self.converter.finished_output.lock().unwrap().clone();

        // Top header + prereq readiness status
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("CONVERT SAFETENSORS / GGUF / EXL3 -> .BASALT")
                    .monospace()
                    .size(12.0)
                    .strong()
                    .color(FG_2),
            );
            if rep.scanned {
                if rep.convert_ready() {
                    ui.label(
                        RichText::new("● Prerequisites Ready")
                            .monospace()
                            .size(11.0)
                            .strong()
                            .color(OK),
                    );
                } else {
                    ui.label(
                        RichText::new("● Missing Conversion Prerequisites")
                            .monospace()
                            .size(11.0)
                            .strong()
                            .color(WARN),
                    );
                    if ui.small_button("Fix in Prerequisites").clicked() {
                        self.active_tab = Tab::BuildGit;
                        self.prereq_panel_expanded = true;
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("Status: {status_txt}"))
                        .monospace()
                        .size(11.5)
                        .color(if busy { WARN } else { FG_2 }),
                );
            });
        });

        ui.add_space(6.0);

        // Finished output banner -> 1-click add to basalt_config.json
        if let Some(out_path) = finished_out {
            egui::Frame::new()
                .fill(BASALT_900)
                .stroke(Stroke::new(1.0_f32, OK))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("Pack ready: {}", out_path.display()))
                                .monospace()
                                .size(11.5)
                                .strong()
                                .color(OK),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Show in Explorer").clicked() {
                                reveal_in_explorer(&out_path);
                            }
                            let models_dir = self.root_path().join("models");
                            let in_models_dir = out_path.parent().map(|p| p == models_dir).unwrap_or(false);
                            if in_models_dir {
                                if accent_button(ui, "Configure & Add to basalt_config.json", OK).clicked() {
                                    let leaf = out_path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .to_string();
                                    let sz = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
                                    self.refresh_local_files();
                                    self.prefill_install_form(&leaf, sz);
                                    self.active_tab = Tab::ModelsHf;
                                }
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }

        // Mode switcher pills
        ui.horizontal_wrapped(|ui| {
            for mode in [
                ConvertMode::Checkpoint,
                ConvertMode::Gguf,
                ConvertMode::Exl3,
                ConvertMode::Utility,
            ] {
                let active = self.conv_req.mode == mode;
                let btn = egui::Button::new(
                    RichText::new(mode.label())
                        .monospace()
                        .size(12.0)
                        .strong()
                        .color(if active { FG } else { FG_3 }),
                )
                .fill(if active { BASALT_900 } else { Color32::TRANSPARENT })
                .stroke(Stroke::new(1.0_f32, if active { ACCENT_LINE } else { LINE_SOFT }))
                .corner_radius(CornerRadius::same(4));
                if ui.add(btn).clicked() && self.conv_req.mode != mode {
                    self.conv_req.mode = mode;
                    self.conv_insp = SourceInspection::default();
                    if !self.conv_req.source_path.trim().is_empty() {
                        self.inspect_convert_source();
                    }
                }
            }
        });

        ui.add_space(6.0);

        let local_packs: Vec<PathBuf> = self
            .local_models
            .iter()
            .map(|(name, _)| self.root_path().join("models").join(name))
            .collect();

        // Main form card
        ui.group(|ui| {
            match self.conv_req.mode {
                ConvertMode::Checkpoint | ConvertMode::Gguf | ConvertMode::Exl3 => {
                    let is_gguf = self.conv_req.mode == ConvertMode::Gguf;
                    let src_label = match self.conv_req.mode {
                        ConvertMode::Checkpoint => "SafeTensors Dir: ",
                        ConvertMode::Gguf => "Source GGUF:     ",
                        ConvertMode::Exl3 => "EXL3 Folder:     ",
                        ConvertMode::Utility => unreachable!(),
                    };
                    let src_hint = match self.conv_req.mode {
                        ConvertMode::Checkpoint => r"path\to\Qwen4-35B-A3B (folder with config.json + *.safetensors)",
                        ConvertMode::Gguf => r"path\to\Model-00001-of-00002.gguf (shard 1 for split GGUFs)",
                        ConvertMode::Exl3 => r"path\to\Qwen4-35B-A3B-exl3 (folder with EXL3 shards)",
                        ConvertMode::Utility => "",
                    };

                    ui.horizontal(|ui| {
                        ui.label(RichText::new(src_label).monospace().size(11.5).color(FG_2));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.conv_req.source_path)
                                .hint_text(src_hint)
                                .desired_width(470.0),
                        );
                        if resp.lost_focus() {
                            self.inspect_convert_source();
                        }
                        if ui.button("Browse...").clicked() {
                            let picked = if is_gguf {
                                rfd::FileDialog::new()
                                    .add_filter("GGUF Model", &["gguf"])
                                    .pick_file()
                            } else {
                                rfd::FileDialog::new().pick_folder()
                            };
                            if let Some(p) = picked {
                                self.conv_req.source_path = p.display().to_string();
                                self.conv_req.out_path.clear();
                                self.conv_req.model_name.clear();
                                self.inspect_convert_source();
                            }
                        }
                        if let Some(unsloth_dir) = self.unsloth_exports_dir.clone() {
                            if ui
                                .small_button(RichText::new("Unsloth Exports...").color(GLASS))
                                .on_hover_text(format!(
                                    "Pick a merged SafeTensors checkpoint or GGUF exported from Unsloth Studio ({})",
                                    unsloth_dir.display()
                                ))
                                .clicked()
                            {
                                let picked = if is_gguf {
                                    rfd::FileDialog::new()
                                        .set_directory(&unsloth_dir)
                                        .add_filter("GGUF Model", &["gguf"])
                                        .pick_file()
                                } else {
                                    rfd::FileDialog::new()
                                        .set_directory(&unsloth_dir)
                                        .pick_folder()
                                };
                                if let Some(p) = picked {
                                    self.conv_req.source_path = p.display().to_string();
                                    self.conv_req.out_path.clear();
                                    self.conv_req.model_name.clear();
                                    self.inspect_convert_source();
                                }
                            }
                        }
                        if ui.small_button("Inspect").clicked() {
                            self.inspect_convert_source();
                        }
                    });

                    // Auto-inspection summary
                    if !self.conv_insp.summary.is_empty() {
                        let col = if self.conv_insp.valid {
                            if self.conv_insp.warning.is_some() { WARN } else { OK }
                        } else {
                            ERR
                        };
                        ui.label(
                            RichText::new(format!("Detected: {}", self.conv_insp.summary))
                                .monospace()
                                .size(11.0)
                                .color(col),
                        );
                    }
                    if let Some(ref w) = self.conv_insp.warning {
                        ui.label(RichText::new(w).size(11.0).color(WARN));
                    }

                    // Output .basalt path + Display Name
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Output .basalt:  ").monospace().size(11.5).color(FG_2));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conv_req.out_path)
                                .hint_text(r"path\to\models\MyModel.basalt")
                                .desired_width(470.0),
                        );
                        if ui.button("Save As...").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .set_directory(self.root_path().join("models"))
                                .add_filter("Basalt Model Pack", &["basalt"])
                                .save_file()
                            {
                                self.conv_req.out_path = p.display().to_string();
                            }
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Model Name:      ").monospace().size(11.5).color(FG_2));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conv_req.model_name)
                                .hint_text("Optional display name stored in pack metadata")
                                .desired_width(250.0),
                        );
                        ui.label(RichText::new("Workers (0=auto):").monospace().size(11.0).color(FG_3));
                        ui.add(egui::DragValue::new(&mut self.conv_req.workers).range(0..=64));
                        ui.checkbox(&mut self.conv_req.force, "--force (overwrite)");
                        if is_gguf {
                            ui.checkbox(&mut self.conv_req.dry_run, "--dry-run");
                        }
                    });

                    // Base pack (--sections-from) picker for copying vision / drafter / tokenizer
                    let sf_label = if self.conv_req.mode == ConvertMode::Exl3 {
                        "Base Pack (req): "
                    } else {
                        "Base Pack (opt): "
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(sf_label).monospace().size(11.5).color(FG_2));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conv_req.sections_from)
                                .hint_text("--sections-from BASE.basalt (copies vision + drafter byte-for-byte)")
                                .desired_width(360.0),
                        );
                        if !local_packs.is_empty() {
                            egui::ComboBox::from_id_salt("conv_base_pack_combo")
                                .selected_text("Pick local...")
                                .width(110.0)
                                .show_ui(ui, |ui| {
                                    if ui.selectable_label(self.conv_req.sections_from.is_empty(), "(none)").clicked() {
                                        self.conv_req.sections_from.clear();
                                    }
                                    for lp in &local_packs {
                                        let leaf = lp.file_name().unwrap_or_default().to_string_lossy().to_string();
                                        let full = lp.display().to_string();
                                        if ui.selectable_label(self.conv_req.sections_from == full, leaf).clicked() {
                                            self.conv_req.sections_from = full;
                                        }
                                    }
                                });
                        }
                        if ui.small_button("Browse").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .set_directory(self.root_path().join("models"))
                                .add_filter("Basalt Pack", &["basalt"])
                                .pick_file()
                            {
                                self.conv_req.sections_from = p.display().to_string();
                            }
                        }
                    });

                    ui.separator();

                    // Mode-specific options
                    match self.conv_req.mode {
                        ConvertMode::Checkpoint => {
                            let is_qwen4 = matches!(
                                self.conv_req.detected_arch,
                                DetectedArch::Qwen4MoE | DetectedArch::Qwen4Dense
                            );
                            if is_qwen4 && self.conv_req.sections_from.trim().is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Qwen4 Recipe:").monospace().size(11.5).color(FG_2));
                                    egui::ComboBox::from_id_salt("conv_q4_preset")
                                        .selected_text(self.conv_req.qwen4_preset.label())
                                        .width(350.0)
                                        .show_ui(ui, |ui| {
                                            for p in [
                                                Qwen4Preset::Nvfp4FiveStep,
                                                Qwen4Preset::Nvfp4SingleStep,
                                                Qwen4Preset::Mxfp8EightBit,
                                            ] {
                                                ui.selectable_value(&mut self.conv_req.qwen4_preset, p, p.label());
                                            }
                                        });
                                });
                                if self.conv_req.qwen4_preset != Qwen4Preset::Mxfp8EightBit {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("--ple-q:").monospace().size(11.0).color(FG_2));
                                        egui::ComboBox::from_id_salt("conv_ple_q")
                                            .selected_text(&self.conv_req.ple_q)
                                            .width(80.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(&mut self.conv_req.ple_q, "iq4_nl".into(), "iq4_nl");
                                                ui.selectable_value(&mut self.conv_req.ple_q, "q8_0".into(), "q8_0");
                                            });
                                        ui.label(RichText::new("--expert-device:").monospace().size(11.0).color(FG_2));
                                        egui::ComboBox::from_id_salt("conv_exp_dev")
                                            .selected_text(&self.conv_req.expert_device)
                                            .width(70.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(&mut self.conv_req.expert_device, "cpu".into(), "cpu");
                                                ui.selectable_value(&mut self.conv_req.expert_device, "cuda".into(), "cuda");
                                            });
                                        ui.label(RichText::new("--expert-stats (opt):").monospace().size(11.0).color(FG_3));
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.conv_req.expert_stats)
                                                .hint_text("stats.npz")
                                                .desired_width(170.0),
                                        );
                                        if ui.small_button("Browse").clicked() {
                                            if let Some(p) = rfd::FileDialog::new()
                                                .add_filter("NumPy Stats", &["npz"])
                                                .pick_file()
                                            {
                                                self.conv_req.expert_stats = p.display().to_string();
                                            }
                                        }
                                    });
                                }
                            }

                            ui.horizontal_wrapped(|ui| {
                                let d_lbl = if self.conv_req.detected_arch == DetectedArch::Inkling2 {
                                    "DFlash2 Dir (--dflash2): "
                                } else {
                                    "Drafter Dir (--drafter): "
                                };
                                ui.label(RichText::new(d_lbl).monospace().size(11.0).color(FG_2));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.conv_req.drafter_dir)
                                        .hint_text("Optional DFlash 2 / assistant drafter folder")
                                        .desired_width(310.0),
                                );
                                if ui.small_button("Browse").clicked() {
                                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        self.conv_req.drafter_dir = d.display().to_string();
                                    }
                                }
                                if !self.conv_req.sections_from.trim().is_empty()
                                    || self.conv_req.qwen4_preset == Qwen4Preset::Nvfp4SingleStep
                                {
                                    ui.checkbox(&mut self.conv_req.dense_q8_0, "--dense-q8-0");
                                }
                                if self.conv_req.detected_arch == DetectedArch::Gemma4 {
                                    ui.checkbox(&mut self.conv_req.mlp_nvfp4, "--mlp-nvfp4");
                                }
                                if self.conv_req.detected_arch == DetectedArch::Qwen35Dense {
                                    ui.label("--head:");
                                    egui::ComboBox::from_id_salt("conv_head_mode")
                                        .selected_text(&self.conv_req.head_mode)
                                        .width(70.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut self.conv_req.head_mode, "fp8".into(), "fp8");
                                            ui.selectable_value(&mut self.conv_req.head_mode, "nvfp4".into(), "nvfp4");
                                        });
                                }
                                if self.conv_req.detected_arch == DetectedArch::Inkling2 {
                                    ui.label("--trunk:");
                                    egui::ComboBox::from_id_salt("conv_trunk_mode")
                                        .selected_text(&self.conv_req.trunk_mode)
                                        .width(70.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut self.conv_req.trunk_mode, "q8".into(), "q8");
                                            ui.selectable_value(&mut self.conv_req.trunk_mode, "bf16".into(), "bf16");
                                        });
                                }
                            });
                        }

                        ConvertMode::Gguf => {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_enabled_ui(
                                    self.conv_req.sections_from.trim().is_empty() && !self.conv_req.no_vision,
                                    |ui| {
                                        ui.label(RichText::new("Vision mmproj:   ").monospace().size(11.0).color(FG_2));
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.conv_req.mmproj_path)
                                                .hint_text("Optional mmproj*.gguf (ignored if Base Pack set)")
                                                .desired_width(300.0),
                                        );
                                        if ui.small_button("Browse").clicked() {
                                            if let Some(p) = rfd::FileDialog::new()
                                                .add_filter("GGUF", &["gguf"])
                                                .pick_file()
                                            {
                                                self.conv_req.mmproj_path = p.display().to_string();
                                            }
                                        }
                                    },
                                );
                                ui.checkbox(&mut self.conv_req.no_vision, "--no-vision");
                                ui.checkbox(&mut self.conv_req.compat_bf16, "--compat-bf16");
                            });
                            if self.conv_req.detected_arch == DetectedArch::Hy4Flash {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Hy4 --hf-dir:").monospace().size(11.0).color(FG_2));
                                    ui.add(egui::TextEdit::singleline(&mut self.conv_req.hf_dir).desired_width(280.0));
                                    if ui.small_button("Browse").clicked() {
                                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                            self.conv_req.hf_dir = d.display().to_string();
                                        }
                                    }
                                    ui.checkbox(&mut self.conv_req.hy4_nvfp4, "--nvfp4");
                                    if self.conv_req.hy4_nvfp4 {
                                        ui.checkbox(&mut self.conv_req.hy4_dense_q6k, "--dense-q6k");
                                    }
                                });
                            }
                        }

                        ConvertMode::Exl3 => {
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut self.conv_req.ngram_from_base, "--ngram-from-base");
                                ui.checkbox(&mut self.conv_req.dense_q8_0, "--dense-q8-0");
                                ui.label(RichText::new("--chat-template (opt):").monospace().size(11.0).color(FG_3));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.conv_req.chat_template)
                                        .hint_text("chat_template.jinja")
                                        .desired_width(220.0),
                                );
                                if ui.small_button("Browse").clicked() {
                                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                                        self.conv_req.chat_template = p.display().to_string();
                                    }
                                }
                            });
                        }

                        ConvertMode::Utility => unreachable!(),
                    }
                }

                ConvertMode::Utility => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Action:").monospace().size(11.5).color(FG_2));
                        egui::ComboBox::from_id_salt("conv_util_action")
                            .selected_text(self.conv_req.utility_action.label())
                            .width(420.0)
                            .show_ui(ui, |ui| {
                                for act in [
                                    UtilityAction::VerifyPack,
                                    UtilityAction::AttachDflash2,
                                    UtilityAction::AttachDspark,
                                ] {
                                    ui.selectable_value(&mut self.conv_req.utility_action, act, act.label());
                                }
                            });
                    });

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Target .basalt:  ").monospace().size(11.5).color(FG_2));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conv_req.utility_pack)
                                .desired_width(360.0),
                        );
                        if !local_packs.is_empty() {
                            egui::ComboBox::from_id_salt("conv_util_pack_combo")
                                .selected_text("Pick local...")
                                .width(110.0)
                                .show_ui(ui, |ui| {
                                    for lp in &local_packs {
                                        let leaf = lp.file_name().unwrap_or_default().to_string_lossy().to_string();
                                        let full = lp.display().to_string();
                                        if ui.selectable_label(self.conv_req.utility_pack == full, leaf).clicked() {
                                            self.conv_req.utility_pack = full;
                                        }
                                    }
                                });
                        }
                        if ui.small_button("Browse").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .set_directory(self.root_path().join("models"))
                                .add_filter("Basalt Pack", &["basalt"])
                                .pick_file()
                            {
                                self.conv_req.utility_pack = p.display().to_string();
                            }
                        }
                    });

                    let extra_lbl = match self.conv_req.utility_action {
                        UtilityAction::VerifyPack => "Source GGUF:     ",
                        UtilityAction::AttachDflash2 => "DFlash 2 Dir:    ",
                        UtilityAction::AttachDspark => "DSpark GGUF:     ",
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(extra_lbl).monospace().size(11.5).color(FG_2));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.conv_req.utility_extra)
                                .desired_width(470.0),
                        );
                        if ui.small_button("Browse").clicked() {
                            let picked = match self.conv_req.utility_action {
                                UtilityAction::AttachDflash2 => rfd::FileDialog::new().pick_folder(),
                                _ => rfd::FileDialog::new().add_filter("GGUF", &["gguf"]).pick_file(),
                            };
                            if let Some(p) = picked {
                                self.conv_req.utility_extra = p.display().to_string();
                            }
                        }
                    });
                }
            }

            ui.add_space(6.0);

            // Live command preview + action buttons
            let preview_res = build_convert_steps(&self.conv_req);
            match &preview_res {
                Ok(steps) => {
                    let preview = format_steps_preview(&self.root_path(), steps);
                    egui::Frame::new()
                        .fill(BASALT_950)
                        .stroke(Stroke::new(1.0_f32, LINE_SOFT))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&preview).monospace().size(10.5).color(GLASS));
                        });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if accent_button(ui, "Run Conversion", ACCENT).clicked() {
                                match self.converter.start_conversion(
                                    self.root_path(),
                                    self.conv_req.clone(),
                                    false,
                                ) {
                                    Ok(()) => self.notify("Conversion started...", OK),
                                    Err(e) => self.notify(e, ERR),
                                }
                            }
                            if ui
                                .button("Run in Console Window")
                                .on_hover_text("Opens a visible user-controlled terminal running convert.py")
                                .clicked()
                            {
                                match self.converter.start_conversion(
                                    self.root_path(),
                                    self.conv_req.clone(),
                                    true,
                                ) {
                                    Ok(()) => self.notify("Launched conversion in visible console window.", OK),
                                    Err(e) => self.notify(e, ERR),
                                }
                            }
                        });
                        if ui.small_button("Copy Command").clicked() {
                            ui.ctx().copy_text(preview);
                            self.notify("Copied convert.py command to clipboard.", OK);
                        }
                        if busy && accent_button(ui, "Cancel", ERR).clicked() {
                            self.converter.cancel();
                        }
                        if ui.small_button("Clear Log").clicked() {
                            self.converter.logs.lock().unwrap().clear();
                        }
                    });
                }
                Err(hint) => {
                    ui.label(RichText::new(hint).monospace().size(11.0).color(FG_3));
                }
            }
        });

        ui.add_space(6.0);

        // Streaming conversion output log
        let lines: Vec<String> = self.converter.logs.lock().unwrap().iter().cloned().collect();
        egui::Frame::new()
            .fill(Color32::from_rgb(0x0A, 0x0C, 0x0E))
            .inner_margin(egui::Margin::same(10))
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0_f32, LINE_SOFT))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("convert_logs_scroll")
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if lines.is_empty() {
                            ui.label(
                                RichText::new("Conversion progress from tools/convert/convert.py will stream here.")
                                    .monospace()
                                    .size(11.5)
                                    .color(FG_3),
                            );
                        }
                        for l in &lines {
                            let col = if l.contains("ERROR") || l.contains("FAILED") || l.contains("error:") {
                                ERR
                            } else if l.contains("===") || l.contains("successfully") {
                                ACCENT
                            } else {
                                FG_2
                            };
                            ui.label(RichText::new(l).monospace().size(11.5).color(col));
                        }
                    });
            });
    }

}
