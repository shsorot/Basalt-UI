#![allow(dead_code)]
use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};
use std::f32::consts::PI;

// Exact Basalt web UI palette (from serve/web/app.css)
pub const BASALT_950: Color32 = Color32::from_rgb(0x0E, 0x11, 0x14); // --bg
pub const BASALT_900: Color32 = Color32::from_rgb(0x15, 0x1A, 0x1F); // --surface
pub const BASALT_800: Color32 = Color32::from_rgb(0x1D, 0x24, 0x2B);
pub const BASALT_700: Color32 = Color32::from_rgb(0x2A, 0x33, 0x3C); // --raised
pub const BASALT_500: Color32 = Color32::from_rgb(0x56, 0x61, 0x6C);

pub const LINE: Color32 = Color32::from_rgb(0x26, 0x2E, 0x36);
pub const LINE_SOFT: Color32 = Color32::from_rgb(0x1C, 0x23, 0x29);

pub const FG: Color32 = Color32::from_rgb(0xE9, 0xEC, 0xEE);
pub const FG_2: Color32 = Color32::from_rgb(0xA7, 0xB0, 0xB8);
pub const FG_3: Color32 = Color32::from_rgb(0x7E, 0x89, 0x93);

pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x3D);
pub const ACCENT_LINE: Color32 = Color32::from_rgba_premultiplied(0x73, 0x37, 0x1B, 0xB5);
pub const EMBER: Color32 = Color32::from_rgb(0xF2, 0x66, 0x2B);
pub const EMBER_HOT: Color32 = Color32::from_rgb(0xFF, 0xB5, 0x47);
pub const EMBER_DEEP: Color32 = Color32::from_rgb(0xB8, 0x40, 0x1A);

pub const OK: Color32 = Color32::from_rgb(0xA3, 0xB8, 0x4B); // olivine
pub const WARN: Color32 = Color32::from_rgb(0xE9, 0xC3, 0x41); // sulfur
pub const ERR: Color32 = Color32::from_rgb(0xD9, 0x3A, 0x5B); // garnet
pub const GLASS: Color32 = Color32::from_rgb(0x6E, 0x9C, 0xC9);

// Expert tiers (exact match with --t-vram / --t-peer / --t-cpu / --warn)
pub const T_VRAM: Color32 = Color32::from_rgb(0xC2, 0xCA, 0xD0);
pub const T_PEER: Color32 = GLASS;
pub const T_CPU: Color32 = Color32::from_rgb(0x5E, 0x6A, 0x75);
pub const T_SSD: Color32 = WARN;

pub fn apply_basalt_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BASALT_950;
    visuals.window_fill = BASALT_900;
    visuals.extreme_bg_color = Color32::from_rgb(0x0A, 0x0C, 0x0E);
    visuals.faint_bg_color = BASALT_900;
    visuals.code_bg_color = BASALT_900;
    visuals.override_text_color = Some(FG);

    visuals.widgets.noninteractive.bg_fill = BASALT_900;
    visuals.widgets.noninteractive.weak_bg_fill = BASALT_900;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE_SOFT);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, FG_2);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = BASALT_900;
    visuals.widgets.inactive.weak_bg_fill = BASALT_800;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, FG);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = BASALT_800;
    visuals.widgets.hovered.weak_bg_fill = BASALT_700;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_LINE);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, FG);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = BASALT_700;
    visuals.widgets.active.weak_bg_fill = BASALT_700;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, FG);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(0xFF, 0x7A, 0x3D, 50);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    visuals.window_corner_radius = CornerRadius::same(8);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.0);
    style.spacing.scroll.bar_width = 7.0;
    ctx.set_style(style);
}

/// Heat-scale color matching Basalt's `HEAT` stops for live decode/prefill rates.
pub fn heat_at(t: f32) -> Color32 {
    const STOPS: &[(f32, [u8; 3])] = &[
        (0.00, [42, 51, 60]),
        (0.30, [90, 42, 30]),
        (0.48, [184, 64, 26]),
        (0.64, [242, 102, 43]),
        (0.82, [255, 181, 71]),
        (1.00, [255, 241, 214]),
    ];
    let t = t.clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = if (t1 - t0).abs() < 1e-6 { 0.0 } else { (t - t0) / (t1 - t0) };
            let lerp = |a: u8, b: u8| -> u8 { ((a as f32) + ((b as f32) - (a as f32)) * f).round() as u8 };
            return Color32::from_rgb(lerp(c0[0], c1[0]), lerp(c0[1], c1[1]), lerp(c0[2], c1[2]));
        }
    }
    EMBER_HOT
}

