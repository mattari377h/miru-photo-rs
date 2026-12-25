use crate::model::RawMode;
use image::{DynamicImage, ImageFormat, ImageReader, RgbImage};
use rawler::decoders::RawDecodeParams;
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use rawler::rawsource::RawSource;
use rayon::prelude::*;
use std::fs;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use thiserror::Error;

/// All 29 RAW extensions supported by `rawler` (lowercase).
pub const RAW_EXTENSIONS: &[&str] = &[
    "nef", "nrw", "cr2", "cr3", "crm", "crw", "arw", "srf", "sr2", "dng", "orf", "ori", "rw2",
    "rwl", "pef", "raf", "srw", "3fr", "fff", "iiq", "mrw", "x3f", "erf", "mos", "mef", "kdc",
    "dcr", "dcs", "ari", "qtk", "raw",
];

pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "bmp", "tif", "tiff", "webp", "nef", "nrw", "cr2", "cr3", "crm", "crw",
    "arw", "srf", "sr2", "dng", "orf", "ori", "rw2", "rwl", "pef", "raf", "srw", "3fr", "fff",
    "iiq", "mrw", "x3f", "erf", "mos", "mef", "kdc", "dcr", "dcs", "ari", "qtk", "raw",
];

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Image decode error: {0}")]
    Image(#[from] image::ImageError),
    #[error("RAW decode error: {0}")]
    Raw(String),
}

