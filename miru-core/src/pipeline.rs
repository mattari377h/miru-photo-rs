use crate::model::{Adjustments, BlendMode, CurveChannel, Document, Layer, ToneCurveSet};
use crate::tools::blend_rgba;
use image::{GrayImage, RgbaImage};
use rayon::prelude::*;
use serde::Serialize;

/// Build a 256-entry LUT via monotone-clamped piecewise linear / Catmull-Rom interpolation.
pub fn build_curve_lut(points: &[[f32; 2]]) -> [u8; 256] {
    if points.is_empty() {
        let mut id = [0u8; 256];
        for (i, v) in id.iter_mut().enumerate() {
            *v = i as u8;
        }
        return id;
    }
    let mut pts: Vec<[f32; 2]> = points.to_vec();
    pts.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f32;
        if x <= pts[0][0] {
            *slot = pts[0][1].clamp(0.0, 255.0).round() as u8;
            continue;
        }
        if x >= pts[pts.len() - 1][0] {
            *slot = pts[pts.len() - 1][1].clamp(0.0, 255.0).round() as u8;
            continue;
        }
        let mut y = x;
        for w in pts.windows(2) {
            let (p0, p1) = (w[0], w[1]);
            if x >= p0[0] && x <= p1[0] {
                let dx = p1[0] - p0[0];
                let t = if dx.abs() < 1e-5 {
                    0.0
                } else {
                    (x - p0[0]) / dx
                };
                y = p0[1] + t * (p1[1] - p0[1]);
                break;
            }
        }
        *slot = y.clamp(0.0, 255.0).round() as u8;
    }
    lut
}

/// Sequentially compose RGB master -> Luminosity -> per-channel R/G/B into 3 256-entry float LUTs.
pub struct ComposedCurveLuts {
    pub r: [f32; 256],
    pub g: [f32; 256],
    pub b: [f32; 256],
    pub lum: [f32; 256],
    pub has_lum: bool,
    pub active: bool,
}

impl ComposedCurveLuts {
    pub fn from_curves(tc: &ToneCurveSet) -> Self {
        let mut r = [0.0f32; 256];
        let mut g = [0.0f32; 256];
        let mut b = [0.0f32; 256];
        let mut lum = [0.0f32; 256];
        if tc.is_identity() {
            for i in 0..256 {
                let v = i as f32 / 255.0;
                r[i] = v;
                g[i] = v;
                b[i] = v;
                lum[i] = v;
            }
            return Self {
                r,
                g,
                b,
                lum,
                has_lum: false,
                active: false,
            };
        }
        let rgb_lut = build_curve_lut(tc.channel(CurveChannel::Rgb));
        let lum_lut = build_curve_lut(tc.channel(CurveChannel::Luminosity));
        let r_lut = build_curve_lut(tc.channel(CurveChannel::Red));
        let g_lut = build_curve_lut(tc.channel(CurveChannel::Green));
        let b_lut = build_curve_lut(tc.channel(CurveChannel::Blue));
        let mut has_lum = false;
        for i in 0..256 {
            let base = rgb_lut[i] as usize;
            r[i] = r_lut[base] as f32 / 255.0;
            g[i] = g_lut[base] as f32 / 255.0;
            b[i] = b_lut[base] as f32 / 255.0;
            lum[i] = lum_lut[i] as f32 / 255.0;
            if lum_lut[i] != i as u8 {
                has_lum = true;
            }
        }
        Self {
            r,
            g,
            b,
            lum,
            has_lum,
            active: true,
        }
    }
}

