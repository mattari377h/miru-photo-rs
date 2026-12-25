use crate::model::{Adjustments, BlendMode, Document, Layer};
use crate::pipeline::{apply_adjustments, composite_document};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use image::{imageops, GrayImage, Luma, Rgba, RgbaImage};
use rayon::prelude::*;
use std::fs;
use std::path::Path;

/// Composite `top` over `base` with blend mode, opacity, and optional L-mode mask (rayon parallel!).
pub fn blend_rgba(
    base: &RgbaImage,
    top: &RgbaImage,
    mode: BlendMode,
    opacity: f32,
    mask: Option<&GrayImage>,
) -> RgbaImage {
    let op = opacity.clamp(0.0, 1.0);
    if op <= 1e-5 {
        return base.clone();
    }
    let (w, h) = base.dimensions();
    let m_res = mask.map(|m| {
        if m.dimensions() != (w, h) {
            imageops::resize(m, w, h, imageops::FilterType::Triangle)
        } else {
            m.clone()
        }
    });
    let b_raw = base.as_raw();
    let t_raw = top.as_raw();
    let m_raw = m_res.as_ref().map(|m| m.as_raw().as_slice());
    let mut out = vec![0u8; b_raw.len()];

    out.par_chunks_mut(4).enumerate().for_each(|(i, px)| {
        let p = i * 4;
        let ba = b_raw[p + 3] as f32 / 255.0;
        let mut ta = (t_raw[p + 3] as f32 / 255.0) * op;
        if let Some(mr) = m_raw {
            ta *= mr[i] as f32 / 255.0;
        }
        if ta <= 1e-5 {
            px.copy_from_slice(&b_raw[p..p + 4]);
            return;
        }
        let br = b_raw[p] as f32 / 255.0;
        let bg = b_raw[p + 1] as f32 / 255.0;
        let bb = b_raw[p + 2] as f32 / 255.0;
        let tr = t_raw[p] as f32 / 255.0;
        let tg = t_raw[p + 1] as f32 / 255.0;
        let tb = t_raw[p + 2] as f32 / 255.0;

        let (bl_r, bl_g, bl_b) = match mode {
            BlendMode::Normal => (tr, tg, tb),
            BlendMode::Multiply => (br * tr, bg * tg, bb * tb),
            BlendMode::Screen => (
                1.0 - (1.0 - br) * (1.0 - tr),
                1.0 - (1.0 - bg) * (1.0 - tg),
                1.0 - (1.0 - bb) * (1.0 - tb),
            ),
            BlendMode::Overlay => (overlay_c(br, tr), overlay_c(bg, tg), overlay_c(bb, tb)),
            BlendMode::Darken => (br.min(tr), bg.min(tg), bb.min(tb)),
            BlendMode::Lighten => (br.max(tr), bg.max(tg), bb.max(tb)),
        };

        let out_a = ta + ba * (1.0 - ta);
        let (or, og, ob) = if ba > 0.001 {
            (
                (1.0 - ta) * br + ta * (ba * bl_r + (1.0 - ba) * tr),
                (1.0 - ta) * bg + ta * (ba * bl_g + (1.0 - ba) * tg),
                (1.0 - ta) * bb + ta * (ba * bl_b + (1.0 - ba) * tb),
            )
        } else {
            (tr, tg, tb)
        };
        if out_a > 0.001 {
            px[0] = (or.clamp(0.0, 1.0) * 255.0).round() as u8;
            px[1] = (og.clamp(0.0, 1.0) * 255.0).round() as u8;
            px[2] = (ob.clamp(0.0, 1.0) * 255.0).round() as u8;
            px[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        } else {
            px.copy_from_slice(&[0, 0, 0, 0]);
        }
    });

    RgbaImage::from_raw(w, h, out).expect("valid blend buffer")
}

#[inline]
fn overlay_c(b: f32, t: f32) -> f32 {
    if b <= 0.5 {
        2.0 * b * t
    } else {
        1.0 - 2.0 * (1.0 - b) * (1.0 - t)
    }
}

pub fn apply_brush_dab(
    doc: &mut Document,
    prev_x: f32,
    prev_y: f32,
    size_prev: f32,
    color: [u8; 4],
    eraser: bool,
) -> bool {
    let (pw, ph) = doc.preview_size();
    if pw == 0 || ph == 0 {
        return false;
    }
    let Some(layer) = doc.active_layer_mut() else {
        return false;
    };
    let (iw, ih) = layer.image.dimensions();
    let sx = iw as f32 / pw as f32;
    let sy = ih as f32 / ph as f32;
    paint_dab_rgba(
        &mut layer.image,
        prev_x * sx,
        prev_y * sy,
        (size_prev * sx).max(2.0),
        color,
        eraser,
    );
    paint_dab_rgba(
        &mut layer.preview_image,
        prev_x,
        prev_y,
        size_prev.max(2.0),
        color,
        eraser,
    );
    layer.bump_dirty();
    doc.invalidate_composite();
    true
}

fn paint_dab_rgba(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    diameter: f32,
    color: [u8; 4],
    eraser: bool,
) {
    let r = (diameter * 0.5).max(1.0);
    let (w, h) = (img.width() as i32, img.height() as i32);
    let x0 = ((cx - r).floor() as i32).max(0);
    let x1 = ((cx + r).ceil() as i32).min(w - 1);
    let y0 = ((cy - r).floor() as i32).max(0);
    let y1 = ((cy + r).ceil() as i32).min(h - 1);
    let alpha_base = color[3] as f32 / 255.0;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d > r {
                continue;
            }
            let soft = (1.0 - (d / r).powi(2)).clamp(0.0, 1.0);
            let px = img.get_pixel_mut(x as u32, y as u32);
            if eraser {
                let keep = 1.0 - soft;
                px[3] = ((px[3] as f32) * keep).round() as u8;
            } else {
                let a = soft * alpha_base;
                for c in 0..3 {
                    px[c] = (px[c] as f32 * (1.0 - a) + color[c] as f32 * a).round() as u8;
                }
                px[3] = (px[3] as f32 + (255.0 - px[3] as f32) * a)
                    .round()
                    .min(255.0) as u8;
            }
        }
    }
}

