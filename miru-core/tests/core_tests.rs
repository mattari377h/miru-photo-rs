use image::{Rgba, RgbaImage};
use miru_core::cutout::auto_cutout_subject;
use miru_core::export::export_document;
use miru_core::model::{Adjustments, BlendMode, CurveChannel, Document, Layer, RawMode};
use miru_core::pipeline::{
    apply_adjustments, composite_document, compute_auto_levels, compute_exact_wb, Histogram,
};
use miru_core::raw::decode_image_file;
use miru_core::tools::{
    apply_brush_dab, apply_healing_brush, apply_selection_action, blend_rgba, crop_doc,
    duplicate_active_layer, flatten_doc, flip_doc, merge_down_active_layer, move_active_layer_down,
    move_active_layer_up, render_text_layer, resize_doc, rotate_doc,
};
use std::path::Path;
use std::time::Instant;

fn make_test_photo(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let r = (20.0 + 180.0 * (x as f32 / w as f32)) as u8;
            let g = (30.0 + 180.0 * (x as f32 / w as f32)) as u8;
            let b = (60.0 + 170.0 * (x as f32 / w as f32)) as u8;
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
    // Blue-cast neutral target patch at (80, 120)
    for y in 110..130 {
        for x in 70..90 {
            img.put_pixel(x, y, Rgba([110, 130, 180, 255]));
        }
    }
    // Bright red spot at (240, 60) for healing brush test
    for y in 55..65 {
        for x in 235..245 {
            img.put_pixel(x, y, Rgba([255, 40, 40, 255]));
        }
    }
    img
}

#[test]
fn test_wb_exact_and_idempotent() {
    let photo = make_test_photo(320, 240);
    let wb1 = compute_exact_wb(&photo, 80, 120, 4).expect("wb1");
    assert!(wb1.temp_eq > 0, "blue patch must shift warmer: {:?}", wb1);
    let adj = Adjustments {
        wb_gains: Some(wb1.gains),
        ..Adjustments::default()
    };
    let out = apply_adjustments(&photo, &adj);
    let p = out.get_pixel(80, 120);
    assert!(
        (p[0] as i32 - p[1] as i32).abs() <= 2,
        "R-G mismatch: {:?}",
        p
    );
    assert!(
        (p[2] as i32 - p[1] as i32).abs() <= 2,
        "B-G mismatch: {:?}",
        p
    );
    // Re-sampling unadjusted layer stays identical
    let wb2 = compute_exact_wb(&photo, 80, 120, 4).expect("wb2");
    assert_eq!(wb1.gains, wb2.gains);
}

#[test]
fn test_exposure_tint_vignette_curve_composition() {
    let photo = make_test_photo(320, 240);
    let base_mean: f32 = photo.pixels().map(|p| p[0] as f32).sum::<f32>() / (320.0 * 240.0);

    let a_m = Adjustments {
        exposure: -1.0,
        ..Adjustments::default()
    };
    let m_mean: f32 = apply_adjustments(&photo, &a_m)
        .pixels()
        .map(|p| p[0] as f32)
        .sum::<f32>()
        / (320.0 * 240.0);

    let a_p = Adjustments {
        exposure: 1.0,
        ..Adjustments::default()
    };
    let p_mean: f32 = apply_adjustments(&photo, &a_p)
        .pixels()
        .map(|p| p[0] as f32)
        .sum::<f32>()
        / (320.0 * 240.0);
    assert!(m_mean < base_mean && base_mean < p_mean);

    // Vignette
    let a_vm = Adjustments {
        vignette: -80,
        ..Adjustments::default()
    };
    let o_vm = apply_adjustments(&photo, &a_vm);
    assert!(o_vm.get_pixel(2, 2)[0] < photo.get_pixel(2, 2)[0]);

    // Sequential tone curve composition (RGB -> Red -> Luminosity)
    let mut a_tc = Adjustments::default();
    *a_tc.tone_curves.channel_mut(CurveChannel::Rgb) =
        vec![[0.0, 0.0], [128.0, 180.0], [255.0, 255.0]];
    *a_tc.tone_curves.channel_mut(CurveChannel::Red) =
        vec![[0.0, 0.0], [180.0, 210.0], [255.0, 255.0]];
    let gray = RgbaImage::from_pixel(16, 16, Rgba([128, 128, 128, 255]));
    let out_tc = apply_adjustments(&gray, &a_tc);
    assert!((out_tc.get_pixel(0, 0)[0] as i32 - 210).abs() <= 2);
    assert!((out_tc.get_pixel(0, 0)[1] as i32 - 180).abs() <= 2);

    // Auto levels
    let low_c = RgbaImage::from_fn(100, 100, |x, _| {
        let v = (60.0 + x as f32 * 0.8) as u8;
        Rgba([v, v, v, 255])
    });
    let (_, co, _, _) = compute_auto_levels(&low_c);
    assert!(co > 1.05);
}

