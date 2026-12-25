use crate::bridge::{AgentBridge, BridgeRequest};
use crate::widgets::{
    apply_flat_dark_theme, draw_checkerboard, load_japanese_fonts, tone_curve_widget, ACCENT,
    BG_BASE, BG_PANEL, BG_WIDGET, BORDER, TEXT, TEXT_MUTED,
};
use egui::{
    Color32, ColorImage, Key, Modifiers, Pos2, Rect, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2,
};
use image::RgbaImage;
use miru_core::cutout::auto_cutout_subject;
use miru_core::export::export_document_with_quality;
use miru_core::model::{Adjustments, BlendMode, CurveChannel, Document, Layer, RawMode};
use miru_core::pipeline::{
    composite_document, composite_original, compute_auto_levels, compute_exact_wb,
    find_auto_wb_point, Histogram,
};
use miru_core::presets::ColorPreset;
use miru_core::raw::{decode_image_with_note, decode_thumbnail, is_supported_image};
use miru_core::style_ai::predict_user_style;
use miru_core::tools::{
    apply_brush_dab, apply_healing_brush, apply_mask_dab, apply_selection_action, crop_doc,
    delete_active_layer, duplicate_active_layer, flatten_doc, flip_doc, merge_down_active_layer,
    move_active_layer_down, move_active_layer_up, render_text_layer, resize_doc, rotate_doc,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTool {
    None,
    Dropper,
    ColorPicker,
    Healing,
    Brush,
    Eraser,
    MaskPaintWhite,
    MaskPaintBlack,
    Crop,
    RectSelect,
    EllipseSelect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Basic,
    ToneCurve,
    Tools,
}

struct ThumbItem {
    path: PathBuf,
    name: String,
    texture: Option<TextureHandle>,
}

pub struct MiruPhotoApp {
    username: String,
    doc: Document,
    raw_mode: RawMode,
    show_original: bool,
    display_mask: bool,
    focus_mode: bool,
    active_tab: RightTab,
    active_tool: ActiveTool,
    curve_channel: CurveChannel,
    curve_drag_idx: Option<usize>,

    // Browser
    items: Vec<ThumbItem>,
    favorites: HashSet<PathBuf>,
    only_favorites: bool,
    thumb_tx: Sender<(PathBuf, RgbaImage)>,
    thumb_rx: Receiver<(PathBuf, RgbaImage)>,

    // Rendering / caches
    canvas_tex: Option<TextureHandle>,
    orig_tex: Option<TextureHandle>,
    canvas_tex_rev: u64,
    canvas_tex_orig: bool,
    canvas_tex_mask: bool,
    show_clipping: bool,
    canvas_tex_clip: bool,
    split_mode: bool,
    split_pos: f32,
    dragging_split: bool,
    clipboard_adj: Option<Adjustments>,
    last_preview_rgba: Option<RgbaImage>,
    histogram: Option<Histogram>,
    last_render_ms: f32,
    decode_note: Option<String>,
    jpeg_quality: u8,
    crop_aspect: Option<f32>, // None=free, Some(w/h)
    active_preset: ColorPreset,

    // Canvas interaction
    zoom: f32,
    pan: Vec2,
    user_zoomed: bool,
    drag_start_px: Option<[f32; 2]>,
    drag_cur_px: Option<[f32; 2]>,
    healing_source: Option<[f32; 2]>,
    hover_img_px: Option<[f32; 2]>,
    magnifier_tex: Option<TextureHandle>,
    magnifier_key: (i32, i32, u64),
    slider_undo_pushed: bool,

    // Tool options
    brush_size: f32,
    brush_color: [u8; 4],
    select_action: &'static str, // mask | delete | fill
    text_input: String,
    text_size: f32,
    resize_w: u32,
    resize_h: u32,

    // Status & AI Bridge
    status_msg: String,
    bridge: Option<AgentBridge>,
    pending_shot_reply: Option<(mpsc::Sender<(u16, Value)>, PathBuf)>,
}

impl MiruPhotoApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        username: String,
        startup_paths: Vec<PathBuf>,
    ) -> Self {
        load_japanese_fonts(&cc.egui_ctx);
        apply_flat_dark_theme(&cc.egui_ctx);

        let (thumb_tx, thumb_rx) = mpsc::channel();
        let bridge = match AgentBridge::start(cc.egui_ctx.clone()) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("AgentBridge failed: {e}");
                None
            }
        };
        let bridge_info = bridge
            .as_ref()
            .map(|b| format!("AI Bridge: 127.0.0.1:{}", b.port))
            .unwrap_or_else(|| "AI Bridge: off".into());

        let (saved_favs, saved_raw, saved_q) = load_prefs();
        let mut app = Self {
            username,
            doc: Document::default(),
            raw_mode: saved_raw,
            show_original: false,
            display_mask: false,
            focus_mode: false,
            active_tab: RightTab::Basic,
            active_tool: ActiveTool::None,
            curve_channel: CurveChannel::Rgb,
            curve_drag_idx: None,

            items: Vec::new(),
            favorites: saved_favs,
            only_favorites: false,
            thumb_tx,
            thumb_rx,

            canvas_tex: None,
            orig_tex: None,
            canvas_tex_rev: 0,
            canvas_tex_orig: false,
            canvas_tex_mask: false,
            show_clipping: false,
            canvas_tex_clip: false,
            split_mode: false,
            split_pos: 0.5,
            dragging_split: false,
            clipboard_adj: None,
            last_preview_rgba: None,
            histogram: None,
            last_render_ms: 0.0,
            decode_note: None,
            jpeg_quality: saved_q,
            crop_aspect: None,
            active_preset: ColorPreset::Original,

            zoom: 1.0,
            pan: Vec2::ZERO,
            user_zoomed: false,
            drag_start_px: None,
            drag_cur_px: None,
            healing_source: None,
            hover_img_px: None,
            magnifier_tex: None,
            magnifier_key: (-1, -1, 0),
            slider_undo_pushed: false,

            brush_size: 22.0,
            brush_color: [232, 184, 74, 255],
            select_action: "mask",
            text_input: "Miru Photo".into(),
            text_size: 96.0,
            resize_w: 1920,
            resize_h: 1280,

            status_msg: format!(
                "準備完了  |  {bridge_info}  |  F: 集中  S: 分割比較  \\: 比較  0/1: 表示倍率"
            ),
            bridge,
            pending_shot_reply: None,
        };

        // Load CLI startup paths immediately
        let mut files = Vec::new();
        for p in startup_paths {
            if p.is_dir() {
                files.extend(collect_images_in_dir(&p));
            } else if p.is_file() && is_supported_image(&p) {
                files.push(p);
            }
        }
        if !files.is_empty() {
            app.add_paths(files.clone(), &cc.egui_ctx);
            app.load_image_path(&files[0]);
        }
        app
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let mut new_paths = Vec::new();
        for p in paths {
            if self.items.iter().any(|it| it.path == p) {
                continue;
            }
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            self.items.push(ThumbItem {
                path: p.clone(),
                name,
                texture: None,
            });
            new_paths.push(p);
        }
        if !new_paths.is_empty() {
            let tx = self.thumb_tx.clone();
            let ctx_c = ctx.clone();
            thread::spawn(move || {
                for p in new_paths {
                    if let Ok(img) = decode_thumbnail(&p, 128) {
                        let _ = tx.send((p, img.to_rgba8()));
                        ctx_c.request_repaint();
                    }
                }
            });
        }
    }

    fn load_image_path(&mut self, path: &Path) {
        let t0 = Instant::now();
        match decode_image_with_note(path, self.raw_mode) {
            Ok(decoded) => {
                let dt = t0.elapsed().as_secs_f32() * 1000.0;
                self.doc = Document::from_dynamic(
                    decoded.image,
                    Some(path.to_string_lossy().into_owned()),
                );
                self.resize_w = self.doc.base_size.0;
                self.resize_h = self.doc.base_size.1;
                self.user_zoomed = false;
                self.pan = Vec2::ZERO;
                self.canvas_tex_rev = 0;
                self.orig_tex = None;
                self.active_preset = ColorPreset::Original;
                self.decode_note = decoded.note.clone();
                self.last_render_ms = dt;
                let note_suffix = decoded
                    .note
                    .as_deref()
                    .map(|n| format!("  ⚠ {n}"))
                    .unwrap_or_default();
                self.status_msg = format!(
                    "読込完了: {} ({}×{}, {:.1} ms, {}){note_suffix}",
                    path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
                    self.doc.base_size.0,
                    self.doc.base_size.1,
                    dt,
                    self.raw_mode.label_ja()
                );
            }
            Err(e) => {
                self.status_msg = format!("読込エラー: {e}");
            }
        }
    }

    fn save_prefs_now(&self) {
        save_prefs(&self.favorites, self.raw_mode, self.jpeg_quality);
    }

    fn default_export_name(&self) -> String {
        if let Some(ref p) = self.doc.source_path {
            let stem = Path::new(p)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("export");
            format!("{stem}_edited.jpg")
        } else {
            "export_edited.jpg".into()
        }
    }

    fn apply_preset(&mut self, preset: ColorPreset) {
        if self.doc.layers.is_empty() {
            return;
        }
        self.doc.push_undo();
        if let Some(l) = self.doc.active_layer_mut() {
            l.adjustments = preset.build_adjustments();
            l.bump_dirty();
        }
        self.active_preset = preset;
        self.doc.invalidate_composite();
        self.status_msg = format!("プリセット適用: {}", preset.label_ja());
    }

    fn ensure_canvas_texture(&mut self, ctx: &egui::Context) {
        if self.doc.layers.is_empty() {
            return;
        }
        if self.split_mode && self.orig_tex.is_none() {
            if let Some(orig) = composite_original(&self.doc, true) {
                let (w, h) = orig.dimensions();
                let ci =
                    ColorImage::from_rgba_unmultiplied([w as usize, h as usize], orig.as_raw());
                self.orig_tex = Some(ctx.load_texture("canvas_orig", ci, TextureOptions::LINEAR));
            }
        }
        if self.canvas_tex.is_some()
            && self.canvas_tex_rev == self.doc.composite_rev
            && self.canvas_tex_orig == self.show_original
            && self.canvas_tex_mask == self.display_mask
            && self.canvas_tex_clip == self.show_clipping
        {
            return;
        }
        let t0 = Instant::now();
        let img_opt = if self.show_original {
            composite_original(&self.doc, true)
        } else {
            composite_document(&mut self.doc, true, self.display_mask)
        };
        if let Some(rgba) = img_opt {
            let dt = t0.elapsed().as_secs_f32() * 1000.0;
            self.last_render_ms = dt;
            self.histogram = Some(Histogram::from_rgba(&rgba));
            let display_rgba = if self.show_clipping && !self.show_original {
                let mut z = rgba.clone();
                for px in z.pixels_mut() {
                    if px[0] >= 252 || px[1] >= 252 || px[2] >= 252 {
                        px.0 = [255, 52, 52, 255];
                    } else if px[0] <= 3 && px[1] <= 3 && px[2] <= 3 {
                        px.0 = [52, 120, 255, 255];
                    }
                }
                z
            } else {
                rgba.clone()
            };
            let (w, h) = display_rgba.dimensions();
            let ci =
                ColorImage::from_rgba_unmultiplied([w as usize, h as usize], display_rgba.as_raw());
            if let Some(ref mut tex) = self.canvas_tex {
                tex.set(ci, TextureOptions::LINEAR);
            } else {
                self.canvas_tex = Some(ctx.load_texture("canvas_main", ci, TextureOptions::LINEAR));
            }
            if !self.show_original && self.split_mode {
                if let Some(orig) = composite_original(&self.doc, true) {
                    let (ow, oh) = orig.dimensions();
                    let oci = ColorImage::from_rgba_unmultiplied(
                        [ow as usize, oh as usize],
                        orig.as_raw(),
                    );
                    if let Some(ref mut ot) = self.orig_tex {
                        ot.set(oci, TextureOptions::LINEAR);
                    } else {
                        self.orig_tex =
                            Some(ctx.load_texture("canvas_orig", oci, TextureOptions::LINEAR));
                    }
                }
            }
            self.last_preview_rgba = Some(rgba);
            self.canvas_tex_rev = self.doc.composite_rev;
            self.canvas_tex_orig = self.show_original;
            self.canvas_tex_mask = self.display_mask;
            self.canvas_tex_clip = self.show_clipping;
        }
    }

    fn mark_active_dirty(&mut self) {
        if let Some(l) = self.doc.active_layer_mut() {
            l.bump_dirty();
        }
        self.doc.invalidate_composite();
    }

    fn apply_wb_at(&mut self, x: i32, y: i32) -> Result<Value, String> {
        let Some(layer) = self.doc.active_layer_ref() else {
            return Err("no active layer".into());
        };
        let src = layer.preview_image.clone();
        let Some(res) = compute_exact_wb(&src, x, y, 4) else {
            return Err("sampled region too dark".into());
        };
        self.doc.push_undo();
        if let Some(layer) = self.doc.active_layer_mut() {
            layer.adjustments.wb_gains = Some(res.gains);
            layer.adjustments.temperature = res.temp_eq;
            layer.adjustments.tint = res.tint_eq;
            layer.bump_dirty();
        }
        self.doc.invalidate_composite();
        self.status_msg = format!(
            "WB補正: ({x},{y}) RGB={:?} → gains={:?}",
            res.sampled_rgb, res.gains
        );
        Ok(json!({
            "ok": true,
            "point": [x, y],
            "wb": res
        }))
    }

    fn build_state_json(&self) -> Value {
        let layers: Vec<Value> = self
            .doc
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                json!({
                    "index": i,
                    "name": l.name,
                    "visible": l.visible,
                    "opacity": (l.opacity * 1000.0).round() / 1000.0,
                    "blend_mode": l.blend_mode.as_api_str(),
                    "has_mask": l.mask.is_some(),
                })
            })
            .collect();
        let adj = self
            .doc
            .active_layer_ref()
            .map(|l| serde_json::to_value(&l.adjustments).unwrap_or(json!({})))
            .unwrap_or(json!({}));
        let (pw, ph) = self.doc.preview_size();
        json!({
            "ok": true,
            "engine": "rust-rayon-egui",
            "image_path": self.doc.source_path,
            "base_image_size": [self.doc.base_size.0, self.doc.base_size.1],
            "preview_size": [pw, ph],
            "last_render_ms": (self.last_render_ms * 10.0).round() / 10.0,
            "active_layer_index": self.doc.active_layer,
            "layers": layers,
            "adjustments": adj,
            "raw_mode": self.raw_mode.as_api_str(),
            "decode_note": self.decode_note,
            "jpeg_quality": self.jpeg_quality,
            "active_preset": self.active_preset.id(),
            "show_original": self.show_original,
            "show_clipping": self.show_clipping,
            "split_mode": self.split_mode,
            "split_pos": (self.split_pos * 1000.0).round() / 1000.0,
            "active_tab": match self.active_tab { RightTab::Basic => 0, RightTab::ToneCurve => 1, RightTab::Tools => 2 },
            "undo_depth": self.doc.undo_stack.len(),
            "redo_depth": self.doc.redo_stack.len(),
        })
    }

    fn poll_bridge(&mut self, ctx: &egui::Context) {
        // Check screenshot events first
        if self.pending_shot_reply.is_some() {
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|ev| {
                    if let egui::Event::Screenshot { image, .. } = ev {
                        Some(image.clone())
                    } else {
                        None
                    }
                })
            });
            if let Some(ci) = shot {
                if let Some((reply, out_path)) = self.pending_shot_reply.take() {
                    let [w, h] = ci.size;
                    let mut buf = Vec::with_capacity(w * h * 4);
                    for px in &ci.pixels {
                        buf.extend_from_slice(&px.to_srgba_unmultiplied());
                    }
                    let res = (|| -> Result<u64, String> {
                        if let Some(par) = out_path.parent() {
                            fs::create_dir_all(par).map_err(|e| e.to_string())?;
                        }
                        let rgba = RgbaImage::from_raw(w as u32, h as u32, buf)
                            .ok_or_else(|| "bad screenshot buffer".to_string())?;
                        rgba.save(&out_path).map_err(|e| e.to_string())?;
                        Ok(fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0))
                    })();
                    match res {
                        Ok(bytes) => {
                            let _ = reply.send((200, json!({"ok": true, "path": out_path.to_string_lossy(), "size": bytes})));
                        }
                        Err(e) => {
                            let _ = reply.send((500, json!({"ok": false, "error": e})));
                        }
                    }
                }
            }
        }

        let mut reqs = Vec::new();
        if let Some(ref b) = self.bridge {
            while let Ok(r) = b.rx.try_recv() {
                reqs.push(r);
            }
        }
        for req in reqs {
            self.handle_bridge_req(req, ctx);
        }
    }

    fn handle_bridge_req(&mut self, req: BridgeRequest, ctx: &egui::Context) {
        if req.path == "/state" {
            let _ = req.reply.send((200, self.build_state_json()));
            return;
        }
        if req.path == "/screenshot" {
            let out_path = default_shot_path();
            self.pending_shot_reply = Some((req.reply, out_path));
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            ctx.request_repaint();
            return;
        }
        let action = req
            .payload
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (st, body) = match action {
            "state" => (200, self.build_state_json()),
            "screenshot" => {
                let out_path = req
                    .payload
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(PathBuf::from)
                    .unwrap_or_else(default_shot_path);
                if out_path.to_string_lossy().contains('\0') {
                    (400, json!({"ok": false, "error": "invalid path"}))
                } else {
                    self.pending_shot_reply = Some((req.reply, out_path));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                    ctx.request_repaint();
                    return;
                }
            }
            "open" => {
                let Some(p_str) = req.payload.get("path").and_then(|v| v.as_str()) else {
                    let _ = req
                        .reply
                        .send((400, json!({"ok": false, "error": "missing path"})));
                    return;
                };
                if p_str.contains('\0') {
                    let _ = req
                        .reply
                        .send((400, json!({"ok": false, "error": "null byte in path"})));
                    return;
                }
                let p = PathBuf::from(p_str);
                if !p.exists() {
                    (404, json!({"ok": false, "error": "path not found"}))
                } else if p.is_dir() {
                    let files = collect_images_in_dir(&p);
                    if files.is_empty() {
                        (400, json!({"ok": false, "error": "no supported images"}))
                    } else {
                        self.add_paths(files.clone(), ctx);
                        self.load_image_path(&files[0]);
                        (
                            200,
                            json!({"ok": true, "loaded": files[0].to_string_lossy(), "count": files.len(), "base_image_size": [self.doc.base_size.0, self.doc.base_size.1]}),
                        )
                    }
                } else {
                    self.add_paths(vec![p.clone()], ctx);
                    self.load_image_path(&p);
                    (
                        200,
                        json!({"ok": true, "loaded": p.to_string_lossy(), "base_image_size": [self.doc.base_size.0, self.doc.base_size.1]}),
                    )
                }
            }
            "set_adjustments" => {
                if self.doc.layers.is_empty() {
                    (400, json!({"ok": false, "error": "no active layer"}))
                } else {
                    self.doc.push_undo();
                    let mut bad = None;
                    let mut applied = serde_json::Map::new();
                    if let Some(obj) = req.payload.as_object() {
                        if let Some(l) = self.doc.active_layer_mut() {
                            let a = &mut l.adjustments;
                            for (k, v) in obj {
                                if k == "action" {
                                    continue;
                                }
                                match k.as_str() {
                                    "exposure" => {
                                        if let Some(f) = v.as_f64() {
                                            a.exposure = (f as f32).clamp(-3.0, 3.0);
                                            applied.insert(k.clone(), json!(a.exposure));
                                        }
                                    }
                                    "brightness" => {
                                        if let Some(f) = v.as_f64() {
                                            a.brightness = (f as f32).clamp(0.0, 2.0);
                                            applied.insert(k.clone(), json!(a.brightness));
                                        }
                                    }
                                    "contrast" => {
                                        if let Some(f) = v.as_f64() {
                                            a.contrast = (f as f32).clamp(0.0, 2.0);
                                            applied.insert(k.clone(), json!(a.contrast));
                                        }
                                    }
                                    "saturation" => {
                                        if let Some(f) = v.as_f64() {
                                            a.saturation = (f as f32).clamp(0.0, 2.0);
                                            applied.insert(k.clone(), json!(a.saturation));
                                        }
                                    }
                                    "sharpness" => {
                                        if let Some(f) = v.as_f64() {
                                            a.sharpness = (f as f32).clamp(0.0, 3.0);
                                            applied.insert(k.clone(), json!(a.sharpness));
                                        }
                                    }
                                    "blur" => {
                                        if let Some(f) = v.as_f64() {
                                            a.blur = (f as f32).clamp(0.0, 15.0);
                                            applied.insert(k.clone(), json!(a.blur));
                                        }
                                    }
                                    "shadows" => {
                                        if let Some(f) = v.as_f64() {
                                            a.shadows = (f.round() as i32).clamp(-100, 100);
                                            applied.insert(k.clone(), json!(a.shadows));
                                        }
                                    }
                                    "highlights" => {
                                        if let Some(f) = v.as_f64() {
                                            a.highlights = (f.round() as i32).clamp(-100, 100);
                                            applied.insert(k.clone(), json!(a.highlights));
                                        }
                                    }
                                    "temperature" => {
                                        if let Some(f) = v.as_f64() {
                                            a.temperature = (f.round() as i32).clamp(-100, 100);
                                            a.wb_gains = None;
                                            applied.insert(k.clone(), json!(a.temperature));
                                        }
                                    }
                                    "tint" => {
                                        if let Some(f) = v.as_f64() {
                                            a.tint = (f.round() as i32).clamp(-100, 100);
                                            a.wb_gains = None;
                                            applied.insert(k.clone(), json!(a.tint));
                                        }
                                    }
                                    "vignette" => {
                                        if let Some(f) = v.as_f64() {
                                            a.vignette = (f.round() as i32).clamp(-100, 100);
                                            applied.insert(k.clone(), json!(a.vignette));
                                        }
                                    }
                                    "grayscale" => {
                                        if let Some(b) = v.as_bool() {
                                            a.grayscale = b;
                                            applied.insert(k.clone(), json!(a.grayscale));
                                        }
                                    }
                                    other => {
                                        bad = Some(other.to_string());
                                        break;
                                    }
                                }
                            }
                            l.bump_dirty();
                        }
                    }
                    if let Some(bad_k) = bad {
                        (
                            400,
                            json!({"ok": false, "error": format!("unknown adjustment key: {bad_k}")}),
                        )
                    } else {
                        self.doc.invalidate_composite();
                        (200, json!({"ok": true, "applied": applied}))
                    }
                }
            }
            "reset" => {
                if self.doc.active_layer_ref().is_some() {
                    self.doc.push_undo();
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.adjustments = Adjustments::default();
                        l.bump_dirty();
                    }
                    self.doc.invalidate_composite();
                }
                (200, json!({"ok": true}))
            }
            "auto_levels" => {
                if let Some(l) = self.doc.active_layer_ref() {
                    let (br, co, sh, hi) = compute_auto_levels(&l.preview_image);
                    self.doc.push_undo();
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.adjustments.brightness = br;
                        l.adjustments.contrast = co;
                        l.adjustments.shadows = sh;
                        l.adjustments.highlights = hi;
                        l.bump_dirty();
                    }
                    self.doc.invalidate_composite();
                    (200, self.build_state_json())
                } else {
                    (400, json!({"ok": false, "error": "no active layer"}))
                }
            }
            "auto_edit" => {
                if let Some(l) = self.doc.active_layer_ref() {
                    let (adj, msg) = predict_user_style(&self.username, &l.preview_image);
                    self.doc.push_undo();
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.adjustments = adj;
                        l.bump_dirty();
                    }
                    self.doc.invalidate_composite();
                    self.status_msg = msg;
                    (200, self.build_state_json())
                } else {
                    (400, json!({"ok": false, "error": "no active layer"}))
                }
            }
            "wb" => {
                let auto = req
                    .payload
                    .get("auto")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let pt = if auto {
                    self.doc
                        .active_layer_ref()
                        .and_then(|l| find_auto_wb_point(&l.preview_image))
                } else {
                    match (
                        req.payload.get("x").and_then(|v| v.as_i64()),
                        req.payload.get("y").and_then(|v| v.as_i64()),
                    ) {
                        (Some(x), Some(y)) => Some((x as i32, y as i32)),
                        _ => None,
                    }
                };
                match pt {
                    Some((x, y)) => match self.apply_wb_at(x, y) {
                        Ok(v) => (200, v),
                        Err(e) => (400, json!({"ok": false, "error": e})),
                    },
                    None => (400, json!({"ok": false, "error": "no valid WB point"})),
                }
            }
            "set_raw_mode" => {
                let m = req
                    .payload
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .and_then(RawMode::from_api_str);
                if let Some(rm) = m {
                    self.raw_mode = rm;
                    if let Some(p) = self.doc.source_path.clone() {
                        self.load_image_path(Path::new(&p));
                    }
                    (200, json!({"ok": true, "raw_mode": rm.as_api_str()}))
                } else {
                    (400, json!({"ok": false, "error": "invalid raw mode"}))
                }
            }
            "auto_cutout" => {
                if let Some(l) = self.doc.active_layer_ref() {
                    let mask = auto_cutout_subject(&l.image);
                    self.doc.push_undo();
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.set_mask(Some(mask));
                    }
                    self.doc.invalidate_composite();
                    (200, json!({"ok": true, "has_mask": true}))
                } else {
                    (400, json!({"ok": false, "error": "no active layer"}))
                }
            }
            "crop" => {
                let (x0, y0, x1, y1) = (
                    req.payload
                        .get("x0")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32,
                    req.payload
                        .get("y0")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32,
                    req.payload
                        .get("x1")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32,
                    req.payload
                        .get("y1")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0) as f32,
                );
                let ok = crop_doc(&mut self.doc, x0, y0, x1, y1);
                (
                    200,
                    json!({"ok": ok, "base_image_size": [self.doc.base_size.0, self.doc.base_size.1]}),
                )
            }
            "rotate" => {
                let deg = req
                    .payload
                    .get("degrees")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(90) as i32;
                rotate_doc(&mut self.doc, deg);
                (
                    200,
                    json!({"ok": true, "base_image_size": [self.doc.base_size.0, self.doc.base_size.1]}),
                )
            }
            "flip" => {
                let h = req
                    .payload
                    .get("horizontal")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                flip_doc(&mut self.doc, h);
                (200, json!({"ok": true}))
            }
            "resize" => {
                let w = req
                    .payload
                    .get("width")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1024) as u32;
                let h = req
                    .payload
                    .get("height")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1024) as u32;
                resize_doc(&mut self.doc, w, h);
                self.resize_w = self.doc.base_size.0;
                self.resize_h = self.doc.base_size.1;
                (
                    200,
                    json!({"ok": true, "base_image_size": [self.doc.base_size.0, self.doc.base_size.1]}),
                )
            }
            "add_text" => {
                let text = req
                    .payload
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if text.is_empty() || self.doc.layers.is_empty() {
                    (400, json!({"ok": false, "error": "empty text or no image"}))
                } else {
                    let fs = req
                        .payload
                        .get("font_size")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(96.0) as f32;
                    let col_arr = req.payload.get("color").and_then(|v| v.as_array());
                    let rgba = if let Some(arr) = col_arr {
                        [
                            arr.first().and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                            arr.get(1).and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                            arr.get(2).and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                            arr.get(3).and_then(|v| v.as_u64()).unwrap_or(255) as u8,
                        ]
                    } else {
                        [255, 255, 255, 255]
                    };
                    self.doc.push_undo();
                    let img = render_text_layer(self.doc.base_size, &text, fs, rgba);
                    self.doc
                        .layers
                        .insert(0, Layer::new(format!("テキスト: {text}"), img));
                    self.doc.active_layer = 0;
                    self.doc.invalidate_composite();
                    (200, json!({"ok": true, "layers": self.doc.layers.len()}))
                }
            }
            "layer_select" => {
                let idx = req
                    .payload
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize;
                if idx < self.doc.layers.len() {
                    self.doc.active_layer = idx;
                    (200, json!({"ok": true, "active_layer_index": idx}))
                } else {
                    (400, json!({"ok": false, "error": "index out of range"}))
                }
            }
            "layer_duplicate" => {
                duplicate_active_layer(&mut self.doc);
                (200, json!({"ok": true, "layers": self.doc.layers.len()}))
            }
            "layer_delete" => {
                delete_active_layer(&mut self.doc);
                (200, json!({"ok": true, "layers": self.doc.layers.len()}))
            }
            "layer_merge_down" => {
                merge_down_active_layer(&mut self.doc);
                (200, json!({"ok": true, "layers": self.doc.layers.len()}))
            }
            "layer_flatten" => {
                flatten_doc(&mut self.doc);
                (200, json!({"ok": true, "layers": self.doc.layers.len()}))
            }
            "layer_opacity" => {
                let pct = req
                    .payload
                    .get("percent")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(100.0)
                    .clamp(0.0, 100.0) as f32;
                if let Some(l) = self.doc.active_layer_mut() {
                    l.opacity = pct / 100.0;
                    l.bump_dirty();
                }
                self.doc.invalidate_composite();
                (
                    200,
                    json!({"ok": true, "opacity_percent": pct.round() as i32}),
                )
            }
            "layer_blend_mode" => {
                let bm = req
                    .payload
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .and_then(BlendMode::from_name);
                if let Some(mode) = bm {
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.blend_mode = mode;
                        l.bump_dirty();
                    }
                    self.doc.invalidate_composite();
                    (200, json!({"ok": true, "blend_mode": mode.as_api_str()}))
                } else {
                    (400, json!({"ok": false, "error": "invalid blend mode"}))
                }
            }
            "undo" => {
                self.doc.undo();
                (
                    200,
                    json!({"ok": true, "undo_depth": self.doc.undo_stack.len()}),
                )
            }
            "redo" => {
                self.doc.redo();
                (
                    200,
                    json!({"ok": true, "redo_depth": self.doc.redo_stack.len()}),
                )
            }
            "compare" => {
                self.show_original = req
                    .payload
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(!self.show_original);
                (
                    200,
                    json!({"ok": true, "show_original": self.show_original}),
                )
            }
            "clipping" => {
                self.show_clipping = req
                    .payload
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(!self.show_clipping);
                (
                    200,
                    json!({"ok": true, "show_clipping": self.show_clipping}),
                )
            }
            "split" => {
                self.split_mode = req
                    .payload
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(!self.split_mode);
                if let Some(pos) = req.payload.get("pos").and_then(|v| v.as_f64()) {
                    self.split_pos = (pos as f32).clamp(0.05, 0.95);
                }
                if self.split_mode {
                    self.show_original = false;
                    self.orig_tex = None;
                }
                (
                    200,
                    json!({"ok": true, "split_mode": self.split_mode, "split_pos": self.split_pos}),
                )
            }
            "preset" => {
                let id = req
                    .payload
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if let Some(p) = ColorPreset::from_id(id) {
                    self.apply_preset(p);
                    (200, json!({"ok": true, "preset": p.id()}))
                } else {
                    (400, json!({"ok": false, "error": "unknown preset"}))
                }
            }
            "tab" => {
                self.active_tab = match req
                    .payload
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                {
                    1 => RightTab::ToneCurve,
                    2 => RightTab::Tools,
                    _ => RightTab::Basic,
                };
                (200, json!({"ok": true}))
            }
            "zoom" => {
                if req.payload.get("mode").and_then(|v| v.as_str()) == Some("100") {
                    self.user_zoomed = true;
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                } else {
                    self.user_zoomed = false;
                    self.pan = Vec2::ZERO;
                }
                (200, json!({"ok": true}))
            }
            "export" => {
                let Some(p_str) = req.payload.get("path").and_then(|v| v.as_str()) else {
                    let _ = req
                        .reply
                        .send((400, json!({"ok": false, "error": "missing path"})));
                    return;
                };
                if p_str.contains('\0') {
                    let _ = req
                        .reply
                        .send((400, json!({"ok": false, "error": "null byte in path"})));
                    return;
                }
                let q = req
                    .payload
                    .get("quality")
                    .and_then(|v| v.as_u64())
                    .map(|v| v.clamp(50, 100) as u8)
                    .unwrap_or(self.jpeg_quality);
                match export_document_with_quality(&mut self.doc, Path::new(p_str), q) {
                    Ok((w, h, bytes)) => (
                        200,
                        json!({"ok": true, "path": p_str, "size": [w, h], "bytes": bytes, "quality": q}),
                    ),
                    Err(e) => (400, json!({"ok": false, "error": e.to_string()})),
                }
            }
            "quit" => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                (200, json!({"ok": true, "closing": true}))
            }
            other => (
                400,
                json!({"ok": false, "error": format!("unsupported action: {other}")}),
            ),
        };
        let _ = req.reply.send((st, body));
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let mut do_open = false;
        let mut do_export = false;
        ctx.input(|i| {
            if i.key_pressed(Key::Z) && i.modifiers.matches_logically(Modifiers::COMMAND) {
                self.doc.undo();
            }
            if (i.key_pressed(Key::Y) && i.modifiers.matches_logically(Modifiers::COMMAND))
                || (i.key_pressed(Key::Z) && i.modifiers.ctrl && i.modifiers.shift)
            {
                self.doc.redo();
            }
            if i.key_pressed(Key::O) && i.modifiers.matches_logically(Modifiers::COMMAND) {
                do_open = true;
            }
            if i.key_pressed(Key::E) && i.modifiers.matches_logically(Modifiers::COMMAND) {
                do_export = true;
            }
            if i.key_pressed(Key::F) && !i.modifiers.any() {
                self.focus_mode = !self.focus_mode;
            }
            if i.key_pressed(Key::S) && !i.modifiers.any() {
                self.split_mode = !self.split_mode;
                if self.split_mode {
                    self.show_original = false;
                    self.orig_tex = None;
                }
            }
            if i.key_pressed(Key::J) && !i.modifiers.any() {
                self.show_clipping = !self.show_clipping;
            }
            if i.key_pressed(Key::C) && i.modifiers.ctrl && i.modifiers.shift {
                if let Some(l) = self.doc.active_layer_ref() {
                    self.clipboard_adj = Some(l.adjustments.clone());
                    self.status_msg = "調整設定をコピーしました (Ctrl+Shift+V で貼付)".into();
                }
            }
            if i.key_pressed(Key::V) && i.modifiers.ctrl && i.modifiers.shift {
                if let Some(cp) = self.clipboard_adj.clone() {
                    self.doc.push_undo();
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.adjustments = cp;
                        l.bump_dirty();
                    }
                    self.doc.invalidate_composite();
                    self.status_msg = "調整設定を貼り付けました".into();
                }
            }
            if i.key_pressed(Key::Backslash) {
                self.show_original = !self.show_original;
            }
            if i.key_pressed(Key::R) && !i.modifiers.any() && !self.doc.layers.is_empty() {
                self.doc.push_undo();
                if let Some(l) = self.doc.active_layer_mut() {
                    l.adjustments = Adjustments::default();
                    l.bump_dirty();
                }
                self.active_preset = ColorPreset::Original;
                self.doc.invalidate_composite();
                self.status_msg = "調整をリセットしました (Ctrl+Zで復元)".into();
            }
            if i.key_pressed(Key::OpenBracket) && !i.modifiers.any() {
                self.brush_size = (self.brush_size - 4.0).max(2.0);
            }
            if i.key_pressed(Key::CloseBracket) && !i.modifiers.any() {
                self.brush_size = (self.brush_size + 4.0).min(160.0);
            }
            if i.key_pressed(Key::Num0) && !i.modifiers.any() {
                self.user_zoomed = false;
                self.pan = Vec2::ZERO;
            }
            if i.key_pressed(Key::Num1) && !i.modifiers.any() {
                self.user_zoomed = true;
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
        });
        if do_open {
            if let Some(file) = rfd::FileDialog::new()
                .add_filter("Images", miru_core::raw::IMAGE_EXTENSIONS)
                .pick_file()
            {
                self.add_paths(vec![file.clone()], ctx);
                self.load_image_path(&file);
            }
        }
        if do_export && !self.doc.layers.is_empty() {
            let def_name = self.default_export_name();
            if let Some(out) = rfd::FileDialog::new()
                .set_file_name(&def_name)
                .add_filter(
                    "JPEG/PNG/TIFF/WebP",
                    &["jpg", "jpeg", "png", "tif", "tiff", "webp"],
                )
                .save_file()
            {
                match export_document_with_quality(&mut self.doc, &out, self.jpeg_quality) {
                    Ok((w, h, b)) => {
                        self.status_msg = format!(
                            "書き出し完了: {} ({w}×{h}, {} KB, Q={})",
                            out.display(),
                            b / 1024,
                            self.jpeg_quality
                        )
                    }
                    Err(e) => self.status_msg = format!("書き出しエラー: {e}"),
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        let mut files = Vec::new();
        for p in dropped {
            if p.is_dir() {
                files.extend(collect_images_in_dir(&p));
            } else if p.is_file() && is_supported_image(&p) {
                files.push(p);
            }
        }
        if !files.is_empty() {
            self.add_paths(files.clone(), ctx);
            self.load_image_path(&files[0]);
        }
    }
}

impl eframe::App for MiruPhotoApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Drain background thumbnails
        while let Ok((p, rgba)) = self.thumb_rx.try_recv() {
            let (w, h) = rgba.dimensions();
            let ci = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
            let tex =
                ctx.load_texture(format!("thumb_{}", p.display()), ci, TextureOptions::LINEAR);
            if let Some(it) = self.items.iter_mut().find(|x| x.path == p) {
                it.texture = Some(tex);
            }
        }

        self.handle_dropped_files(ctx);
        self.poll_bridge(ctx);
        self.handle_shortcuts(ctx);
        self.ensure_canvas_texture(ctx);

        // Top menu & toolbar
        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::NONE
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("MIRU PHOTO").strong().color(ACCENT));
                    ui.separator();
                    if ui.button("フォルダを開く").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            let files = collect_images_in_dir(&dir);
                            if !files.is_empty() {
                                self.add_paths(files.clone(), ctx);
                                self.load_image_path(&files[0]);
                            }
                        }
                    }
                    if ui.button("ファイルを開く").clicked() {
                        if let Some(file) = rfd::FileDialog::new()
                            .add_filter("Images", miru_core::raw::IMAGE_EXTENSIONS)
                            .pick_file()
                        {
                            self.add_paths(vec![file.clone()], ctx);
                            self.load_image_path(&file);
                        }
                    }
                    if ui.button("書き出し").clicked() && !self.doc.layers.is_empty() {
                        let def_name = self.default_export_name();
                        if let Some(out) = rfd::FileDialog::new()
                            .set_file_name(&def_name)
                            .add_filter(
                                "JPEG/PNG/TIFF/WebP",
                                &["jpg", "jpeg", "png", "tif", "tiff", "webp"],
                            )
                            .save_file()
                        {
                            match export_document_with_quality(
                                &mut self.doc,
                                &out,
                                self.jpeg_quality,
                            ) {
                                Ok((w, h, b)) => {
                                    self.status_msg = format!(
                                        "書き出し完了: {} ({w}×{h}, {} KB, Q={})",
                                        out.display(),
                                        b / 1024,
                                        self.jpeg_quality
                                    )
                                }
                                Err(e) => self.status_msg = format!("書き出しエラー: {e}"),
                            }
                        }
                    }
                    ui.separator();
                    if ui.button("元に戻す").clicked() {
                        self.doc.undo();
                    }
                    if ui.button("やり直し").clicked() {
                        self.doc.redo();
                    }
                    let cmp_btn = egui::Button::new(
                        RichText::new("比較 (Before)").color(if self.show_original {
                            BG_BASE
                        } else {
                            TEXT
                        }),
                    )
                    .fill(if self.show_original {
                        ACCENT
                    } else {
                        BG_WIDGET
                    });
                    if ui.add(cmp_btn).clicked() {
                        self.show_original = !self.show_original;
                        if self.show_original {
                            self.split_mode = false;
                        }
                    }
                    let spl_btn =
                        egui::Button::new(RichText::new("分割比較").color(if self.split_mode {
                            BG_BASE
                        } else {
                            TEXT
                        }))
                        .fill(if self.split_mode {
                            ACCENT
                        } else {
                            BG_WIDGET
                        });
                    if ui.add(spl_btn).clicked() {
                        self.split_mode = !self.split_mode;
                        if self.split_mode {
                            self.show_original = false;
                            self.orig_tex = None;
                        }
                    }
                    if ui.button("一括書出").clicked()
                        && !self.items.is_empty()
                        && !self.doc.layers.is_empty()
                    {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            let adj = self
                                .doc
                                .active_layer_ref()
                                .map(|l| l.adjustments.clone())
                                .unwrap_or_default();
                            let mut ok_n = 0usize;
                            for it in &self.items {
                                if let Ok(dec) = decode_image_with_note(&it.path, self.raw_mode) {
                                    let mut td = Document::from_dynamic(dec.image, None);
                                    td.layers[0].adjustments = adj.clone();
                                    td.layers[0].bump_dirty();
                                    td.invalidate_composite();
                                    let stem = it
                                        .path
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("out");
                                    let outp = dir.join(format!("{stem}_edited.jpg"));
                                    if export_document_with_quality(
                                        &mut td,
                                        &outp,
                                        self.jpeg_quality,
                                    )
                                    .is_ok()
                                    {
                                        ok_n += 1;
                                    }
                                }
                            }
                            self.status_msg = format!(
                                "一括書き出し完了: {ok_n}/{} 件 → {}",
                                self.items.len(),
                                dir.display()
                            );
                        }
                    }
                    let clip_btn =
                        egui::Button::new(RichText::new("白黒警告").color(if self.show_clipping {
                            BG_BASE
                        } else {
                            TEXT
                        }))
                        .fill(if self.show_clipping {
                            ACCENT
                        } else {
                            BG_WIDGET
                        });
                    if ui
                        .add(clip_btn)
                        .on_hover_text("白飛び(赤)/黒潰れ(青)を警告表示 [J]")
                        .clicked()
                    {
                        self.show_clipping = !self.show_clipping;
                    }
                    if ui.button("全体").clicked() {
                        self.user_zoomed = false;
                        self.pan = Vec2::ZERO;
                    }
                    if ui.button("100%").clicked() {
                        self.user_zoomed = true;
                        self.zoom = 1.0;
                        self.pan = Vec2::ZERO;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("描画 {:.1} ms", self.last_render_ms))
                                .color(if self.last_render_ms < 30.0 {
                                    ACCENT
                                } else {
                                    TEXT_MUTED
                                })
                                .small(),
                        );
                    });
                });
            });

        // Bottom status bar
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status_msg).color(TEXT_MUTED).small());
                });
            });

        // Left thumbnail browser
        if !self.focus_mode {
            egui::SidePanel::left("left_browser")
                .default_width(220.0)
                .min_width(160.0)
                .frame(
                    egui::Frame::NONE
                        .fill(BG_PANEL)
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.only_favorites, "お気に入りのみ");
                        if ui.button("クリア").clicked() {
                            self.items.clear();
                        }
                    });
                    ui.separator();
                    let mut load_target = None;
                    let mut fav_toggle = None;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for it in &self.items {
                            let is_fav = self.favorites.contains(&it.path);
                            if self.only_favorites && !is_fav {
                                continue;
                            }
                            let selected = self.doc.source_path.as_deref()
                                == Some(it.path.to_str().unwrap_or(""));
                            let bg = if selected {
                                Color32::from_rgb(0x2d, 0x29, 0x1e)
                            } else if is_fav {
                                Color32::from_rgb(0x25, 0x22, 0x19)
                            } else {
                                BG_WIDGET
                            };
                            let frame = egui::Frame::NONE
                                .fill(bg)
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if selected { ACCENT } else { BORDER },
                                ))
                                .corner_radius(4.0)
                                .inner_margin(6.0);
                            frame.show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if let Some(ref tex) = it.texture {
                                        let sz = tex.size_vec2();
                                        let sc = 48.0 / sz.x.max(sz.y).max(1.0);
                                        ui.image((tex.id(), sz * sc));
                                    } else {
                                        ui.allocate_space(Vec2::splat(48.0));
                                    }
                                    ui.vertical(|ui| {
                                        let name_rt = RichText::new(&it.name).color(if selected {
                                            ACCENT
                                        } else {
                                            TEXT
                                        });
                                        if ui.selectable_label(selected, name_rt).clicked() {
                                            load_target = Some(it.path.clone());
                                        }
                                        if ui
                                            .small_button(if is_fav {
                                                "★ お気に入り"
                                            } else {
                                                "☆"
                                            })
                                            .clicked()
                                        {
                                            fav_toggle = Some(it.path.clone());
                                        }
                                    });
                                });
                            });
                            ui.add_space(4.0);
                        }
                    });
                    if let Some(p) = fav_toggle {
                        if !self.favorites.remove(&p) {
                            self.favorites.insert(p);
                        }
                        self.save_prefs_now();
                    }
                    if let Some(p) = load_target {
                        self.load_image_path(&p);
                    }
                });
        }

        // Right panel: Layers + Magnifier + 3 Tabs
        if !self.focus_mode {
            egui::SidePanel::right("right_inspector")
                .default_width(340.0)
                .min_width(300.0)
                .frame(
                    egui::Frame::NONE
                        .fill(BG_PANEL)
                        .inner_margin(egui::Margin::same(10)),
                )
                .show(ctx, |ui| {
                    self.ui_layers_section(ui);
                    ui.add_space(6.0);

                    // Fixed-size 120x120 WB magnifier (never shrinks canvas!)
                    if self.active_tool == ActiveTool::Dropper {
                        self.ui_magnifier(ui, ctx);
                        ui.add_space(6.0);
                    }

                    ui.horizontal(|ui| {
                        for (tab, label) in [
                            (RightTab::Basic, "基本調整"),
                            (RightTab::ToneCurve, "トーンカーブ"),
                            (RightTab::Tools, "ツール・変形"),
                        ] {
                            let active = self.active_tab == tab;
                            let btn = egui::Button::new(RichText::new(label).color(if active {
                                BG_BASE
                            } else {
                                TEXT
                            }))
                            .fill(if active {
                                ACCENT
                            } else {
                                BG_WIDGET
                            });
                            if ui.add(btn).clicked() {
                                self.active_tab = tab;
                            }
                        }
                    });
                    ui.separator();

                    egui::ScrollArea::vertical().show(ui, |ui| match self.active_tab {
                        RightTab::Basic => self.ui_basic_tab(ui),
                        RightTab::ToneCurve => self.ui_tone_curve_tab(ui),
                        RightTab::Tools => self.ui_tools_tab(ui),
                    });
                });
        }

        // Center Canvas
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_BASE))
            .show(ctx, |ui| {
                self.ui_canvas(ui, ctx);
            });
    }
}

