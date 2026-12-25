use crate::model::{Adjustments, CurveChannel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPreset {
    Original,
    CinemaWarm,
    CoolSky,
    MonoContrast,
    FilmFade,
    PortraitSoft,
}

impl ColorPreset {
    pub const ALL: [Self; 6] = [
        Self::Original,
        Self::CinemaWarm,
        Self::CoolSky,
        Self::MonoContrast,
        Self::FilmFade,
        Self::PortraitSoft,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::CinemaWarm => "cinema_warm",
            Self::CoolSky => "cool_sky",
            Self::MonoContrast => "mono_contrast",
            Self::FilmFade => "film_fade",
            Self::PortraitSoft => "portrait_soft",
        }
    }

    pub fn label_ja(self) -> &'static str {
        match self {
            Self::Original => "なし",
            Self::CinemaWarm => "シネマ暖色",
            Self::CoolSky => "クール青空",
            Self::MonoContrast => "モノクロ高対比",
            Self::FilmFade => "フィルム褪色",
            Self::PortraitSoft => "ソフト明調",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "original" | "reset" | "なし" => Some(Self::Original),
            "cinema_warm" | "シネマ暖色" => Some(Self::CinemaWarm),
            "cool_sky" | "クール青空" => Some(Self::CoolSky),
            "mono_contrast" | "モノクロ高対比" => Some(Self::MonoContrast),
            "film_fade" | "フィルム褪色" => Some(Self::FilmFade),
            "portrait_soft" | "ソフト明調" => Some(Self::PortraitSoft),
            _ => None,
        }
    }

    pub fn build_adjustments(self) -> Adjustments {
        let mut a = Adjustments::default();
        match self {
            Self::Original => {}
            Self::CinemaWarm => {
                a.exposure = 0.1;
                a.contrast = 1.14;
                a.saturation = 1.12;
                a.shadows = 24;
                a.highlights = -22;
                a.temperature = 16;
                a.tint = 4;
                a.vignette = -24;
                a.sharpness = 1.2;
                *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                    vec![[0.0, 8.0], [64.0, 56.0], [192.0, 204.0], [255.0, 250.0]];
            }
            Self::CoolSky => {
                a.exposure = 0.15;
                a.contrast = 1.18;
                a.saturation = 1.24;
                a.shadows = 32;
                a.highlights = -30;
                a.temperature = -10;
                a.vignette = -18;
                a.sharpness = 1.35;
                *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                    vec![[0.0, 0.0], [64.0, 54.0], [192.0, 208.0], [255.0, 255.0]];
            }
            Self::MonoContrast => {
                a.grayscale = true;
                a.contrast = 1.32;
                a.shadows = 18;
                a.highlights = -28;
                a.vignette = -36;
                a.sharpness = 1.3;
                *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                    vec![[0.0, 0.0], [56.0, 40.0], [196.0, 214.0], [255.0, 255.0]];
            }
            Self::FilmFade => {
                a.contrast = 0.94;
                a.saturation = 0.84;
                a.shadows = 20;
                a.highlights = -18;
                a.temperature = 8;
                a.vignette = -16;
                *a.tone_curves.channel_mut(CurveChannel::Rgb) =
                    vec![[0.0, 22.0], [72.0, 74.0], [192.0, 198.0], [255.0, 240.0]];
            }
            Self::PortraitSoft => {
                a.exposure = 0.25;
                a.contrast = 0.96;
                a.saturation = 0.95;
                a.shadows = 30;
                a.highlights = -20;
                a.temperature = 8;
                a.tint = 6;
                a.blur = 0.4;
            }
        }
        a
    }
}
