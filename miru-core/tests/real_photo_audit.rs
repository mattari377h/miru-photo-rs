use image::imageops::FilterType;
use image::RgbaImage;
use miru_core::cutout::auto_cutout_subject;
use miru_core::export::export_document;
use miru_core::model::{BlendMode, CurveChannel, Document, Layer, RawMode};
use miru_core::pipeline::{composite_document, compute_auto_levels, compute_exact_wb};
use miru_core::raw::decode_image_file;
use miru_core::tools::{crop_doc, duplicate_active_layer, flip_doc, render_text_layer, rotate_doc};
use std::path::Path;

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
    let total_c = (n * 3.0) as u64;
    let target99 = (total_c as f64 * 0.99) as u64;
    let mut acc = 0u64;
    let mut p99 = 0.0f64;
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
fn real_photo_preview_vs_export_audit() {
    let p7100_owned =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../test_samples/real_product/DSC_7100.JPG");
    let p7100 = p7100_owned.as_path();
    let p7096_owned =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../test_samples/real_product/DSC_7096.JPG");
    let p7096 = p7096_owned.as_path();
    if !p7100.exists() || !p7096.exists() {
        eprintln!("SKIP: real_product files missing");
        return;
    }

    let _tmp = tempfile::tempdir().unwrap();
    let out_owned = std::env::var_os("MIRU_AUDIT_OUT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| _tmp.path().join("real_audit"));
    let out_dir = out_owned.as_path();
    std::fs::create_dir_all(out_dir).unwrap();

    // 1. Decode DSC_7100.JPG & check baseline preview vs export
    let img = decode_image_file(p7100, RawMode::CameraSrgb).expect("decode 7100");
    println!("DSC_7100 loaded: {}x{}", img.width(), img.height());

    let mut base_doc = Document::from_dynamic(img.clone(), Some(p7100.to_string_lossy().into()));
    let base_prev = composite_document(&mut base_doc, true, false).unwrap();

    // Helper: run scenario, verify diff vs baseline, verify preview vs exported PNG & JPG
    let run_case = |label: &str, setup: &dyn Fn(&mut Document), save_jpg: bool| {
        let mut d = Document::from_dynamic(img.clone(), None);
        setup(&mut d);
        if let Some(l) = d.active_layer_mut() {
            l.bump_dirty();
        }
        d.invalidate_composite();
        let prev = composite_document(&mut d, true, false).unwrap();
        let (mae_vs_base, _, _, _) = diff_stats(&base_prev, &prev);

        let png_path = out_dir.join(format!("{label}.png"));
        let (ew, eh, eb) = export_document(&mut d, &png_path).unwrap();
        let exp_png = image::open(&png_path).unwrap().to_rgba8();
        let (mae_p, p99_p, max_p, dch_p) = diff_stats(&prev, &exp_png);

        let jpg_info = if save_jpg {
            let jp = out_dir.join(format!("{label}.jpg"));
            export_document(&mut d, &jp).unwrap();
            let ej = image::open(&jp).unwrap().to_rgba8();
            let (mj, p99j, maxj, dchj) = diff_stats(&prev, &ej);
            format!(
                " | JPG MAE={mj:.2} P99={p99j:.0} Max={maxj} dRGB=[{:.2},{:.2},{:.2}]",
                dchj[0], dchj[1], dchj[2]
            )
        } else {
            String::new()
        };

        let kb = eb / 1024;
        println!(
            "[{label:22}] vsBase={mae_vs_base:5.2} | PNG({ew}x{eh},{kb}KB) MAE={mae_p:4.2} P99={p99_p:3.0} Max={max_p:3} dRGB=[{:+.2},{:+.2},{:+.2}]{jpg_info}",
            dch_p[0], dch_p[1], dch_p[2]
        );
    };

    run_case("00_noop", &|_| {}, true);
    run_case(
        "01_exposure_p05",
        &|d| {
            d.layers[0].adjustments.exposure = 0.5;
        },
        false,
    );
    run_case(
        "02_bright_contrast",
        &|d| {
            d.layers[0].adjustments.brightness = 1.15;
            d.layers[0].adjustments.contrast = 1.2;
        },
        false,
    );
    run_case(
        "03_sat_p40",
        &|d| {
            d.layers[0].adjustments.saturation = 1.4;
        },
        false,
    );
    run_case(
        "04_shadows_hi",
        &|d| {
            d.layers[0].adjustments.shadows = 45;
            d.layers[0].adjustments.highlights = -35;
        },
        false,
    );
    run_case(
        "05_temp_tint",
        &|d| {
            d.layers[0].adjustments.temperature = 25;
            d.layers[0].adjustments.tint = 15;
        },
        false,
    );
    run_case(
        "06_vignette_m60",
        &|d| {
            d.layers[0].adjustments.vignette = -60;
        },
        false,
    );
    run_case(
        "07_grayscale",
        &|d| {
            d.layers[0].adjustments.grayscale = true;
        },
        false,
    );
    run_case(
        "08_tone_curve",
        &|d| {
            *d.layers[0]
                .adjustments
                .tone_curves
                .channel_mut(CurveChannel::Rgb) =
                vec![[0.0, 0.0], [64.0, 48.0], [192.0, 214.0], [255.0, 255.0]];
        },
        false,
    );
    run_case(
        "09_sharpness_200",
        &|d| {
            d.layers[0].adjustments.sharpness = 2.0;
        },
        false,
    );
    run_case(
        "10_blur_30",
        &|d| {
            d.layers[0].adjustments.blur = 3.0;
        },
        false,
    );
    run_case(
        "11_combo_all_color",
        &|d| {
            let a = &mut d.layers[0].adjustments;
            a.exposure = 0.35;
            a.brightness = 1.06;
            a.contrast = 1.16;
            a.saturation = 1.22;
            a.shadows = 38;
            a.highlights = -25;
            a.temperature = 14;
            a.tint = 6;
            a.vignette = -30;
            *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                vec![[0.0, 0.0], [70.0, 58.0], [185.0, 204.0], [255.0, 255.0]];
        },
        true,
    );
    run_case(
        "12_combo_color_sharp",
        &|d| {
            let a = &mut d.layers[0].adjustments;
            a.exposure = 0.35;
            a.contrast = 1.16;
            a.shadows = 38;
            a.highlights = -25;
            a.sharpness = 1.8;
            a.blur = 1.5;
        },
        true,
    );
    run_case(
        "13_layer_blend_text",
        &|d| {
            duplicate_active_layer(d);
            d.layers[0].blend_mode = BlendMode::Multiply;
            d.layers[0].opacity = 0.45;
            d.layers[0].bump_dirty();
            let txt = render_text_layer(d.base_size, "REAL PHOTO TEST", 220.0, [232, 184, 74, 255]);
            d.layers.insert(0, Layer::new("Text", txt));
            d.active_layer = 0;
        },
        true,
    );
    run_case(
        "14_auto_cutout",
        &|d| {
            let m = auto_cutout_subject(&d.layers[0].image);
            d.layers[0].set_mask(Some(m));
        },
        false,
    );
    run_case(
        "15_auto_levels",
        &|d| {
            let (br, co, sh, hi) = compute_auto_levels(&d.layers[0].preview_image);
            let a = &mut d.layers[0].adjustments;
            a.brightness = br;
            a.contrast = co;
            a.shadows = sh;
            a.highlights = hi;
        },
        false,
    );
    run_case(
        "16_crop_rot_flip",
        &|d| {
            assert!(crop_doc(d, 100.0, 100.0, 1200.0, 1000.0));
            rotate_doc(d, 90);
            flip_doc(d, true);
        },
        false,
    );

    // 2. DSC_7096 exact WB on the white box region (~center-left upper white border)
    let img7096 = decode_image_file(p7096, RawMode::CameraSrgb).expect("decode 7096");
    let mut d96 = Document::from_dynamic(img7096, None);
    let (pw, ph) = d96.preview_size();
    // Upper white box margin inside preview
    let wb_res = compute_exact_wb(
        &d96.layers[0].preview_image,
        (pw / 2) as i32,
        (ph as f32 * 0.24) as i32,
        6,
    )
    .expect("wb");
    d96.layers[0].adjustments.wb_gains = Some(wb_res.gains);
    d96.layers[0].adjustments.temperature = wb_res.temp_eq;
    d96.layers[0].adjustments.tint = wb_res.tint_eq;
    d96.layers[0].bump_dirty();
    d96.invalidate_composite();
    let prev96 = composite_document(&mut d96, true, false).unwrap();
    let px = prev96.get_pixel(pw / 2, (ph as f32 * 0.24) as u32);
    let p96_out = out_dir.join("17_7096_wb.jpg");
    export_document(&mut d96, &p96_out).unwrap();
    let e96 = image::open(&p96_out).unwrap().to_rgba8();
    let (m96, p99_96, max96, dch96) = diff_stats(&prev96, &e96);
    println!(
        "[17_7096_wb            ] sampled={:?} gains={:?} -> prev_px=[{},{},{}] | JPG MAE={m96:.2} P99={p99_96:.0} Max={max96} dRGB=[{:+.2},{:+.2},{:+.2}]",
        wb_res.sampled_rgb, wb_res.gains, px[0], px[1], px[2], dch96[0], dch96[1], dch96[2]
    );
    assert!(
        (px[0] as i32 - px[1] as i32).abs() <= 2 && (px[2] as i32 - px[1] as i32).abs() <= 2,
        "WB not neutral: {:?}",
        px
    );
}

#[test]
fn real_outdoor_landscape_audit() {
    let land_owned = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../test_samples/real_landscape/landscape_garden_arch.jpg");
    let land = land_owned.as_path();
    let shelf_owned = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../test_samples/real_landscape/nikon_shelf.jpg");
    let shelf = shelf_owned.as_path();
    if !land.exists() {
        eprintln!("SKIP: real_landscape files missing");
        return;
    }
    let _tmp = tempfile::tempdir().unwrap();
    let out_owned = std::env::var_os("MIRU_AUDIT_OUT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| _tmp.path().join("landscape_audit"));
    let out_dir = out_owned.as_path();
    std::fs::create_dir_all(out_dir).unwrap();

    let img = decode_image_file(land, RawMode::CameraSrgb).expect("decode landscape");
    println!("LANDSCAPE loaded: {}x{}", img.width(), img.height());

    let mut base_doc = Document::from_dynamic(img.clone(), None);
    let base_prev = composite_document(&mut base_doc, true, false).unwrap();
    let base_jpg = out_dir.join("00_before.jpg");
    export_document(&mut base_doc, &base_jpg).unwrap();

    let run = |label: &str, setup: &dyn Fn(&mut Document), save_jpg: bool| {
        let mut d = Document::from_dynamic(img.clone(), None);
        setup(&mut d);
        if let Some(l) = d.active_layer_mut() {
            l.bump_dirty();
        }
        d.invalidate_composite();
        let prev = composite_document(&mut d, true, false).unwrap();
        let (vs_base, _, _, _) = diff_stats(&base_prev, &prev);
        let p_png = out_dir.join(format!("{label}.png"));
        let (ew, eh, eb) = export_document(&mut d, &p_png).unwrap();
        let exp_png = image::open(&p_png).unwrap().to_rgba8();
        let (mp, p99p, maxp, dch) = diff_stats(&prev, &exp_png);
        let jinfo = if save_jpg {
            let p_jpg = out_dir.join(format!("{label}.jpg"));
            export_document(&mut d, &p_jpg).unwrap();
            let ej = image::open(&p_jpg).unwrap().to_rgba8();
            let (mj, p99j, maxj, dchj) = diff_stats(&prev, &ej);
            format!(
                " | JPG MAE={mj:.2} P99={p99j:.0} Max={maxj} dRGB=[{:+.2},{:+.2},{:+.2}]",
                dchj[0], dchj[1], dchj[2]
            )
        } else {
            String::new()
        };
        println!(
            "[LAND {label:18}] vsBase={vs_base:5.2} | PNG({ew}x{eh},{}KB) MAE={mp:.2} P99={p99p:.0} Max={maxp:3} dRGB=[{:+.2},{:+.2},{:+.2}]{jinfo}",
            eb / 1024, dch[0], dch[1], dch[2]
        );
    };

    run("00_noop", &|_| {}, false);
    run(
        "01_color_only",
        &|d| {
            let a = &mut d.layers[0].adjustments;
            a.exposure = 0.25;
            a.contrast = 1.18;
            a.saturation = 1.28;
            a.shadows = 42;
            a.highlights = -35;
            a.temperature = 10;
            a.vignette = -25;
            *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                vec![[0.0, 0.0], [64.0, 52.0], [192.0, 208.0], [255.0, 255.0]];
        },
        true,
    );
    run(
        "01_sharp_only_145",
        &|d| {
            d.layers[0].adjustments.sharpness = 1.45;
        },
        false,
    );
    run(
        "01_landscape_vivid",
        &|d| {
            let a = &mut d.layers[0].adjustments;
            a.exposure = 0.25;
            a.contrast = 1.18;
            a.saturation = 1.28;
            a.shadows = 42;
            a.highlights = -35;
            a.temperature = 10;
            a.vignette = -25;
            a.sharpness = 1.45;
            *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                vec![[0.0, 0.0], [64.0, 52.0], [192.0, 208.0], [255.0, 255.0]];
        },
        true,
    );

    run(
        "02_blur_25",
        &|d| {
            d.layers[0].adjustments.blur = 2.5;
        },
        true,
    );

    run(
        "03_bw_dramatic",
        &|d| {
            let a = &mut d.layers[0].adjustments;
            a.grayscale = true;
            a.contrast = 1.35;
            a.shadows = 20;
            a.highlights = -30;
            a.vignette = -45;
        },
        true,
    );

    run(
        "04_wb_tile_wall",
        &|d| {
            let (pw, ph) = d.preview_size();
            // White architectural tile wall (~upper-right of arch)
            let wb = compute_exact_wb(
                &d.layers[0].preview_image,
                (pw as f32 * 0.72) as i32,
                (ph as f32 * 0.44) as i32,
                4,
            )
            .expect("wb wall");
            d.layers[0].adjustments.wb_gains = Some(wb.gains);
            println!(
                "  WB tile wall sampled={:?} gains={:?}",
                wb.sampled_rgb, wb.gains
            );
        },
        true,
    );

    if shelf.exists() {
        let s_img = decode_image_file(shelf, RawMode::CameraSrgb).expect("decode shelf");
        println!(
            "NIKON_SHELF EXIF-transposed size: {}x{}",
            s_img.width(),
            s_img.height()
        );
        let mut ds = Document::from_dynamic(s_img, None);
        export_document(&mut ds, &out_dir.join("05_nikon_shelf_upright.jpg")).unwrap();
    }
}