fn hex_points(cx: f32, cy: f32, r: f32) -> Vec<Pos2> {
    (0..6)
        .map(|k| {
            let a = PI / 3.0 * (k as f32) - PI / 2.0;
            Pos2::new(cx + a.cos() * r, cy + a.sin() * r)
        })
        .collect()
}

/// Draws Basalt's 7-hexagon volcanic mark (exact geometry from serve/web/mark.svg).
pub fn draw_basalt_mark(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    let s = size / 64.0;
    let ox = rect.left();
    let oy = rect.top();

    p.rect_filled(rect, CornerRadius::same((size * 0.22) as u8), BASALT_950);

    let ring: &[(f32, f32, Color32)] = &[
        (47.59, 32.00, Color32::from_rgb(0x2C, 0x35, 0x3E)),
        (39.79, 45.50, Color32::from_rgb(0x22, 0x2A, 0x31)),
        (24.21, 45.50, Color32::from_rgb(0x2C, 0x35, 0x3E)),
        (16.41, 32.00, Color32::from_rgb(0x22, 0x2A, 0x31)),
        (24.21, 18.50, Color32::from_rgb(0x3A, 0x45, 0x50)),
        (39.79, 18.50, Color32::from_rgb(0x2C, 0x35, 0x3E)),
        (32.00, 32.00, EMBER),
    ];
    let r = 8.1 * s;
    for &(cx, cy, col) in ring {
        let pts = hex_points(ox + cx * s, oy + cy * s, r);
        p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
    }
}

/// Draws a small pointy-top hexagon legend swatch (matching `.leg span::before`).
pub fn draw_hex_swatch(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 11.0), egui::Sense::hover());
    let pts = hex_points(rect.center().x, rect.center().y, 5.0);
    ui.painter().add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn nice_ceil(v: f32) -> f32 {
    const STEPS: &[f32] = &[
        10.0, 20.0, 50.0, 100.0, 120.0, 150.0, 200.0, 250.0, 300.0, 400.0, 500.0, 600.0, 800.0,
        1000.0, 1500.0, 2000.0, 3000.0, 4000.0, 5000.0, 8000.0, 10000.0, 16000.0, 20000.0,
    ];
    let target = v * 1.15;
    STEPS
        .iter()
        .copied()
        .find(|&s| s >= target)
        .unwrap_or_else(|| (target / 10000.0).ceil() * 10000.0)
}

/// Draws a 60-second area sparkline matching Basalt's hero `miniChart`.
pub fn draw_area_chart(
    ui: &mut egui::Ui,
    samples: &[Option<f32>],
    height: f32,
    stroke_color: Color32,
    fill_alpha: u8,
    floor_max: f32,
) {
    let avail_w = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, height), egui::Sense::hover());
    let p = ui.painter();

    let chart_rect = Rect::from_min_max(rect.min, Pos2::new((rect.right() - 34.0).max(rect.left() + 40.0), rect.bottom()));

    // Baseline
    p.line_segment(
        [Pos2::new(chart_rect.left(), chart_rect.bottom() - 1.0), Pos2::new(chart_rect.right(), chart_rect.bottom() - 1.0)],
        Stroke::new(1.0_f32, LINE),
    );

    let data_max = samples.iter().flatten().copied().fold(0.0f32, f32::max);
    let max_val = nice_ceil(data_max.max(floor_max).max(40.0));

    let tick_label = if max_val >= 1000.0 {
        format!("{:.1}k", max_val / 1000.0).replace(".0k", "k")
    } else {
        format!("{}", max_val.round() as i64)
    };
    p.text(
        Pos2::new(rect.right() - 2.0, rect.top()),
        egui::Align2::RIGHT_TOP,
        tick_label,
        FontId::monospace(10.5),
        FG_3,
    );

    if samples.len() < 2 {
        return;
    }

    let n = (samples.len() - 1) as f32;
    let map_pt = |i: usize, v: f32| -> Pos2 {
        let x = chart_rect.left() + (i as f32 / n) * chart_rect.width();
        let frac = (v / max_val).clamp(0.0, 1.0);
        let y = chart_rect.bottom() - 2.0 - frac * (chart_rect.height() - 5.0);
        Pos2::new(x, y)
    };

    let fill_col = Color32::from_rgba_unmultiplied(stroke_color.r(), stroke_color.g(), stroke_color.b(), fill_alpha);

    let mut seg: Vec<Pos2> = Vec::new();
    let flush = |seg: &mut Vec<Pos2>| {
        if seg.len() >= 2 {
            // Subtle vertical bands under polyline for area fill
            for w in seg.windows(2) {
                let quad = vec![
                    w[0],
                    w[1],
                    Pos2::new(w[1].x, chart_rect.bottom() - 1.0),
                    Pos2::new(w[0].x, chart_rect.bottom() - 1.0),
                ];
                p.add(egui::Shape::convex_polygon(quad, fill_col, Stroke::NONE));
            }
            p.add(egui::Shape::line(seg.clone(), Stroke::new(1.6_f32, stroke_color)));
        } else if seg.len() == 1 {
            p.circle_filled(seg[0], 2.0, stroke_color);
        }
        seg.clear();
    };

    for (i, s) in samples.iter().enumerate() {
        if let Some(v) = s {
            seg.push(map_pt(i, *v));
        } else {
            flush(&mut seg);
        }
    }
    flush(&mut seg);
}

