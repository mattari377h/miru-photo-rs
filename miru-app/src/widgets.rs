use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Pos2, Rect, Sense, Stroke, Vec2,
    Visuals,
};
use miru_core::model::{CurveChannel, ToneCurveSet};
use miru_core::pipeline::Histogram;
use std::fs;
use std::sync::Arc;

// Flat matte dark palette matching Miru Photo Editor philosophy
pub const BG_BASE: Color32 = Color32::from_rgb(0x15, 0x17, 0x1b);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x1a, 0x1d, 0x22);
pub const BG_WIDGET: Color32 = Color32::from_rgb(0x23, 0x27, 0x30);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x2c, 0x31, 0x3d);
pub const BORDER: Color32 = Color32::from_rgb(0x32, 0x38, 0x45);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe4, 0xdf);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9a, 0xa2, 0xb0);
pub const ACCENT: Color32 = Color32::from_rgb(0xe8, 0xb8, 0x4a);

pub fn apply_flat_dark_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_BASE;
    visuals.panel_fill = BG_PANEL;
    visuals.faint_bg_color = BG_WIDGET;
    visuals.extreme_bg_color = Color32::from_rgb(0x0f, 0x11, 0x14);
    visuals.override_text_color = Some(TEXT);
    visuals.slider_trailing_fill = true;
    visuals.selection.bg_fill = Color32::from_rgb(0x3a, 0x32, 0x1a);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(4);

    let cr = CornerRadius::same(4);
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.noninteractive.corner_radius = cr;

    visuals.widgets.inactive.bg_fill = BG_WIDGET;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.corner_radius = cr;

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.hovered.corner_radius = cr;

    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, BG_BASE);
    visuals.widgets.active.corner_radius = cr;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 6.0);
    style.spacing.slider_width = 160.0;
    ctx.set_style(style);
}

pub fn load_japanese_fonts(ctx: &egui::Context) {
    let candidates = [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    ];
    for p in candidates {
        if let Ok(bytes) = fs::read(p) {
            let mut fonts = FontDefinitions::default();
            let mut data = FontData::from_owned(bytes);
            data.index = 0;
            fonts.font_data.insert("noto_cjk".into(), Arc::new(data));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "noto_cjk".into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("noto_cjk".into());
            ctx.set_fonts(fonts);
            return;
        }
    }
}