impl MiruPhotoApp {
    fn ui_layers_section(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("レイヤー").strong().color(TEXT));
        egui::Frame::NONE
            .fill(Color32::from_rgb(0x11, 0x13, 0x17))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(4.0)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.set_min_height(92.0);
                let mut select_idx = None;
                let mut toggle_vis = None;
                for (i, l) in self.doc.layers.iter().enumerate() {
                    let active = i == self.doc.active_layer;
                    ui.horizontal(|ui| {
                        let vis_txt = if l.visible { "✓" } else { "·" };
                        if ui.small_button(vis_txt).clicked() {
                            toggle_vis = Some(i);
                        }
                        let lbl = if l.mask.is_some() {
                            format!("{} [M]", l.name)
                        } else {
                            l.name.clone()
                        };
                        let lbl_rt = RichText::new(lbl).color(if active { ACCENT } else { TEXT });
                        if ui.selectable_label(active, lbl_rt).clicked() {
                            select_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = select_idx {
                    self.doc.active_layer = i;
                }
                if let Some(i) = toggle_vis {
                    self.doc.layers[i].visible = !self.doc.layers[i].visible;
                    self.doc.invalidate_composite();
                }
            });

        ui.horizontal_wrapped(|ui| {
            if ui.small_button("+ 追加").clicked() && !self.doc.layers.is_empty() {
                self.doc.push_undo();
                let (w, h) = self.doc.base_size;
                let n = self.doc.layers.len() + 1;
                self.doc
                    .layers
                    .insert(0, Layer::new(format!("レイヤー {n}"), RgbaImage::new(w, h)));
                self.doc.active_layer = 0;
                self.doc.invalidate_composite();
            }
            if ui.small_button("- 削除").clicked() {
                delete_active_layer(&mut self.doc);
            }
            if ui.small_button("↑").clicked() {
                move_active_layer_up(&mut self.doc);
            }
            if ui.small_button("↓").clicked() {
                move_active_layer_down(&mut self.doc);
            }
            if ui.small_button("複製").clicked() {
                duplicate_active_layer(&mut self.doc);
            }
            if ui.small_button("下統合").clicked() {
                merge_down_active_layer(&mut self.doc);
            }
            if ui.small_button("全統合").clicked() {
                flatten_doc(&mut self.doc);
            }
        });

        let mut changed_blend = false;
        if let Some(l) = self.doc.active_layer_mut() {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("blend_mode_cb")
                    .selected_text(l.blend_mode.label_ja())
                    .width(105.0)
                    .show_ui(ui, |ui| {
                        for m in BlendMode::ALL {
                            if ui
                                .selectable_value(&mut l.blend_mode, m, m.label_ja())
                                .changed()
                            {
                                changed_blend = true;
                            }
                        }
                    });
                let mut pct = (l.opacity * 100.0).round() as i32;
                let s = ui.add(egui::Slider::new(&mut pct, 0..=100).suffix("%"));
                if s.changed() {
                    l.opacity = pct as f32 / 100.0;
                    changed_blend = true;
                }
            });
        }
        if changed_blend {
            self.mark_active_dirty();
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.display_mask, "マスク表示");
            if ui.small_button("マスク白").clicked() {
                self.active_tool = ActiveTool::MaskPaintWhite;
            }
            if ui.small_button("マスク黒").clicked() {
                self.active_tool = ActiveTool::MaskPaintBlack;
            }
            if ui.small_button("マスク解除").clicked() {
                if let Some(l) = self.doc.active_layer_mut() {
                    l.set_mask(None);
                }
                self.doc.invalidate_composite();
            }
        });
    }

    fn ui_magnifier(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(ref preview) = self.last_preview_rgba else {
            return;
        };
        let Some([hx, hy]) = self.hover_img_px else {
            ui.label(
                RichText::new("画像上を動かしてWB位置を確認")
                    .color(TEXT_MUTED)
                    .small(),
            );
            return;
        };
        let key = (hx.round() as i32, hy.round() as i32, self.doc.composite_rev);
        if self.magnifier_key != key || self.magnifier_tex.is_none() {
            let half = 15i32;
            let (w, h) = (preview.width() as i32, preview.height() as i32);
            let mut crop = RgbaImage::new((half * 2) as u32, (half * 2) as u32);
            for dy in -half..half {
                for dx in -half..half {
                    let sx = (key.0 + dx).clamp(0, w - 1) as u32;
                    let sy = (key.1 + dy).clamp(0, h - 1) as u32;
                    crop.put_pixel(
                        (dx + half) as u32,
                        (dy + half) as u32,
                        *preview.get_pixel(sx, sy),
                    );
                }
            }
            let ci = ColorImage::from_rgba_unmultiplied(
                [crop.width() as usize, crop.height() as usize],
                crop.as_raw(),
            );
            self.magnifier_tex = Some(ctx.load_texture("wb_mag", ci, TextureOptions::NEAREST));
            self.magnifier_key = key;
        }
        if let Some(ref tex) = self.magnifier_tex {
            ui.centered_and_justified(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(120.0), Sense::hover());
                let p = ui.painter_at(rect);
                p.image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                let c = rect.center();
                let st = Stroke::new(1.2_f32, ACCENT);
                p.line_segment(
                    [Pos2::new(c.x, rect.top()), Pos2::new(c.x, rect.bottom())],
                    st,
                );
                p.line_segment(
                    [Pos2::new(rect.left(), c.y), Pos2::new(rect.right(), c.y)],
                    st,
                );
                p.rect_stroke(
                    rect,
                    3.0,
                    Stroke::new(1.0_f32, BORDER),
                    egui::StrokeKind::Inside,
                );
            });
        }
    }

    fn ui_basic_tab(&mut self, ui: &mut egui::Ui) {
        if self.doc.layers.is_empty() {
            ui.label(RichText::new("画像を読み込んでください").color(TEXT_MUTED));
            return;
        }
        let mut dirty = false;
        let mut clear_wb_gains = false;
        let mut any_drag_start = false;
        let mut any_drag_stop = false;

        let mut adj = self.doc.active_layer_ref().unwrap().adjustments.clone();

        // 1-click Film / Color Presets
        ui.label(RichText::new("プリセット").color(TEXT_MUTED).small());
        let mut clicked_preset = None;
        ui.horizontal_wrapped(|ui| {
            for p in ColorPreset::ALL {
                let on = self.active_preset == p;
                let btn = egui::Button::new(
                    RichText::new(p.label_ja())
                        .color(if on { BG_BASE } else { TEXT })
                        .small(),
                )
                .fill(if on { ACCENT } else { BG_WIDGET });
                if ui.add(btn).clicked() {
                    clicked_preset = Some(p);
                }
            }
        });
        if let Some(p) = clicked_preset {
            self.apply_preset(p);
            return;
        }
        ui.separator();

        macro_rules! slider_row {
            ($label:expr, $val:expr, $default:expr, $range:expr, $suffix:expr, $speed:expr) => {{
                ui.horizontal(|ui| {
                    let lbl_r =
                        ui.add_sized([74.0, 20.0], egui::Label::new($label).sense(Sense::click()));
                    let mut reset = false;
                    if lbl_r.double_clicked() {
                        *$val = $default;
                        reset = true;
                        dirty = true;
                    }
                    let s = ui.add(egui::Slider::new($val, $range).show_value(false));
                    let d = ui.add(
                        egui::DragValue::new($val)
                            .range($range)
                            .speed($speed)
                            .suffix($suffix),
                    );
                    if s.drag_started() || d.drag_started() {
                        any_drag_start = true;
                    }
                    if s.drag_stopped() || d.drag_stopped() {
                        any_drag_stop = true;
                    }
                    if reset || s.changed() || d.changed() {
                        dirty = true;
                        true
                    } else {
                        false
                    }
                })
                .inner
            }};
        }

        let mut ev = adj.exposure;
        if slider_row!("露光量", &mut ev, 0.0_f32, -3.0..=3.0, " EV", 0.02) {
            adj.exposure = ev;
        }
        let mut br = (adj.brightness - 1.0) * 100.0;
        if slider_row!("明るさ", &mut br, 0.0_f32, -100.0..=100.0, "", 1.0) {
            adj.brightness = 1.0 + br / 100.0;
        }
        let mut co = (adj.contrast - 1.0) * 100.0;
        if slider_row!("コントラスト", &mut co, 0.0_f32, -100.0..=100.0, "", 1.0) {
            adj.contrast = 1.0 + co / 100.0;
        }
        let mut sa = adj.saturation * 100.0;
        if slider_row!("彩度", &mut sa, 100.0_f32, 0.0..=200.0, "", 1.0) {
            adj.saturation = sa / 100.0;
        }
        let mut sh = adj.shadows;
        if slider_row!("シャドウ", &mut sh, 0, -100..=100, "", 1.0) {
            adj.shadows = sh;
        }
        let mut hi = adj.highlights;
        if slider_row!("ハイライト", &mut hi, 0, -100..=100, "", 1.0) {
            adj.highlights = hi;
        }
        let mut te = adj.temperature;
        if slider_row!("色温度", &mut te, 0, -100..=100, "", 1.0) {
            adj.temperature = te;
            clear_wb_gains = true;
        }
        ui.label(
            RichText::new(format!("  推定色温度: {}K", 6500 + te * 35))
                .color(TEXT_MUTED)
                .small(),
        );
        let mut ti = adj.tint;
        if slider_row!("色合い", &mut ti, 0, -100..=100, "", 1.0) {
            adj.tint = ti;
            clear_wb_gains = true;
        }
        let mut sp = adj.sharpness * 100.0;
        if slider_row!("シャープ", &mut sp, 100.0_f32, 0.0..=300.0, "", 1.0) {
            adj.sharpness = sp / 100.0;
        }
        let mut bl = adj.blur;
        if slider_row!("ぼかし", &mut bl, 0.0_f32, 0.0..=15.0, " px", 0.1) {
            adj.blur = bl;
        }
        let mut vi = adj.vignette;
        if slider_row!("ビネット", &mut vi, 0, -100..=100, "", 1.0) {
            adj.vignette = vi;
        }

        if ui
            .checkbox(&mut adj.grayscale, "白黒 (モノクローム)")
            .changed()
        {
            dirty = true;
        }
        if clear_wb_gains {
            adj.wb_gains = None;
        }

        if any_drag_start && !self.slider_undo_pushed {
            self.doc.push_undo();
            self.slider_undo_pushed = true;
        }
        if any_drag_stop {
            self.slider_undo_pushed = false;
        }
        if dirty {
            if let Some(l) = self.doc.active_layer_mut() {
                l.adjustments = adj;
                l.bump_dirty();
            }
            self.doc.invalidate_composite();
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("自動レベル").clicked() {
                if let Some(l) = self.doc.active_layer_ref() {
                    let (br, co, sh, hi) = compute_auto_levels(&l.preview_image);
                    self.doc.push_undo();
                    if let Some(l) = self.doc.active_layer_mut() {
                        l.adjustments.brightness = br;
                        l.adjustments.contrast = co;
                        l.adjustments.shadows = sh;
                        l.adjustments.highlights = hi;
                        l.bump_dirty();
                    }
                    self.doc.invalidate_composite();
                }
            }
            if ui.button("全リセット").clicked() {
                self.doc.push_undo();
                if let Some(l) = self.doc.active_layer_mut() {
                    l.adjustments = Adjustments::default();
                    l.bump_dirty();
                }
                self.doc.invalidate_composite();
            }
        });
        if ui.button("AI 自動編集（学習スタイル）").clicked() {
            if let Some(l) = self.doc.active_layer_ref() {
                let (pred, msg) = predict_user_style(&self.username, &l.preview_image);
                self.doc.push_undo();
                if let Some(l) = self.doc.active_layer_mut() {
                    l.adjustments = pred;
                    l.bump_dirty();
                }
                self.doc.invalidate_composite();
                self.status_msg = msg;
            }
        }
        ui.horizontal(|ui| {
            let wb_on = self.active_tool == ActiveTool::Dropper;
            let wb_btn = egui::Button::new(RichText::new("WBスポイト").color(if wb_on {
                BG_BASE
            } else {
                TEXT
            }))
            .fill(if wb_on { ACCENT } else { BG_WIDGET });
            if ui.add(wb_btn).clicked() {
                self.active_tool = if wb_on {
                    ActiveTool::None
                } else {
                    ActiveTool::Dropper
                };
                self.status_msg = if self.active_tool == ActiveTool::Dropper {
                    "WBスポイト: 画像内の白〜グレーをクリック".into()
                } else {
                    "WBスポイト終了".into()
                };
            }
            if ui.button("自動WB").clicked() {
                if let Some(pt) = self
                    .doc
                    .active_layer_ref()
                    .and_then(|l| find_auto_wb_point(&l.preview_image))
                {
                    let _ = self.apply_wb_at(pt.0, pt.1);
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("RAW表示:");
            let mut changed_raw = false;
            egui::ComboBox::from_id_salt("raw_mode_cb")
                .selected_text(self.raw_mode.label_ja())
                .show_ui(ui, |ui| {
                    for rm in RawMode::ALL {
                        if ui
                            .selectable_value(&mut self.raw_mode, rm, rm.label_ja())
                            .changed()
                        {
                            changed_raw = true;
                        }
                    }
                });
            if changed_raw {
                self.save_prefs_now();
                if let Some(p) = self.doc.source_path.clone() {
                    self.load_image_path(Path::new(&p));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("JPEG品質:");
            if ui
                .add(egui::Slider::new(&mut self.jpeg_quality, 60..=100).suffix("%"))
                .changed()
            {
                self.save_prefs_now();
            }
        });
        ui.label(
            RichText::new("項目名をダブルクリックで個別リセット")
                .color(TEXT_MUTED)
                .small(),
        );
    }

    fn ui_tone_curve_tab(&mut self, ui: &mut egui::Ui) {
        let Some(l) = self.doc.active_layer_ref() else {
            ui.label(RichText::new("画像を読み込んでください").color(TEXT_MUTED));
            return;
        };
        let mut curves = l.adjustments.tone_curves.clone();
        let (changed, started) = tone_curve_widget(
            ui,
            &mut curves,
            &mut self.curve_channel,
            &mut self.curve_drag_idx,
            self.histogram.as_ref(),
        );
        if started {
            self.doc.push_undo();
        }
        if changed {
            if let Some(l) = self.doc.active_layer_mut() {
                l.adjustments.tone_curves = curves;
                l.bump_dirty();
            }
            self.doc.invalidate_composite();
        }
        ui.label(
            RichText::new("左クリック/ドラッグで点追加・移動、右クリックで削除")
                .color(TEXT_MUTED)
                .small(),
        );
    }

    fn ui_tools_tab(&mut self, ui: &mut egui::Ui) {
        if ui.button("対象物の自動切り出し（背景透過）").clicked() {
            if let Some(l) = self.doc.active_layer_ref() {
                let t0 = Instant::now();
                let mask = auto_cutout_subject(&l.image);
                let dt = t0.elapsed().as_secs_f32() * 1000.0;
                self.doc.push_undo();
                if let Some(l) = self.doc.active_layer_mut() {
                    l.set_mask(Some(mask));
                }
                self.doc.invalidate_composite();
                self.status_msg = format!(
                    "自動切り出し完了 ({:.1} ms / PNG書き出しで背景透過保存)",
                    dt
                );
            }
        }

        ui.separator();
        ui.label(RichText::new("変形・トリミング").strong().color(TEXT));
        ui.horizontal(|ui| {
            let crop_on = self.active_tool == ActiveTool::Crop;
            if ui
                .add(
                    egui::Button::new(RichText::new("トリミング").color(if crop_on {
                        BG_BASE
                    } else {
                        TEXT
                    }))
                    .fill(if crop_on { ACCENT } else { BG_WIDGET }),
                )
                .clicked()
            {
                self.active_tool = if crop_on {
                    ActiveTool::None
                } else {
                    ActiveTool::Crop
                };
            }
            for (lbl, ar) in [
                ("自由", None),
                ("16:9", Some(16.0 / 9.0)),
                ("3:2", Some(1.5)),
                ("4:3", Some(4.0 / 3.0)),
                ("1:1", Some(1.0)),
            ] {
                let on = self.crop_aspect == ar;
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(lbl)
                                .color(if on { BG_BASE } else { TEXT })
                                .small(),
                        )
                        .fill(if on { ACCENT } else { BG_WIDGET }),
                    )
                    .clicked()
                {
                    self.crop_aspect = ar;
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("左90°").clicked() {
                rotate_doc(&mut self.doc, -90);
            }
            if ui.button("右90°").clicked() {
                rotate_doc(&mut self.doc, 90);
            }
            if ui.button("180°").clicked() {
                rotate_doc(&mut self.doc, 180);
            }
        });
        ui.horizontal(|ui| {
            if ui.button("左右反転").clicked() {
                flip_doc(&mut self.doc, true);
            }
            if ui.button("上下反転").clicked() {
                flip_doc(&mut self.doc, false);
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut self.resize_w).range(16..=16000));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut self.resize_h).range(16..=16000));
            if ui.button("リサイズ").clicked() {
                resize_doc(&mut self.doc, self.resize_w, self.resize_h);
            }
        });

        ui.separator();
        ui.label(RichText::new("選択範囲").strong().color(TEXT));
        ui.horizontal(|ui| {
            let r_on = self.active_tool == ActiveTool::RectSelect;
            let e_on = self.active_tool == ActiveTool::EllipseSelect;
            if ui
                .add(
                    egui::Button::new(RichText::new("矩形").color(if r_on {
                        BG_BASE
                    } else {
                        TEXT
                    }))
                    .fill(if r_on { ACCENT } else { BG_WIDGET }),
                )
                .clicked()
            {
                self.active_tool = if r_on {
                    ActiveTool::None
                } else {
                    ActiveTool::RectSelect
                };
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("楕円").color(if e_on {
                        BG_BASE
                    } else {
                        TEXT
                    }))
                    .fill(if e_on { ACCENT } else { BG_WIDGET }),
                )
                .clicked()
            {
                self.active_tool = if e_on {
                    ActiveTool::None
                } else {
                    ActiveTool::EllipseSelect
                };
            }
        });
        egui::ComboBox::from_id_salt("sel_action")
            .selected_text(match self.select_action {
                "mask" => "マスク化（選択範囲を残す）",
                "delete" => "選択範囲を削除（透過）",
                _ => "選択範囲を塗りつぶし",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.select_action,
                    "mask",
                    "マスク化（選択範囲を残す）",
                );
                ui.selectable_value(&mut self.select_action, "delete", "選択範囲を削除（透過）");
                ui.selectable_value(&mut self.select_action, "fill", "選択範囲を塗りつぶし");
            });

        ui.separator();
        ui.label(RichText::new("描画・修復・テキスト").strong().color(TEXT));
        ui.horizontal_wrapped(|ui| {
            for (t, label) in [
                (ActiveTool::Brush, "ブラシ"),
                (ActiveTool::Eraser, "消しゴム"),
                (ActiveTool::Healing, "修復"),
                (ActiveTool::ColorPicker, "色スポイト"),
            ] {
                let on = self.active_tool == t;
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).color(if on {
                            BG_BASE
                        } else {
                            TEXT
                        }))
                        .fill(if on { ACCENT } else { BG_WIDGET }),
                    )
                    .clicked()
                {
                    self.active_tool = if on { ActiveTool::None } else { t };
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("太さ");
            ui.add(egui::Slider::new(&mut self.brush_size, 2.0..=160.0));
        });
        ui.horizontal(|ui| {
            ui.label("色");
            let mut rgb = [
                self.brush_color[0] as f32 / 255.0,
                self.brush_color[1] as f32 / 255.0,
                self.brush_color[2] as f32 / 255.0,
            ];
            if ui.color_edit_button_rgb(&mut rgb).changed() {
                self.brush_color = [
                    (rgb[0] * 255.0).round() as u8,
                    (rgb[1] * 255.0).round() as u8,
                    (rgb[2] * 255.0).round() as u8,
                    255,
                ];
            }
        });
        ui.text_edit_singleline(&mut self.text_input);
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.text_size)
                    .range(12.0..=512.0)
                    .suffix(" px"),
            );
            if ui.button("T テキストレイヤー追加").clicked()
                && !self.doc.layers.is_empty()
                && !self.text_input.trim().is_empty()
            {
                self.doc.push_undo();
                let img = render_text_layer(
                    self.doc.base_size,
                    &self.text_input,
                    self.text_size,
                    self.brush_color,
                );
                self.doc.layers.insert(
                    0,
                    Layer::new(format!("テキスト: {}", self.text_input.trim()), img),
                );
                self.doc.active_layer = 0;
                self.doc.invalidate_composite();
            }
        });
    }

    fn ui_canvas(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let avail = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(avail, Sense::click_and_drag());
        let painter = ui.painter_at(avail);
        painter.rect_filled(avail, 0.0, BG_BASE);

        let Some(ref tex) = self.canvas_tex else {
            painter.text(
                avail.center(),
                egui::Align2::CENTER_CENTER,
                "画像を開くか、フォルダを指定してください",
                egui::FontId::proportional(16.0),
                TEXT_MUTED,
            );
            return;
        };

        let img_sz = tex.size_vec2();
        if !self.user_zoomed {
            let zx = (avail.width() - 24.0).max(64.0) / img_sz.x.max(1.0);
            let zy = (avail.height() - 24.0).max(64.0) / img_sz.y.max(1.0);
            self.zoom = zx.min(zy);
        }

        // Scroll wheel Zoom-to-Cursor (anchors exact pixel under mouse pointer!)
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.5 {
                let old_zoom = self.zoom;
                let new_zoom = (old_zoom * (1.0 + scroll * 0.002)).clamp(0.05, 8.0);
                if let Some(mpos) = resp.hover_pos() {
                    let center_before = avail.center() + self.pan;
                    let rel = mpos - center_before;
                    let ratio = new_zoom / old_zoom.max(1e-4);
                    self.pan -= rel * (ratio - 1.0);
                }
                self.user_zoomed = true;
                self.zoom = new_zoom;
            }
        }

        let draw_sz = img_sz * self.zoom;
        let center = avail.center() + self.pan;
        let img_rect = Rect::from_center_size(center, draw_sz);

        draw_checkerboard(&painter, img_rect, 12.0);
        if self.split_mode && !self.show_original {
            if let Some(ref orig_tex) = self.orig_tex {
                let sx = (img_rect.left() + img_rect.width() * self.split_pos)
                    .clamp(img_rect.left() + 4.0, img_rect.right() - 4.0);
                let left_rect = Rect::from_min_max(img_rect.min, Pos2::new(sx, img_rect.max.y));
                let right_rect = Rect::from_min_max(Pos2::new(sx, img_rect.min.y), img_rect.max);
                let uv_left = Rect::from_min_max(Pos2::ZERO, Pos2::new(self.split_pos, 1.0));
                let uv_right =
                    Rect::from_min_max(Pos2::new(self.split_pos, 0.0), Pos2::new(1.0, 1.0));
                painter.image(orig_tex.id(), left_rect, uv_left, Color32::WHITE);
                painter.image(tex.id(), right_rect, uv_right, Color32::WHITE);
                painter.line_segment(
                    [
                        Pos2::new(sx, img_rect.top()),
                        Pos2::new(sx, img_rect.bottom()),
                    ],
                    Stroke::new(2.0_f32, ACCENT),
                );
                painter.circle_filled(Pos2::new(sx, img_rect.center().y), 10.0, ACCENT);
                let tag_bg = Color32::from_rgba_unmultiplied(0x15, 0x17, 0x1b, 200);
                let before_gal = painter.layout_no_wrap(
                    "BEFORE".into(),
                    egui::FontId::proportional(12.0),
                    ACCENT,
                );
                let bpos = Pos2::new(img_rect.left() + 12.0, img_rect.top() + 12.0);
                let br = Rect::from_min_size(bpos, before_gal.size()).expand2(Vec2::new(6.0, 3.0));
                painter.rect_filled(br, 3.0, tag_bg);
                painter.galley(bpos, before_gal, ACCENT);
                let after_gal = painter.layout_no_wrap(
                    "AFTER".into(),
                    egui::FontId::proportional(12.0),
                    ACCENT,
                );
                let apos = Pos2::new(
                    img_rect.right() - 12.0 - after_gal.size().x,
                    img_rect.top() + 12.0,
                );
                let ar = Rect::from_min_size(apos, after_gal.size()).expand2(Vec2::new(6.0, 3.0));
                painter.rect_filled(ar, 3.0, tag_bg);
                painter.galley(apos, after_gal, ACCENT);
            } else {
                painter.image(
                    tex.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        } else {
            painter.image(
                tex.id(),
                img_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            img_rect,
            0.0,
            Stroke::new(1.0_f32, BORDER),
            egui::StrokeKind::Inside,
        );

        let zoom = self.zoom;
        let to_img = |p: Pos2| -> [f32; 2] {
            [
                ((p.x - img_rect.left()) / zoom).clamp(0.0, img_sz.x - 1.0),
                ((p.y - img_rect.top()) / zoom).clamp(0.0, img_sz.y - 1.0),
            ]
        };
        let to_scr = |px: [f32; 2]| -> Pos2 {
            Pos2::new(
                img_rect.left() + px[0] * zoom,
                img_rect.top() + px[1] * zoom,
            )
        };

        if let Some(pos) = resp.hover_pos() {
            if img_rect.contains(pos) {
                self.hover_img_px = Some(to_img(pos));
            }
        }

        // Click handling for Dropper / ColorPicker / Healing source
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if img_rect.contains(pos) {
                    let pt = to_img(pos);
                    match self.active_tool {
                        ActiveTool::Dropper => {
                            let _ = self.apply_wb_at(pt[0].round() as i32, pt[1].round() as i32);
                            self.active_tool = ActiveTool::None;
                        }
                        ActiveTool::ColorPicker => {
                            if let Some(ref p) = self.last_preview_rgba {
                                let px = p.get_pixel(pt[0].round() as u32, pt[1].round() as u32);
                                self.brush_color = [px[0], px[1], px[2], 255];
                                self.status_msg =
                                    format!("色取得: RGB({}, {}, {})", px[0], px[1], px[2]);
                            }
                            self.active_tool = ActiveTool::None;
                        }
                        ActiveTool::Healing if ui.input(|i| i.modifiers.ctrl) => {
                            self.healing_source = Some(pt);
                            self.status_msg =
                                format!("修復コピー元を設定: ({:.0}, {:.0})", pt[0], pt[1]);
                        }
                        _ => {}
                    }
                }
            }
        }

        // Drag handling (with interactive Split-Wipe divider & Crop aspect lock)
        if resp.drag_started() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if self.split_mode && !self.show_original {
                    let sx = img_rect.left() + img_rect.width() * self.split_pos;
                    if (pos.x - sx).abs() < 18.0 {
                        self.dragging_split = true;
                    }
                }
                if !self.dragging_split {
                    let pt = to_img(pos);
                    match self.active_tool {
                        ActiveTool::Brush
                        | ActiveTool::Eraser
                        | ActiveTool::Healing
                        | ActiveTool::MaskPaintWhite
                        | ActiveTool::MaskPaintBlack => {
                            self.doc.push_undo();
                        }
                        ActiveTool::Crop | ActiveTool::RectSelect | ActiveTool::EllipseSelect => {
                            self.drag_start_px = Some(pt);
                            self.drag_cur_px = Some(pt);
                        }
                        _ => {}
                    }
                }
            }
        }
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if self.dragging_split {
                    self.split_pos =
                        ((pos.x - img_rect.left()) / img_rect.width().max(1.0)).clamp(0.05, 0.95);
                } else {
                    let mut pt = to_img(pos);
                    match self.active_tool {
                        ActiveTool::None => {
                            self.pan += resp.drag_delta();
                        }
                        ActiveTool::Brush => {
                            apply_brush_dab(
                                &mut self.doc,
                                pt[0],
                                pt[1],
                                self.brush_size,
                                self.brush_color,
                                false,
                            );
                        }
                        ActiveTool::Eraser => {
                            apply_brush_dab(
                                &mut self.doc,
                                pt[0],
                                pt[1],
                                self.brush_size,
                                self.brush_color,
                                true,
                            );
                        }
                        ActiveTool::MaskPaintWhite => {
                            apply_mask_dab(&mut self.doc, pt[0], pt[1], self.brush_size, 255);
                        }
                        ActiveTool::MaskPaintBlack => {
                            apply_mask_dab(&mut self.doc, pt[0], pt[1], self.brush_size, 0);
                        }
                        ActiveTool::Healing => {
                            if let Some(src) = self.healing_source {
                                apply_healing_brush(
                                    &mut self.doc,
                                    pt[0],
                                    pt[1],
                                    src[0],
                                    src[1],
                                    self.brush_size,
                                );
                            }
                        }
                        ActiveTool::Crop => {
                            if let (Some(a), Some(ar)) = (self.drag_start_px, self.crop_aspect) {
                                let dx = pt[0] - a[0];
                                let sign_y = if pt[1] >= a[1] { 1.0 } else { -1.0 };
                                pt[1] = (a[1] + sign_y * dx.abs() / ar).clamp(0.0, img_sz.y - 1.0);
                            }
                            self.drag_cur_px = Some(pt);
                        }
                        ActiveTool::RectSelect | ActiveTool::EllipseSelect => {
                            self.drag_cur_px = Some(pt);
                        }
                        _ => {}
                    }
                }
            }
        }
        if resp.drag_stopped() {
            if self.dragging_split {
                self.dragging_split = false;
            }
            if let (Some(a), Some(b)) = (self.drag_start_px.take(), self.drag_cur_px.take()) {
                match self.active_tool {
                    ActiveTool::Crop => {
                        let ok = crop_doc(&mut self.doc, a[0], a[1], b[0], b[1]);
                        self.resize_w = self.doc.base_size.0;
                        self.resize_h = self.doc.base_size.1;
                        self.status_msg = if ok {
                            "トリミング完了".into()
                        } else {
                            "範囲が小さすぎます".into()
                        };
                        self.active_tool = ActiveTool::None;
                    }
                    ActiveTool::RectSelect | ActiveTool::EllipseSelect => {
                        let ell = self.active_tool == ActiveTool::EllipseSelect;
                        apply_selection_action(
                            &mut self.doc,
                            (a[0], a[1], b[0], b[1]),
                            ell,
                            self.select_action,
                            self.brush_color,
                        );
                        self.status_msg = format!("選択範囲適用: {}", self.select_action);
                        self.active_tool = ActiveTool::None;
                    }
                    _ => {}
                }
            }
        }

        // Rubber-band overlay for Crop / Rect / Ellipse
        if let (Some(a), Some(b)) = (self.drag_start_px, self.drag_cur_px) {
            let r = Rect::from_two_pos(to_scr(a), to_scr(b));
            let st = Stroke::new(2.0_f32, ACCENT);
            if self.active_tool == ActiveTool::EllipseSelect {
                painter.add(egui::Shape::ellipse_stroke(r.center(), r.size() * 0.5, st));
            } else {
                painter.rect_stroke(r, 0.0, st, egui::StrokeKind::Outside);
            }
        }
    }
}

