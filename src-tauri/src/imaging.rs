//! 导出图像管线：可选的截图美化（渐变留白、圆角、柔和阴影、水印），以及 JPEG / WebP 编码。

use std::io::Cursor;

use image::{DynamicImage, ImageEncoder, RgbaImage};
use crate::settings::Settings;

pub struct EncodedExport {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

fn decode_png(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory(bytes)
        .map_err(|e| format!("解码截图失败: {e}"))
        .map(|i| i.to_rgba8())
}

fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败: {e}"))?;
    Ok(out)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

fn gradient_palette(name: &str) -> ([f32; 3], [f32; 3]) {
    match name {
        "ocean" => ([14.0, 165.0, 233.0], [30.0, 64.0, 175.0]),
        "sunset" => ([251.0, 146.0, 60.0], [190.0, 24.0, 93.0]),
        "forest" => ([52.0, 211.0, 153.0], [6.0, 95.0, 70.0]),
        "slate" => ([226.0, 232.0, 240.0], [148.0, 163.0, 184.0]),
        _ => ([99.0, 102.0, 241.0], [236.0, 72.0, 153.0]),
    }
}

fn rounded_sdf(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn blend_pixel(dst: &mut [u8], r: f32, g: f32, b: f32, a: f32) {
    let a = a.clamp(0.0, 1.0);
    dst[0] = (dst[0] as f32 * (1.0 - a) + r * a).round().clamp(0.0, 255.0) as u8;
    dst[1] = (dst[1] as f32 * (1.0 - a) + g * a).round().clamp(0.0, 255.0) as u8;
    dst[2] = (dst[2] as f32 * (1.0 - a) + b * a).round().clamp(0.0, 255.0) as u8;
    dst[3] = 255;
}

// 5x7 点阵仅用于右下角小型 “SnapCard” 水印，不依赖系统字体或额外字体文件。
fn glyph(ch: char) -> [u8; 7] {
    match ch {
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        _ => [0; 7],
    }
}

fn draw_watermark(canvas: &mut RgbaImage, right: i32, bottom: i32, scale: i32) {
    let text = "SNAPCARD";
    let advance = 6 * scale;
    let total = advance * text.len() as i32 - scale;
    let mut ox = right - total;
    let oy = bottom - 7 * scale;
    for ch in text.chars() {
        let rows = glyph(ch);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5 {
                if bits & (1 << (4 - col)) != 0 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let x = ox + col * scale + dx;
                            let y = oy + row as i32 * scale + dy;
                            if x >= 0 && y >= 0 && (x as u32) < canvas.width() && (y as u32) < canvas.height() {
                                let px = canvas.get_pixel_mut(x as u32, y as u32);
                                blend_pixel(&mut px.0, 255.0, 255.0, 255.0, 0.62);
                            }
                        }
                    }
                }
            }
        }
        ox += advance;
    }
}

