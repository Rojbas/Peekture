//! The SnapCraft application icon, drawn procedurally (no bundled artwork):
//! a red rounded square with a white aperture ring.

use image::RgbaImage;

pub fn app_icon(size: u32) -> RgbaImage {
    let s = size as f32;
    let c = s / 2.0;
    RgbaImage::from_fn(size, size, |x, y| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        // Signed distance to a rounded square.
        let r = s * 0.22;
        let half = c - s * 0.04 - r;
        let dx = (fx - c).abs() - half;
        let dy = (fy - c).abs() - half;
        let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
        let alpha = (0.5 - d).clamp(0.0, 1.0);
        let dist = (fx - c).hypot(fy - c);
        let ring = (s * 0.06 - (dist - s * 0.24).abs()).clamp(0.0, 1.0);
        let dot = (s * 0.1 - dist + 0.5).clamp(0.0, 1.0);
        let w = ring.max(dot);
        let mix = |base: f32| (base * (1.0 - w) + 255.0 * w) as u8;
        image::Rgba([mix(226.0), mix(54.0), mix(45.0), (alpha * 255.0) as u8])
    })
}

/// Encode a multi-resolution `.ico` file.
pub fn app_icon_ico() -> image::ImageResult<Vec<u8>> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let frames = [16u32, 24, 32, 48, 64, 128, 256]
        .iter()
        .map(|&s| {
            let img = app_icon(s);
            IcoFrame::as_png(img.as_raw(), s, s, image::ExtendedColorType::Rgba8)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    IcoEncoder::new(&mut out).encode_images(&frames)?;
    Ok(out)
}