#[derive(Clone, Copy)]
pub struct HexCell {
    pub tier: u8,       // 0=VRAM, 1=Peer, 2=CPU/RAM, 3=SSD, 255=off/outline
    pub opacity: f32,   // 0.25..1.0
    pub miss_edge: bool,
}

/// Draws Basalt's signature hexagonal expert map (exact layout algorithm from serve/web/app.js).
pub fn draw_hex_expert_map(ui: &mut egui::Ui, cells: &[HexCell], height: f32) {
    let w_avail = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w_avail, height), egui::Sense::hover());
    let p = ui.painter();

    let n = cells.len().max(1);
    let g = 2.0f32;
    let mut best: Option<(usize, usize, f32, f32)> = None;
    for c in 8..=64 {
        let w = w_avail / (c as f32 + 0.5) - g;
        let r = n.div_ceil(c);
        let h = w * 1.1547;
        let need = (r as f32) * (h * 0.75 + g * 0.87) + h * 0.25;
        if w > 3.2 && need <= height {
            if best.map(|b| w > b.2).unwrap_or(true) {
                best = Some((c, r, w, h));
            }
        }
    }
    let (cols, rows, w, h) = best.unwrap_or_else(|| {
        let cols = 32usize;
        let w = (w_avail / (cols as f32 + 0.5) - g).max(3.5);
        (cols, n.div_ceil(cols), w, w * 1.1547)
    });

    let sx = w + g;
    let sy = h * 0.75 + g * 0.87;
    let used_w = (cols as f32) * sx + sx * 0.5 - g;
    let used_h = (rows as f32) * sy + h * 0.25;
    let ox = rect.left() + ((w_avail - used_w) * 0.5).max(0.0);
    let oy = rect.top() + ((height - used_h) * 0.5).max(0.0);
    let radius = h * 0.5;

    for (i, cell) in cells.iter().enumerate() {
        let row = i / cols;
        let col = i % cols;
        let cx = ox + w * 0.5 + (col as f32) * sx + if row % 2 == 1 { sx * 0.5 } else { 0.0 };
        let cy = oy + h * 0.5 + (row as f32) * sy;
        let pts = hex_points(cx, cy, radius);

        if cell.tier == 255 {
            p.add(egui::Shape::closed_line(pts, Stroke::new(0.8_f32, BASALT_700)));
        } else {
            let base = match cell.tier {
                0 => T_VRAM,
                1 => T_PEER,
                2 => T_CPU,
                _ => T_SSD,
            };
            let alpha = (cell.opacity.clamp(0.18, 1.0) * 255.0).round() as u8;
            let fill = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), alpha);
            let stroke = if cell.miss_edge {
                Stroke::new(1.1_f32, ACCENT)
            } else {
                Stroke::NONE
            };
            p.add(egui::Shape::convex_polygon(pts, fill, stroke));
        }
    }
}

/// Thin 4px progress bar matching `.bar4`.
pub fn draw_bar4(ui: &mut egui::Ui, frac: f32, color: Color32) {
    let w = ui.available_width().max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 4.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(2), BASALT_800);
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width() * f, rect.height()));
        p.rect_filled(fill_rect, CornerRadius::same(2), color);
    }
}

/// Accent outline button matching Basalt's `.unload` / `.btn` style.
pub fn accent_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let border = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 120);
    let btn = egui::Button::new(egui::RichText::new(text).color(color).strong())
        .fill(BASALT_900)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(7));
    ui.add(btn)
}