/// SINGLE fused parallel pixel pass over RGBA8 buffer (zero intermediate PIL/NumPy allocations!).
/// Runs all color/tone/EV/WB/tint/shadows/highlights/temp/vignette/grayscale/curve ops in ONE pass.
pub fn apply_adjustments(src: &RgbaImage, adj: &Adjustments) -> RgbaImage {
    if adj.is_noop() {
        return src.clone();
    }
    let (w, h) = src.dimensions();
    let src_raw = src.as_raw();
    let mut out_raw = vec![0u8; src_raw.len()];

    // Precompute scalar constants & LUTs outside the pixel loop (huge speedup!)
    let ev_gain = if adj.exposure.abs() > 1e-4 {
        2.0f32.powf(adj.exposure)
    } else {
        1.0
    };
    let has_ev = (ev_gain - 1.0).abs() > 1e-4;
    // Precompute EV LUT for 256 byte values -> eliminates millions of powf() calls!
    let mut ev_lut = [0.0f32; 256];
    for (i, slot) in ev_lut.iter_mut().enumerate() {
        let v = i as f32 / 255.0;
        *slot = if has_ev {
            (v.powf(2.2) * ev_gain).clamp(0.0, 1.0).powf(1.0 / 2.2)
        } else {
            v
        };
    }

    let wb = adj.wb_gains.unwrap_or([1.0, 1.0, 1.0]);
    let has_wb = adj.wb_gains.is_some();
    let temp = adj.temperature as f32 / 100.0;
    let tint = adj.tint as f32 / 100.0;
    let sh = adj.shadows as f32 / 100.0;
    let hi = adj.highlights as f32 / 100.0;
    let bright = adj.brightness;
    let contrast = adj.contrast;
    let sat = adj.saturation;
    let gray = adj.grayscale;
    let vig = adj.vignette as f32 / 100.0;
    let has_vig = adj.vignette != 0;
    let inv_hw = 1.0 / (w as f32 * 0.5).max(1.0);
    let inv_hh = 1.0 / (h as f32 * 0.5).max(1.0);
    let curves = ComposedCurveLuts::from_curves(&adj.tone_curves);

    // Combined static per-channel multipliers for WB + Temp + Tint (zero branch per pixel)
    let r_mul = (if has_wb { wb[0] } else { 1.0 + 0.14 * temp }) * (1.0 + 0.14 * tint);
    let g_mul = (if has_wb { wb[1] } else { 1.0 }) * (1.0 - 0.16 * tint);
    let b_mul = (if has_wb { wb[2] } else { 1.0 - 0.14 * temp }) * (1.0 + 0.14 * tint);

    out_raw
        .par_chunks_mut((w * 4) as usize)
        .enumerate()
        .for_each(|(y, out_row)| {
            let row_off = y * (w as usize) * 4;
            let ny = (y as f32 - h as f32 * 0.5) * inv_hh;
            let ny2 = ny * ny;
            for x in 0..w as usize {
                let p = row_off + x * 4;
                let mut r = ev_lut[src_raw[p] as usize];
                let mut g = ev_lut[src_raw[p + 1] as usize];
                let mut b = ev_lut[src_raw[p + 2] as usize];
                let a = src_raw[p + 3];

                // WB + Temperature + Tint
                r *= r_mul;
                g *= g_mul;
                b *= b_mul;

                // Brightness & Contrast (around midpoint 0.5)
                if (bright - 1.0).abs() > 1e-4 {
                    r *= bright;
                    g *= bright;
                    b *= bright;
                }
                if (contrast - 1.0).abs() > 1e-4 {
                    r = (r - 0.5) * contrast + 0.5;
                    g = (g - 0.5) * contrast + 0.5;
                    b = (b - 0.5) * contrast + 0.5;
                }

                // Shadows & Highlights recovery
                if sh.abs() > 1e-4 || hi.abs() > 1e-4 {
                    let l = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
                    let mut delta = 0.0f32;
                    if sh.abs() > 1e-4 {
                        let w_s = (1.0 - l) * (1.0 - l);
                        delta += sh * 0.35 * w_s;
                    }
                    if hi.abs() > 1e-4 {
                        let w_h = l * l;
                        delta += hi * 0.35 * w_h;
                    }
                    r += delta;
                    g += delta;
                    b += delta;
                }

                // Vignette
                if has_vig {
                    let nx = (x as f32 - w as f32 * 0.5) * inv_hw;
                    let r2 = ((nx * nx + ny2) * 0.5).clamp(0.0, 1.5);
                    let f = 1.0 + vig * 0.85 * r2 * r2.sqrt(); // ~r2^1.5 without slow powf
                    r *= f;
                    g *= f;
                    b *= f;
                }

                // Tone curves (sequential RGB -> Luminosity -> R/G/B)
                if curves.active {
                    let ri = (r.clamp(0.0, 1.0) * 255.0).round() as usize;
                    let gi = (g.clamp(0.0, 1.0) * 255.0).round() as usize;
                    let bi = (b.clamp(0.0, 1.0) * 255.0).round() as usize;
                    r = curves.r[ri];
                    g = curves.g[gi];
                    b = curves.b[bi];
                    if curves.has_lum {
                        let l0 = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
                        let l1 = curves.lum[(l0 * 255.0).round() as usize];
                        if l0 > 1e-4 {
                            let scale = l1 / l0;
                            r *= scale;
                            g *= scale;
                            b *= scale;
                        } else {
                            let d = l1 - l0;
                            r += d;
                            g += d;
                            b += d;
                        }
                    }
                }

                // Saturation / Grayscale
                if gray {
                    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    r = l;
                    g = l;
                    b = l;
                } else if (sat - 1.0).abs() > 1e-4 {
                    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    r = l + (r - l) * sat;
                    g = l + (g - l) * sat;
                    b = l + (b - l) * sat;
                }

                out_row[x * 4] = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
                out_row[x * 4 + 1] = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
                out_row[x * 4 + 2] = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
                out_row[x * 4 + 3] = a;
            }
        });

    let mut img = RgbaImage::from_raw(w, h, out_raw).expect("valid buffer");

    // Scale spatial filter radii relative to PREVIEW_MAX_EDGE (1400px) so preview == full-res export!
    let radius_scale = (w.max(h) as f32 / Layer::PREVIEW_MAX_EDGE as f32).max(0.25);
    if adj.blur > 0.05 {
        img = fast_gaussian_blur(&img, adj.blur * radius_scale);
    }
    if (adj.sharpness - 1.0).abs() > 0.02 {
        img = apply_sharpness(&img, adj.sharpness, 1.0 * radius_scale);
    }
    img
}

