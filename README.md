# Miru Photo Editor (Rust / `miru-photo-rs`)

Fast, local-first, **AI-native** desktop photo editor written in pure Rust (`eframe`/`egui` + `rayon` + `image` + `rawler` + `ab_glyph`).

- Single **~20 MB native binary** (zero Python / Conda runtime needed)
- **Flat matte dark UI** (`#15171b` / `#1a1d22` / `#232730` / `#e8b84a` amber accent)
- **Fused parallel pixel pipeline** with resolution-scaled blur/sharpness for preview == full-res export parity
- **AI-Native Loopback Bridge** (`127.0.0.1` + `0600` bearer token) so humans and AI agents edit the exact same live canvas

![Miru Photo Editor v1.0.0 Split-Wipe Before/After on 90.5MP CC0 Mt. Fuji](docs/hero_split_fuji.png)

## Features
- **Adjustments (12 sliders + direct numeric input + double-click reset)**: Exposure (EV), Brightness, Contrast, Saturation, Shadows, Highlights, Temperature (K), Tint, Sharpness, Blur, Vignette, Grayscale
- **1-Click Presets**: Original, Cinema Warm, Cool Sky, Mono Contrast, Film Fade, Portrait Soft
- **5-Channel Tone Curve**: `RGB` / `Red` / `Green` / `Blue` / `Luminosity` with live histogram backdrop
- **Exact White Balance**: Click-to-neutralize eyedropper with fixed `120×120` amber crosshair magnifier + Auto WB
- **Compare Views**: Interactive **Split-Wipe (`S`)** with draggable divider + full Before/After (`\`)
- **Layers & Masks**: Add, Delete, Duplicate, Move Up/Down, Visibility, Opacity, 6 Blend Modes (`Normal`, `Multiply`, `Screen`, `Overlay`, `Darken`, `Lighten`), Merge Down, Flatten, Mask Display & White/Black Paint
- **Tools & Transform**: Offline Auto Subject Cutout, Crop (Free / `16:9` / `3:2` / `4:3` / `1:1`), Rotate, Flip, Resize (Lanczos3), Rect/Ellipse Selection (`mask`/`delete`/`fill`), Brush, Eraser, Healing Brush, Color Picker, CJK Text Layers
- **RAW & Export**: Pure-Rust **`rawler 0.8.0`** (**738 cameras**, **29+ extensions**: `.CR3`, `.NEF`, `.ARW`, `.RAF`, `.ORF`, `.RW2`, `.PEF`, `.DNG`, `.SRW`, `.3FR`, `.IIQ`, etc.) with PPG Bayer & X-Trans demosaic, Fuji SuperCCD rotation, Bradford D65 color matrices, `catch_unwind` crash resilience, and highest-res embedded-JPEG fallback (incl. `.CR3` ISOBMFF & `.RAF`). JPEG quality slider (`60..=100`, default `95`), PNG/TIFF/WebP support, drag-and-drop open, persistent prefs (`~/.image_editor_data/miru_rs_prefs.json`, `0600`).

## Measured Performance (Linux x86_64, 16-core CPU, X11/OpenGL `glow`, Release)
| Workload | Legacy Python (`1400px`) | `miru-photo-rs` (`1400px`) | Notes |
| --- | ---: | ---: | --- |
| `Eibsee_Alps_CC0.jpg` (`4608×3456`) Decode | `181.2 ms` | **`108.6 ms`** | `1.7×` faster |
| `Eibsee_Alps_CC0.jpg` Full FX (`1400×1050`) | `411.7 ms` | **`27.7 ms`** | **`14.9×` faster** |
| `Nikon_D700_CC0.NEF` (`4256×2832`) Decode | `136.5 ms` | **`50.1 ms`** | `2.7×` faster |
| `Mount_Fuji_sunset_CC0.jpg` (**90.5 MP**, `11650×7767`) | — | **`390.5 ms` dec / `8.1 ms` FX / `2.70 s` export** | `JPG MAE = 0.51 / P99 = 2` |

Preview-vs-Export parity verified across 18 real-photo cases (`DSC_7100.JPG` PNG `MAE 0.00–0.58 / P99 ≤ 2`, JPG `MAE 0.66–1.08 / P99 ≤ 4`; high-frequency outdoor landscape `4032×3024` `vivid combo PNG MAE = 1.60`).

## Keyboard Shortcuts
| Key | Action |
| --- | --- |
| `Ctrl+O` / `Ctrl+E` | Open file / Export |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |
| `S` / `\` / `J` | Split-Wipe compare / Full Before-After / Highlight & Shadow clipping zebra |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / Paste adjustments |
| `F` | Focus mode (hide side panels) |
| `R` | Reset active layer adjustments (undoable) |
| `0` / `1` | Zoom Fit / 100% |
| `[` / `]` | Decrease / Increase brush size |
| Double-click label | Reset individual slider |

## Build & Run
```bash
cargo test --release
cargo build --release
./launch.sh --user default /path/to/photos/
```

## AI-Native Control Bridge (`bridge.rs`)
Binds strictly to `127.0.0.1` (random ephemeral port) and writes a `0600` bearer token file to `~/.image_editor_data/agent_bridge.json` (automatically removed on clean exit). Supports constant-time auth, 256 KB body cap, and strict action allowlist:

`state`, `open`, `set_adjustments`, `preset`, `reset`, `auto_levels`, `auto_edit`, `wb`, `set_raw_mode`, `auto_cutout`, `crop`, `rotate`, `flip`, `resize`, `add_text`, `layer_*`, `undo`, `redo`, `compare`, `clipping`, `split`, `tab`, `zoom`, `screenshot`, `export`, `quit`.

## Known Limitations
- **RAW proprietary compression**: `rawler 0.8.0` supports 738+ cameras including Canon `.CR3`, Nikon Z6/Z7/Z8/Z9, Sony α7 IV/R V, Fujifilm X-T3–T5/X100VI compressed `.RAF`, OM-1, and Panasonic S5/GH6. Proprietary compressed variants not yet decoded (e.g. Nikon Z 8 `HE`/`HE*` 8-bit) automatically fall back to the full-resolution embedded camera JPEG (`8256×5504`) with an explicit status-bar notice.
- **LGPL-2.1 notice**: `miru-photo-rs` source is MIT; the `rawler` dependency is licensed under LGPL-2.1.
- **Auto subject cutout**: Fast offline K-Means border-color matting (`~50 ms`) excels on clean/product backgrounds; complex crowd/foliage scenes have softer edges than neural models (`rembg`).
- **High-frequency `1:1` sharpening**: Preview uses a `1400 px` working buffer (`MAE 1.06–1.60` on dense pine needles vs full-res export).
- **Display server**: Tested on Linux X11 + OpenGL (`glow`).

## License
[MIT](LICENSE)
