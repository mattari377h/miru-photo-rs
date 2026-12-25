use image::{ImageBuffer, Rgb, RgbImage};
use miru_core::model::RawMode;
use miru_core::raw::decode_image_with_note;
use std::path::Path;
use std::time::Instant;

#[test]
fn test_multibrand_cc0_raw_matrix() {
    let Some(base_os) = std::env::var_os("MIRU_RAW_TEST_DIR") else {
        eprintln!("SKIP: set MIRU_RAW_TEST_DIR to run multi-brand RAW matrix");
        return;
    };
    let base = std::path::PathBuf::from(base_os);
    if !base.exists() {
        eprintln!("SKIP: MIRU_RAW_TEST_DIR directory not found");
        return;
    }

    let _tmp = tempfile::tempdir().unwrap();
    let out_dir = std::env::var_os("MIRU_AUDIT_OUT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| _tmp.path().join("raw_brand_audit_out"));
    let _ = std::fs::create_dir_all(&out_dir);

    let files = [
        ("canon_r6.cr3", base.join("canon_r6.cr3")),
        ("fuji_xt4.raf", base.join("fuji_xt4.raf")),
        ("sony_a7m4.arw", base.join("sony_a7m4.arw")),
        ("om_om1.orf", base.join("om_om1.orf")),
        ("pana_s5.rw2", base.join("pana_s5.rw2")),
        ("pentax_k3m3.pef", base.join("pentax_k3m3.pef")),
        ("nikon_z8_he.nef", base.join("nikon_z8_he.nef")),
        (
            "nikon_d700.nef",
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../test_samples/cc0_raw/Nikon_D700_CC0.NEF"),
        ),
        (
            "nikon_z6.nef",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../test_samples/cc0_raw/Nikon_Z6_CC0.NEF"),
        ),
    ];

    let mut tiles: Vec<RgbImage> = Vec::new();
    let mut pass_count = 0usize;

    for (label, path) in &files {
        if !path.exists() {
            println!("{label:18} | MISSING");
            continue;
        }
        let t0 = Instant::now();
        let cam_res = decode_image_with_note(path, RawMode::CameraSrgb);
        let cam_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let raw_res = decode_image_with_note(path, RawMode::RawSrgb);
        let raw_ms = t1.elapsed().as_secs_f64() * 1000.0;

        match (cam_res, raw_res) {
            (Ok(cam), Ok(raw)) => {
                pass_count += 1;
                let cn = cam.note.as_deref().unwrap_or("-");
                let rn = raw.note.as_deref().unwrap_or("rawler");
                println!(
                    "{label:18} | CAM {}x{} ({cam_ms:6.1}ms, {cn}) | RAW {}x{} ({raw_ms:6.1}ms, {rn})",
                    cam.image.width(),
                    cam.image.height(),
                    raw.image.width(),
                    raw.image.height(),
                );
                tiles.push(raw.image.thumbnail(480, 320).to_rgb8());
            }
            (cam_r, raw_r) => {
                println!(
                    "{label:18} | CAM_ERR={:?} | RAW_ERR={:?}",
                    cam_r.err(),
                    raw_r.err()
                );
            }
        }
    }

    // Save contact sheet of all decoded RAWs for visual QA
    if !tiles.is_empty() {
        let tw = 480u32;
        let th = 320u32;
        let cols = 3u32;
        let rows = (tiles.len() as u32).div_ceil(cols);
        let mut sheet = ImageBuffer::from_pixel(cols * tw, rows * th, Rgb([20, 22, 26]));
        for (i, tile) in tiles.iter().enumerate() {
            let cx = (i as u32 % cols) * tw + (tw.saturating_sub(tile.width())) / 2;
            let cy = (i as u32 / cols) * th + (th.saturating_sub(tile.height())) / 2;
            for y in 0..tile.height() {
                for x in 0..tile.width() {
                    sheet.put_pixel(cx + x, cy + y, *tile.get_pixel(x, y));
                }
            }
        }
        let sheet_p = out_dir.join("RAW_MATRIX_SHEET.jpg");
        let _ = sheet.save(&sheet_p);
        println!("SHEET: {}", sheet_p.display());
    }

    assert!(
        pass_count >= 7,
        "expected at least 7/9 brands decoded, got {pass_count}"
    );
}