/// Fast parallel separable Gaussian blur (O(W*H*r) with tiny 1D kernel).
pub fn fast_gaussian_blur(src: &RgbaImage, sigma: f32) -> RgbaImage {
    let (w, h) = src.dimensions();
    let r = (sigma * 2.5).ceil() as isize;
    let r = r.clamp(1, 48);
    let mut kernel = vec![0.0f32; (2 * r + 1) as usize];
    let inv2s2 = 1.0 / (2.0 * sigma * sigma).max(1e-4);
    let mut sum = 0.0f32;
    for i in -r..=r {
        let v = (-(i * i) as f32 * inv2s2).exp();
        kernel[(i + r) as usize] = v;
        sum += v;
    }
    for v in &mut kernel {
        *v /= sum;
    }

    let raw = src.as_raw();
    let mut tmp = vec![0u8; raw.len()];
    // Horizontal pass
    tmp.par_chunks_mut((w * 4) as usize)
        .enumerate()
        .for_each(|(y, out_row)| {
            let row_base = y * (w as usize) * 4;
            for x in 0..w as isize {
                let mut acc = [0.0f32; 4];
                for k in -r..=r {
                    let xx = (x + k).clamp(0, w as isize - 1) as usize;
                    let wt = kernel[(k + r) as usize];
                    let p = row_base + xx * 4;
                    acc[0] += raw[p] as f32 * wt;
                    acc[1] += raw[p + 1] as f32 * wt;
                    acc[2] += raw[p + 2] as f32 * wt;
                    acc[3] += raw[p + 3] as f32 * wt;
                }
                let o = x as usize * 4;
                out_row[o] = acc[0].round().clamp(0.0, 255.0) as u8;
                out_row[o + 1] = acc[1].round().clamp(0.0, 255.0) as u8;
                out_row[o + 2] = acc[2].round().clamp(0.0, 255.0) as u8;
                out_row[o + 3] = acc[3].round().clamp(0.0, 255.0) as u8;
            }
        });

    let mut out = vec![0u8; raw.len()];
    // Vertical pass
    out.par_chunks_mut((w * 4) as usize)
        .enumerate()
        .for_each(|(y, out_row)| {
            let yi = y as isize;
            for x in 0..w as usize {
                let mut acc = [0.0f32; 4];
                for k in -r..=r {
                    let yy = (yi + k).clamp(0, h as isize - 1) as usize;
                    let wt = kernel[(k + r) as usize];
                    let p = (yy * w as usize + x) * 4;
                    acc[0] += tmp[p] as f32 * wt;
                    acc[1] += tmp[p + 1] as f32 * wt;
                    acc[2] += tmp[p + 2] as f32 * wt;
                    acc[3] += tmp[p + 3] as f32 * wt;
                }
                let o = x * 4;
                out_row[o] = acc[0].round().clamp(0.0, 255.0) as u8;
                out_row[o + 1] = acc[1].round().clamp(0.0, 255.0) as u8;
                out_row[o + 2] = acc[2].round().clamp(0.0, 255.0) as u8;
                out_row[o + 3] = acc[3].round().clamp(0.0, 255.0) as u8;
            }
        });

    RgbaImage::from_raw(w, h, out).expect("valid blur buffer")
}

