use image::{DynamicImage, GrayImage, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
}

impl BlendMode {
    pub const ALL: [BlendMode; 6] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
    ];

    pub fn label_ja(self) -> &'static str {
        match self {
            BlendMode::Normal => "通常",
            BlendMode::Multiply => "乗算",
            BlendMode::Screen => "スクリーン",
            BlendMode::Overlay => "オーバーレイ",
            BlendMode::Darken => "比較 (暗)",
            BlendMode::Lighten => "比較 (明)",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "Normal" | "通常" => Some(Self::Normal),
            "Multiply" | "乗算" => Some(Self::Multiply),
            "Screen" | "スクリーン" => Some(Self::Screen),
            "Overlay" | "オーバーレイ" => Some(Self::Overlay),
            "Darken" | "比較 (暗)" => Some(Self::Darken),
            "Lighten" | "比較 (明)" => Some(Self::Lighten),
            _ => None,
        }
    }

    pub fn as_api_str(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
            BlendMode::Darken => "Darken",
            BlendMode::Lighten => "Lighten",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawMode {
    #[serde(rename = "camera_srgb")]
    CameraSrgb,
    #[serde(rename = "raw_srgb")]
    RawSrgb,
    #[serde(rename = "flat")]
    Flat,
}

impl RawMode {
    pub const ALL: [RawMode; 3] = [Self::CameraSrgb, Self::RawSrgb, Self::Flat];

    pub fn label_ja(self) -> &'static str {
        match self {
            Self::CameraSrgb => "カメラ準拠 sRGB（推奨）",
            Self::RawSrgb => "RAW現像 sRGB（線形寄り）",
            Self::Flat => "フラット（現像余裕重視）",
        }
    }

    pub fn as_api_str(self) -> &'static str {
        match self {
            Self::CameraSrgb => "camera_srgb",
            Self::RawSrgb => "raw_srgb",
            Self::Flat => "flat",
        }
    }

    pub fn from_api_str(s: &str) -> Option<Self> {
        match s {
            "camera_srgb" => Some(Self::CameraSrgb),
            "raw_srgb" => Some(Self::RawSrgb),
            "flat" => Some(Self::Flat),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CurveChannel {
    Rgb,
    Luminosity,
    Red,
    Green,
    Blue,
}

impl CurveChannel {
    pub const ALL: [Self; 5] = [
        Self::Rgb,
        Self::Red,
        Self::Green,
        Self::Blue,
        Self::Luminosity,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Red => "R",
            Self::Green => "G",
            Self::Blue => "B",
            Self::Luminosity => "L",
        }
    }
}

/// Control points in normalized curve space: x in [0, 255] input, y in [0, 255] output (0=bottom, 255=top).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToneCurveSet {
    pub rgb: Vec<[f32; 2]>,
    pub luminosity: Vec<[f32; 2]>,
    pub red: Vec<[f32; 2]>,
    pub green: Vec<[f32; 2]>,
    pub blue: Vec<[f32; 2]>,
}

impl Default for ToneCurveSet {
    fn default() -> Self {
        let id = vec![[0.0, 0.0], [255.0, 255.0]];
        Self {
            rgb: id.clone(),
            luminosity: id.clone(),
            red: id.clone(),
            green: id.clone(),
            blue: id,
        }
    }
}

impl ToneCurveSet {
    pub fn channel(&self, ch: CurveChannel) -> &Vec<[f32; 2]> {
        match ch {
            CurveChannel::Rgb => &self.rgb,
            CurveChannel::Luminosity => &self.luminosity,
            CurveChannel::Red => &self.red,
            CurveChannel::Green => &self.green,
            CurveChannel::Blue => &self.blue,
        }
    }

    pub fn channel_mut(&mut self, ch: CurveChannel) -> &mut Vec<[f32; 2]> {
        match ch {
            CurveChannel::Rgb => &mut self.rgb,
            CurveChannel::Luminosity => &mut self.luminosity,
            CurveChannel::Red => &mut self.red,
            CurveChannel::Green => &mut self.green,
            CurveChannel::Blue => &mut self.blue,
        }
    }

    pub fn is_identity(&self) -> bool {
        fn is_id(pts: &[[f32; 2]]) -> bool {
            pts.len() == 2
                && (pts[0][0] - 0.0).abs() < 0.01
                && (pts[0][1] - 0.0).abs() < 0.01
                && (pts[1][0] - 255.0).abs() < 0.01
                && (pts[1][1] - 255.0).abs() < 0.01
        }
        is_id(&self.rgb)
            && is_id(&self.luminosity)
            && is_id(&self.red)
            && is_id(&self.green)
            && is_id(&self.blue)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Adjustments {
    pub exposure: f32,    // EV (-3.0 .. +3.0)
    pub brightness: f32,  // 1.0 neutral (0.0 .. 2.0)
    pub contrast: f32,    // 1.0 neutral (0.0 .. 2.0)
    pub saturation: f32,  // 1.0 neutral (0.0 .. 2.0)
    pub shadows: i32,     // -100 .. +100
    pub highlights: i32,  // -100 .. +100
    pub temperature: i32, // -100 .. +100
    pub tint: i32,        // -100 .. +100
    pub sharpness: f32,   // 1.0 neutral (0.0 .. 3.0)
    pub blur: f32,        // sigma px (0.0 .. 15.0)
    pub vignette: i32,    // -100 .. +100
    pub grayscale: bool,
    pub wb_gains: Option<[f32; 3]>,
    pub tone_curves: ToneCurveSet,
}

impl Default for Adjustments {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            shadows: 0,
            highlights: 0,
            temperature: 0,
            tint: 0,
            sharpness: 1.0,
            blur: 0.0,
            vignette: 0,
            grayscale: false,
            wb_gains: None,
            tone_curves: ToneCurveSet::default(),
        }
    }
}