pub fn apply_mask_dab(
    doc: &mut Document,
    prev_x: f32,
    prev_y: f32,
    size_prev: f32,
    paint_val: u8,
) -> bool {
    let (pw, ph) = doc.preview_size();
    if pw == 0 || ph == 0 {
        return false;
    }
    let Some(layer) = doc.active_layer_mut() else {
        return false;
    };
    let (iw, ih) = layer.image.dimensions();
    if layer.mask.is_none() {
        layer.mask = Some(GrayImage::from_pixel(iw, ih, Luma([255])));
        layer.preview_mask = Some(GrayImage::from_pixel(pw, ph, Luma([255])));
    }
    let sx = iw as f32 / pw as f32;
    let sy = ih as f32 / ph as f32;
    if let Some(ref mut m) = layer.mask {
        paint_dab_gray(
            m,
            prev_x * sx,
            prev_y * sy,
            (size_prev * sx).max(2.0),
            paint_val,
        );
    }
    if let Some(ref mut pm) = layer.preview_mask {
        paint_dab_gray(pm, prev_x, prev_y, size_prev.max(2.0), paint_val);
    }
    layer.bump_dirty();
    doc.invalidate_composite();
    true
}

fn paint_dab_gray(img: &mut GrayImage, cx: f32, cy: f32, diameter: f32, val: u8) {
    let r = (diameter * 0.5).max(1.0);
    let (w, h) = (img.width() as i32, img.height() as i32);
    let x0 = ((cx - r).floor() as i32).max(0);
    let x1 = ((cx + r).ceil() as i32).min(w - 1);
    let y0 = ((cy - r).floor() as i32).max(0);
    let y1 = ((cy + r).ceil() as i32).min(h - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d > r {
                continue;
            }
            let soft = (1.0 - (d / r).powi(2)).clamp(0.0, 1.0);
            let px = img.get_pixel_mut(x as u32, y as u32);
            px[0] = (px[0] as f32 * (1.0 - soft) + val as f32 * soft).round() as u8;
        }
    }
}

/// Soft-feathered healing clone brush (source point -> target point).
pub fn apply_healing_brush(
    doc: &mut Document,
    tx_prev: f32,
    ty_prev: f32,
    sx_prev: f32,
    sy_prev: f32,
    size_prev: f32,
) -> bool {
    let (pw, ph) = doc.preview_size();
    if pw == 0 || ph == 0 {
        return false;
    }
    let Some(layer) = doc.active_layer_mut() else {
        return false;
    };
    let (iw, ih) = layer.image.dimensions();
    let fx = iw as f32 / pw as f32;
    let fy = ih as f32 / ph as f32;
    heal_patch(
        &mut layer.image,
        tx_prev * fx,
        ty_prev * fy,
        sx_prev * fx,
        sy_prev * fy,
        (size_prev * fx).max(4.0),
    );
    heal_patch(
        &mut layer.preview_image,
        tx_prev,
        ty_prev,
        sx_prev,
        sy_prev,
        size_prev.max(4.0),
    );
    layer.bump_dirty();
    doc.invalidate_composite();
    true
}