/// Fast parallel unsharp mask matching Pillow's sharpness semantics (1.0=identity, >1 sharper, <1 softer).
pub fn apply_sharpness(src: &RgbaImage, sharpness: f32, sigma: f32) -> RgbaImage {
    let blurred = fast_gaussian_blur(src, sigma.max(0.4));
    let a = src.as_raw();
    let b = blurred.as_raw();
    let mut out = vec![0u8; a.len()];
    let amt = sharpness - 1.0;
    out.par_chunks_mut(4).enumerate().for_each(|(i, px)| {
        let p = i * 4;
        for c in 0..3 {
            let s = a[p + c] as f32;
            let bl = b[p + c] as f32;
            px[c] = (s + (s - bl) * amt * 1.4).round().clamp(0.0, 255.0) as u8;
        }
        px[3] = a[p + 3];
    });
    RgbaImage::from_raw(src.width(), src.height(), out).expect("valid sharp buffer")
}

/// Composite full document (with caching on preview=true so repeated calls hit in <0.1ms!).
pub fn composite_document(
    doc: &mut Document,
    preview: bool,
    display_mask_overlay: bool,
) -> Option<RgbaImage> {
    if doc.layers.is_empty() {
        return None;
    }
    if preview && !display_mask_overlay {
        if let Some((rev, ref cached)) = doc.cached_preview_composite {
            if rev == doc.composite_rev {
                return Some(cached.clone());
            }
        }
    }

    // Ensure every visible layer's adjusted image is computed (cached per-layer on preview!)
    let (w, h) = if preview {
        doc.preview_size()
    } else {
        doc.base_size
    };
    if w == 0 || h == 0 {
        return None;
    }

    let mut base = RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 0]));
    // Layers are ordered top-to-bottom in UI (`layers[0]` is topmost), so composite in reverse order!
    let n = doc.layers.len();
    for idx in (0..n).rev() {
        let layer_out = {
            let layer: &mut Layer = &mut doc.layers[idx];
            if !layer.visible {
                continue;
            }
            if preview {
                let need_recompute = match layer.cached_adjusted_preview {
                    Some((r, _)) => r != layer.cache_rev,
                    None => true,
                };
                if need_recompute {
                    let adj_img = apply_adjustments(&layer.preview_image, &layer.adjustments);
                    layer.cached_adjusted_preview = Some((layer.cache_rev, adj_img));
                }
                let img = layer.cached_adjusted_preview.as_ref().unwrap().1.clone();
                let mask = layer.preview_mask.clone();
                (img, mask, layer.blend_mode, layer.opacity)
            } else {
                let img = apply_adjustments(&layer.image, &layer.adjustments);
                let mask = layer.mask.clone();
                (img, mask, layer.blend_mode, layer.opacity)
            }
        };
        let (top_img, mask_opt, mode, opacity) = layer_out;
        let top_resized = if top_img.dimensions() != (w, h) {
            image::imageops::resize(&top_img, w, h, image::imageops::FilterType::Triangle)
        } else {
            top_img
        };
        base = blend_rgba(&base, &top_resized, mode, opacity, mask_opt.as_ref());
    }

    if display_mask_overlay {
        if let Some(mask) = doc.active_layer_ref().and_then(|l| {
            if preview {
                l.preview_mask.as_ref()
            } else {
                l.mask.as_ref()
            }
        }) {
            overlay_mask_tint(&mut base, mask);
        }
    }

    if preview && !display_mask_overlay {
        doc.cached_preview_composite = Some((doc.composite_rev, base.clone()));
    }
    Some(base)
}

