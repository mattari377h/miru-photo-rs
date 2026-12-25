use image::imageops::FilterType;
use image::RgbaImage;
use miru_core::export::export_document;
use miru_core::model::{CurveChannel, Document, RawMode};
use miru_core::pipeline::{composite_document, compute_exact_wb};
use miru_core::raw::decode_image_file;
use std::path::Path;
use std::time::Instant;

fn diff_stats(prev: &RgbaImage, exp_full: &RgbaImage) -> (f64, f64, u8, [f64; 3]) {
    let (pw, ph) = prev.dimensions();
    let exp_res = if exp_full.dimensions() != (pw, ph) {
        image::imageops::resize(exp_full, pw, ph, FilterType::Triangle)
    } else {
        exp_full.clone()
    };
    let n = (pw as u64 * ph as u64) as f64;
    let mut sum_abs = 0.0f64;
    let mut sum_ch = [0.0f64; 3];
    let mut max_d = 0u8;
    let mut hist = [0u64; 256];
    for (a, b) in prev.pixels().zip(exp_res.pixels()) {
        for c in 0..3 {
            let d = (a[c] as i32 - b[c] as i32).unsigned_abs() as u8;
            sum_abs += d as f64;
            sum_ch[c] += b[c] as f64 - a[c] as f64;
            if d > max_d {
                max_d = d;
            }
            hist[d as usize] += 1;
        }
    }
    let target99 = (n * 3.0 * 0.99) as u64;
    let mut acc = 0u64;
    let mut p99 = 0.0;
    for (v, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc >= target99 {
            p99 = v as f64;
            break;
        }
    }
    (
        sum_abs / (n * 3.0),
        p99,
        max_d,
        [sum_ch[0] / n, sum_ch[1] / n, sum_ch[2] / n],
    )
}

