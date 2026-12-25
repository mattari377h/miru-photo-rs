use image::{imageops::FilterType, GrayImage, Luma, RgbaImage};
use rayon::prelude::*;
use std::collections::VecDeque;

/// Pure-Rust fast offline subject cutout (border-sampled K-Means + center prior + connected components + feather).
pub fn auto_cutout_subject(src: &RgbaImage) -> GrayImage {
    let (orig_w, orig_h) = src.dimensions();
    let max_dim = 480u32;
    let scale = (max_dim as f32 / orig_w.max(orig_h).max(1) as f32).min(1.0);
    let sw = ((orig_w as f32 * scale).round() as u32).max(24);
    let sh = ((orig_h as f32 * scale).round() as u32).max(24);
    let small = image::imageops::resize(src, sw, sh, FilterType::Triangle);

    let w = sw as usize;
    let h = sh as usize;
    let pad = (w.min(h) / 16).max(3);

    // Collect border ring pixels for multi-tone background clustering
    let mut samples: Vec<[f32; 3]> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if y < pad || y >= h - pad || x < pad || x >= w - pad {
                let p = small.get_pixel(x as u32, y as u32);
                samples.push([p[0] as f32, p[1] as f32, p[2] as f32]);
            }
        }
    }
    let step = (samples.len() / 600).max(1);
    let sub: Vec<[f32; 3]> = samples.into_iter().step_by(step).collect();
    let centers = kmeans_3(&sub);

    // Distance map weighted with gentle spatial center prior
    let mut scores = vec![0.0f32; w * h];
    scores.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let ny = (y as f32 - h as f32 * 0.5) / (h as f32 * 0.5).max(1.0);
        for (x, slot) in row.iter_mut().enumerate() {
            let p = small.get_pixel(x as u32, y as u32);
            let px = [p[0] as f32, p[1] as f32, p[2] as f32];
            let mut best = f32::MAX;
            for c in &centers {
                let dr = px[0] - c[0];
                let dg = px[1] - c[1];
                let db = px[2] - c[2];
                let d = (dr * dr + dg * dg + db * db).sqrt();
                if d < best {
                    best = d;
                }
            }
            let nx = (x as f32 - w as f32 * 0.5) / (w as f32 * 0.5).max(1.0);
            let prior = (1.25 - 0.55 * (nx * nx + ny * ny)).clamp(0.35, 1.15);
            *slot = best * prior;
        }
    });

    let mut sorted = scores.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let thr = sorted[(sorted.len() * 52) / 100].max(18.0);
    let mut fg: Vec<bool> = scores.iter().map(|&s| s > thr).collect();

    // Closing (dilate -> erode) + flood-fill interior holes + keep dominant components
    fg = morph_dilate(&fg, w, h, 2);
    fg = morph_erode(&fg, w, h, 2);
    fg = fill_holes(&fg, w, h);
    fg = keep_major_components(&fg, w, h, 0.18);

    // Feather small mask and resize back to original resolution
    let mut mask_small = GrayImage::new(sw, sh);
    for y in 0..h {
        for x in 0..w {
            mask_small.put_pixel(
                x as u32,
                y as u32,
                Luma([if fg[y * w + x] { 255 } else { 0 }]),
            );
        }
    }
    let feathered = image::imageops::blur(&mask_small, 2.0);
    image::imageops::resize(&feathered, orig_w, orig_h, FilterType::Triangle)
}

fn kmeans_3(pts: &[[f32; 3]]) -> Vec<[f32; 3]> {
    if pts.is_empty() {
        return vec![[0.0, 0.0, 0.0]];
    }
    // Deterministic spread initialization
    let k = 3.min(pts.len());
    let mut centers: Vec<[f32; 3]> = (0..k).map(|i| pts[(i * pts.len()) / k]).collect();
    for _ in 0..8 {
        let mut sum = vec![[0.0f32; 3]; k];
        let mut cnt = vec![0u32; k];
        for p in pts {
            let mut best_i = 0;
            let mut best_d = f32::MAX;
            for (i, c) in centers.iter().enumerate() {
                let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
                if d < best_d {
                    best_d = d;
                    best_i = i;
                }
            }
            sum[best_i][0] += p[0];
            sum[best_i][1] += p[1];
            sum[best_i][2] += p[2];
            cnt[best_i] += 1;
        }
        for i in 0..k {
            if cnt[i] > 0 {
                centers[i] = [
                    sum[i][0] / cnt[i] as f32,
                    sum[i][1] / cnt[i] as f32,
                    sum[i][2] / cnt[i] as f32,
                ];
            }
        }
    }
    centers
}

fn morph_dilate(src: &[bool], w: usize, h: usize, iters: usize) -> Vec<bool> {
    let mut cur = src.to_vec();
    for _ in 0..iters {
        let mut next = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut any = false;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0
                            && nx < w as isize
                            && ny >= 0
                            && ny < h as isize
                            && cur[ny as usize * w + nx as usize]
                        {
                            any = true;
                        }
                    }
                }
                next[y * w + x] = any;
            }
        }
        cur = next;
    }
    cur
}

fn morph_erode(src: &[bool], w: usize, h: usize, iters: usize) -> Vec<bool> {
    let mut cur = src.to_vec();
    for _ in 0..iters {
        let mut next = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut all = true;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0
                            && nx < w as isize
                            && ny >= 0
                            && ny < h as isize
                            && !cur[ny as usize * w + nx as usize]
                        {
                            all = false;
                        }
                    }
                }
                next[y * w + x] = all;
            }
        }
        cur = next;
    }
    cur
}

fn fill_holes(src: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut bg = vec![false; w * h];
    let mut q = VecDeque::new();
    for x in 0..w {
        if !src[x] {
            bg[x] = true;
            q.push_back((x, 0));
        }
        let bot = (h - 1) * w + x;
        if !src[bot] {
            bg[bot] = true;
            q.push_back((x, h - 1));
        }
    }
    for y in 0..h {
        if !src[y * w] {
            bg[y * w] = true;
            q.push_back((0, y));
        }
        let rt = y * w + (w - 1);
        if !src[rt] {
            bg[rt] = true;
            q.push_back((w - 1, y));
        }
    }
    while let Some((x, y)) = q.pop_front() {
        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                let i = ny as usize * w + nx as usize;
                if !src[i] && !bg[i] {
                    bg[i] = true;
                    q.push_back((nx as usize, ny as usize));
                }
            }
        }
    }
    bg.into_iter().map(|is_bg| !is_bg).collect()
}

fn keep_major_components(src: &[bool], w: usize, h: usize, min_frac: f32) -> Vec<bool> {
    let mut lbl = vec![0u32; w * h];
    let mut sizes = vec![0usize];
    let mut next_lbl = 1u32;
    let mut q = VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if src[i] && lbl[i] == 0 {
                lbl[i] = next_lbl;
                let mut sz = 1;
                q.push_back((x, y));
                while let Some((cx, cy)) = q.pop_front() {
                    for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                            let ni = ny as usize * w + nx as usize;
                            if src[ni] && lbl[ni] == 0 {
                                lbl[ni] = next_lbl;
                                sz += 1;
                                q.push_back((nx as usize, ny as usize));
                            }
                        }
                    }
                }
                sizes.push(sz);
                next_lbl += 1;
            }
        }
    }
    let max_sz = *sizes.iter().max().unwrap_or(&0) as f32;
    if max_sz <= 0.0 {
        return src.to_vec();
    }
    let keep_thr = max_sz * min_frac;
    lbl.into_iter()
        .map(|l| l > 0 && (sizes[l as usize] as f32) >= keep_thr)
        .collect()
}
