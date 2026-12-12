use crate::prereqs::{
    self, launch_install_in_visible_console, PrereqReport, PrereqScope, PrereqStatus,
};
use crate::theme::{accent_button, ACCENT, BASALT_900, ERR, FG, FG_2, FG_3, GLASS, LINE, OK, WARN};
use crate::{BasaltUiApp, Tab};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use std::sync::atomic::Ordering;

impl BasaltUiApp {
    pub(crate) fn render_prereq_startup_banner(&mut self, ui: &mut egui::Ui) {
        if self.prereq_banner_dismissed {
            return;
        }
        let rep = self.prereqs.report.lock().unwrap().clone();
        if !rep.scanned {
            return;
        }
        let missing_build = rep.missing_build();
        let missing_conv = rep.missing_convert();
        if missing_build.is_empty() && missing_conv.is_empty() {
            return;
        }

        let mut names: Vec<&str> = missing_build
            .iter()
            .chain(missing_conv.iter())
            .map(|i| i.name)
            .collect();
        names.dedup();

        egui::Frame::new()
            .fill(Color32::from_rgb(0x23, 0x1B, 0x10))
            .stroke(Stroke::new(1.0_f32, WARN))
            .inner_margin(egui::Margin::symmetric(18, 6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Prerequisites missing ({} · {}): {}",
                            rep.os.label(),
                            rep.pkg_mgr.short_name(),
                            names.join(", ")
                        ))
                        .monospace()
                        .size(11.5)
                        .strong()
                        .color(WARN),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Dismiss").clicked() {
                            self.prereq_banner_dismissed = true;
                        }
                        if accent_button(ui, "Review & Install", ACCENT).clicked() {
                            self.active_tab = Tab::BuildGit;
                            self.prereq_panel_expanded = true;
                        }
                    });
                });
            });
    }

    pub(crate) fn render_prereqs_card(&mut self, ui: &mut egui::Ui) {
        let rep: PrereqReport = self.prereqs.report.lock().unwrap().clone();
        let checking = self.prereqs.checking.load(Ordering::SeqCst);
        let missing_n = rep.total_missing_required();
        let expanded = self.prereq_panel_expanded || missing_n > 0;

        let border = if !rep.scanned {
            LINE
        } else if missing_n > 0 {
            WARN
        } else {
            LINE
        };

        let mut cmd_to_run: Option<(String, String)> = None;
        let mut cmd_to_copy: Option<String> = None;
        let mut trigger_recheck = false;

        egui::Frame::new()
            .fill(BASALT_900)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("PREREQUISITES · SOURCE BUILD & MODEL CONVERSION")
                            .monospace()
                            .size(11.5)
                            .strong()
                            .color(FG_2),
                    );
                    if checking {
                        ui.spinner();
                        ui.label(RichText::new("Checking...").monospace().size(11.0).color(FG_3));
                    } else if rep.scanned {
                        let (badge_txt, badge_col) = if missing_n == 0 {
                            (
                                format!(
                                    "ALL READY (Build + Convert) · {} ({})",
                                    rep.os.label(),
                                    rep.pkg_mgr.label()
                                ),
                                OK,
                            )
                        } else {
                            let b_tag = if rep.build_ready() { "Build OK" } else { "Build missing" };
                            let c_tag = if rep.convert_ready() { "Convert OK" } else { "Convert missing" };
                            (
                                format!(
                                    "{missing_n} MISSING ({b_tag} · {c_tag}) · {} ({})",
                                    rep.os.label(),
                                    rep.pkg_mgr.label()
                                ),
                                WARN,
                            )
                        };
                        ui.label(RichText::new(badge_txt).monospace().size(11.0).strong().color(badge_col));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let toggle_lbl = if expanded { "Hide Details" } else { "Show Details" };
                        if missing_n == 0 && ui.small_button(toggle_lbl).clicked() {
                            self.prereq_panel_expanded = !self.prereq_panel_expanded;
                        }
                        if ui.small_button("Re-check").clicked() {
                            trigger_recheck = true;
                        }
                        if missing_n > 0 {
                            if let Some(all_cmd) = rep.combined_install_command(None) {
                                let lbl = format!("Install All Missing ({})", rep.pkg_mgr.short_name());
                                if accent_button(ui, &lbl, ACCENT).clicked() {
                                    cmd_to_run = Some((all_cmd, "Basalt Prerequisites Installer".into()));
                                }
                            }
                        }
                    });
                });

                if expanded && rep.scanned {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "Package manager: {}  ·  Install buttons open a visible console window so you keep full control.",
                            rep.pkg_mgr_detail
                        ))
                        .monospace()
                        .size(10.5)
                        .color(FG_3),
                    );
                    ui.add_space(4.0);

                    for scope in [PrereqScope::Build, PrereqScope::Convert] {
                        ui.label(
                            RichText::new(scope.label().to_ascii_uppercase())
                                .monospace()
                                .size(10.5)
                                .strong()
                                .color(GLASS),
                        );
                        egui::Grid::new(format!("prereq_grid_{:?}", scope))
                            .num_columns(4)
                            .spacing([10.0, 4.0])
                            .show(ui, |ui| {
                                for item in rep.items.iter().filter(|i| i.scope == scope) {
                                    let (tag, col) = match item.status {
                                        PrereqStatus::Ok => ("[OK]", OK),
                                        PrereqStatus::Missing => ("[MISSING]", ERR),
                                        PrereqStatus::Outdated => ("[OUTDATED]", WARN),
                                        PrereqStatus::OptionalMissing => ("[OPTIONAL]", FG_3),
                                        PrereqStatus::NotApplicable => ("[N/A]", FG_3),
                                    };
                                    ui.label(RichText::new(tag).monospace().size(11.0).strong().color(col));
                                    let name_resp = ui.label(
                                        RichText::new(item.name)
                                            .monospace()
                                            .size(11.5)
                                            .color(if item.needs_attention() { FG } else { FG_2 }),
                                    );
                                    if let Some(ref note) = item.install_note {
                                        name_resp.on_hover_text(note);
                                    }
                                    ui.label(
                                        RichText::new(&item.detail)
                                            .monospace()
                                            .size(10.5)
                                            .color(FG_3),
                                    );
                                    ui.horizontal(|ui| {
                                        if let Some(ref cmd) = item.install_cmd {
                                            if item.needs_attention()
                                                || item.status == PrereqStatus::OptionalMissing
                                            {
                                                let btn_lbl = if item.is_venv_setup {
                                                    if item.id == "torch_cuda" {
                                                        "Install torch CUDA"
                                                    } else {
                                                        "Setup .venv"
                                                    }
                                                } else {
                                                    match rep.pkg_mgr {
                                                        prereqs::PackageManager::Winget => "Install (winget)",
                                                        prereqs::PackageManager::Brew => "Install (brew)",
                                                        prereqs::PackageManager::None => "Install",
                                                        _ => "Install (pkg)",
                                                    }
                                                };
                                                let btn = if item.needs_attention() {
                                                    accent_button(ui, btn_lbl, ACCENT)
                                                } else {
                                                    ui.small_button(btn_lbl)
                                                };
                                                if btn.on_hover_text(cmd).clicked() {
                                                    cmd_to_run = Some((
                                                        cmd.clone(),
                                                        format!("Install {}", item.name),
                                                    ));
                                                }
                                                if ui.small_button("Copy").on_hover_text(cmd).clicked() {
                                                    cmd_to_copy = Some(cmd.clone());
                                                }
                                            }
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                        ui.add_space(4.0);
                    }
                }
            });

        if trigger_recheck {
            self.prereqs.refresh(self.root_path());
            self.proc_mgr.refresh_git_and_toolchain(self.root_path(), false);
            self.notify("Re-checking build & conversion prerequisites...", FG_2);
        }
        if let Some((cmd, title)) = cmd_to_run {
            match launch_install_in_visible_console(&cmd, &title) {
                Ok(()) => self.notify(
                    format!("Opened console for '{title}'. Click Re-check once finished."),
                    OK,
                ),
                Err(e) => self.notify(e, ERR),
            }
        }
        if let Some(cmd) = cmd_to_copy {
            ui.ctx().copy_text(cmd);
            self.notify("Copied install command to clipboard.", OK);
        }
    }

}