/// 把原始截图放入渐变留白中：圆角裁切、柔和投影、可选品牌水印。
pub fn beautify(src: &RgbaImage, s: &Settings) -> RgbaImage {
    let pad = s.beauty_padding as u32;
    let radius = s.beauty_radius.min(s.beauty_padding / 2) as f32;
    let (c0, c1) = gradient_palette(&s.beauty_gradient);
    let (sw, sh) = src.dimensions();
    let (w, h) = (sw + pad * 2, sh + pad * 2);
    let mut out = RgbaImage::new(w, h);
    let denom = (w + h).max(1) as f32;
    for y in 0..h {
        for x in 0..w {
            let t = (x as f32 + y as f32) / denom;
            let px = out.get_pixel_mut(x, y);
            px.0 = [
                lerp(c0[0], c1[0], t).round() as u8,
                lerp(c0[1], c1[1], t).round() as u8,
                lerp(c0[2], c1[2], t).round() as u8,
                255,
            ];
        }
    }
    let cx = w as f32 / 2.0;
    let cy = h as f32 / 2.0;
    let hw = sw as f32 / 2.0;
    let hh = sh as f32 / 2.0;
    if s.beauty_shadow && pad >= 8 {
        let offset = (pad as f32 * 0.16).max(2.0);
        let blur = (pad as f32 * 0.24).max(3.0);
        for y in 0..h {
            for x in 0..w {
                let d = rounded_sdf(x as f32 + 0.5, y as f32 + 0.5, cx, cy + offset, hw, hh, radius);
                let a = 0.30 * (1.0 - ((d + blur) / (2.0 * blur)).clamp(0.0, 1.0));
                if a > 0.002 {
                    let px = out.get_pixel_mut(x, y);
                    blend_pixel(&mut px.0, 8.0, 12.0, 24.0, a);
                }
            }
        }
    }
    // 圆角抗锯齿遮罩 + 原图合成。
    for sy in 0..sh {
        for sx in 0..sw {
            let px = src.get_pixel(sx, sy);
            if px[3] == 0 { continue; }
            let dx = (pad + sx) as f32 + 0.5;
            let dy = (pad + sy) as f32 + 0.5;
            let coverage = if radius > 0.0 {
                (0.5 - rounded_sdf(dx, dy, cx, cy, hw, hh, radius)).clamp(0.0, 1.0)
            } else { 1.0 };
            if coverage > 0.0 {
                let a = coverage * (px[3] as f32 / 255.0);
                let dst = out.get_pixel_mut(pad + sx, pad + sy);
                blend_pixel(&mut dst.0, px[0] as f32, px[1] as f32, px[2] as f32, a);
            }
        }
    }
    if s.beauty_watermark && pad >= 20 {
        draw_watermark(&mut out, (w - pad) as i32, (h - (pad / 2).saturating_sub(7)) as i32, 2);
    }
    out
}

/// 复制 / 贴图使用的 PNG：美化开启时输出美化后的 PNG，否则原样返回。
pub fn png_for_composite(png: &[u8], s: &Settings) -> Result<Vec<u8>, String> {
    if !s.beauty_enabled { return Ok(png.to_vec()); }
    let src = decode_png(png)?;
    encode_png(&beautify(&src, s))
}

/// 按设置格式编码保存：PNG 无损、JPEG / WebP 使用质量参数；美化在编码前应用。
pub fn encode_for_save(png: &[u8], s: &Settings) -> Result<EncodedExport, String> {
    encode_impl(png, s, true, None)
}

/// 保存工作台：可选在美化之后把最终输出缩放到指定尺寸（Lanczos3）。
pub fn encode_for_save_sized(
    png: &[u8],
    s: &Settings,
    width: u32,
    height: u32,
) -> Result<EncodedExport, String> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err("输出尺寸需在 1–16384 像素范围内".into());
    }
    if width as u64 * height as u64 > 64_000_000 {
        return Err("输出尺寸过大（最多约 6400 万像素）".into());
    }
    encode_impl(png, s, true, Some((width, height)))
}

/// 已应用美化的 PNG（例如贴图缓存）只做格式编码，避免二次套框。
pub fn encode_raw_format(png: &[u8], s: &Settings) -> Result<EncodedExport, String> {
    encode_impl(png, s, false, None)
}