pub fn composite_original(doc: &Document, preview: bool) -> Option<RgbaImage> {
    let layer = doc.layers.last()?;
    Some(if preview {
        layer.preview_image.clone()
    } else {
        layer.image.clone()
    })
}

fn overlay_mask_tint(img: &mut RgbaImage, mask: &GrayImage) {
    let (w, h) = img.dimensions();
    let m_res = if mask.dimensions() != (w, h) {
        image::imageops::resize(mask, w, h, image::imageops::FilterType::Nearest)
    } else {
        mask.clone()
    };
    let mr = m_res.as_raw();
    img.as_mut()
        .par_chunks_mut(4)
        .enumerate()
        .for_each(|(i, px)| {
            let masked = 1.0 - mr[i] as f32 / 255.0;
            if masked > 0.05 {
                let t = masked * 0.55;
                px[0] = (px[0] as f32 * (1.0 - t) + 232.0 * t).round() as u8;
                px[1] = (px[1] as f32 * (1.0 - t) + 70.0 * t).round() as u8;
                px[2] = (px[2] as f32 * (1.0 - t) + 70.0 * t).round() as u8;
            }
        });
}

#[derive(Debug, Clone, Serialize)]
pub struct WbSampleResult {
    pub gains: [f32; 3],
    pub temp_eq: i32,
    pub tint_eq: i32,
    pub sampled_rgb: [u8; 3],
}

/// Exact neutral-gray WB gains from median RGB in 9x9 patch around (x, y).
pub fn compute_exact_wb(src: &RgbaImage, x: i32, y: i32, radius: i32) -> Option<WbSampleResult> {
    let (w, h) = (src.width() as i32, src.height() as i32);
    if w == 0 || h == 0 {
        return None;
    }
    let cx = x.clamp(0, w - 1);
    let cy = y.clamp(0, h - 1);
    let (x0, x1) = ((cx - radius).max(0), (cx + radius).min(w - 1));
    let (y0, y1) = ((cy - radius).max(0), (cy + radius).min(h - 1));
    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();
    for yy in y0..=y1 {
        for xx in x0..=x1 {
            let p = src.get_pixel(xx as u32, yy as u32);
            rs.push(p[0] as f32);
            gs.push(p[1] as f32);
            bs.push(p[2] as f32);
        }
    }
    rs.sort_by(|a, b| a.total_cmp(b));
    gs.sort_by(|a, b| a.total_cmp(b));
    bs.sort_by(|a, b| a.total_cmp(b));
    let mid = rs.len() / 2;
    let (rm, gm, bm) = (rs[mid], gs[mid], bs[mid]);
    if rm < 2.0 || gm < 2.0 || bm < 2.0 {
        return None;
    }
    let wr = (gm / rm).clamp(0.45, 2.2);
    let wg = 1.0f32;
    let wb = (gm / bm).clamp(0.45, 2.2);
    let temp_eq = ((wr - wb) * 90.0).round().clamp(-100.0, 100.0) as i32;
    let tint_eq = (((wr + wb) * 0.5 - 1.0) * 140.0)
        .round()
        .clamp(-100.0, 100.0) as i32;
    Some(WbSampleResult {
        gains: [
            (wr * 10000.0).round() / 10000.0,
            wg,
            (wb * 10000.0).round() / 10000.0,
        ],
        temp_eq,
        tint_eq,
        sampled_rgb: [rm.round() as u8, gm.round() as u8, bm.round() as u8],
    })
}