#[test]
fn test_layers_blends_transforms_tools_text() {
    let bg = RgbaImage::from_pixel(64, 64, Rgba([100, 150, 200, 255]));
    let fg = RgbaImage::from_pixel(64, 64, Rgba([200, 100, 50, 255]));
    for m in BlendMode::ALL {
        assert_eq!(blend_rgba(&bg, &fg, m, 0.5, None).dimensions(), (64, 64));
    }

    let mut doc = Document::from_dynamic(
        image::DynamicImage::ImageRgba8(make_test_photo(320, 240)),
        None,
    );
    duplicate_active_layer(&mut doc);
    assert_eq!(doc.layers.len(), 2);
    move_active_layer_down(&mut doc);
    assert_eq!(doc.active_layer, 1);
    move_active_layer_up(&mut doc);
    assert_eq!(doc.active_layer, 0);
    merge_down_active_layer(&mut doc);
    assert_eq!(doc.layers.len(), 1);
    doc.layers.insert(
        0,
        Layer::new(
            "Top",
            RgbaImage::from_pixel(320, 240, Rgba([255, 0, 0, 80])),
        ),
    );
    flatten_doc(&mut doc);
    assert_eq!(doc.layers.len(), 1);

    assert!(crop_doc(&mut doc, 20.0, 10.0, 220.0, 160.0));
    assert_eq!(doc.base_size, (200, 150));
    rotate_doc(&mut doc, 90);
    assert_eq!(doc.base_size, (150, 200));
    flip_doc(&mut doc, true);
    resize_doc(&mut doc, 120, 160);
    assert_eq!(doc.base_size, (120, 160));

    assert!(apply_brush_dab(
        &mut doc,
        20.0,
        20.0,
        10.0,
        [255, 0, 0, 255],
        false
    ));
    assert!(apply_brush_dab(
        &mut doc,
        20.0,
        20.0,
        6.0,
        [0, 0, 0, 255],
        true
    ));
    assert!(apply_healing_brush(&mut doc, 60.0, 60.0, 20.0, 20.0, 14.0));
    assert!(apply_selection_action(
        &mut doc,
        (10.0, 10.0, 90.0, 90.0),
        true,
        "mask",
        [0, 0, 0, 255]
    ));
    assert!(doc.layers[0].mask.is_some());
    assert!(doc.undo());
    assert!(doc.redo());

    let txt = render_text_layer((320, 120), "Miru テスト", 42.0, [232, 184, 74, 255]);
    assert!(
        txt.pixels().any(|p| p[3] > 200),
        "text layer should render opaque pixels"
    );

    let mask = auto_cutout_subject(&make_test_photo(320, 240));
    assert_eq!(mask.dimensions(), (320, 240));

    // Presets + custom JPEG quality export
    let tmp = tempfile::tempdir().expect("tmp");
    for preset in miru_core::presets::ColorPreset::ALL {
        let out = apply_adjustments(&make_test_photo(320, 240), &preset.build_adjustments());
        assert_eq!(out.dimensions(), (320, 240));
    }
    let mut d_q = Document::from_dynamic(
        image::DynamicImage::ImageRgba8(make_test_photo(320, 240)),
        None,
    );
    let (_, _, b_low) =
        miru_core::export::export_document_with_quality(&mut d_q, &tmp.path().join("q60.jpg"), 60)
            .unwrap();
    let (_, _, b_hi) =
        miru_core::export::export_document_with_quality(&mut d_q, &tmp.path().join("q98.jpg"), 98)
            .unwrap();
    assert!(
        b_hi > b_low,
        "Q98 export ({b_hi}) must be larger than Q60 ({b_low})"
    );
}