fn encode_impl(
    png: &[u8],
    s: &Settings,
    apply_beauty: bool,
    target_size: Option<(u32, u32)>,
) -> Result<EncodedExport, String> {
    let do_beauty = apply_beauty && s.beauty_enabled;
    let src = if do_beauty || s.image_format != "png" || target_size.is_some() {
        Some(decode_png(png)?)
    } else {
        None
    };
    let mut composed = if do_beauty { Some(beautify(src.as_ref().unwrap(), s)) } else { src };
    if let (Some(img), Some((w, h))) = (composed.as_mut(), target_size) {
        if img.dimensions() != (w, h) {
            *img = image::imageops::resize(img, w, h, image::imageops::FilterType::Lanczos3);
        }
    }
    match s.image_format.as_str() {
        "jpeg" => {
            let img = composed.as_ref().unwrap();
            let rgb = rgb_over_white(img);
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, s.image_quality)
                .write_image(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("JPEG 编码失败: {e}"))?;
            Ok(EncodedExport { bytes: out, extension: "jpg" })
        }
        "webp" => {
            let img = composed.as_ref().unwrap();
            let rgb = rgb_over_white(img);
            let mem = webp::Encoder::from_rgb(rgb.as_raw(), rgb.width(), rgb.height()).encode(s.image_quality as f32);
            Ok(EncodedExport { bytes: mem.to_vec(), extension: "webp" })
        }
        _ => {
            let bytes = if let Some(img) = composed { encode_png(&img)? } else { png.to_vec() };
            Ok(EncodedExport { bytes, extension: "png" })
        }
    }
}

fn rgb_over_white(img: &RgbaImage) -> image::RgbImage {
    let mut rgb = image::RgbImage::new(img.width(), img.height());
    for (dst, src) in rgb.pixels_mut().zip(img.pixels()) {
        let a = src[3] as f32 / 255.0;
        dst.0 = [
            (src[0] as f32 * a + 255.0 * (1.0 - a)).round() as u8,
            (src[1] as f32 * a + 255.0 * (1.0 - a)).round() as u8,
            (src[2] as f32 * a + 255.0 * (1.0 - a)).round() as u8,
        ];
    }
    rgb
}

pub fn format_label(fmt: &str) -> &'static str {
    match fmt { "jpeg" => "JPEG", "webp" => "WebP", _ => "PNG" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    #[test]
    fn beauty_corners_are_transparent_and_center_matches_source() {
        let src = RgbaImage::from_pixel(40, 24, image::Rgba([12, 180, 90, 255]));
        let mut s = Settings::default();
        s.beauty_enabled = true;
        s.beauty_padding = 20;
        s.beauty_radius = 8;
        let out = beautify(&src, &s);
        assert_eq!(out.dimensions(), (80, 64));
        assert_ne!(out.get_pixel(0, 0).0[..3], [12, 180, 90]);
        assert_eq!(out.get_pixel(40, 32).0, [12, 180, 90, 255]);
    }

    #[test]
    fn encodes_jpeg_and_lossy_webp() {
        let img = RgbaImage::from_pixel(32, 24, image::Rgba([30, 120, 220, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut s = Settings::default();
        s.image_quality = 72;
        s.image_format = "jpeg".into();
        let jpg = encode_for_save(&png, &s).unwrap();
        assert_eq!(jpg.extension, "jpg");
        assert_eq!(&jpg.bytes[..2], &[0xff, 0xd8]);
        s.image_format = "webp".into();
        let webp = encode_for_save(&png, &s).unwrap();
        assert_eq!(webp.extension, "webp");
        assert_eq!(&webp.bytes[..4], b"RIFF");
        let back = image::load_from_memory(&jpg.bytes).unwrap();
        assert_eq!(back.dimensions(), (32, 24));
    }

    #[test]
    fn sized_export_after_beauty_has_exact_dimensions_and_rejects_overflow() {
        let img = RgbaImage::from_pixel(40, 20, image::Rgba([220, 80, 30, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut s = Settings::default();
        s.image_format = "jpeg".into();
        s.image_quality = 70;
        s.beauty_enabled = true;
        s.beauty_padding = 8;
        // 40x20 + 16px padding → 56x36，再缩为 28x18。
        let out = encode_for_save_sized(&png, &s, 28, 18).unwrap();
        let back = image::load_from_memory(&out.bytes).unwrap();
        assert_eq!(back.dimensions(), (28, 18));
        assert!(encode_for_save_sized(&png, &s, 0, 18).is_err());
        assert!(encode_for_save_sized(&png, &s, 16384, 16384).is_err());
    }
}