/// Auto-detect brightest uniform near-neutral patch in preview image.
pub fn find_auto_wb_point(src: &RgbaImage) -> Option<(i32, i32)> {
    let (w, h) = (src.width() as i32, src.height() as i32);
    if w < 16 || h < 16 {
        return None;
    }
    let step = (w.min(h) / 48).max(8);
    let mut best_score = f32::NEG_INFINITY;
    let mut best = None;
    for y in (6..h - 6).step_by(step as usize) {
        for x in (6..w - 6).step_by(step as usize) {
            let mut sum = [0.0f32; 3];
            let mut sum_sq = 0.0f32;
            let mut max_c = 0.0f32;
            let mut n = 0.0f32;
            for yy in y - 4..=y + 4 {
                for xx in x - 4..=x + 4 {
                    let p = src.get_pixel(xx as u32, yy as u32);
                    let r = p[0] as f32;
                    let g = p[1] as f32;
                    let b = p[2] as f32;
                    sum[0] += r;
                    sum[1] += g;
                    sum[2] += b;
                    let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    sum_sq += l * l;
                    max_c = max_c.max(r).max(g).max(b);
                    n += 1.0;
                }
            }
            let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
            let lum = 0.2126 * mean[0] + 0.7152 * mean[1] + 0.0722 * mean[2];
            if lum < 75.0 || lum > 240.0 || max_c > 248.0 {
                continue;
            }
            let var = (sum_sq / n - lum * lum).max(0.0);
            let chroma = mean[0].max(mean[1]).max(mean[2]) - mean[0].min(mean[1]).min(mean[2]);
            let score = lum * 0.45 - chroma * 2.2 - var.sqrt() * 0.8;
            if score > best_score {
                best_score = score;
                best = Some((x, y));
            }
        }
    }
    best
}

/// Analyze image luminance and return balanced non-destructive adjustments.
pub fn compute_auto_levels(src: &RgbaImage) -> (f32, f32, i32, i32) {
    let mut bins = [0u64; 256];
    let mut total = 0u64;
    for px in src.pixels() {
        let l = (0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32)
            .round()
            .clamp(0.0, 255.0) as usize;
        bins[l] += 1;
        total += 1;
    }
    if total == 0 {
        return (1.0, 1.0, 0, 0);
    }
    let pct = |p: f64| -> f32 {
        let target = (total as f64 * p) as u64;
        let mut acc = 0u64;
        for (i, &c) in bins.iter().enumerate() {
            acc += c;
            if acc >= target {
                return i as f32;
            }
        }
        255.0
    };
    let lo = pct(0.005);
    let mid = pct(0.5);
    let hi = pct(0.995);
    let span = (hi - lo).max(30.0);
    let contrast = (225.0 / span).clamp(0.85, 1.55);
    let brightness = (1.0 + (122.0 - mid) / 360.0).clamp(0.75, 1.35);
    let shadows = ((42.0 - lo) * 0.8).round().clamp(-30.0, 55.0) as i32;
    let highlights = ((220.0 - hi) * 0.6).round().clamp(-45.0, 25.0) as i32;
    (
        (brightness * 100.0).round() / 100.0,
        (contrast * 100.0).round() / 100.0,
        shadows,
        highlights,
    )
}

#[derive(Debug, Clone)]
pub struct Histogram {
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    pub l: [u32; 256],
    pub max_val: u32,
}

impl Histogram {
    pub fn from_rgba(img: &RgbaImage) -> Self {
        let mut r = [0u32; 256];
        let mut g = [0u32; 256];
        let mut b = [0u32; 256];
        let mut l = [0u32; 256];
        // Stride-sample large previews cleanly for sub-millisecond histogram update
        let raw = img.as_raw();
        let stride = (raw.len() / 4 / 60_000).max(1) * 4;
        for i in (0..raw.len()).step_by(stride) {
            let rv = raw[i] as usize;
            let gv = raw[i + 1] as usize;
            let bv = raw[i + 2] as usize;
            let lv = (0.2126 * rv as f32 + 0.7152 * gv as f32 + 0.0722 * bv as f32)
                .round()
                .clamp(0.0, 255.0) as usize;
            r[rv] += 1;
            g[gv] += 1;
            b[bv] += 1;
            l[lv] += 1;
        }
        // Exclude pure black/white spike bins (0, 255) so curve histogram stays readable
        let max_val = (1..255)
            .map(|i| l[i].max(r[i]).max(g[i]).max(b[i]))
            .max()
            .unwrap_or(1)
            .max(1);
        Self {
            r,
            g,
            b,
            l,
            max_val,
        }
    }
}

pub fn blend_mode_list() -> &'static [BlendMode] {
    &BlendMode::ALL
}
