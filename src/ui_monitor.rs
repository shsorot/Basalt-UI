use crate::api::TelemetryState;
use crate::config_mgr::{save_prefs, OFFICIAL_BASALT_REPO};
use crate::theme::{
    accent_button, draw_bar4, ACCENT, BASALT_700, ERR, FG, FG_2, FG_3, LINE_SOFT, OK, T_VRAM,
    WARN,
};
use crate::{glass_or_cpu, BasaltUiApp};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use std::sync::atomic::Ordering;

impl BasaltUiApp {
    pub(crate) fn render_monitor_tab(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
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

    pub(crate) fn render_logs_tab(&mut self, ui: &mut egui::Ui, snap: &TelemetryState) {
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


    pub(crate) fn render_build_git_tab(&mut self, ui: &mut egui::Ui) {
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
                        .hint_text("Path to Basalt folder")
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
        self.render_prereqs_card(ui);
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

}
