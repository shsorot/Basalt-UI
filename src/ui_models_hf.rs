use crate::config_mgr::install_model_into_config;
use crate::theme::{
    accent_button, draw_bar4, ACCENT, ACCENT_LINE, BASALT_900, ERR, FG, FG_2, FG_3, LINE_SOFT, OK,
};
use crate::BasaltUiApp;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke, Vec2};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

impl BasaltUiApp {
    pub(crate) fn render_models_hf_tab(&mut self, ui: &mut egui::Ui) {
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

        // Top search bar (wraps cleanly on narrow custom windows, expands in fullscreen)
        let search_w = (ui.available_width() * 0.34).clamp(160.0, 440.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Hugging Face Search:").strong().color(FG_2));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.hf_query)
                    .hint_text("e.g. Qwen4, Flash-Next, Inkling, Gemma...")
                    .desired_width(search_w),
            );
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

        // Responsive body: 2 full-height fill panels on wide/fullscreen windows, stacked vertically on narrow custom windows
        let avail_w = ui.available_width();
        let avail_h = ui.available_height().max(220.0);
        let stacked = avail_w < 840.0;

        if stacked {
            egui::ScrollArea::vertical()
                .id_salt("hf_models_stacked_outer")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let repos_h = (avail_h * 0.42).clamp(150.0, 360.0);
                    self.render_hf_repos_card(ui, avail_w, repos_h);
                    ui.add_space(8.0);
                    let right_h = (avail_h * 0.56).clamp(240.0, 480.0);
                    self.render_hf_files_and_local_card(ui, avail_w, right_h, dl.active);
                });
        } else {
            let gap = 10.0;
            let col_w = ((avail_w - gap) * 0.5).max(260.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                self.render_hf_repos_card(ui, col_w, avail_h);
                self.render_hf_files_and_local_card(ui, col_w, avail_h, dl.active);
            });
        }
    }

    fn render_hf_repos_card(&mut self, ui: &mut egui::Ui, width: f32, height: f32) {
        let repos = self.hf.repos.lock().unwrap().clone();
        let selected = self.hf.selected_repo.lock().unwrap().clone();

        ui.allocate_ui_with_layout(
            Vec2::new(width, height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                egui::Frame::group(ui.style())
                    .fill(BASALT_900)
                    .stroke(Stroke::new(1.0_f32, LINE_SOFT))
                    .show(ui, |ui| {
                        let inner_w = (width - 16.0).max(160.0);
                        let inner_h = (height - 16.0).max(100.0);
                        ui.set_min_size(Vec2::new(inner_w, inner_h));
                        ui.set_max_size(Vec2::new(inner_w, inner_h));

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("HUGGING FACE REPOSITORIES ({})", repos.len()))
                                    .monospace()
                                    .size(11.5)
                                    .strong()
                                    .color(FG_2),
                            );
                        });
                        ui.add_space(4.0);

                        let list_h = (ui.available_height() - 2.0).max(60.0);
                        egui::ScrollArea::vertical()
                            .id_salt("hf_repos_scroll")
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                            .max_height(list_h)
                            .show(ui, |ui| {
                                if repos.is_empty() {
                                    ui.label(
                                        RichText::new("Click 'Search HF' to browse .basalt model packs.")
                                            .color(FG_3),
                                    );
                                }
                                for r in &repos {
                                    let is_sel = selected.as_deref() == Some(r.id.as_str());
                                    let row_fill = if is_sel {
                                        Color32::from_rgba_unmultiplied(0xFF, 0x7A, 0x3D, 28)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let frame_resp = egui::Frame::new()
                                        .fill(row_fill)
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(egui::Margin::symmetric(6, 3))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.set_width(ui.available_width());
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    let stats = format!("↓{}  ♥{}", r.downloads, r.likes);
                                                    ui.label(RichText::new(stats).monospace().size(11.0).color(FG_3));
                                                    ui.add_space(8.0);
                                                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&r.id)
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(if is_sel { ACCENT } else { FG }),
                                                            )
                                                            .truncate()
                                                            .selectable(false),
                                                        );
                                                    });
                                                });
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if frame_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if frame_resp.on_hover_text(&r.id).clicked() {
                                        self.hf.inspect_repo(r.id.clone());
                                    }
                                }
                            });
                    });
            },
        );
    }

    fn render_hf_files_and_local_card(&mut self, ui: &mut egui::Ui, width: f32, height: f32, dl_busy: bool) {
        let sel_repo = self.hf.selected_repo.lock().unwrap().clone();
        let sel_name = sel_repo.as_deref().unwrap_or("Select a repository");
        let files = self.hf.repo_files.lock().unwrap().clone();
        let models_dir = self.root_path().join("models");
        let token_opt = if self.prefs.hf_token.trim().is_empty() {
            None
        } else {
            Some(self.prefs.hf_token.clone())
        };
        let locals = self.local_models.clone();

        ui.allocate_ui_with_layout(
            Vec2::new(width, height),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                egui::Frame::group(ui.style())
                    .fill(BASALT_900)
                    .stroke(Stroke::new(1.0_f32, LINE_SOFT))
                    .show(ui, |ui| {
                        let inner_w = (width - 16.0).max(160.0);
                        let inner_h = (height - 16.0).max(140.0);
                        ui.set_min_size(Vec2::new(inner_w, inner_h));
                        ui.set_max_size(Vec2::new(inner_w, inner_h));

                        // Section 1: Pack files header
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("PACK FILES · {sel_name}"))
                                        .monospace()
                                        .size(11.5)
                                        .strong()
                                        .color(FG_2),
                                )
                                .truncate(),
                            )
                            .on_hover_text(sel_name);
                            if self.hf.inspecting.load(Ordering::SeqCst) {
                                ui.spinner();
                            }
                        });
                        ui.add_space(4.0);

                        // Dynamic vertical split across PACK FILES, LOCAL MODELS, and optional Install form
                        let install_open = !self.install_filename.is_empty();
                        let install_reserve = if !install_open {
                            0.0
                        } else if inner_w < 540.0 {
                            132.0
                        } else {
                            102.0
                        };
                        let overhead = 42.0; // separator + LOCAL MODELS header + spacing
                        let scroll_budget = (ui.available_height() - install_reserve - overhead).max(110.0);
                        let files_h = (scroll_budget * 0.56).max(58.0);
                        let local_h = (scroll_budget - files_h).max(52.0);

                        egui::ScrollArea::vertical()
                            .id_salt("hf_files_scroll")
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                            .max_height(files_h)
                            .show(ui, |ui| {
                                if files.is_empty() {
                                    let msg = if sel_repo.is_some() {
                                        "No .basalt files in this repository — select a Basalt pack repo (or convert GGUF/SafeTensors in the Convert tab)."
                                    } else {
                                        "No .basalt files shown yet — select a repository on the left."
                                    };
                                    ui.label(RichText::new(msg).color(FG_3));
                                }
                                for f in &files {
                                    let gib = f.size_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                                    let leaf = Path::new(&f.filename)
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .to_string();
                                    let already = models_dir.join(&leaf).exists();
                                    ui.horizontal(|ui| {
                                        ui.set_width(ui.available_width());
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if already {
                                                if ui.small_button("Install to Config").clicked() {
                                                    self.prefill_install_form(&leaf, f.size_bytes);
                                                }
                                            } else {
                                                ui.add_enabled_ui(!dl_busy, |ui| {
                                                    if accent_button(ui, "Download", ACCENT).clicked() {
                                                        self.hf.start_download(
                                                            f.clone(),
                                                            models_dir.clone(),
                                                            token_opt.clone(),
                                                        );
                                                    }
                                                });
                                            }
                                            ui.label(RichText::new(format!("{gib:.2} GiB")).monospace().size(11.0).color(FG_3));
                                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&leaf)
                                                            .monospace()
                                                            .size(11.5)
                                                            .color(if already { OK } else { FG }),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(&leaf);
                                            });
                                        });
                                    });
                                }
                            });

                        ui.separator();
                        ui.label(
                            RichText::new(format!("LOCAL MODELS & QUICK INSTALL ({})", locals.len()))
                                .monospace()
                                .size(11.5)
                                .strong()
                                .color(FG_2),
                        );

                        egui::ScrollArea::vertical()
                            .id_salt("local_models_scroll")
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                            .max_height(local_h)
                            .show(ui, |ui| {
                                if locals.is_empty() {
                                    ui.label(
                                        RichText::new("No local .basalt files found in <Basalt>\\models.")
                                            .color(FG_3),
                                    );
                                }
                                for (name, sz) in locals {
                                    let gib = sz as f64 / (1024.0 * 1024.0 * 1024.0);
                                    ui.horizontal(|ui| {
                                        ui.set_width(ui.available_width());
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.small_button("Configure").clicked() {
                                                self.prefill_install_form(&name, sz);
                                            }
                                            ui.label(RichText::new(format!("{gib:.2} GiB")).monospace().size(11.0).color(FG_3));
                                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&name).monospace().size(11.0).color(FG_2),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(&name);
                                            });
                                        });
                                    });
                                }
                            });

                        if install_open {
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("Install: {}", self.install_filename))
                                            .monospace()
                                            .size(11.5)
                                            .color(ACCENT),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&self.install_filename);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("x").on_hover_text("Close install panel").clicked() {
                                        self.install_filename.clear();
                                    }
                                });
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Alias:");
                                ui.add(egui::TextEdit::singleline(&mut self.install_alias).desired_width(170.0));
                                ui.label("Ctx:");
                                ui.add(
                                    egui::DragValue::new(&mut self.install_max_ctx)
                                        .speed(8192)
                                        .range(8192..=1_048_576),
                                );
                                ui.label("Slots:");
                                ui.add(egui::DragValue::new(&mut self.install_max_running).range(1..=64));
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("KV:");
                                egui::ComboBox::from_id_salt("inst_kv")
                                    .selected_text(&self.install_kv)
                                    .width(68.0)
                                    .show_ui(ui, |ui| {
                                        for k in ["int8", "fp16", "k8v4", "nvfp4", "q4_0"] {
                                            ui.selectable_value(&mut self.install_kv, k.into(), k);
                                        }
                                    });
                                ui.label("PLE:");
                                egui::ComboBox::from_id_salt("inst_ple")
                                    .selected_text(&self.install_ple_io)
                                    .width(68.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.install_ple_io, "direct".into(), "direct");
                                        ui.selectable_value(&mut self.install_ple_io, "ram".into(), "ram");
                                    });
                                ui.label("RAM GiB (0=auto):");
                                ui.add(egui::DragValue::new(&mut self.install_ram_budget_gib).range(0..=128));
                                if accent_button(ui, "Add to basalt_config.json", OK).clicked() {
                                    let budget = if self.install_ram_budget_gib > 0 {
                                        Some(self.install_ram_budget_gib)
                                    } else {
                                        None
                                    };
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
                                            self.load_editor_text(new_json);
                                            self.refresh_local_files();
                                            self.notify(
                                                format!(
                                                    "Added '{}' to basalt_config.json (auto-backup created). Restart Basalt to load.",
                                                    self.install_alias
                                                ),
                                                OK,
                                            );
                                        }
                                        Err(e) => self.notify(e, ERR),
                                    }
                                }
                            });
                        }
                    });
            },
        );
    }

}
