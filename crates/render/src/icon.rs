//! The icons of the two programs, drawn procedurally (no bundled artwork): a
//! summit in fading bands against a glow, with the lines of a map in the sky,
//! on a rounded square, blue for the Editor and red for Peekture Capture.
//! The pictures of the installers show the same mountain.
//! Lengths are parts of the icon's side; y grows downwards.

use image::{RgbImage, RgbaImage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIcon {
    Editor,
    Capture,
}

type Rgb = [f32; 3];

const WHITE: Rgb = [255.0; 3];
const GLOW: Rgb = [255.0, 196.0, 150.0];

impl AppIcon {
    /// The square's colour at its top and at its bottom.
    fn colors(self) -> [Rgb; 2] {
        match self {
            Self::Editor => [[40.0, 140.0, 232.0], [6.0, 84.0, 170.0]],
            Self::Capture => [[236.0, 72.0, 60.0], [186.0, 26.0, 24.0]],
        }
    }
}

/// What is drawn at one size: less, and larger, where there are few pixels.
struct Detail {
    /// The mountain's outline; it goes on below the icon and beside it.
    ridge: &'static [[f32; 2]],
    /// Heights of the lines between the bands.
    bands: &'static [f32],
    /// How white each band is, from the summit down.
    whites: &'static [f32],
    /// The map lines: distance between them and width.
    map: Option<(f32, f32)>,
}

const RIDGE: &[[f32; 2]] = &[
    [-0.1, 1.1],
    [-0.05, 0.90],
    [0.16, 0.70],
    [0.25, 0.72],
    [0.43, 0.47],
    [0.49, 0.49],
    [0.645, 0.22],
    [0.76, 0.42],
    [0.82, 0.44],
    [1.1, 0.84],
    [1.1, 1.1],
];
const PLAIN_RIDGE: &[[f32; 2]] = &[
    [-0.1, 1.1],
    [-0.1, 0.94],
    [0.63, 0.23],
    [1.1, 0.84],
    [1.1, 1.1],
];

fn detail(size: u32) -> Detail {
    if size < 32 {
        return Detail {
            ridge: PLAIN_RIDGE,
            bands: &[0.52, 0.79],
            whites: &[1.0, 0.64, 0.34],
            map: None,
        };
    }
    Detail {
        ridge: RIDGE,
        bands: &[0.47, 0.62, 0.77, 0.91],
        whites: &[1.0, 0.78, 0.57, 0.38, 0.22],
        map: Some(if size < 64 {
            (0.16, 0.032)
        } else {
            (0.115, 0.017)
        }),
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let ([ar, ag, ab], [br, bg, bb]) = (a, b);
    [(ar, br), (ag, bg), (ab, bb)].map(|(a, b)| a * (1.0 - t) + b * t)
}

/// Distance from `(x, y)` to the closed outline `points`, negative inside.
fn polygon(points: &[[f32; 2]], x: f32, y: f32) -> f32 {
    let mut near = f32::MAX;
    let mut inside = false;
    let next = points.iter().cycle().skip(1);
    for ([ax, ay], [bx, by]) in points.iter().zip(next) {
        let (vx, vy) = (bx - ax, by - ay);
        let t = ((x - ax) * vx + (y - ay) * vy) / (vx * vx + vy * vy);
        let t = t.clamp(0.0, 1.0);
        near = near.min((x - ax - t * vx).hypot(y - ay - t * vy));
        if (*ay > y) != (*by > y) && x < vx * (y - ay) / vy + ax {
            inside = !inside;
        }
    }
    if inside { -near } else { near }
}

/// Distance from `(x, y)` to the nearest map line: rings round the summit.
fn map_line(x: f32, y: f32, step: f32) -> f32 {
    let (dx, dy) = (x - 0.645, y - 0.27);
    let (angle, radius) = (dy.atan2(dx), dx.hypot(dy));
    (0..8)
        .map(|i| {
            let i = i as f32;
            let bumps = 0.08 * (3.0 * angle + 1.0 + i * 0.2).sin();
            let bumps = bumps + 0.05 * (5.0 * angle + i * 0.4).sin();
            (radius - (0.17 + i * step) * (1.0 + bumps)).abs()
        })
        .fold(f32::MAX, f32::min)
}

/// Distance from `(x, y)` to the rounded square.
fn square(x: f32, y: f32) -> f32 {
    const RADIUS: f32 = 0.22;
    let half = 0.46 - RADIUS;
    let (dx, dy) = ((x - 0.5).abs() - half, (y - 0.5).abs() - half);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - RADIUS
}

/// The picture inside the rounded square, `s` pixels high.
fn scene(colors: [Rgb; 2], detail: &Detail, s: f32, x: f32, y: f32) -> Rgb {
    // How much of a pixel is in what is `d` away from its middle.
    let cover = |d: f32| (0.5 - d * s).clamp(0.0, 1.0);
    let [top, bottom] = colors;
    let mountain = cover(polygon(detail.ridge, x, y) - 0.012);
    let near = (1.0 - (x - 0.63).hypot(y - 0.36) / 0.68).max(0.0);
    let mut color = mix(mix(top, bottom, y), GLOW, 0.6 * near * near);
    if let Some((step, width)) = detail.map {
        // In the sky only: they would show through the bands.
        let line = cover(map_line(x, y, step) - width / 2.0);
        color = mix(color, WHITE, 0.34 * line * (1.0 - mountain));
    }
    let mut whites = detail.whites.iter().copied();
    let mut white = whites.next().unwrap_or(1.0);
    for (i, (height, below)) in detail.bands.iter().zip(whites).enumerate() {
        let wave = 0.024 * (x * 11.0 + i as f32 * 1.9 + 0.6).sin();
        let under = cover(height + wave - 0.08 * (x - 0.5) - y);
        white = white * (1.0 - under) + below * under;
    }
    mix(color, WHITE, white * mountain)
}

pub fn app_icon(icon: AppIcon, size: u32) -> RgbaImage {
    let s = size as f32;
    let detail = detail(size);
    RgbaImage::from_fn(size, size, |px, py| {
        let (x, y) = ((px as f32 + 0.5) / s, (py as f32 + 0.5) / s);
        let [r, g, b] = scene(icon.colors(), &detail, s, x, y).map(|c| c.round() as u8);
        let a = (0.5 - square(x, y) * s).clamp(0.0, 1.0);
        image::Rgba([r, g, b, (a * 255.0).round() as u8])
    })
}

/// The pictures of the Windows installers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallerPicture {
    /// The left of the setup program's window, at twice its size; the rest of
    /// the window is white.
    Setup,
    /// The first and the last page of the MSI, at its size on a display at
    /// 100 %: Windows speckles a larger one when it shrinks it.
    Page,
    /// The top of the MSI's other pages.
    Banner,
}

/// The mountain, fading to white where the text begins.
pub fn installer_picture(picture: InstallerPicture) -> RgbImage {
    // The size, where the summit is and where it has faded.
    let (w, h, summit, end) = match picture {
        InstallerPicture::Setup => (720, 840, 0.44, 1.0),
        InstallerPicture::Page => (493, 312, 0.15, 0.33),
        InstallerPicture::Banner => {
            let mut banner = RgbaImage::from_pixel(493, 58, image::Rgba([255; 4]));
            let icon = app_icon(AppIcon::Editor, 46);
            image::imageops::overlay(&mut banner, &icon, 439, 6);
            return image::DynamicImage::ImageRgba8(banner).to_rgb8();
        }
    };
    let (width, s) = (w as f32, h as f32);
    let detail = detail(h);
    RgbImage::from_fn(w, h, |px, py| {
        let (x, y) = ((px as f32 + 0.5) / width, (py as f32 + 0.5) / s);
        let color = scene(
            AppIcon::Editor.colors(),
            &detail,
            s,
            (x - summit) * width / s + 0.645,
            y,
        );
        let t = ((x / end - 0.35) / 0.65).clamp(0.0, 1.0);
        let white = t * t * (3.0 - 2.0 * t);
        image::Rgb(mix(color, WHITE, white).map(|c| c.round() as u8))
    })
}

/// Encode a multi-resolution `.ico` file.
pub fn app_icon_ico(icon: AppIcon) -> image::ImageResult<Vec<u8>> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let frames = [16u32, 24, 32, 48, 64, 128, 256]
        .iter()
        .map(|&s| {
            let img = app_icon(icon, s);
            IcoFrame::as_png(img.as_raw(), s, s, image::ExtendedColorType::Rgba8)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    IcoEncoder::new(&mut out).encode_images(&frames)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The icon files that Windows shows for the programs and the installer.
    #[test]
    fn the_icon_files_are_the_drawn_icons() {
        for (icon, name) in [
            (AppIcon::Editor, "peekture"),
            (AppIcon::Capture, "peekture-capture"),
        ] {
            let file = format!("{}/../../assets/{name}.ico", env!("CARGO_MANIFEST_DIR"));
            let ico = std::fs::read(&file).unwrap();
            // The list of pictures: 16 bytes each, ending in length and offset.
            let list = ico[6..].as_chunks::<16>().0;
            let sizes = [16, 24, 32, 48, 64, 128, 256];
            assert_eq!(usize::from(ico[4]), sizes.len());
            for (size, e) in sizes.into_iter().zip(list) {
                let at = |i| u32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]]) as usize;
                let kept = image::load_from_memory(&ico[at(12)..][..at(8)]).unwrap();
                let (kept, drawn) = (kept.to_rgba8(), app_icon(icon, size));
                // Another processor may round differently.
                let same = kept.dimensions() == drawn.dimensions()
                    && kept
                        .iter()
                        .zip(drawn.iter())
                        .all(|(a, b)| a.abs_diff(*b) <= 2);
                assert!(
                    same,
                    "{file}, {size} px: out of date, run `cargo xtask icon`"
                );
            }
        }
    }

    /// The pictures in the installers, white where their text is.
    #[test]
    fn the_installer_pictures_are_the_drawn_ones() {
        use InstallerPicture::{Banner, Page, Setup};
        for (picture, file, white) in [
            (Setup, "setup.png", 1.0),
            (Page, "page.jpg", 0.33),
            (Banner, "banner.jpg", 0.0),
        ] {
            let file = format!(
                "{}/../../packaging/windows/{file}",
                env!("CARGO_MANIFEST_DIR")
            );
            let kept = image::open(&file).unwrap().to_rgb8();
            let drawn = installer_picture(picture);
            assert_eq!(kept.dimensions(), drawn.dimensions(), "{file}");
            // A JPEG is near, not the same.
            let apart: u64 = (kept.iter().zip(drawn.iter()))
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            let apart = apart as f64 / kept.len() as f64;
            assert!(
                apart < 1.0,
                "{file}: out of date ({apart}), run `cargo xtask icon`"
            );
            let from = (white * drawn.width() as f32) as u32;
            let end = if picture == Banner {
                430
            } else {
                drawn.width()
            };
            let clear = drawn
                .enumerate_pixels()
                .filter(|(x, _, _)| (from..end).contains(x));
            for (x, y, p) in clear {
                assert_eq!(p.0, [255; 3], "{file} at {x},{y}");
            }
        }
    }

    /// The same white summit at every size, on blue for the Editor and on red
    /// for Peekture Capture, with map lines where there is room for them.
    #[test]
    fn the_icons_differ_in_colour_only() {
        for size in [16, 24, 32, 48, 64, 128, 256] {
            let [editor, capture] = [AppIcon::Editor, AppIcon::Capture].map(|i| app_icon(i, size));
            let at = |img: &RgbaImage, x: f32, y: f32| {
                img.get_pixel((x * size as f32) as u32, (y * size as f32) as u32)
                    .0
            };
            let [r, _, b, a] = at(&editor, 0.1, 0.4);
            assert!(b > r.saturating_add(80) && a == 255, "{size}: {r} {b} {a}");
            let [r, _, b, a] = at(&capture, 0.1, 0.4);
            assert!(r > b.saturating_add(80) && a == 255, "{size}: {r} {b} {a}");
            for img in [&editor, &capture] {
                assert_eq!(at(img, 0.0, 0.0)[3], 0, "{size}: the corner is clear");
                assert_eq!(at(img, 0.64, 0.38), [255; 4], "{size}: the summit");
                assert_ne!(at(img, 0.64, 0.85), [255; 4], "{size}: a lower band");
            }
            let clear = |img: &RgbaImage| img.pixels().map(|p| p.0[3]).collect::<Vec<_>>();
            assert_eq!(clear(&editor), clear(&capture), "{size}");
            // Along the sky at the left: lines are lighter than both sides.
            let row: Vec<u8> = (size / 8..size * 2 / 5)
                .map(|x| editor.get_pixel(x, size / 4).0[0])
                .collect();
            let lines = row
                .windows(3)
                .filter(|w| w[1] > w[0].saturating_add(4) && w[1] >= w[2])
                .count();
            assert_eq!(lines > 0, size >= 32, "{size}: {row:?}");
        }
    }
}