#[test]
fn test_safe_24mp_decode_and_speed_benchmark() {
    let sample_owned =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../test_samples/bench_24mp_landscape.png");
    let sample = sample_owned.as_path();
    if !sample.exists() {
        return;
    }
    let t0 = Instant::now();
    let img = decode_image_file(sample, RawMode::CameraSrgb).expect("decode 24mp sample");
    let t_dec = t0.elapsed().as_secs_f32() * 1000.0;
    assert_eq!(img.width(), 4024);
    assert_eq!(img.height(), 6048);

    let mut doc = Document::from_dynamic(img, Some(sample.to_string_lossy().into_owned()));
    {
        let a = &mut doc.layers[0].adjustments;
        a.exposure = 0.3;
        a.brightness = 1.15;
        a.contrast = 1.12;
        a.shadows = 30;
        a.highlights = -20;
        a.temperature = 15;
        a.tint = 10;
        a.vignette = -30;
        a.sharpness = 1.5;
        a.wb_gains = Some([1.1, 1.0, 0.9]);
        doc.layers[0].bump_dirty();
    }
    doc.invalidate_composite();

    let t1 = Instant::now();
    let out = composite_document(&mut doc, true, false).expect("comp");
    let t_full_fx = t1.elapsed().as_secs_f32() * 1000.0;

    let t2 = Instant::now();
    let _hit = composite_document(&mut doc, true, false).expect("comp hit");
    let t_hit = t2.elapsed().as_secs_f32() * 1000.0;

    let hist = Histogram::from_rgba(&out);
    assert!(hist.max_val > 0);

    let tmp = tempfile::tempdir().expect("tempdir");
    let exp = tmp.path().join("bench_out.jpg");
    let (ew, eh, eb) = export_document(&mut doc, &exp).expect("export");
    assert_eq!((ew, eh), (4024, 6048));
    assert!(eb > 100_000);

    println!(
        "RUST_BENCH 24MP | decode={t_dec:.1}ms | preview={:?} | full_fx={t_full_fx:.2}ms | cache_hit={t_hit:.3}ms | export={ew}x{eh} ({eb}B)",
        out.dimensions()
    );
    #[cfg(not(debug_assertions))]
    assert!(
        t_full_fx < 500.0,
        "expected fast fused pipeline in release build, got {t_full_fx}ms"
    );

    // Verify auto-cutout on clean studio camera still-life (zero faces!)
    let still_owned =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../test_samples/camera_still_life.png");
    let still = still_owned.as_path();
    if still.exists() {
        let simg = decode_image_file(still, RawMode::CameraSrgb)
            .expect("decode still")
            .to_rgba8();
        let tc = Instant::now();
        let mask = auto_cutout_subject(&simg);
        let dt_c = tc.elapsed().as_secs_f32() * 1000.0;
        let fg_pct = mask.pixels().filter(|p| p[0] > 128).count() as f32
            / (mask.width() * mask.height()) as f32;
        println!("RUST_CUTOUT camera_still_life | {dt_c:.1}ms | fg_ratio={fg_pct:.3}");
        assert!(
            fg_pct > 0.10 && fg_pct < 0.85,
            "cutout fg_ratio unexpected: {fg_pct}"
        );
    }
}
