use crate::model::Document;
use crate::pipeline::composite_document;
use image::codecs::jpeg::JpegEncoder;
use image::DynamicImage;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("No image loaded to export")]
    Empty,
    #[error("Image save error: {0}")]
    Image(#[from] image::ImageError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn export_document(
    doc: &mut Document,
    out_path: &Path,
) -> Result<(u32, u32, u64), ExportError> {
    export_document_with_quality(doc, out_path, 92)
}

pub fn export_document_with_quality(
    doc: &mut Document,
    out_path: &Path,
    jpeg_quality: u8,
) -> Result<(u32, u32, u64), ExportError> {
    let comp = composite_document(doc, false, false).ok_or(ExportError::Empty)?;
    let (w, h) = comp.dimensions();
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let ext = out_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "jpg" || ext == "jpeg" {
        let rgb = DynamicImage::ImageRgba8(comp).to_rgb8();
        let file = File::create(out_path)?;
        let mut writer = BufWriter::new(file);
        let q = jpeg_quality.clamp(50, 100);
        let mut enc = JpegEncoder::new_with_quality(&mut writer, q);
        enc.encode_image(&rgb)?;
    } else {
        comp.save(out_path)?;
    }
    let bytes = std::fs::metadata(out_path)?.len();
    Ok((w, h, bytes))
}