fn collect_images_in_dir(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() && is_supported_image(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn prefs_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join(".image_editor_data")
        .join("miru_rs_prefs.json")
}

fn load_prefs() -> (HashSet<PathBuf>, RawMode, u8) {
    let p = prefs_path();
    let Ok(raw) = fs::read_to_string(p) else {
        return (HashSet::new(), RawMode::CameraSrgb, 95);
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return (HashSet::new(), RawMode::CameraSrgb, 95);
    };
    let favs = v
        .get("favorites")
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.as_str().map(PathBuf::from))
                .collect()
        })
        .unwrap_or_default();
    let rm = v
        .get("raw_mode")
        .and_then(|s| s.as_str())
        .and_then(RawMode::from_api_str)
        .unwrap_or(RawMode::CameraSrgb);
    let q = v
        .get("jpeg_quality")
        .and_then(|x| x.as_u64())
        .map(|x| x.clamp(60, 100) as u8)
        .unwrap_or(95);
    (favs, rm, q)
}

fn save_prefs(favs: &HashSet<PathBuf>, raw_mode: RawMode, jpeg_quality: u8) {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let p = prefs_path();
    if let Some(par) = p.parent() {
        let _ = fs::create_dir_all(par);
    }
    let fav_list: Vec<String> = favs
        .iter()
        .map(|x| x.to_string_lossy().into_owned())
        .collect();
    let data = json!({
        "favorites": fav_list,
        "raw_mode": raw_mode.as_api_str(),
        "jpeg_quality": jpeg_quality,
    });
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);
    if let Ok(mut f) = opts.open(&p) {
        let _ = f.write_all(
            serde_json::to_string_pretty(&data)
                .unwrap_or_default()
                .as_bytes(),
        );
    }
}

fn default_shot_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join(".image_editor_data")
        .join("agent_shots")
        .join("latest_rs.png")
}