impl Adjustments {
    pub fn is_noop(&self) -> bool {
        self.exposure.abs() < 1e-4
            && (self.brightness - 1.0).abs() < 1e-4
            && (self.contrast - 1.0).abs() < 1e-4
            && (self.saturation - 1.0).abs() < 1e-4
            && self.shadows == 0
            && self.highlights == 0
            && self.temperature == 0
            && self.tint == 0
            && (self.sharpness - 1.0).abs() < 1e-4
            && self.blur < 0.05
            && self.vignette == 0
            && !self.grayscale
            && self.wb_gains.is_none()
            && self.tone_curves.is_identity()
    }
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub name: String,
    pub image: RgbaImage,
    pub preview_image: RgbaImage,
    pub mask: Option<GrayImage>,
    pub preview_mask: Option<GrayImage>,
    pub visible: bool,
    pub opacity: f32,
    pub blend_mode: BlendMode,
    pub adjustments: Adjustments,
    pub cache_rev: u64,
    pub cached_adjusted_preview: Option<(u64, RgbaImage)>,
}

impl Layer {
    pub const PREVIEW_MAX_EDGE: u32 = 1400;

    pub fn new(name: impl Into<String>, image: RgbaImage) -> Self {
        let preview_image = make_preview_rgba(&image, Self::PREVIEW_MAX_EDGE);
        Self {
            name: name.into(),
            image,
            preview_image,
            mask: None,
            preview_mask: None,
            visible: true,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            adjustments: Adjustments::default(),
            cache_rev: 1,
            cached_adjusted_preview: None,
        }
    }

    pub fn refresh_preview(&mut self) {
        self.preview_image = make_preview_rgba(&self.image, Self::PREVIEW_MAX_EDGE);
        self.preview_mask = self
            .mask
            .as_ref()
            .map(|m| make_preview_gray(m, Self::PREVIEW_MAX_EDGE));
        self.bump_dirty();
    }

    pub fn set_mask(&mut self, mask: Option<GrayImage>) {
        self.preview_mask = mask
            .as_ref()
            .map(|m| make_preview_gray(m, Self::PREVIEW_MAX_EDGE));
        self.mask = mask;
        self.bump_dirty();
    }

    pub fn bump_dirty(&mut self) {
        self.cache_rev = self.cache_rev.wrapping_add(1).max(1);
    }
}

pub fn make_preview_rgba(img: &RgbaImage, max_edge: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    if w <= max_edge && h <= max_edge {
        return img.clone();
    }
    let scale = max_edge as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    // Triangle (bilinear) is ~4x faster than Lanczos3 for preview generation and crisp enough
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle)
}

pub fn make_preview_gray(img: &GrayImage, max_edge: u32) -> GrayImage {
    let (w, h) = img.dimensions();
    if w <= max_edge && h <= max_edge {
        return img.clone();
    }
    let scale = max_edge as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle)
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub layers: Vec<Layer>,
    pub active_layer: usize,
    pub base_size: (u32, u32),
}

#[derive(Debug, Clone)]
pub struct Document {
    pub source_path: Option<String>,
    pub base_size: (u32, u32),
    pub layers: Vec<Layer>,
    pub active_layer: usize,
    pub undo_stack: Vec<Snapshot>,
    pub redo_stack: Vec<Snapshot>,
    pub max_history: usize,
    /// Composite preview cache keyed by composite_rev
    pub composite_rev: u64,
    pub cached_preview_composite: Option<(u64, RgbaImage)>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            source_path: None,
            base_size: (0, 0),
            layers: Vec::new(),
            active_layer: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_history: 25,
            composite_rev: 1,
            cached_preview_composite: None,
        }
    }
}

impl Document {
    pub fn from_dynamic(img: DynamicImage, source_path: Option<String>) -> Self {
        let rgba = img.to_rgba8();
        let base_size = rgba.dimensions();
        Self {
            source_path,
            base_size,
            layers: vec![Layer::new("Background", rgba)],
            ..Self::default()
        }
    }

    pub fn invalidate_composite(&mut self) {
        self.composite_rev = self.composite_rev.wrapping_add(1).max(1);
    }

    pub fn push_undo(&mut self) {
        if self.layers.is_empty() {
            return;
        }
        let snap = Snapshot {
            layers: self.layers.clone(),
            active_layer: self.active_layer,
            base_size: self.base_size,
        };
        self.undo_stack.push(snap);
        if self.undo_stack.len() > self.max_history {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo_stack.pop() {
            let cur = Snapshot {
                layers: std::mem::replace(&mut self.layers, prev.layers),
                active_layer: self.active_layer,
                base_size: self.base_size,
            };
            self.redo_stack.push(cur);
            self.active_layer = prev.active_layer.min(self.layers.len().saturating_sub(1));
            self.base_size = prev.base_size;
            self.invalidate_composite();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(next) = self.redo_stack.pop() {
            let cur = Snapshot {
                layers: std::mem::replace(&mut self.layers, next.layers),
                active_layer: self.active_layer,
                base_size: self.base_size,
            };
            self.undo_stack.push(cur);
            self.active_layer = next.active_layer.min(self.layers.len().saturating_sub(1));
            self.base_size = next.base_size;
            self.invalidate_composite();
            true
        } else {
            false
        }
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        self.layers.get_mut(self.active_layer)
    }

    pub fn active_layer_ref(&self) -> Option<&Layer> {
        self.layers.get(self.active_layer)
    }

    pub fn preview_size(&self) -> (u32, u32) {
        self.layers
            .first()
            .map(|l| l.preview_image.dimensions())
            .unwrap_or((0, 0))
    }
}