pub fn is_raw_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| RAW_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| IMAGE_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn apply_exif_orientation(img: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn read_u16(bytes: &[u8], off: usize, le: bool) -> Option<u16> {
    let s = bytes.get(off..off + 2)?;
    Some(if le {
        u16::from_le_bytes([s[0], s[1]])
    } else {
        u16::from_be_bytes([s[0], s[1]])
    })
}

fn read_u32(bytes: &[u8], off: usize, le: bool) -> Option<u32> {
    let s = bytes.get(off..off + 4)?;
    Some(if le {
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    } else {
        u32::from_be_bytes([s[0], s[1], s[2], s[3]])
    })
}

/// Extract TIFF IFD0 orientation and candidate embedded JPEG slices from TIFF/NEF/DNG/ARW/CR2.
fn parse_tiff_embedded(bytes: &[u8]) -> (u16, Vec<(usize, usize)>) {
    if bytes.len() < 8 {
        return (1, Vec::new());
    }
    let le = match &bytes[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return (1, Vec::new()),
    };
    let magic = read_u16(bytes, 2, le).unwrap_or(0);
    if magic != 42 && magic != 0x0055 {
        return (1, Vec::new());
    }
    let first_ifd = match read_u32(bytes, 4, le) {
        Some(o) => o as usize,
        None => return (1, Vec::new()),
    };

    let mut orientation: u16 = 1;
    let mut jpegs: Vec<(usize, usize)> = Vec::new();
    let mut queue = vec![first_ifd];
    let mut visited = Vec::new();

    while let Some(ifd_off) = queue.pop() {
        if ifd_off == 0
            || ifd_off + 2 > bytes.len()
            || visited.contains(&ifd_off)
            || visited.len() > 64
        {
            continue;
        }
        visited.push(ifd_off);
        let count = match read_u16(bytes, ifd_off, le) {
            Some(c) if c < 512 => c as usize,
            _ => continue,
        };
        let mut jpeg_off: Option<usize> = None;
        let mut jpeg_len: Option<usize> = None;

        for i in 0..count {
            let entry = ifd_off + 2 + i * 12;
            let Some(tag) = read_u16(bytes, entry, le) else {
                break;
            };
            let Some(ftype) = read_u16(bytes, entry + 2, le) else {
                break;
            };
            let Some(fcount) = read_u32(bytes, entry + 4, le) else {
                break;
            };
            match tag {
                0x0112 => {
                    if orientation == 1 {
                        if let Some(val) = read_u16(bytes, entry + 8, le) {
                            if (1..=8).contains(&val) {
                                orientation = val;
                            }
                        }
                    }
                }
                0x0201 => {
                    jpeg_off = read_u32(bytes, entry + 8, le).map(|v| v as usize);
                }
                0x0202 => {
                    jpeg_len = read_u32(bytes, entry + 8, le).map(|v| v as usize);
                }
                0x014A => {
                    if fcount == 1 {
                        if let Some(sub) = read_u32(bytes, entry + 8, le) {
                            queue.push(sub as usize);
                        }
                    } else if ftype == 4 || ftype == 13 {
                        if let Some(list_off) = read_u32(bytes, entry + 8, le) {
                            for k in 0..(fcount as usize).min(16) {
                                if let Some(sub) = read_u32(bytes, list_off as usize + k * 4, le) {
                                    queue.push(sub as usize);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let (Some(o), Some(l)) = (jpeg_off, jpeg_len) {
            if l > 16_384 && o + l <= bytes.len() && bytes[o] == 0xFF && bytes[o + 1] == 0xD8 {
                jpegs.push((o, l));
            }
        }
        let next_ifd_pos = ifd_off + 2 + count * 12;
        if let Some(next_ifd) = read_u32(bytes, next_ifd_pos, le) {
            if next_ifd != 0 {
                queue.push(next_ifd as usize);
            }
        }
    }

    jpegs.sort_by_key(|&(_, len)| std::cmp::Reverse(len));
    (orientation, jpegs)
}

/// Extract EXIF orientation from a standard JPEG APP1 marker.
fn jpeg_exif_orientation(bytes: &[u8]) -> u16 {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return 1;
    }
    let mut i = 2;
    while i + 4 < bytes.len() {
        if bytes[i] != 0xFF {
            break;
        }
        let marker = bytes[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if len < 2 || i + 2 + len > bytes.len() {
            break;
        }
        if marker == 0xE1 && len > 14 && &bytes[i + 4..i + 10] == b"Exif\0\0" {
            let (ori, _) = parse_tiff_embedded(&bytes[i + 10..i + 2 + len]);
            return ori;
        }
        i += 2 + len;
    }
    1
}

/// Decode the largest embedded JPEG inside a TIFF-based RAW file (NEF/DNG/ARW/CR2/ORF/PEF/RW2).
pub fn decode_raw_embedded_jpeg(bytes: &[u8]) -> Option<(DynamicImage, u16)> {
    let (orientation, jpegs) = parse_tiff_embedded(bytes);
    for (off, len) in jpegs {
        let slice = &bytes[off..off + len];
        if let Ok(img) = image::load_from_memory_with_format(slice, ImageFormat::Jpeg) {
            let jpeg_ori = jpeg_exif_orientation(slice);
            let ori = if jpeg_ori != 1 { jpeg_ori } else { orientation };
            return Some((img, ori));
        }
    }
    None
}

/// Extract an embedded JPEG preview via `rawler` (handles CR3 ISOBMFF, RAF, NEF, ARW, DNG, ORF, RW2, etc.).
/// Wrapped in `catch_unwind` so upstream decoder panics cannot crash the application.
fn decode_raw_preview_rawler(path: &Path, allow_thumb: bool) -> Option<(DynamicImage, u16)> {
    let path_buf = path.to_path_buf();
    let res = catch_unwind(AssertUnwindSafe(move || {
        let source = RawSource::new(&path_buf).ok()?;
        let decoder = rawler::get_decoder(&source).ok()?;
        let params = RawDecodeParams::default();
        let ori = decoder
            .raw_metadata(&source, &params)
            .ok()
            .and_then(|m| m.exif.orientation)
            .unwrap_or(1);
        let full = decoder.full_image(&source, &params).ok().flatten();
        let preview = if full.is_none() {
            decoder.preview_image(&source, &params).ok().flatten()
        } else {
            None
        };
        let thumb = if full.is_none() && preview.is_none() && allow_thumb {
            decoder.thumbnail_image(&source, &params).ok().flatten()
        } else {
            None
        };
        full.or(preview).or(thumb).map(|img| (img, ori))
    }));
    res.ok().flatten()
}

/// Extract the highest-resolution embedded preview available from either TIFF scanning or `rawler`.
fn decode_best_embedded_preview(path: &Path, allow_thumb: bool) -> Option<(DynamicImage, u16)> {
    let tiff_cand = fs::read(path)
        .ok()
        .and_then(|bytes| decode_raw_embedded_jpeg(&bytes));
    let rawler_cand = decode_raw_preview_rawler(path, allow_thumb);
    match (tiff_cand, rawler_cand) {
        (Some(a), Some(b)) => {
            let area_a = u64::from(a.0.width()) * u64::from(a.0.height());
            let area_b = u64::from(b.0.width()) * u64::from(b.0.height());
            if area_b > area_a {
                Some(b)
            } else {
                Some(a)
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn map_rawler_orientation(ori: rawler::Orientation) -> u16 {
    match ori {
        rawler::Orientation::Normal | rawler::Orientation::Unknown => 1,
        rawler::Orientation::HorizontalFlip => 2,
        rawler::Orientation::Rotate180 => 3,
        rawler::Orientation::VerticalFlip => 4,
        rawler::Orientation::Transpose => 5,
        rawler::Orientation::Rotate90 => 6,
        rawler::Orientation::Transverse => 7,
        rawler::Orientation::Rotate270 => 8,
    }
}

#[inline]
fn srgb_tone(v: f32, flat: bool) -> u8 {
    let srgb = v.clamp(0.0, 1.0);
    let val = if flat {
        srgb
    } else {
        // Gentle filmic smoothstep blend (38%) for natural blacks without crushing highlights
        let curve = srgb * srgb * (3.0 - 2.0 * srgb);
        srgb * 0.62 + curve * 0.38
    };
    (val.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Pure-Rust RAW development via `rawler` (738+ cameras: CR3/NEF/ARW/RAF/DNG/ORF/RW2/PEF/SRW/3FR/IIQ).
/// Uses PPG Bayer demosaic, X-Trans demosaic, Fuji SuperCCD rotation, Bradford D65 color matrices,
/// active/default crops, and wraps decoding in `catch_unwind` for crash resilience.
fn decode_raw_rawler(path: &Path, flat: bool) -> Result<DynamicImage, DecodeError> {
    let path_buf = path.to_path_buf();
    let result = catch_unwind(AssertUnwindSafe(
        move || -> Result<DynamicImage, DecodeError> {
            let source = RawSource::new(&path_buf)?;
            let decoder =
                rawler::get_decoder(&source).map_err(|e| DecodeError::Raw(e.to_string()))?;
            let raw = decoder
                .raw_image(&source, &RawDecodeParams::default(), false)
                .map_err(|e| DecodeError::Raw(e.to_string()))?;
            let ori = map_rawler_orientation(raw.orientation);

            let mut steps = vec![
                ProcessingStep::Rescale,
                ProcessingStep::Demosaic,
                ProcessingStep::FujiRotate,
            ];
            // Avoid rawler's internal assertion when both active_area and fuji_rotation_width are set
            if !(raw.active_area.is_some() && raw.fuji_rotation_width.is_some()) {
                steps.push(ProcessingStep::CropActiveArea);
            }
            steps.extend_from_slice(&[
                ProcessingStep::WhiteBalance,
                ProcessingStep::Calibrate,
                ProcessingStep::CropDefault,
                ProcessingStep::SRgb,
            ]);

            let develop = RawDevelop::new_with(&steps);
            let inter = develop
                .develop_intermediate(&raw)
                .map_err(|e| DecodeError::Raw(e.to_string()))?;

            let dyn_img = match inter {
                Intermediate::ThreeColor(rgb) => {
                    let w = rgb.width;
                    let h = rgb.height;
                    let buf: Vec<u8> = rgb
                        .data
                        .par_iter()
                        .flat_map_iter(|px| {
                            [
                                srgb_tone(px[0], flat),
                                srgb_tone(px[1], flat),
                                srgb_tone(px[2], flat),
                            ]
                        })
                        .collect();
                    let img = RgbImage::from_raw(w as u32, h as u32, buf)
                        .ok_or_else(|| DecodeError::Raw("failed to construct RGB image".into()))?;
                    DynamicImage::ImageRgb8(img)
                }
                Intermediate::FourColor(ch4) => {
                    let w = ch4.width;
                    let h = ch4.height;
                    let buf: Vec<u8> = ch4
                        .data
                        .par_iter()
                        .flat_map_iter(|px| {
                            [
                                srgb_tone(px[0], flat),
                                srgb_tone(px[1], flat),
                                srgb_tone(px[2], flat),
                            ]
                        })
                        .collect();
                    let img = RgbImage::from_raw(w as u32, h as u32, buf)
                        .ok_or_else(|| DecodeError::Raw("failed to construct RGB image".into()))?;
                    DynamicImage::ImageRgb8(img)
                }
                Intermediate::Monochrome(mono) => {
                    let w = mono.width;
                    let h = mono.height;
                    let buf: Vec<u8> = mono
                        .data
                        .par_iter()
                        .flat_map_iter(|&v| {
                            let y = srgb_tone(v, flat);
                            [y, y, y]
                        })
                        .collect();
                    let img = RgbImage::from_raw(w as u32, h as u32, buf).ok_or_else(|| {
                        DecodeError::Raw("failed to construct monochrome image".into())
                    })?;
                    DynamicImage::ImageRgb8(img)
                }
            };

            Ok(apply_exif_orientation(dyn_img, ori))
        },
    ));

    match result {
        Ok(inner) => inner,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(|s| s.as_str()))
                .unwrap_or("unknown decoder panic");
            Err(DecodeError::Raw(format!("rawler panic caught: {msg}")))
        }
    }
}

pub struct DecodedImage {
    pub image: DynamicImage,
    pub note: Option<String>,
}

pub fn decode_image_with_note(path: &Path, raw_mode: RawMode) -> Result<DecodedImage, DecodeError> {
    if is_raw_path(path) {
        match raw_mode {
            RawMode::CameraSrgb => {
                if let Some((img, ori)) = decode_best_embedded_preview(path, false) {
                    return Ok(DecodedImage {
                        image: apply_exif_orientation(img, ori),
                        note: None,
                    });
                }
                let img = decode_raw_rawler(path, false)?;
                Ok(DecodedImage {
                    image: img,
                    note: Some("内蔵JPEGなし → rawler現像".into()),
                })
            }
            RawMode::RawSrgb => match decode_raw_rawler(path, false) {
                Ok(img) => Ok(DecodedImage {
                    image: img,
                    note: None,
                }),
                Err(raw_err) => {
                    if let Some((img, ori)) = decode_best_embedded_preview(path, false) {
                        Ok(DecodedImage {
                            image: apply_exif_orientation(img, ori),
                            note: Some("rawler未対応形式 → 内蔵JPEG使用".into()),
                        })
                    } else {
                        Err(raw_err)
                    }
                }
            },
            RawMode::Flat => match decode_raw_rawler(path, true) {
                Ok(img) => Ok(DecodedImage {
                    image: img,
                    note: None,
                }),
                Err(raw_err) => {
                    if let Some((img, ori)) = decode_best_embedded_preview(path, false) {
                        Ok(DecodedImage {
                            image: apply_exif_orientation(img, ori),
                            note: Some("rawler未対応形式 → 内蔵JPEG使用".into()),
                        })
                    } else {
                        Err(raw_err)
                    }
                }
            },
        }
    } else {
        let bytes = fs::read(path)?;
        let ori = jpeg_exif_orientation(&bytes);
        let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
        let img = reader.decode()?;
        Ok(DecodedImage {
            image: apply_exif_orientation(img, ori),
            note: None,
        })
    }
}

pub fn decode_image_file(path: &Path, raw_mode: RawMode) -> Result<DynamicImage, DecodeError> {
    decode_image_with_note(path, raw_mode).map(|d| d.image)
}

pub fn decode_thumbnail(path: &Path, max_edge: u32) -> Result<DynamicImage, DecodeError> {
    if is_raw_path(path) {
        if let Some((img, ori)) = decode_best_embedded_preview(path, true) {
            let upright = apply_exif_orientation(img, ori);
            return Ok(upright.thumbnail(max_edge, max_edge));
        }
        return Ok(decode_raw_rawler(path, false)?.thumbnail(max_edge, max_edge));
    }
    Ok(decode_image_file(path, RawMode::CameraSrgb)?.thumbnail(max_edge, max_edge))
}