fn heal_patch(img: &mut RgbaImage, tx: f32, ty: f32, sx: f32, sy: f32, diameter: f32) {
    let r = (diameter * 0.5).max(2.0);
    let (w, h) = (img.width() as i32, img.height() as i32);
    let copy = img.clone();
    let x0 = ((tx - r).floor() as i32).max(0);
    let x1 = ((tx + r).ceil() as i32).min(w - 1);
    let y0 = ((ty - r).floor() as i32).max(0);
    let y1 = ((ty + r).ceil() as i32).min(h - 1);
    let ox = sx - tx;
    let oy = sy - ty;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 - tx).powi(2) + (y as f32 - ty).powi(2)).sqrt();
            if d > r {
                continue;
            }
            let spx = (x as f32 + ox).round().clamp(0.0, (w - 1) as f32) as u32;
            let spy = (y as f32 + oy).round().clamp(0.0, (h - 1) as f32) as u32;
            let src_p = copy.get_pixel(spx, spy);
            let dst_p = img.get_pixel_mut(x as u32, y as u32);
            let w_s = (1.0 - (d / r).powi(2)).clamp(0.0, 1.0);
            for c in 0..3 {
                dst_p[c] = (dst_p[c] as f32 * (1.0 - w_s) + src_p[c] as f32 * w_s).round() as u8;
            }
        }
    }
}

