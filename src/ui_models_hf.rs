use crate::config_mgr::{
    arch_build_warning, arch_supports_max_running, arch_supports_ple_io, arch_valid_kv_choices,
    install_model_into_config, model_entry_matches, save_prefs, UninstallPlan, INSTALL_DEDICATED_KEYS,
};
use crate::hf::{hf_repo_url, HfModelCard, LocalPack};
use crate::markdown::render_markdown;
use crate::model_probe::engine_args;
use crate::process::list_basalt_os_processes;
use crate::schema::{SettingScope, SettingSpec};
use crate::theme::{
    accent_button, draw_bar4, ACCENT, ACCENT_LINE, BASALT_800, BASALT_900, BASALT_950, ERR, FG,
    FG_2, FG_3, GLASS, LINE, LINE_SOFT, OK, WARN,
};
use crate::ui_settings::{kind_of_value, render_dynamic_setting_row, render_model_check, row_note, DynamicTarget};
use crate::{BasaltUiApp, HfRightView, Tab};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke, Vec2};
use serde_json::{json, Map, Value};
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
        self.render_uninstall_dialog(ui.ctx());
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
        let root = self.root_path();
        let models_dir = root.join("models");
        let token_opt = if self.prefs.hf_token.trim().is_empty() {
            None
        } else {
            Some(self.prefs.hf_token.clone())
        };
        let configured = self.config_value.as_ref()
            .and_then(|v| v.get("models"))
            .and_then(|v| v.as_array());
        let locals: Vec<_> = self.local_models.iter().map(|pack| {
            let in_config = configured.is_some_and(|models| {
                models.iter().any(|m| model_entry_matches(&root, m, &pack.name))
            });
            (pack.clone(), in_config)
        }).collect();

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
                        let install_arch = self
                            .install_pack_meta
                            .as_ref()
                            .map(|m| m.arch.as_str());
                        let install_build_warn = install_arch.and_then(|a| {
                            arch_build_warning(a, self.compiled_models.as_deref(), &self.source_builtin_models)
                        });
                        let warn_extra = if install_build_warn.is_some() { 34.0 } else { 0.0 };
                        // check line + "More options" toggle, plus the options list when it is open
                        let more_extra = 46.0 + if self.install_more_open { 214.0 } else { 0.0 };
                        let install_reserve = if !install_open {
                            0.0
                        } else if inner_w < 540.0 {
                            152.0 + warn_extra + more_extra
                        } else {
                            122.0 + warn_extra + more_extra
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
                                        let msg = if inspecting {
                                            "Checking repository..."
                                        } else if sel_repo.is_some() {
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
                                        let local = locals.iter().find(|(pack, _)| pack.name == leaf);
                                        let already = models_dir.join(&leaf).is_file();
                                        ui.horizontal(|ui| {
                                            ui.set_width(ui.available_width());
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if let Some((LocalPack { meta: Err(error), .. }, _)) = local {
                                                    if ui.small_button(RichText::new("Pack error").color(ERR)).on_hover_text(error).clicked() {
                                                        self.notify(format!("{leaf}: {error}"), ERR);
                                                    }
                                                } else if already {
                                                    let label = if matches!(local, Some((_, true))) { "Edit" } else { "Install to Config" };
                                                    if ui.small_button(label).clicked() {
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

                        let unconfigured_n = locals.iter().filter(|(_, in_config)| !in_config).count();

                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("LOCAL MODELS & QUICK INSTALL ({})", locals.len()))
                                    .monospace()
                                    .size(11.5)
                                    .strong()
                                    .color(FG_2),
                            );
                            if unconfigured_n > 0 {
                                ui.label(
                                    RichText::new(format!("· {unconfigured_n} not in basalt_config.json"))
                                        .monospace()
                                        .size(10.5)
                                        .color(WARN),
                                );
                            }
                        });

                        let blocked = self.uninstall_blocker();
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
                                for (pack, in_config) in &locals {
                                    self.render_local_pack(ui, pack, *in_config, blocked);
                                }
                            });

                        if install_open {
                            ui.separator();
                            let install_arch_owned = self
                                .install_pack_meta
                                .as_ref()
                                .map(|m| m.arch.clone());
                            let install_arch_ref = install_arch_owned.as_deref();
                            let has_vision = self
                                .install_pack_meta
                                .as_ref()
                                .map(|m| m.has_vision)
                                .unwrap_or(false);
                            let editing = locals.iter().any(|(p, configured)| *configured && p.name == self.install_filename);
                            let action = if editing { "Edit" } else { "Install" };

                            // The entry as it would be saved: the existing entry, "More options" edits, then the form fields.
                            let schema = self.schema_mgr.state.lock().unwrap().clone();
                            let root = self.root_path();
                            let cfg = self.config_value.as_ref();
                            let shared: Map<String, Value> = cfg
                                .and_then(|v| v.get("engine"))
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            let existing_entry: Map<String, Value> = cfg
                                .and_then(|v| v.get("models"))
                                .and_then(Value::as_array)
                                .and_then(|arr| arr.iter().find(|e| model_entry_matches(&root, e, &self.install_filename)))
                                .and_then(Value::as_object)
                                .cloned()
                                .unwrap_or_default();
                            let mut extra_view: Map<String, Value> = existing_entry
                                .iter()
                                .filter(|(k, _)| !INSTALL_DEDICATED_KEYS.contains(&k.as_str()) && !self.install_removed.contains(*k))
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect();
                            for (k, v) in &self.install_extra {
                                extra_view.insert(k.clone(), v.clone());
                            }
                            let mut probe_entry = extra_view.clone();
                            probe_entry.insert("max-context".into(), json!(self.install_max_ctx));
                            if arch_supports_max_running(install_arch_ref) && self.install_max_running > 0 {
                                probe_entry.insert("max-running".into(), json!(self.install_max_running));
                            }
                            if !self.install_kv.is_empty() {
                                probe_entry.insert("kv".into(), json!(self.install_kv));
                            }
                            if arch_supports_ple_io(install_arch_ref) && !self.install_ple_io.is_empty() {
                                probe_entry.insert("ple-io".into(), json!(self.install_ple_io));
                            }
                            if self.install_ram_budget_gib > 0 {
                                probe_entry.insert("resident-budget-gib".into(), json!(self.install_ram_budget_gib));
                            }
                            let pack_rel = format!("models/{}", self.install_filename);
                            let args = engine_args(&schema, &shared, &probe_entry);
                            let (report, checking) = self.probe_mgr.request(ui.ctx(), &root, &pack_rel, &args);

                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{action}: {}", self.install_filename))
                                            .monospace()
                                            .size(11.5)
                                            .color(ACCENT),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&self.install_filename);
                                if let Some(a) = install_arch_ref {
                                    let vis_lbl = if has_vision { "vision" } else { "text-only" };
                                    ui.label(
                                        RichText::new(format!("[{a} · {vis_lbl}]"))
                                            .monospace()
                                            .size(10.5)
                                            .color(GLASS),
                                    );
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("x").on_hover_text("Close install panel").clicked() {
                                        self.install_filename.clear();
                                        self.install_pack_meta = None;
                                    }
                                });
                            });

                            if let Some((tag, tip)) = install_build_warn {
                                ui.horizontal_wrapped(|ui| {
                                    let col = if tag == "PULL+BUILD" { ERR } else { WARN };
                                    ui.label(RichText::new(format!("⚠ {tip}")).size(10.5).color(col));
                                    if ui.small_button("Set -DBASALT_MODELS=all & Open Build Tab").clicked() {
                                        self.prefs.build_models = "all".to_string();
                                        save_prefs(&self.prefs);
                                        self.active_tab = Tab::BuildGit;
                                        self.notify("Set -DBASALT_MODELS=all — click Pull & Build in Build & Git.", OK);
                                    }
                                });
                            }
                            render_model_check(ui, install_arch_ref, report.as_ref(), checking, self.server_up());

                            ui.horizontal_wrapped(|ui| {
                                ui.label("Alias:");
                                ui.add(egui::TextEdit::singleline(&mut self.install_alias).desired_width(170.0));
                                ui.label("Ctx:");
                                ui.add(
                                    egui::DragValue::new(&mut self.install_max_ctx)
                                        .speed(8192)
                                        .range(8192..=1_048_576),
                                );
                                if arch_supports_max_running(install_arch_ref) {
                                    ui.label("Slots:");
                                    ui.add(egui::DragValue::new(&mut self.install_max_running).range(1..=64));
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                let kv_choices: Vec<String> = match report.as_ref().filter(|r| !r.kv_supported.is_empty()) {
                                    Some(r) => r.kv_supported.clone(),
                                    None => arch_valid_kv_choices(install_arch_ref).iter().map(|s| s.to_string()).collect(),
                                };
                                if !kv_choices.is_empty() {
                                    if !kv_choices.contains(&self.install_kv) {
                                        self.install_kv = kv_choices[0].clone();
                                    }
                                    ui.label("KV:");
                                    egui::ComboBox::from_id_salt("inst_kv")
                                        .selected_text(&self.install_kv)
                                        .width(68.0)
                                        .show_ui(ui, |ui| {
                                            for k in &kv_choices {
                                                ui.selectable_value(&mut self.install_kv, k.clone(), k);
                                            }
                                        });
                                }
                                if arch_supports_ple_io(install_arch_ref) {
                                    ui.label("PLE:");
                                    egui::ComboBox::from_id_salt("inst_ple")
                                        .selected_text(&self.install_ple_io)
                                        .width(68.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut self.install_ple_io, "direct".into(), "direct");
                                            ui.selectable_value(&mut self.install_ple_io, "ram".into(), "ram");
                                        });
                                }
                                ui.label("RAM GiB (0=auto):");
                                ui.add(egui::DragValue::new(&mut self.install_ram_budget_gib).range(0..=128));
                                let save_label = if editing { "Save changes" } else { "Add to basalt_config.json" };
                                if accent_button(ui, save_label, OK).clicked() {
                                    if self.config_dirty {
                                        self.notify("Save or reload your Settings changes before editing models.", WARN);
                                        return;
                                    }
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
                                        &self.install_extra,
                                        &self.install_removed,
                                    ) {
                                        Ok(new_json) => {
                                            self.install_extra.clear();
                                            self.install_removed.clear();
                                            self.load_editor_text(new_json);
                                            self.refresh_local_files();
                                            self.notify(
                                                format!(
                                                    "Saved '{}' in basalt_config.json (auto-backup created). Restart Basalt to load.",
                                                    self.install_alias
                                                ),
                                                OK,
                                            );
                                        }
                                        Err(e) => self.notify(e, ERR),
                                    }
                                }
                            });
                            self.render_install_more_options(ui, &schema, install_arch_ref, &extra_view, &shared, report.as_ref());
                        }
                    });
            },
        );
    }

    /// "More options": every other option the engine build lists for this model, edited with
    /// the same rows as Settings → Models and saved by the form's save button.
    fn render_install_more_options(
        &mut self,
        ui: &mut egui::Ui,
        schema: &crate::schema::DiscoveredSchema,
        arch: Option<&str>,
        extra_view: &Map<String, Value>,
        shared: &Map<String, Value>,
        report: Option<&crate::model_probe::PackReport>,
    ) {
        let show_other = self.settings_show_other_models || !schema.has_flag_table;
        let needle = self.install_more_search.trim().to_ascii_lowercase();
        let mut specs: Vec<SettingSpec> = schema
            .settings
            .iter()
            .filter(|s| s.scope.applies_to_model() && !INSTALL_DEDICATED_KEYS.contains(&s.key.as_str()))
            .filter(|s| {
                let set = extra_view.contains_key(&s.key);
                if s.advanced && !self.settings_show_advanced && !set && needle.is_empty() {
                    return false;
                }
                if let (Some(a), false) = (arch, show_other) {
                    if !set && !s.applies_to_arch(a) {
                        return false;
                    }
                }
                needle.is_empty()
                    || s.key.to_ascii_lowercase().contains(&needle)
                    || s.help.to_ascii_lowercase().contains(&needle)
            })
            .cloned()
            .collect();
        for (k, v) in extra_view {
            if !schema.settings.iter().any(|s| &s.key == k) && (needle.is_empty() || k.contains(&needle)) {
                specs.push(SettingSpec {
                    help: "Present in basalt_config.json (not listed by current binary schema).".into(),
                    ..SettingSpec::new(k.clone(), SettingScope::ModelOrEngine, kind_of_value(v), "Custom / Fork Keys")
                });
            }
        }
        specs.sort_by(|a, b| extra_view.contains_key(&b.key).cmp(&extra_view.contains_key(&a.key)).then(a.key.cmp(&b.key)));

        let n_set = extra_view.len();
        let n_bad = specs
            .iter()
            .filter(|s| extra_view.contains_key(&s.key))
            .filter(|s| row_note(s, true, arch, report).is_some_and(|(_, c)| c == ERR || c == WARN))
            .count();
        ui.horizontal_wrapped(|ui| {
            let arrow = if self.install_more_open { "▾" } else { "▸" };
            let mut lbl = RichText::new(format!("{arrow} More options for {} ({n_set} set)", arch.unwrap_or("this model")))
                .monospace()
                .size(11.0);
            if n_bad > 0 {
                lbl = lbl.color(WARN);
            }
            if ui
                .small_button(lbl)
                .on_hover_text("Every option the installed engine lists for this model, filtered with Basalt's flag table. Saved with the button above.")
                .clicked()
            {
                self.install_more_open = !self.install_more_open;
            }
            if n_bad > 0 {
                ui.label(RichText::new(format!("{n_bad} need attention")).size(10.5).color(WARN));
            }
            if self.install_more_open {
                ui.add(
                    egui::TextEdit::singleline(&mut self.install_more_search)
                        .hint_text("search options…")
                        .desired_width(150.0),
                );
                ui.checkbox(&mut self.settings_show_advanced, "advanced");
                ui.checkbox(&mut self.settings_show_other_models, "other models");
            }
            if !self.install_extra.is_empty() || !self.install_removed.is_empty() {
                ui.label(RichText::new("unsaved").size(10.5).color(ACCENT));
            }
        });
        if !self.install_more_open {
            return;
        }

        let mut pending_set: Vec<(String, Value)> = Vec::new();
        let mut pending_unset: Vec<String> = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("inst_more_opts")
            .max_height(196.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if specs.is_empty() {
                    ui.label(RichText::new("No options match.").color(FG_3));
                }
                for spec in &specs {
                    let cur = extra_view.get(&spec.key);
                    let inherited = if cur.is_none() { shared.get(&spec.key) } else { None };
                    render_dynamic_setting_row(
                        ui,
                        spec,
                        cur,
                        inherited,
                        DynamicTarget::ModelOverride,
                        row_note(spec, cur.is_some(), arch, report),
                        &mut pending_set,
                        &mut pending_unset,
                    );
                }
            });
        for (k, v) in pending_set {
            self.install_removed.remove(&k);
            self.install_extra.insert(k, v);
        }
        for k in pending_unset {
            self.install_extra.remove(&k);
            self.install_removed.insert(k);
        }
    }

    fn render_local_pack(
        &mut self,
        ui: &mut egui::Ui,
        pack: &LocalPack,
        in_config: bool,
        blocked: Option<&str>,
    ) {
        let compact = ui.available_width() < 540.0;
        let show_name = |ui: &mut egui::Ui| {
            let mut tip = pack.path.display().to_string();
            match &pack.meta {
                Ok(meta) => {
                    let vision = if meta.has_vision { "vision" } else { "text-only" };
                    if let Some(name) = &meta.name {
                        tip.push_str(&format!("\n{name}"));
                    }
                    tip.push_str(&format!("\n{} · {vision}", meta.arch));
                    if let Some(ctx) = meta.native_ctx {
                        tip.push_str(&format!(" · {ctx} tokens"));
                    }
                }
                Err(error) => tip.push_str(&format!("\n{error}")),
            }
            let label = RichText::new(&pack.name).monospace().size(11.0).color(if in_config { FG_2 } else { FG });
            ui.add(egui::Label::new(label).truncate()).on_hover_text(tip);
        };
        if compact {
            show_name(ui);
        }
        ui.horizontal(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(blocked.is_none(), egui::Button::new(RichText::new("Uninstall").color(ERR)).small())
                    .on_hover_text("Review removal from disk and basalt_config.json")
                    .on_disabled_hover_text(blocked.unwrap_or_default())
                    .clicked()
                {
                    match UninstallPlan::prepare(&self.root_path(), &pack.name) {
                        Ok(plan) => self.pending_uninstall = Some(plan),
                        Err(e) => self.notify(e, ERR),
                    }
                }
                match &pack.meta {
                    Err(error) => {
                        if ui.small_button(RichText::new("Pack error").color(ERR)).on_hover_text(error).clicked() {
                            self.notify(format!("{}: {error}", pack.name), ERR);
                        }
                    }
                    Ok(meta) => {
                        let action = if in_config { "Edit" } else { "Install" };
                        if ui.small_button(RichText::new(action).color(if in_config { FG } else { ACCENT })).clicked() {
                            self.prefill_install_form(&pack.name, pack.size_bytes);
                        }
                        if let Some((tag, tip)) = arch_build_warning(
                            &meta.arch, self.compiled_models.as_deref(), &self.source_builtin_models,
                        ) {
                            let color = if tag == "PULL+BUILD" { ERR } else { WARN };
                            ui.label(RichText::new(tag).monospace().size(10.0).strong().color(color)).on_hover_text(tip);
                        }
                    }
                }
                let gib = pack.size_bytes as f64 / 1024_f64.powi(3);
                ui.label(RichText::new(format!("{gib:.2} GiB")).monospace().size(11.0).color(FG_3));
                let (status, color) = if in_config { ("IN CONFIG", OK) } else { ("NOT IN CONFIG", WARN) };
                ui.label(RichText::new(status).monospace().size(10.0).color(color))
                    .on_hover_text("Registration in basalt_config.json is separate from pack compatibility.");
                if !compact {
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), show_name);
                }
            });
        });
    }

    fn uninstall_blocker(&self) -> Option<&'static str> {
        let busy = {
            let state = self.telemetry.lock().unwrap();
            state.online || state.action_busy
        };
        if busy
            || self.proc_mgr.managed_running.load(Ordering::SeqCst)
            || self.proc_mgr.attached_pid.load(Ordering::SeqCst) != 0
            || !self.proc_mgr.detected_instances.lock().unwrap().is_empty()
        {
            return Some("Stop Basalt before uninstalling a model.");
        }
        if self.config_dirty {
            return Some("Save or reload your Settings changes before uninstalling.");
        }
        if self.hf.download.lock().unwrap().active || self.converter.running.load(Ordering::SeqCst) {
            return Some("Wait for downloads and conversions to finish before uninstalling.");
        }
        None
    }

    fn render_uninstall_dialog(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.pending_uninstall.take() else { return };
        let blocked = self.uninstall_blocker();
        let dialog = egui::Modal::new(egui::Id::new("uninstall_local_pack")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Uninstall model?");
            ui.label(format!("Permanently delete this file ({:.2} GiB):", plan.size_bytes as f64 / 1024_f64.powi(3)));
            ui.add(egui::Label::new(RichText::new(plan.path.display().to_string()).monospace()).wrap());
            if plan.aliases.is_empty() {
                ui.label("This download is not registered. No configuration will change.");
            } else {
                ui.label("Also remove these entries from basalt_config.json:");
                egui::ScrollArea::vertical().max_height(100.0).show(ui, |ui| {
                    for alias in &plan.aliases {
                        ui.add(egui::Label::new(RichText::new(alias).monospace()).wrap());
                    }
                });
                ui.label("The configuration will be backed up first. Editor settings and caches will not change.");
            }
            ui.label(RichText::new("The model file itself will not be backed up.").color(WARN));
            if let Some(reason) = blocked {
                ui.label(RichText::new(reason).color(ERR));
            }
            ui.separator();
            ui.horizontal(|ui| {
                let cancel = ui.button("Cancel").clicked();
                let confirm = ui.add_enabled_ui(blocked.is_none(), |ui| {
                    accent_button(ui, "Uninstall permanently", ERR).clicked()
                }).inner;
                (cancel, confirm)
            }).inner
        });
        let (cancel, confirm) = dialog.inner;
        if cancel || dialog.should_close() {
            return;
        }
        if !confirm {
            self.pending_uninstall = Some(plan);
            return;
        }
        if let Some(reason) = self.uninstall_blocker() {
            self.notify(reason, ERR);
            return;
        }
        // A new instance can start between the scanner's last poll and confirmation.
        if !list_basalt_os_processes().is_empty() {
            self.notify("Stop Basalt before uninstalling a model.", ERR);
            return;
        }
        if let Err(e) = plan.execute(&self.root_path()) {
            self.refresh_local_files();
            self.notify(e, ERR);
            return;
        }
        if self.root_path().join("models").join(&self.install_filename) == plan.path {
            self.install_filename.clear();
            self.install_pack_meta = None;
        }
        {
            let mut download = self.hf.download.lock().unwrap();
            if download.finished_path.as_ref() == Some(&plan.path) {
                *download = Default::default();
            }
            let mut output = self.converter.finished_output.lock().unwrap();
            if output.as_ref() == Some(&plan.path) {
                *output = None;
            }
        }
        for selection in [&mut self.conv_req.utility_pack, &mut self.conv_req.sections_from] {
            if Path::new(selection.as_str()) == plan.path {
                selection.clear();
            }
        }
        {
            let mut state = self.telemetry.lock().unwrap();
            if state.action_model.as_ref().is_some_and(|model| plan.aliases.contains(model)) {
                state.action_message = None;
                state.action_model = None;
                state.action_is_error = false;
                state.action_updated_at = None;
            }
        }
        if let Some(config) = plan.config_after_removal() {
            self.selected_model_idx = 0;
            self.load_editor_text(config.to_owned());
        }
        self.refresh_local_files();
        let note = if plan.aliases.is_empty() {
            "Configuration unchanged."
        } else {
            "Configuration backed up and updated. Re-sync editors if needed."
        };
        self.notify(format!("Uninstalled {}. {note}", plan.path.display()), OK);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_waits_for_server_shutdown_even_between_telemetry_polls() {
        let mut app = BasaltUiApp::with_prefs(Default::default());
        assert!(app.uninstall_blocker().is_none());
        app.proc_mgr.managed_running.store(true, Ordering::SeqCst);
        assert!(app.uninstall_blocker().is_some());
        app.proc_mgr.managed_running.store(false, Ordering::SeqCst);
        app.proc_mgr.attached_pid.store(42, Ordering::SeqCst);
        assert!(app.uninstall_blocker().is_some());
        app.proc_mgr.attached_pid.store(0, Ordering::SeqCst);
        app.telemetry.lock().unwrap().online = true;
        assert!(app.uninstall_blocker().is_some());
        app.telemetry.lock().unwrap().online = false;
        app.config_dirty = true;
        assert!(app.uninstall_blocker().is_some());
        app.config_dirty = false;
        assert!(app.uninstall_blocker().is_none());
    }
}
