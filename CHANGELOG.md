# Changelog

## v1.2.0 — 2026-12-24
### Changed & Added
- **Multi-Brand Pure-Rust RAW Upgrade (`rawloader 0.37` → `rawler 0.8.0`)**: Expanded camera database from **507 → 738 cameras** and supported extensions from **9 → 31** (`.CR3`, `.NEF`, `.NRW`, `.ARW`, `.RAF`, `.ORF`, `.RW2`, `.RWL`, `.PEF`, `.DNG`, `.SRW`, `.3FR`, `.FFF`, `.IIQ`, `.MRW`, `.X3F`, etc.).
- **Higher-Quality RAW Demosaic & Color**: Uses `rawler`'s PPG Bayer demosaic, X-Trans demosaic, Fuji SuperCCD rotation, active/default sensor crops, and Bradford D65 color matrices (`Nikon D700 raw_srgb` `MAE 19.9 → 12.1`; `Nikon Z 6 14bit` now natively develops at `6048×4024`).
- **Crash-Resilient Fallback**: Wrapped all `rawler` decoding and preview calls in `std::panic::catch_unwind`; selects the highest-resolution embedded preview across TIFF scanning and `rawler` (`.CR3` ISOBMFF, `.RAF`). Unsupported variants (e.g. Nikon Z 8 `HE`) cleanly fall back to full-res embedded JPEG (`8256×5504`) with an explicit UI notice.
- **Verified 9-Camera CC0 RAW Matrix**: Tested `canon_r6.cr3`, `fuji_xt4.raf`, `sony_a7m4.arw`, `om_om1.orf`, `pana_s5.rw2`, `pentax_k3m3.pef`, `nikon_z8_he.nef`, `nikon_d700.nef`, and `nikon_z6.nef` — **9/9 PASS** (`8/9` native `rawler`, `1/9` full-res embedded JPEG fallback).

## v1.1.0 — 2026-12-24
### Added & Improved
- **Highlight/Shadow Clipping Zebra Warning (`J`)**: Live red (`>=252`) / blue (`<=3`) clipping overlay (preview-only, never modifies exports).
- **Zoom-to-Cursor**: Scroll wheel zooms cleanly around the exact pixel under the mouse pointer.
- **Copy/Paste Adjustments (`Ctrl+Shift+C` / `Ctrl+Shift+V`) & Batch Export (`一括書出`)**: Copy active adjustments and export all loaded images with current settings and JPEG quality.
- **Cross-Platform Portability**: `#[cfg(unix)]` guards on `OpenOptionsExt::mode(0o600)` so non-Unix targets compile cleanly.
- **CLI Flags**: Added `--version` / `-V` and `--help` / `-h`.
- **Static Quality & Tests**: Zero warnings under `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check`, added `miru-app` auth/bridge unit tests, and enforced both in GitHub Actions CI.

## v1.0.0 — 2026-12-24
Initial public release of **Miru Photo Editor (Rust / `miru-photo-rs`)**.

### Added
- **Fused Parallel Pipeline (`miru-core`)**: Single-pass `rayon` float32 + LUT engine for Exposure (EV), Brightness, Contrast, Saturation, Shadows, Highlights, Temperature (K), Tint, Sharpness (resolution-scaled unsharp mask), Blur (resolution-scaled separable Gaussian), Vignette, Grayscale, Exact Neutral WB Gains, and 5-channel sequential Tone Curves (`RGB -> Luminosity -> R/G/B`).
- **RAW & High-Resolution Decoding**: Fast embedded camera JPEG + EXIF orientation extractor for Nikon/Canon/Sony RAW files, plus pure-Rust `rawloader` Bayer demosaic with row-normalized `cam->XYZ->sRGB` D65 3×3 color matrix, sensor crop, and graceful embedded-JPEG fallback (with explicit UI decode note when fallback triggers). Tested up to **90.5 MP** (`11650×7767`).
- **Layers, Masks & Editing Tools**: Add/Delete/Duplicate/Reorder/Merge Down/Flatten, Opacity, 6 blend modes (`Normal`, `Multiply`, `Screen`, `Overlay`, `Darken`, `Lighten`), Mask display & painting, offline K-Means subject cutout, Crop (with aspect ratio presets `Free`/`16:9`/`3:2`/`4:3`/`1:1`), Rotate, Flip, Resize (Lanczos3), Rect/Ellipse Selection (`mask`/`delete`/`fill`), Brush, Eraser, Healing Brush, Color Picker, and CJK Text Layers (`ab_glyph`).
- **Desktop UX (`miru-app`)**: Flat matte dark `egui`/`eframe` (`glow` + X11) UI with single amber accent (`#e8b84a`), interactive **Before/After Split-Wipe (`S`)** and full toggle (`\`), 6 1-click Film/Color Presets, double-click slider reset, drag-and-drop file/folder open, configurable JPEG export quality (`60..=100`, default `95`), persistent user preferences (`0o600`), fixed `120×120` WB magnifier with crosshair, and live histogram.
- **AI-Native Loopback Bridge (`bridge.rs`)**: `127.0.0.1`-only HTTP+JSON server with 192-bit bearer token (`0o600`), constant-time comparison, 256 KB body limit, strict action allowlist, and live Qt/Python `photo_ctl.py` compatibility.
- **Tests & CI**: Unit tests, real-photo Preview-vs-Export parity audits, CC0 D700/Z6/Alps/90.5MP Mt. Fuji audits, and GitHub Actions CI workflow.