pub fn create_selection_mask(
    size: (u32, u32),
    box_px: (f32, f32, f32, f32),
    ellipse: bool,
) -> GrayImage {
    let (w, h) = size;
    let x0 = box_px.0.min(box_px.2);
    let x1 = box_px.0.max(box_px.2);
    let y0 = box_px.1.min(box_px.3);
    let y1 = box_px.1.max(box_px.3);
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let rx = ((x1 - x0) * 0.5).max(1.0);
    let ry = ((y1 - y0) * 0.5).max(1.0);
    let mut mask = GrayImage::new(w, h);
    for y in 0..h {
        let yf = y as f32;
        for x in 0..w {
            let xf = x as f32;
            let inside = if ellipse {
                ((xf - cx) / rx).powi(2) + ((yf - cy) / ry).powi(2) <= 1.0
            } else {
                xf >= x0 && xf <= x1 && yf >= y0 && yf <= y1
            };
            if inside {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
    }
    mask
}

pub fn apply_selection_action(
    doc: &mut Document,
    box_prev: (f32, f32, f32, f32),
    ellipse: bool,
    action: &str,
    fill_color: [u8; 4],
) -> bool {
    let (pw, ph) = doc.preview_size();
    if pw == 0 || ph == 0 {
        return false;
    }
    doc.push_undo();
    let Some(layer) = doc.active_layer_mut() else {
        return false;
    };
    let (iw, ih) = layer.image.dimensions();
    let fx = iw as f32 / pw as f32;
    let fy = ih as f32 / ph as f32;
    let full_box = (
        box_prev.0 * fx,
        box_prev.1 * fy,
        box_prev.2 * fx,
        box_prev.3 * fy,
    );
    let mask = create_selection_mask((iw, ih), full_box, ellipse);
    match action {
        "mask" => {
            layer.set_mask(Some(mask));
        }
        "delete" => {
            for (p, m) in layer.image.pixels_mut().zip(mask.pixels()) {
                if m[0] > 127 {
                    p[3] = 0;
                }
            }
            layer.refresh_preview();
        }
        "fill" => {
            for (p, m) in layer.image.pixels_mut().zip(mask.pixels()) {
                if m[0] > 127 {
                    *p = Rgba(fill_color);
                }
            }
            layer.refresh_preview();
        }
        _ => return false,
    }
    doc.invalidate_composite();
    true
}

pub fn crop_doc(doc: &mut Document, x0_p: f32, y0_p: f32, x1_p: f32, y1_p: f32) -> bool {
    let (pw, ph) = doc.preview_size();
    if pw == 0 || ph == 0 || doc.layers.is_empty() {
        return false;
    }
    let (iw, ih) = doc.base_size;
    let fx = iw as f32 / pw as f32;
    let fy = ih as f32 / ph as f32;
    let x0 = (x0_p.min(x1_p) * fx)
        .round()
        .clamp(0.0, iw.saturating_sub(2) as f32) as u32;
    let y0 = (y0_p.min(y1_p) * fy)
        .round()
        .clamp(0.0, ih.saturating_sub(2) as f32) as u32;
    let x1 = (x0_p.max(x1_p) * fx)
        .round()
        .clamp((x0 + 2) as f32, iw as f32) as u32;
    let y1 = (y0_p.max(y1_p) * fy)
        .round()
        .clamp((y0 + 2) as f32, ih as f32) as u32;
    let cw = x1 - x0;
    let ch = y1 - y0;
    if cw < 10 || ch < 10 {
        return false;
    }
    doc.push_undo();
    for layer in &mut doc.layers {
        layer.image = imageops::crop_imm(&layer.image, x0, y0, cw, ch).to_image();
        if let Some(m) = layer.mask.take() {
            layer.mask = Some(imageops::crop_imm(&m, x0, y0, cw, ch).to_image());
        }
        layer.refresh_preview();
    }
    doc.base_size = (cw, ch);
    doc.invalidate_composite();
    true
}

pub fn rotate_doc(doc: &mut Document, degrees: i32) {
    if doc.layers.is_empty() {
        return;
    }
    doc.push_undo();
    for layer in &mut doc.layers {
        layer.image = match degrees {
            90 => imageops::rotate90(&layer.image),
            -90 | 270 => imageops::rotate270(&layer.image),
            180 => imageops::rotate180(&layer.image),
            _ => layer.image.clone(),
        };
        if let Some(m) = layer.mask.take() {
            layer.mask = Some(match degrees {
                90 => imageops::rotate90(&m),
                -90 | 270 => imageops::rotate270(&m),
                180 => imageops::rotate180(&m),
                _ => m,
            });
        }
        layer.refresh_preview();
    }
    doc.base_size = doc.layers[0].image.dimensions();
    doc.invalidate_composite();
}

pub fn flip_doc(doc: &mut Document, horizontal: bool) {
    if doc.layers.is_empty() {
        return;
    }
    doc.push_undo();
    for layer in &mut doc.layers {
        layer.image = if horizontal {
            imageops::flip_horizontal(&layer.image)
        } else {
            imageops::flip_vertical(&layer.image)
        };
        if let Some(m) = layer.mask.take() {
            layer.mask = Some(if horizontal {
                imageops::flip_horizontal(&m)
            } else {
                imageops::flip_vertical(&m)
            });
        }
        layer.refresh_preview();
    }
    doc.invalidate_composite();
}

pub fn resize_doc(doc: &mut Document, new_w: u32, new_h: u32) {
    if doc.layers.is_empty() {
        return;
    }
    let nw = new_w.max(16);
    let nh = new_h.max(16);
    doc.push_undo();
    for layer in &mut doc.layers {
        layer.image = imageops::resize(&layer.image, nw, nh, imageops::FilterType::Lanczos3);
        if let Some(m) = layer.mask.take() {
            layer.mask = Some(imageops::resize(&m, nw, nh, imageops::FilterType::Lanczos3));
        }
        layer.refresh_preview();
    }
    doc.base_size = (nw, nh);
    doc.invalidate_composite();
}

pub fn duplicate_active_layer(doc: &mut Document) {
    if doc.layers.is_empty() {
        return;
    }
    doc.push_undo();
    let idx = doc.active_layer.min(doc.layers.len() - 1);
    let mut cp = doc.layers[idx].clone();
    cp.name = format!("{} コピー", cp.name);
    doc.layers.insert(idx, cp);
    doc.active_layer = idx;
    doc.invalidate_composite();
}

pub fn delete_active_layer(doc: &mut Document) {
    if doc.layers.len() <= 1 {
        return;
    }
    doc.push_undo();
    let idx = doc.active_layer.min(doc.layers.len() - 1);
    doc.layers.remove(idx);
    doc.active_layer = idx.min(doc.layers.len() - 1);
    doc.invalidate_composite();
}

pub fn move_active_layer_up(doc: &mut Document) {
    if doc.active_layer == 0 || doc.layers.len() < 2 {
        return;
    }
    doc.push_undo();
    doc.layers.swap(doc.active_layer, doc.active_layer - 1);
    doc.active_layer -= 1;
    doc.invalidate_composite();
}

pub fn move_active_layer_down(doc: &mut Document) {
    if doc.active_layer + 1 >= doc.layers.len() {
        return;
    }
    doc.push_undo();
    doc.layers.swap(doc.active_layer, doc.active_layer + 1);
    doc.active_layer += 1;
    doc.invalidate_composite();
}

pub fn merge_down_active_layer(doc: &mut Document) {
    let idx = doc.active_layer;
    if idx + 1 >= doc.layers.len() {
        return;
    }
    doc.push_undo();
    let top_adj = apply_adjustments(&doc.layers[idx].image, &doc.layers[idx].adjustments);
    let bot_adj = apply_adjustments(&doc.layers[idx + 1].image, &doc.layers[idx + 1].adjustments);
    let merged = blend_rgba(
        &bot_adj,
        &top_adj,
        doc.layers[idx].blend_mode,
        doc.layers[idx].opacity,
        doc.layers[idx].mask.as_ref(),
    );
    let bot = &mut doc.layers[idx + 1];
    bot.image = merged;
    bot.adjustments = Adjustments::default();
    bot.set_mask(None);
    bot.opacity = 1.0;
    bot.blend_mode = BlendMode::Normal;
    bot.refresh_preview();
    doc.layers.remove(idx);
    doc.active_layer = idx.min(doc.layers.len() - 1);
    doc.invalidate_composite();
}

pub fn flatten_doc(doc: &mut Document) {
    if doc.layers.len() <= 1 {
        return;
    }
    doc.push_undo();
    if let Some(comp) = composite_document(doc, false, false) {
        doc.layers.clear();
        doc.layers.push(Layer::new("統合レイヤー", comp));
        doc.active_layer = 0;
        doc.invalidate_composite();
    }
}

pub fn find_cjk_font_bytes() -> Option<Vec<u8>> {
    let candidates = [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ];
    for p in candidates {
        if Path::new(p).exists() {
            if let Ok(b) = fs::read(p) {
                return Some(b);
            }
        }
    }
    None
}

/// Rasterize text onto a transparent RGBA image matching canvas size (pure Rust ab_glyph + NotoSansCJK).
pub fn render_text_layer(
    size: (u32, u32),
    text: &str,
    font_size: f32,
    color: [u8; 4],
) -> RgbaImage {
    let (w, h) = size;
    let mut canvas = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 0]));
    let Some(font_bytes) = find_cjk_font_bytes() else {
        return canvas;
    };
    let Ok(font) = FontRef::try_from_slice_and_index(&font_bytes, 0) else {
        return canvas;
    };
    let scale = PxScale::from(font_size.clamp(8.0, 600.0));
    let scaled = font.as_scaled(scale);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return canvas;
    }
    let line_h = scaled.height() + scaled.line_gap().max(font_size * 0.12);
    let total_h = line_h * lines.len() as f32;
    let start_y = ((h as f32 - total_h) * 0.5).max(0.0);

    for (li, line) in lines.iter().enumerate() {
        // Measure line width for horizontal centering
        let mut line_w = 0.0f32;
        let mut prev = None;
        for ch in line.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                line_w += scaled.kern(p, gid);
            }
            line_w += scaled.h_advance(gid);
            prev = Some(gid);
        }
        let mut x = ((w as f32 - line_w) * 0.5).max(0.0);
        let baseline_y = start_y + li as f32 * line_h + scaled.ascent();
        let mut prev = None;
        for ch in line.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                x += scaled.kern(p, gid);
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bb = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let px = bb.min.x as i32 + gx as i32;
                    let py = bb.min.y as i32 + gy as i32;
                    if px >= 0 && py >= 0 && px < w as i32 && py < h as i32 {
                        let a = (cov * color[3] as f32 / 255.0).clamp(0.0, 1.0);
                        let p = canvas.get_pixel_mut(px as u32, py as u32);
                        let out_a = a + (p[3] as f32 / 255.0) * (1.0 - a);
                        if out_a > 0.001 {
                            for c in 0..3 {
                                let dst = p[c] as f32 / 255.0;
                                let src = color[c] as f32 / 255.0;
                                p[c] = (((src * a + dst * (p[3] as f32 / 255.0) * (1.0 - a))
                                    / out_a)
                                    .clamp(0.0, 1.0)
                                    * 255.0)
                                    .round() as u8;
                            }
                            p[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
                        }
                    }
                });
            }
            x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
    canvas
}
