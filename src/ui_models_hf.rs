use crate::config_mgr::install_model_into_config;
use crate::hf::{hf_repo_url, HfModelCard};
use crate::markdown::render_markdown;
use crate::theme::{
    accent_button, draw_bar4, ACCENT, ACCENT_LINE, BASALT_800, BASALT_900, BASALT_950, ERR, FG,
    FG_2, FG_3, GLASS, LINE, LINE_SOFT, OK, WARN,
};
use crate::{BasaltUiApp, HfRightView};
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

        // Optional resizable floating Model Card reader window (zero main-panel congestion)
        self.render_hf_card_popout_window(ui.ctx());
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
                                    let updated = r.last_modified.split('T').next().unwrap_or("");
                                    let hover_tip = if updated.is_empty() {
                                        format!("{}\nClick to inspect pack files & model card", r.id)
                                    } else {
                                        format!(
                                            "{}\nUpdated: {updated} · ↓{} · ♥{}\nClick to inspect pack files & model card",
                                            r.id, r.downloads, r.likes
                                        )
                                    };
                                    if frame_resp.on_hover_text(hover_tip).clicked() {
                                        let tok = if self.prefs.hf_token.trim().is_empty() {
                                            None
                                        } else {
                                            Some(self.prefs.hf_token.clone())
                                        };
                                        self.hf.inspect_repo(r.id.clone(), tok);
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
        let card = self.hf.repo_card.lock().unwrap().clone();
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

                        // Section 1: Header with Files / Model Card switch + Expand + Open on HF link
                        let compact = inner_w < 520.0;
                        let inspecting = self.hf.inspecting.load(Ordering::SeqCst);
                        let readme_loading = card.as_ref().map(|c| c.readme_loading).unwrap_or(false);
                        let row_h = ui.spacing().interact_size.y.max(22.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), row_h),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if let Some(ref repo_id) = sel_repo {
                                    let repo_url = hf_repo_url(repo_id);
                                    let hf_lbl = if compact { "HF ↗" } else { "Open on HF ↗" };
                                    if ui
                                        .link(RichText::new(hf_lbl).monospace().size(11.0).color(GLASS))
                                        .on_hover_text(format!("Open {repo_url} in your browser"))
                                        .clicked()
                                    {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(repo_url));
                                    }

                                    ui.add_space(6.0);
                                    let expand_lbl = if compact { "Pop" } else { "Expand" };
                                    let expand_col = if self.hf_card_popout_open { ACCENT } else { FG_2 };
                                    if ui
                                        .small_button(RichText::new(expand_lbl).monospace().size(10.5).color(expand_col))
                                        .on_hover_text("Open Model Card in a separate resizable reader window")
                                        .clicked()
                                    {
                                        self.hf_card_popout_open = !self.hf_card_popout_open;
                                    }

                                    ui.add_space(4.0);
                                    let card_active = self.hf_right_view == HfRightView::ModelCard;
                                    let card_lbl = if compact { "Card" } else { "Model Card" };
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(card_lbl)
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(if card_active { ACCENT } else { FG_2 }),
                                            )
                                            .fill(if card_active { BASALT_800 } else { Color32::TRANSPARENT })
                                            .stroke(Stroke::new(
                                                1.0_f32,
                                                if card_active { ACCENT_LINE } else { LINE },
                                            )),
                                        )
                                        .on_hover_text("View repository README / Model Card inline")
                                        .clicked()
                                    {
                                        self.hf_right_view = HfRightView::ModelCard;
                                    }

                                    let files_active = self.hf_right_view == HfRightView::Files;
                                    let files_lbl = format!("Files ({})", files.len());
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(files_lbl)
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(if files_active { ACCENT } else { FG_2 }),
                                            )
                                            .fill(if files_active { BASALT_800 } else { Color32::TRANSPARENT })
                                            .stroke(Stroke::new(
                                                1.0_f32,
                                                if files_active { ACCENT_LINE } else { LINE },
                                            )),
                                        )
                                        .on_hover_text("View downloadable .basalt pack files")
                                        .clicked()
                                    {
                                        self.hf_right_view = HfRightView::Files;
                                    }
                                    ui.add_space(6.0);
                                }

                                let rem_w = ui.available_width().max(0.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(rem_w, row_h),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        let prefix = match self.hf_right_view {
                                            HfRightView::Files => "PACK FILES",
                                            HfRightView::ModelCard => "MODEL CARD",
                                        };
                                        let title = if sel_repo.is_some() {
                                            format!("{prefix} · {sel_name}")
                                        } else {
                                            format!("{prefix} · Select a repository")
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&title)
                                                    .monospace()
                                                    .size(11.5)
                                                    .strong()
                                                    .color(FG_2),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(sel_name);
                                        if inspecting
                                            || (self.hf_right_view == HfRightView::ModelCard && readme_loading)
                                        {
                                            ui.spinner();
                                        }
                                    },
                                );
                            },
                        );
                        ui.add_space(4.0);

                        // Dynamic vertical split across top pane (Files or Model Card), LOCAL MODELS, and optional Install form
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
                        let top_ratio = match self.hf_right_view {
                            HfRightView::Files => 0.56,
                            HfRightView::ModelCard => 0.68,
                        };
                        let top_h = (scroll_budget * top_ratio).max(68.0);
                        let local_h = (scroll_budget - top_h).max(52.0);

                        if self.hf_right_view == HfRightView::ModelCard {
                            self.render_hf_model_card_pane(ui, sel_repo.as_deref(), card.as_ref(), top_h, "inline_card");
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("hf_files_scroll")
                                .auto_shrink([false, false])
                                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                                .max_height(top_h)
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
                        }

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

    fn render_hf_model_card_meta_strip(&mut self, ui: &mut egui::Ui, card: &HfModelCard) {
        let meta = &card.meta;
        let has_any = meta.base_model.is_some()
            || meta.license.is_some()
            || meta.quantized_by.is_some()
            || meta.last_modified.is_some()
            || meta.gated;

        egui::Frame::new()
            .fill(BASALT_950)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .corner_radius(CornerRadius::same(4))
            .stroke(Stroke::new(1.0_f32, LINE_SOFT))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.set_width(ui.available_width());
                    if meta.gated {
                        ui.label(
                            RichText::new("GATED")
                                .monospace()
                                .size(10.0)
                                .strong()
                                .color(WARN),
                        )
                        .on_hover_text("Requires accepting terms on Hugging Face and setting an HF Token in Settings -> Prefs & Backups");
                    }
                    if let Some(ref base) = meta.base_model {
                        ui.label(RichText::new("Base:").monospace().size(10.5).color(FG_3));
                        if base.contains('/') {
                            let base_url = hf_repo_url(base);
                            if ui
                                .link(RichText::new(base).monospace().size(10.5).color(GLASS))
                                .on_hover_text(format!("Open base model {base_url}"))
                                .clicked()
                            {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(base_url));
                            }
                        } else {
                            ui.label(RichText::new(base).monospace().size(10.5).color(FG_2));
                        }
                    }
                    if let Some(ref lic) = meta.license {
                        ui.label(RichText::new(format!("· {lic}")).monospace().size(10.5).color(FG_2));
                    }
                    if let Some(ref qby) = meta.quantized_by {
                        ui.label(RichText::new(format!("· by {qby}")).monospace().size(10.5).color(FG_3));
                    }
                    if let Some(ref upd) = meta.last_modified {
                        ui.label(RichText::new(format!("· {upd}")).monospace().size(10.5).color(FG_3));
                    }
                    if !has_any {
                        ui.label(
                            RichText::new(format!("↓{} · ♥{}", meta.downloads, meta.likes))
                                .monospace()
                                .size(10.5)
                                .color(FG_3),
                        );
                    }
                    ui.label(RichText::new("|").monospace().size(10.0).color(LINE));
                    ui.checkbox(
                        &mut self.hf_card_show_raw,
                        RichText::new("Raw").monospace().size(10.0).color(FG_3),
                    )
                    .on_hover_text("Toggle between formatted Markdown and raw README.md source");
                });
            });
    }

    fn render_hf_model_card_pane(
        &mut self,
        ui: &mut egui::Ui,
        sel_repo: Option<&str>,
        card: Option<&HfModelCard>,
        max_h: f32,
        id_prefix: &str,
    ) {
        let Some(repo_id) = sel_repo else {
            ui.allocate_ui(Vec2::new(ui.available_width(), max_h), |ui| {
                ui.label(
                    RichText::new("Select a repository on the left to read its Hugging Face model card.")
                        .color(FG_3),
                );
            });
            return;
        };

        let mut scroll_h = max_h;
        if let Some(c) = card {
            let before_y = ui.cursor().top();
            self.render_hf_model_card_meta_strip(ui, c);
            ui.add_space(4.0);
            let used = (ui.cursor().top() - before_y).max(0.0);
            scroll_h = (max_h - used).max(48.0);
        }

        egui::ScrollArea::vertical()
            .id_salt(format!("{id_prefix}_scroll"))
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .max_height(scroll_h)
            .show(ui, |ui| {
                self.render_hf_model_card_content(ui, repo_id, card, id_prefix);
            });
    }

    fn render_hf_model_card_content(
        &mut self,
        ui: &mut egui::Ui,
        repo_id: &str,
        card: Option<&HfModelCard>,
        id_prefix: &str,
    ) {
        let Some(c) = card else {
            ui.label(RichText::new("Loading model card...").color(FG_3));
            return;
        };

        if c.readme_loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Fetching README.md from Hugging Face...").color(FG_3));
            });
            return;
        }

        if let Some(ref err) = c.readme_error {
            ui.label(RichText::new(format!("Could not load model card: {err}")).monospace().size(11.0).color(ERR));
            let repo_url = hf_repo_url(repo_id);
            if ui
                .link(RichText::new(format!("View directly on Hugging Face: {repo_url} ↗")).monospace().size(11.0).color(GLASS))
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(repo_url));
            }
            return;
        }

        match c.readme_markdown.as_deref() {
            Some(md) if !md.trim().is_empty() => {
                if self.hf_card_show_raw {
                    let mut raw_slice: &str = md;
                    ui.add(
                        egui::TextEdit::multiline(&mut raw_slice)
                            .font(egui::FontId::monospace(11.0))
                            .desired_width(ui.available_width()),
                    );
                } else {
                    render_markdown(ui, md, repo_id, id_prefix, &mut self.hf_card_copied_code);
                }
            }
            _ => {
                ui.label(RichText::new("This repository does not publish a README.md model card.").color(FG_3));
                let repo_url = hf_repo_url(repo_id);
                if ui
                    .link(RichText::new("Open repository on Hugging Face ↗").monospace().size(11.0).color(GLASS))
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(repo_url));
                }
            }
        }
    }

    fn render_hf_card_popout_window(&mut self, ctx: &egui::Context) {
        if !self.hf_card_popout_open {
            return;
        }
        let sel_repo = self.hf.selected_repo.lock().unwrap().clone();
        let Some(repo_id) = sel_repo else {
            self.hf_card_popout_open = false;
            return;
        };
        let card = self.hf.repo_card.lock().unwrap().clone();
        let repo_url = hf_repo_url(&repo_id);

        let mut open = self.hf_card_popout_open;
        egui::Window::new(format!("Model Card · {repo_id}"))
            .id(egui::Id::new("hf_model_card_popout_win"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size([760.0, 560.0])
            .min_size([420.0, 300.0])
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(BASALT_900)
                    .stroke(Stroke::new(1.0_f32, LINE)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&repo_id).monospace().size(12.0).strong().color(FG));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .link(RichText::new("Open on Hugging Face ↗").monospace().size(11.5).color(ACCENT))
                            .on_hover_text(&repo_url)
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(repo_url.clone()));
                        }
                        if ui
                            .small_button(RichText::new("Copy URL").monospace().size(10.5).color(FG_2))
                            .clicked()
                        {
                            ctx.copy_text(repo_url.clone());
                            self.notify("Copied Hugging Face repository URL.", OK);
                        }
                    });
                });
                ui.add_space(4.0);

                if let Some(ref c) = card {
                    self.render_hf_model_card_meta_strip(ui, c);
                    ui.add_space(6.0);
                }

                let avail_h = ui.available_height().max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt("hf_popout_card_scroll")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .max_height(avail_h)
                    .show(ui, |ui| {
                        self.render_hf_model_card_content(ui, &repo_id, card.as_ref(), "popout_card");
                    });
            });
        self.hf_card_popout_open = open;
    }

}
