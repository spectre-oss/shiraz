// SPDX-License-Identifier: GPL-3.0-only
//! Pure-Rust RGBA fallback PNG encoder and APK launcher icon normalization (PNG/WebP/JPEG -> PNG).

use std::fs::File;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use image::{DynamicImage, ImageFormat};
use shiraz_apk::extract_icon_from_reader;
use shiraz_platform::lock::atomic_write_file;

use crate::error::{DesktopError, Result, reject_if_symlink};

pub const DEFAULT_FALLBACK_SIZE: u32 = 128;

const PALETTE: [(u8, u8, u8); 6] = [
    (16, 185, 129),
    (59, 130, 246),
    (245, 158, 11),
    (139, 92, 246),
    (236, 72, 153),
    (14, 165, 233),
];

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn png_chunk(tag: &[u8; 4], payload: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(tag);
    hasher.update(payload);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
}

/// Encodes a deterministic concentric-circle RGBA PNG matching `spectre_daemon._write_fallback_png`.
pub fn encode_fallback_png(label: &str, size: u32) -> Result<Vec<u8>> {
    if size == 0 || size > 4096 {
        return Err(DesktopError::InvalidArgument(format!(
            "Fallback PNG size must be in 1..=4096, got {size}"
        )));
    }
    let effective = if label.is_empty() { "A" } else { label };
    let seed = effective.chars().map(|c| c as usize).sum::<usize>() % PALETTE.len();
    let (r, g, b) = PALETTE[seed];

    let row_stride = 1 + (size as usize) * 4;
    let mut rows = Vec::with_capacity(row_stride * (size as usize));
    let cx = (size as f64 - 1.0) * 0.5;
    let cy = cx;
    let rad = (size as f64) * 0.44;
    let inner = (size as f64) * 0.20;
    let size_f = size as f64;

    for y in 0..size {
        rows.push(0);
        let y_f = y as f64;
        let dy = y_f - cy;
        for x in 0..size {
            let dx = (x as f64) - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= inner {
                rows.extend_from_slice(&[255, 255, 255, 255]);
            } else if dist <= rad {
                let shade = (1.0 - (y_f / size_f) * 0.22).max(0.75);
                rows.push(((r as f64) * shade) as u8);
                rows.push(((g as f64) * shade) as u8);
                rows.push(((b as f64) * shade) as u8);
                rows.push(255);
            } else {
                rows.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
    encoder
        .write_all(&rows)
        .map_err(|err| DesktopError::Format(format!("zlib encode error: {err}")))?;
    let idat = encoder
        .finish()
        .map_err(|err| DesktopError::Format(format!("zlib finish error: {err}")))?;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut png = Vec::with_capacity(64 + idat.len());
    png.extend_from_slice(PNG_MAGIC);
    png_chunk(b"IHDR", &ihdr, &mut png);
    png_chunk(b"IDAT", &idat, &mut png);
    png_chunk(b"IEND", &[], &mut png);
    Ok(png)
}

/// Writes a fallback RGBA PNG atomically to `dest`, refusing symlinks.
pub fn write_fallback_png(dest: &Path, label: &str, size: u32) -> Result<()> {
    reject_if_symlink(dest)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|err| DesktopError::io(parent, err))?;
    }
    let png = encode_fallback_png(label, size)?;
    atomic_write_file(dest, &png, 0o644, false)?;
    Ok(())
}

/// Normalizes PNG, WebP, or JPEG bytes to valid PNG bytes.
pub fn convert_image_bytes_to_png(raw: &[u8]) -> Result<Vec<u8>> {
    if raw.starts_with(PNG_MAGIC)
        && image::load_from_memory_with_format(raw, ImageFormat::Png).is_ok()
    {
        return Ok(raw.to_vec());
    }
    let decoded = image::load_from_memory(raw)
        .map_err(|err| DesktopError::Format(format!("Failed to decode icon image: {err}")))?;
    let rgba = DynamicImage::ImageRgba8(decoded.to_rgba8());
    let mut out = Cursor::new(Vec::new());
    rgba.write_to(&mut out, ImageFormat::Png)
        .map_err(|err| DesktopError::Format(format!("Failed to encode icon PNG: {err}")))?;
    Ok(out.into_inner())
}

/// Extracts the APK's launcher icon as PNG to `dest_png`, falling back to `write_fallback_png`.
pub fn extract_launcher_icon_png(apk: &Path, dest_png: &Path, label: &str) -> Result<PathBuf> {
    reject_if_symlink(dest_png)?;
    if let Some(parent) = dest_png.parent() {
        std::fs::create_dir_all(parent).map_err(|err| DesktopError::io(parent, err))?;
    }

    if let Ok(mut file) = File::open(apk)
        && let Ok((record, files)) = extract_icon_from_reader(&mut file)
    {
        let mut candidate_names: Vec<&str> = Vec::new();
        if record.kind == "bitmap" {
            if let Some(img) = record.image.as_deref().filter(|s| !s.is_empty()) {
                candidate_names.push(img);
            }
        } else if record.kind == "adaptive" {
            if let Some(fg) = record.foreground.as_deref().filter(|s| !s.is_empty()) {
                candidate_names.push(fg);
            }
            if let Some(bg) = record.background.as_deref().filter(|s| !s.is_empty()) {
                candidate_names.push(bg);
            }
        }

        for cand in candidate_names {
            if let Some((_, raw)) = files.iter().find(|(name, _)| name == cand)
                && let Ok(png_bytes) = convert_image_bytes_to_png(raw)
            {
                atomic_write_file(dest_png, &png_bytes, 0o644, false)?;
                return Ok(dest_png.to_path_buf());
            }
        }
    }

    let fallback_label = if !label.is_empty() {
        label.to_owned()
    } else {
        apk.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("A")
            .to_owned()
    };
    write_fallback_png(dest_png, &fallback_label, DEFAULT_FALLBACK_SIZE)?;
    Ok(dest_png.to_path_buf())
}