#[test]
fn cc0_raw_and_landscape_audit() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../test_samples/cc0_raw");
    let base = base.as_path();
    let _tmp = tempfile::tempdir().unwrap();
    let out_owned = std::env::var_os("MIRU_AUDIT_OUT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| _tmp.path().join("cc0_audit"));
    let out = out_owned.as_path();
    std::fs::create_dir_all(out).unwrap();

    // 1. Real Nikon D700 & Z6 NEF RAW modes comparison!
    for nef_name in ["Nikon_D700_CC0.NEF", "Nikon_Z6_CC0.NEF"] {
        let p = base.join(nef_name);
        if !p.exists() {
            continue;
        }
        let t0 = Instant::now();
        let cam = decode_image_file(&p, RawMode::CameraSrgb).expect("cam srgb");
        let dt_cam = t0.elapsed().as_secs_f32() * 1000.0;
        let cam_rgba = cam.to_rgba8();
        let mut d_cam = Document::from_dynamic(cam.clone(), None);
        let cam_prev = composite_document(&mut d_cam, true, false).unwrap();

        let t1 = Instant::now();
        match decode_image_file(&p, RawMode::RawSrgb) {
            Ok(raw_img) => {
                let dt_raw = t1.elapsed().as_secs_f32() * 1000.0;
                let mut d_raw = Document::from_dynamic(raw_img.clone(), None);
                let raw_prev = composite_document(&mut d_raw, true, false).unwrap();
                let (mae, p99, max_d, drgb) = diff_stats(&cam_prev, &raw_prev);
                println!(
                    "[{nef_name}] camera_srgb: {}x{} ({dt_cam:.1}ms) | raw_srgb: {}x{} ({dt_raw:.1}ms) | raw-vs-cam MAE={mae:.1} P99={p99:.0} Max={max_d} dRGB=[{:+.1},{:+.1},{:+.1}]",
                    cam_rgba.width(), cam_rgba.height(), raw_img.width(), raw_img.height(), drgb[0], drgb[1], drgb[2]
                );
                // Save preview thumbnails for side-by-side visual check!
                image::DynamicImage::ImageRgba8(image::imageops::resize(
                    &cam_prev,
                    1000,
                    1000 * cam_prev.height() / cam_prev.width(),
                    FilterType::Triangle,
                ))
                .to_rgb8()
                .save(out.join(format!("{nef_name}_camera_srgb.jpg")))
                .unwrap();
                image::DynamicImage::ImageRgba8(image::imageops::resize(
                    &raw_prev,
                    1000,
                    1000 * raw_prev.height() / raw_prev.width(),
                    FilterType::Triangle,
                ))
                .to_rgb8()
                .save(out.join(format!("{nef_name}_raw_srgb.jpg")))
                .unwrap();
            }
            Err(e) => {
                println!(
                    "[{nef_name}] camera_srgb: {}x{} ({dt_cam:.1}ms) | raw_srgb ERROR: {e}",
                    cam_rgba.width(),
                    cam_rgba.height()
                );
            }
        }
        if nef_name == "Nikon_D700_CC0.NEF" {
            if let Ok(flat_img) = decode_image_file(&p, RawMode::Flat) {
                let mut d_flat = Document::from_dynamic(flat_img, None);
                let flat_prev = composite_document(&mut d_flat, true, false).unwrap();
                let (mae, p99, max_d, drgb) = diff_stats(&cam_prev, &flat_prev);
                println!(
                    "[{nef_name}] flat-vs-cam MAE={mae:.1} P99={p99:.0} Max={max_d} dRGB=[{:+.1},{:+.1},{:+.1}]",
                    drgb[0], drgb[1], drgb[2]
                );
            }
        }
    }

    // 2. Eibsee Alps (15.9MP) real outdoor landscape vivid edit + Preview vs Export
    let eib = base.join("Eibsee_Alps_CC0.jpg");
    if eib.exists() {
        let t0 = Instant::now();
        let img = decode_image_file(&eib, RawMode::CameraSrgb).expect("eibsee");
        let dt_dec = t0.elapsed().as_secs_f32() * 1000.0;
        let mut d = Document::from_dynamic(img, None);
        {
            let a = &mut d.layers[0].adjustments;
            a.exposure = 0.2;
            a.contrast = 1.15;
            a.saturation = 1.24;
            a.shadows = 35;
            a.highlights = -25;
            a.temperature = 8;
            a.vignette = -22;
            a.sharpness = 1.3;
            *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                vec![[0.0, 0.0], [64.0, 54.0], [192.0, 206.0], [255.0, 255.0]];
            d.layers[0].bump_dirty();
        }
        d.invalidate_composite();
        let t1 = Instant::now();
        let prev = composite_document(&mut d, true, false).unwrap();
        let dt_fx = t1.elapsed().as_secs_f32() * 1000.0;
        let ej = out.join("eibsee_vivid.jpg");
        let (ew, eh, eb) = export_document(&mut d, &ej).unwrap();
        let exp = image::open(&ej).unwrap().to_rgba8();
        let (mae, p99, max_d, drgb) = diff_stats(&prev, &exp);
        println!(
            "[Eibsee_Alps_CC0.jpg] dec={dt_dec:.1}ms | fx={dt_fx:.1}ms | exp=({ew}x{eh},{}KB) | JPG MAE={mae:.2} P99={p99:.0} Max={max_d} dRGB=[{:+.2},{:+.2},{:+.2}]",
            eb / 1024, drgb[0], drgb[1], drgb[2]
        );
        image::DynamicImage::ImageRgba8(prev)
            .to_rgb8()
            .save(out.join("eibsee_prev.jpg"))
            .unwrap();
    }

    // 3. Mt. Fuji sunset (90.5MP = 11650x7767!!) extreme stress test!
    let fuji = base.join("Mount_Fuji_sunset_CC0.jpg");
    if fuji.exists() {
        let t0 = Instant::now();
        match decode_image_file(&fuji, RawMode::CameraSrgb) {
            Ok(img) => {
                let dt_dec = t0.elapsed().as_secs_f32() * 1000.0;
                let (fw, fh) = (img.width(), img.height());
                let mut d = Document::from_dynamic(img, None);
                {
                    let a = &mut d.layers[0].adjustments;
                    a.exposure = 0.18;
                    a.contrast = 1.14;
                    a.saturation = 1.2;
                    a.shadows = 28;
                    a.highlights = -22;
                    a.temperature = 10;
                    d.layers[0].bump_dirty();
                }
                d.invalidate_composite();
                let t1 = Instant::now();
                let prev = composite_document(&mut d, true, false).unwrap();
                let dt_fx = t1.elapsed().as_secs_f32() * 1000.0;
                let wb_opt = compute_exact_wb(
                    &d.layers[0].preview_image,
                    (prev.width() as f32 * 0.5) as i32,
                    (prev.height() as f32 * 0.48) as i32,
                    4,
                );
                let out_prev = out.join("fuji_vivid_preview.jpg");
                image::DynamicImage::ImageRgba8(prev.clone())
                    .to_rgb8()
                    .save(&out_prev)
                    .unwrap();
                // Full-resolution 90.5MP export + preview-vs-export diff!
                let out_full = out.join("fuji_vivid_90mp.jpg");
                let te = Instant::now();
                let (ew, eh, eb) = export_document(&mut d, &out_full).expect("90mp export");
                let dt_exp = te.elapsed().as_secs_f32() * 1000.0;
                let exp_img = decode_image_file(&out_full, RawMode::CameraSrgb)
                    .expect("re-read 90mp")
                    .to_rgba8();
                let (mae, p99, max_d, drgb) = diff_stats(&prev, &exp_img);
                println!(
                    "[Mount_Fuji_90MP] dec={dt_dec:.1}ms | size={fw}x{fh} | preview={:?} fx={dt_fx:.1}ms | export={ew}x{eh} ({}MB, {dt_exp:.0}ms) | JPG MAE={mae:.2} P99={p99:.0} Max={max_d} dRGB=[{:+.2},{:+.2},{:+.2}] | snow_wb={:?}",
                    prev.dimensions(), eb / (1024 * 1024), drgb[0], drgb[1], drgb[2], wb_opt.map(|w| w.sampled_rgb)
                );
            }
            Err(e) => {
                println!("[Mount_Fuji_90MP] DECODE ERROR: {e}");
            }
        }
    }
}