/// Interactive 5-channel Tone Curve widget with live histogram backdrop.
/// Returns (changed, drag_started).
pub fn tone_curve_widget(
    ui: &mut egui::Ui,
    curves: &mut ToneCurveSet,
    channel: &mut CurveChannel,
    drag_idx: &mut Option<usize>,
    histogram: Option<&Histogram>,
) -> (bool, bool) {
    let mut changed = false;
    let mut started = false;
    let size = Vec2::new(ui.available_width().clamp(200.0, 300.0), 210.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 4.0, Color32::from_rgb(0x11, 0x13, 0x17));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );

    // 4x4 grid
    let grid_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x23, 0x28, 0x33));
    for i in 1..4 {
        let t = i as f32 / 4.0;
        let x = rect.left() + t * rect.width();
        let y = rect.top() + t * rect.height();
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            grid_stroke,
        );
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            grid_stroke,
        );
    }

    // Live histogram bars behind curve
    if let Some(hist) = histogram {
        let bins = match channel {
            CurveChannel::Red => &hist.r,
            CurveChannel::Green => &hist.g,
            CurveChannel::Blue => &hist.b,
            CurveChannel::Rgb | CurveChannel::Luminosity => &hist.l,
        };
        let fill_col = match channel {
            CurveChannel::Red => Color32::from_rgba_unmultiplied(220, 80, 80, 90),
            CurveChannel::Green => Color32::from_rgba_unmultiplied(80, 200, 120, 90),
            CurveChannel::Blue => Color32::from_rgba_unmultiplied(90, 145, 240, 90),
            CurveChannel::Rgb | CurveChannel::Luminosity => {
                Color32::from_rgba_unmultiplied(155, 162, 175, 85)
            }
        };
        let max_v = hist.max_val.max(1) as f32;
        for (i, &c) in bins.iter().enumerate() {
            let x = rect.left() + (i as f32 / 255.0) * rect.width();
            let h_frac = (c as f32 / max_v).clamp(0.0, 1.0);
            let y_top = rect.bottom() - h_frac * (rect.height() * 0.92);
            painter.line_segment(
                [Pos2::new(x, rect.bottom()), Pos2::new(x, y_top)],
                Stroke::new((rect.width() / 255.0).max(1.0), fill_col),
            );
        }
    }

    let to_screen = |pt: [f32; 2]| -> Pos2 {
        Pos2::new(
            rect.left() + (pt[0] / 255.0) * rect.width(),
            rect.bottom() - (pt[1] / 255.0) * rect.height(),
        )
    };
    let from_screen = |p: Pos2| -> [f32; 2] {
        [
            ((p.x - rect.left()) / rect.width() * 255.0).clamp(0.0, 255.0),
            ((rect.bottom() - p.y) / rect.height() * 255.0).clamp(0.0, 255.0),
        ]
    };

    let curve_col = match channel {
        CurveChannel::Red => Color32::from_rgb(235, 95, 95),
        CurveChannel::Green => Color32::from_rgb(95, 215, 130),
        CurveChannel::Blue => Color32::from_rgb(100, 160, 245),
        CurveChannel::Rgb => TEXT,
        CurveChannel::Luminosity => ACCENT,
    };

    // Interaction on control points
    let pts = curves.channel_mut(*channel);
    if resp.drag_started() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let mut hit = None;
            for (i, pt) in pts.iter().enumerate() {
                if to_screen(*pt).distance(pos) < 11.0 {
                    hit = Some(i);
                    break;
                }
            }
            started = true;
            if let Some(idx) = hit {
                *drag_idx = Some(idx);
            } else {
                let np = from_screen(pos);
                pts.push(np);
                pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
                *drag_idx = pts
                    .iter()
                    .position(|p| (p[0] - np[0]).abs() < 0.01 && (p[1] - np[1]).abs() < 0.01);
                changed = true;
            }
        }
    }
    if resp.dragged() {
        if let (Some(idx), Some(pos)) = (*drag_idx, resp.interact_pointer_pos()) {
            if idx < pts.len() {
                let mut np = from_screen(pos);
                if idx == 0 {
                    np[0] = 0.0;
                } else if idx + 1 == pts.len() {
                    np[0] = 255.0;
                } else {
                    np[0] = np[0].clamp(pts[idx - 1][0] + 1.0, pts[idx + 1][0] - 1.0);
                }
                pts[idx] = np;
                changed = true;
            }
        }
    }
    if resp.drag_stopped() {
        *drag_idx = None;
    }
    // Right click deletes intermediate point
    if resp.secondary_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            if pts.len() > 2 {
                if let Some(idx) =
                    (1..pts.len() - 1).find(|&i| to_screen(pts[i]).distance(pos) < 12.0)
                {
                    pts.remove(idx);
                    changed = true;
                }
            }
        }
    }

    // Draw curve polyline from LUT
    let lut = miru_core::pipeline::build_curve_lut(pts);
    let poly: Vec<Pos2> = lut
        .iter()
        .enumerate()
        .step_by(2)
        .map(|(x, &y)| to_screen([x as f32, y as f32]))
        .collect();
    painter.add(egui::Shape::line(poly, Stroke::new(2.0_f32, curve_col)));

    // Control handles
    for pt in pts.iter() {
        let sp = to_screen(*pt);
        painter.circle_filled(sp, 4.5, curve_col);
        painter.circle_stroke(sp, 4.5, Stroke::new(1.0_f32, BG_BASE));
    }

    ui.horizontal(|ui| {
        for ch in CurveChannel::ALL {
            let active = *channel == ch;
            let txt =
                egui::RichText::new(ch.short_label()).color(if active { BG_BASE } else { TEXT });
            let btn = egui::Button::new(txt).fill(if active { ACCENT } else { BG_WIDGET });
            if ui.add(btn).clicked() {
                *channel = ch;
            }
        }
    });
    if ui.button("カーブをリセット").clicked() {
        *curves.channel_mut(*channel) = vec![[0.0, 0.0], [255.0, 255.0]];
        changed = true;
    }
    (changed, started)
}

/// Draw crisp checkerboard backdrop for transparent alpha previews.
pub fn draw_checkerboard(painter: &egui::Painter, rect: Rect, tile: f32) {
    let c1 = Color32::from_rgb(0x1b, 0x1e, 0x24);
    let c2 = Color32::from_rgb(0x24, 0x28, 0x30);
    painter.rect_filled(rect, 0.0, c1);
    let cols = (rect.width() / tile).ceil() as i32;
    let rows = (rect.height() / tile).ceil() as i32;
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                continue;
            }
            let x0 = rect.left() + c as f32 * tile;
            let y0 = rect.top() + r as f32 * tile;
            let cr = Rect::from_min_max(
                Pos2::new(x0, y0),
                Pos2::new(
                    (x0 + tile).min(rect.right()),
                    (y0 + tile).min(rect.bottom()),
                ),
            );
            painter.rect_filled(cr, 0.0, c2);
        }
    }
}
