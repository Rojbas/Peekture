//! CPU renderer for Peekture documents.
//!
//! One code path serves both the on-screen canvas and file export, so what
//! the editor shows is exactly what gets saved. Shapes are rasterized with
//! tiny-skia; text is shaped and rasterized with cosmic-text.

mod cache;
mod effects;
mod icon;
mod objects;
mod pixels;
mod text;

pub use cache::{DisplayImage, RenderCache, changed};
pub use effects::{apply_effects, effects_drawn, effects_size};
pub use icon::{AppIcon, InstallerPicture, app_icon, app_icon_ico, installer_picture};
pub use objects::{Drawn, SHADOW_REACH, drawn_bounds, is_layered, shows_in, step_label};
pub use pixels::{box_blur_rgba, image_to_pixmap, pixmap_into_image, pixmap_to_image};
pub use text::{LINE_HEIGHT, TextEngine, font_data, measure_text};

use peekture_doc::{Document, ObjectKind, Pt, RgbaImage};
use tiny_skia::Pixmap;

/// Options for a render pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderOptions {
    /// Object to leave out (e.g. while its text is being edited in place).
    pub skip_object: Option<u64>,
    /// Skip whole-image effects and rounded corners (used for flattening).
    pub canvas_only: bool,
}

/// Result of a full render.
pub struct Rendered {
    pub image: RgbaImage,
    /// Where document pixel (0,0) lands inside `image` (effects such as
    /// borders and shadows grow the output).
    pub origin: Pt,
}

/// Composite base + annotations into a pixmap the size of the canvas.
pub fn render_canvas(doc: &Document, opts: &RenderOptions) -> Pixmap {
    let mut pm = image_to_pixmap(&doc.base);
    for obj in &doc.objects {
        if Some(obj.id) == opts.skip_object {
            continue;
        }
        objects::draw_object(&mut pm, obj);
    }
    pm
}

/// Why `doc` cannot be drawn, if it cannot: an image in it without pixels, say.
/// It is blank in a render, so what is exported, copied or shown is asked about
/// first (`an_image_that_cannot_be_drawn_is_not_exported` in `peekture-io`).
pub fn undrawable(doc: &Document) -> Option<String> {
    let layers = doc.objects.iter().filter_map(|o| match &o.kind {
        ObjectKind::Image { pixels, .. } => Some(pixels),
        _ => None,
    });
    let bad = std::iter::once(&doc.base)
        .chain(layers)
        .find(|img| !pixels::drawable(img))?;
    let (w, h) = bad.dimensions();
    Some(format!("an image of {w} × {h} pixels cannot be drawn"))
}

/// Render the document as it would be exported.
pub fn render(doc: &Document, opts: &RenderOptions) -> Rendered {
    let pm = render_canvas(doc, opts);
    if opts.canvas_only {
        return Rendered {
            image: pixmap_into_image(pm),
            origin: Pt::ZERO,
        };
    }
    let (image, origin) = apply_effects(pixmap_into_image(pm), doc.corner_radius, &doc.effects);
    Rendered { image, origin }
}

/// Flatten annotations into the pixels (no effects).
pub fn flatten(doc: &Document) -> RgbaImage {
    render(
        doc,
        &RenderOptions {
            canvas_only: true,
            ..Default::default()
        },
    )
    .image
}

/// Preview a raster-effect object (blur, spotlight, magnify) on top of a
/// sample backdrop, for Quick Styles thumbnails.
pub fn render_style_swatch_on(obj: &peekture_doc::Object, backdrop: &RgbaImage) -> RgbaImage {
    let mut pm = image_to_pixmap(backdrop);
    objects::draw_object(&mut pm, obj);
    pixmap_into_image(pm)
}

/// Render a small preview of a single style for Quick Styles thumbnails.
pub fn render_style_swatch(obj: &peekture_doc::Object, w: u32, h: u32) -> RgbaImage {
    let mut pm = pixels::new_pixmap(w, h);
    objects::draw_object(&mut pm, obj);
    pixmap_into_image(pm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_doc::{Color, Effect, Rect, Style};

    fn white(w: u32, h: u32) -> Document {
        Document::new(RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([255, 255, 255, 255]),
        ))
    }

    #[test]
    fn an_image_with_bytes_to_spare_is_drawn() {
        let image = RgbaImage::from_raw(3, 2, vec![200; 3 * 2 * 4 + 5]).unwrap();
        let doc = Document::new(image);
        assert_eq!(undrawable(&doc), None);
        let out = render(&doc, &RenderOptions::default()).image;
        assert_eq!(out.dimensions(), (3, 2));
        assert_eq!(out.get_pixel(2, 1).0, [200; 4]);
    }

    /// Every pixel is either untouched white or exactly one of `colors`.
    fn assert_only(img: &RgbaImage, colors: &[Color]) {
        for (x, y, p) in img.enumerate_pixels() {
            let ok =
                p.0 == [255, 255, 255, 255] || colors.iter().any(|c| p.0 == [c.r, c.g, c.b, 255]);
            assert!(
                ok,
                "blended pixel {:?} at ({x}, {y}) of {}x{}",
                p.0,
                img.width(),
                img.height()
            );
        }
    }

    /// A see-through arrow or callout is one shape: where its parts overlap
    /// (line and head, line and round end, box and pointer, a pointer's
    /// outline inside the box) it looks the same as anywhere else on it.
    #[test]
    fn see_through_parts_of_one_object_show_once() {
        let half_red = Color {
            a: 128,
            ..Color::RED
        };
        let mut doc = white(560, 300);
        doc.add(
            ObjectKind::Arrow {
                a: Pt::new(30.0, 50.0),
                b: Pt::new(230.0, 50.0),
            },
            Style {
                stroke: half_red,
                width: 16.0,
                shadow: false,
                start_cap: peekture_doc::ArrowCap::Circle,
                end_cap: peekture_doc::ArrowCap::Arrow,
                ..Style::default()
            },
        );
        doc.add(
            ObjectKind::Callout {
                rect: Rect::new(Pt::new(300.0, 40.0), Pt::new(500.0, 140.0)),
                tail: Pt::new(330.0, 250.0),
                text: String::new(),
                extra_tails: Vec::new(),
            },
            Style {
                fill: half_red,
                stroke: Color {
                    a: 200,
                    ..Color::BLUE
                },
                width: 6.0,
                shadow: false,
                callout: peekture_doc::CalloutShape::Rectangle,
                pointer: peekture_doc::PointerStyle::Wedge,
                ..Style::default()
            },
        );
        let img = flatten(&doc);
        let px = |x, y| img.get_pixel(x, y).0;
        // Arrow: the middle of the line; where it runs into the head; the
        // head alone; where it starts inside the round end; the end alone.
        let line = px(130, 50);
        assert_ne!(line, [255, 255, 255, 255]);
        for (x, what) in [
            (193, "line into head"),
            (215, "head"),
            (40, "line into end"),
            (12, "end"),
        ] {
            assert_eq!(px(x, 50), line, "{what} at ({x}, 50)");
        }
        // Callout: the box away from the pointer; the box over the
        // pointer; on the pointer's outline inside the box; just inside
        // the box's own edge.
        let body = px(470, 60);
        assert_ne!(body, [255, 255, 255, 255]);
        for (x, y, what) in [
            (390, 120, "box over the pointer"),
            (404, 120, "pointer outline inside the box"),
            (450, 138, "inside the bottom edge"),
        ] {
            assert_eq!(px(x, y), body, "{what} at ({x}, {y})");
        }
    }

    /// Black text in a text box at half opacity is half black on white,
    /// like the rest of the object (it was faded twice: a pale grey).
    /// A border or shadow larger than any image may be (from a file, or set
    /// before commands checked it) is left out: it asked for terabytes, and
    /// running out of memory ends the program. One that fits is drawn.
    #[test]
    fn an_effect_too_large_is_left_out_not_drawn() {
        let black = Color::rgb(0, 0, 0);
        let mut doc = Document::new(RgbaImage::new(10, 8));
        doc.effects = vec![
            Effect::Border {
                width: 1e6,
                color: black,
            },
            Effect::Shadow {
                offset: 1e6,
                blur: 4.0,
                color: black,
            },
            Effect::Border {
                width: 2.0,
                color: black,
            },
        ];
        let out = render(&doc, &RenderOptions::default()).image;
        assert_eq!(out.dimensions(), (14, 12));
        assert_eq!(
            effects_size(10, 8, &doc.effects).0,
            10 + 2_000_000 + 1_000_016 + 4
        );
    }

    #[test]
    fn text_takes_the_object_opacity_once() {
        let mut doc = white(400, 160);
        doc.add(
            ObjectKind::Text {
                rect: Rect::new(Pt::new(10.0, 10.0), Pt::new(390.0, 150.0)),
                text: "HIM".into(),
            },
            Style {
                text_color: Color::BLACK,
                font_size: 90.0,
                bold: true,
                fill: Color::TRANSPARENT,
                stroke: Color::TRANSPARENT,
                width: 0.0,
                shadow: false,
                opacity: 0.5,
                ..Style::default()
            },
        );
        let img = flatten(&doc);
        // The middle of a thick stroke is fully covered: 255 × (1 − 0.5).
        let darkest = img.pixels().map(|p| p.0[0]).min().unwrap_or(255);
        assert!((126..=129).contains(&darkest), "darkest {darkest}");
    }

    #[test]
    fn rectangle_edges_cover_whole_pixels() {
        // Between pixels on every side, with odd and even outline widths.
        for width in [0.0, 1.0, 2.0, 3.0, 8.0] {
            let mut doc = white(100, 100);
            doc.add(
                ObjectKind::Shape {
                    rect: Rect::from_xywh(10.4, 12.6, 50.3, 40.7),
                },
                Style {
                    shape: peekture_doc::ShapeKind::Rectangle,
                    fill: Color::RED,
                    stroke: Color::BLUE,
                    width,
                    shadow: false,
                    ..Style::default()
                },
            );
            let img = flatten(&doc);
            assert_only(&img, &[Color::RED, Color::BLUE]);
            // The fill reaches the rounded edges: (10, 13) to (61, 53).
            if width == 0.0 {
                let red = [Color::RED.r, Color::RED.g, Color::RED.b, 255];
                assert_eq!(img.get_pixel(10, 13).0, red);
                assert_eq!(img.get_pixel(60, 52).0, red);
                assert_eq!(img.get_pixel(9, 13).0, [255, 255, 255, 255]);
                assert_eq!(img.get_pixel(61, 53).0, [255, 255, 255, 255]);
            }
        }
    }

    #[test]
    fn step_badges_take_their_shape_and_label() {
        use peekture_doc::{Pt, ShapeKind, StepLabel};
        // A red badge, radius 27, with a white label on a black image.
        let badge = |shape, label| {
            let mut doc =
                Document::new(RgbaImage::from_pixel(100, 100, image::Rgba([0, 0, 0, 255])));
            doc.add(
                ObjectKind::Step {
                    center: Pt::new(50.0, 50.0),
                    number: 18,
                    turn: peekture_doc::Object::STEP_TURN,
                    stretch: None,
                },
                Style {
                    fill: Color::RED,
                    stroke: Color::RED,
                    text_color: Color::WHITE,
                    font_size: 30.0,
                    shadow: false,
                    step_shape: shape,
                    step_label: label,
                    ..Style::default()
                },
            );
            flatten(&doc)
        };
        let red = [Color::RED.r, Color::RED.g, Color::RED.b, 255];
        // A circle leaves its box's corners empty; a square (half side
        // 24.3) fills them.
        let circle = badge(ShapeKind::Ellipse, StepLabel::Numbers);
        let square = badge(ShapeKind::Rectangle, StepLabel::Numbers);
        assert_eq!(circle.get_pixel(28, 28).0, [0, 0, 0, 255]);
        assert_eq!(square.get_pixel(28, 28).0, red);
        // Light label pixels: how many, and the farthest from the centre.
        let label = |img: &RgbaImage| {
            img.enumerate_pixels()
                .filter(|(_, _, p)| p.0[1] > 150)
                .map(|(x, y, _)| (x as f32 - 50.0).abs().max((y as f32 - 50.0).abs()))
                .fold((0, 0.0f32), |(n, far), d| (n + 1, far.max(d)))
        };
        // "XVIII" is wider than "18" yet shrinks to stay across the circle.
        let (n18, far18) = label(&circle);
        let (n_roman, far_roman) = label(&badge(ShapeKind::Ellipse, StepLabel::UpperRoman));
        assert!(n18 > 20 && n_roman > 20, "both labels show");
        assert!(far18 < 22.0, "18 reaches {far18}");
        assert!(far_roman < 22.0, "XVIII reaches {far_roman}");
        let (n_letters, _) = label(&badge(ShapeKind::Ellipse, StepLabel::UpperLetters));
        assert!(n_letters > 20, "R shows");
    }

    /// The number of a stretched or turned step is not: it is upright, and as
    /// large as fits.
    #[test]
    fn a_stretched_step_keeps_its_number_in_shape() {
        use peekture_doc::{Pt, ShapeKind};
        let number = |shape, turn, stretch| {
            let black = image::Rgba([0, 0, 0, 255]);
            let mut doc = Document::new(RgbaImage::from_pixel(200, 200, black));
            let step = ObjectKind::Step {
                center: Pt::new(100.0, 100.0),
                number: 3,
                turn,
                stretch: Some(stretch),
            };
            let style = Style {
                fill: Color::RED,
                stroke: Color::TRANSPARENT,
                text_color: Color::WHITE,
                font_size: 60.0,
                shadow: false,
                step_shape: shape,
                ..Style::default()
            };
            doc.add(step, style);
            let img = flatten(&doc);
            // The box of the pixels lighter than a level of green or red.
            let side = |channel: usize| {
                let lit = |p: &image::Rgba<u8>| p.0[channel] > 150;
                let on: Vec<_> = img.enumerate_pixels().filter(|(.., p)| lit(p)).collect();
                let span = |v: Vec<u32>| v.iter().max().unwrap() - v.iter().min().unwrap() + 1;
                let across = span(on.iter().map(|(x, ..)| *x).collect());
                let down = span(on.iter().map(|(_, y, _)| *y).collect());
                (across as f32, down as f32)
            };
            (side(1), side(0))
        };
        for shape in [ShapeKind::Ellipse, ShapeKind::Rectangle, ShapeKind::Drop] {
            let ((w, h), _) = number(shape, 0.0, Pt::new(1.0, 1.0));
            // Half as wide: the same digit. Turned to its side: lower.
            let ((w2, h2), (bw, bh)) = number(shape, 0.0, Pt::new(0.5, 1.0));
            assert!(bh > 1.5 * bw, "{shape:?} is narrow");
            assert_eq!((w, h), (w2, h2), "{shape:?}");
            let ((w3, h3), (bw, bh)) = number(shape, 90.0, Pt::new(0.3, 1.0));
            assert!(bw > bh, "{shape:?} lies down");
            assert!(h3 < 0.8 * h && h3 > w3, "{shape:?}: {w3} x {h3}");
            assert!((w3 / h3 - w / h).abs() < 0.1, "{shape:?}: not squeezed");
        }
    }

    /// Its corners stuck out of its bounds, and were cut off at the edge of
    /// the image.
    #[test]
    fn the_outline_of_a_turned_square_step_is_within_its_bounds() {
        let white = image::Rgba([255, 255, 255, 255]);
        let mut doc = Document::new(RgbaImage::from_pixel(200, 200, white));
        let step = ObjectKind::Step {
            center: peekture_doc::Pt::new(100.0, 100.0),
            number: 1,
            turn: 225.0,
            stretch: None,
        };
        let style = Style {
            fill: Color::RED,
            stroke: Color::BLUE,
            width: 40.0,
            shadow: false,
            step_shape: peekture_doc::ShapeKind::Rectangle,
            ..Style::default()
        };
        let id = doc.add(step, style);
        let within = doc.get(id).unwrap().outer_bounds().expand(1.0);
        for (x, y, p) in flatten(&doc).enumerate_pixels() {
            let at = peekture_doc::Pt::new(x as f32 + 0.5, y as f32 + 0.5);
            assert!(within.contains(at) || *p == white, "{x}, {y}: {within:?}");
        }
    }

    #[test]
    fn filled_shape_paints_pixels() {
        let mut doc = white(100, 100);
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 50.0, 50.0),
            },
            Style {
                fill: Color::BLUE,
                shadow: false,
                ..Style::default()
            },
        );
        let img = flatten(&doc);
        let p = img.get_pixel(35, 35).0;
        assert_eq!(p, [Color::BLUE.r, Color::BLUE.g, Color::BLUE.b, 255]);
        assert_eq!(img.get_pixel(90, 90).0, [255, 255, 255, 255]);
    }

    #[test]
    fn border_grows_output() {
        let mut doc = white(40, 30);
        doc.effects.push(Effect::Border {
            width: 5.0,
            color: Color::BLACK,
        });
        let r = render(&doc, &RenderOptions::default());
        assert_eq!(r.image.dimensions(), (50, 40));
        assert_eq!(r.origin, Pt::new(5.0, 5.0));
        assert_eq!(r.image.get_pixel(1, 1).0, [0, 0, 0, 255]);
    }

    #[test]
    fn pixelate_changes_region_only() {
        let mut base = RgbaImage::new(64, 64);
        for (x, y, p) in base.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 4) as u8, (y * 4) as u8, 0, 255]);
        }
        let mut doc = Document::new(base.clone());
        doc.add(
            ObjectKind::Blur {
                rect: Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            },
            Style {
                blur: peekture_doc::BlurMode::Pixelate,
                intensity: 8.0,
                ..Style::default()
            },
        );
        let img = flatten(&doc);
        assert_eq!(img.get_pixel(0, 0), img.get_pixel(7, 7));
        assert_eq!(img.get_pixel(50, 50), base.get_pixel(50, 50));
    }

    /// A blur intensity of a billion, or one that is not finite, from a
    /// document that did not come from a file (a file's is brought within
    /// range when it opens) renders at once.
    #[test]
    fn a_huge_blur_intensity_renders_at_once() {
        let mut doc = white(400, 300);
        let rect = Rect::from_xywh(10.0, 10.0, 300.0, 200.0);
        for blur in [
            peekture_doc::BlurMode::Gaussian,
            peekture_doc::BlurMode::Pixelate,
        ] {
            for intensity in [1e9, f32::INFINITY, f32::NAN] {
                let style = Style {
                    blur,
                    intensity,
                    ..Style::default()
                };
                doc.add(ObjectKind::Blur { rect }, style);
            }
        }
        let start = std::time::Instant::now();
        let img = flatten(&doc);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
        assert_only(&img, &[]);
    }

    #[test]
    fn callout_text_is_clipped_to_the_box() {
        let mut doc = white(300, 300);
        let long = "a very long text that cannot possibly fit into this small box ".repeat(6);
        doc.add(
            ObjectKind::Callout {
                rect: Rect::from_xywh(50.0, 50.0, 120.0, 50.0),
                tail: Pt::new(60.0, 60.0), // inside the box: no pointer drawn
                text: long,
                extra_tails: Vec::new(),
            },
            Style {
                fill: Color::WHITE,
                stroke: Color::TRANSPARENT,
                text_color: Color::BLACK,
                shadow: false,
                ..Style::default()
            },
        );
        let img = flatten(&doc);
        // Nothing dark may appear below the bubble.
        for y in 110..300 {
            for x in 0..300 {
                let p = img.get_pixel(x, y).0;
                assert!(p[0] > 200, "text spilled out of the callout at {x},{y}");
            }
        }
    }

    /// Every pixel an object changes lies in its [`drawn_bounds`]: what is
    /// flattened beneath another object is decided by them.
    #[test]
    fn an_object_changes_nothing_outside_its_drawn_bounds() {
        use peekture_doc::{CalloutShape, PointerStyle, ShapeKind};
        let base = RgbaImage::from_fn(200, 200, |x, y| {
            let v = if (x / 3 + y / 5) % 2 == 0 { 250 } else { 120 };
            image::Rgba([v, 200, 255 - v / 2, 255])
        });
        let r = Rect::from_xywh(60.3, 70.6, 60.0, 40.0);
        let points = vec![
            Pt::new(60.0, 60.0),
            Pt::new(110.0, 130.0),
            Pt::new(130.0, 80.0),
        ];
        let (a, b) = (Pt::new(60.0, 70.0), Pt::new(130.0, 120.0));
        let callout = ObjectKind::Callout {
            rect: r,
            tail: Pt::new(150.0, 150.0),
            text: "Hi".into(),
            extra_tails: Vec::new(),
        };
        let mut kinds: Vec<(ObjectKind, Style)> = [
            ObjectKind::Arrow { a, b },
            ObjectKind::Line { a, b },
            ObjectKind::Shape { rect: r },
            ObjectKind::Text {
                rect: r,
                text: "Hello, a text too long for its box".into(),
            },
            ObjectKind::Step {
                center: Pt::new(100.0, 100.0),
                number: 88,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            ObjectKind::Stamp { rect: r },
            ObjectKind::Pen {
                points: points.clone(),
            },
            ObjectKind::Highlight { points },
            ObjectKind::HighlightArea { rect: r },
            ObjectKind::Blur { rect: r },
            ObjectKind::Spotlight {
                rect: r,
                corners: Vec::new(),
            },
            ObjectKind::Magnify {
                rect: r,
                source: None,
            },
        ]
        .into_iter()
        .map(|k| (k, Style::default()))
        .collect();
        for shape in CalloutShape::ALL {
            for pointer in [PointerStyle::Wedge, PointerStyle::Arrow] {
                let style = Style {
                    callout: shape,
                    pointer,
                    ..Style::default()
                };
                kinds.push((callout.clone(), style));
            }
        }
        kinds.push((
            ObjectKind::Magnify {
                rect: r,
                source: Some(Rect::from_xywh(20.0, 25.0, 30.0, 20.0)),
            },
            Style {
                lens_apart: true,
                zoom: 2.0,
                ..Style::default()
            },
        ));
        for turn in [90.0, 135.0, 200.0] {
            for stretch in [Pt::new(-0.4, 1.0), Pt::new(1.0, 0.5)] {
                let step = ObjectKind::Step {
                    center: Pt::new(100.0, 100.0),
                    number: 88,
                    turn,
                    stretch: Some(stretch),
                };
                kinds.push((step, Style::default()));
            }
        }
        for (kind, style) in kinds {
            for (width, shape) in [
                (0.0, ShapeKind::Rectangle),
                (9.0, ShapeKind::Ellipse),
                (9.0, ShapeKind::Drop),
            ] {
                for shadow_dir in [[1, 1], [-1, 0], [0, -1]] {
                    let mut doc = Document::new(base.clone());
                    let style = Style {
                        width,
                        shape,
                        step_shape: shape,
                        shadow: true,
                        shadow_dir,
                        fill: Color::BLUE,
                        dim: 0.0,
                        ..style.clone()
                    };
                    let id = doc.add(kind.clone(), style);
                    let o = doc.get(id).unwrap();
                    let within = drawn_bounds(o, (200, 200)).all;
                    for (x, y, p) in flatten(&doc).enumerate_pixels() {
                        let at = Pt::new(x as f32 + 0.5, y as f32 + 0.5);
                        assert!(
                            within.contains(at) || p == base.get_pixel(x, y),
                            "{o:?} at {x}, {y}, outside {within:?}"
                        );
                    }
                }
            }
        }
        // One that dims reaches everywhere.
        let mut doc = Document::new(base);
        let id = doc.add(
            ObjectKind::Spotlight {
                rect: r,
                corners: Vec::new(),
            },
            Style::default(),
        );
        let drawn = drawn_bounds(doc.get(id).unwrap(), (200, 200));
        assert_eq!((drawn.body, drawn.all), (doc.bounds(), doc.bounds()));
    }

    #[test]
    fn every_object_kind_renders() {
        use peekture_doc::Pt as P;
        let mut doc = white(200, 200);
        let r = Rect::from_xywh(20.0, 20.0, 80.0, 60.0);
        let kinds = vec![
            ObjectKind::Arrow {
                a: P::new(10.0, 10.0),
                b: P::new(150.0, 150.0),
            },
            ObjectKind::Line {
                a: P::new(10.0, 150.0),
                b: P::new(150.0, 10.0),
            },
            ObjectKind::Shape { rect: r },
            ObjectKind::Text {
                rect: r,
                text: "Hello".into(),
            },
            ObjectKind::Callout {
                rect: r,
                tail: P::new(180.0, 180.0),
                text: "Hi".into(),
                extra_tails: Vec::new(),
            },
            ObjectKind::Step {
                center: P::new(100.0, 100.0),
                number: 3,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            ObjectKind::Stamp { rect: r },
            ObjectKind::Pen {
                points: vec![P::new(0.0, 0.0), P::new(50.0, 80.0)],
            },
            ObjectKind::Highlight {
                points: vec![P::new(0.0, 100.0), P::new(150.0, 100.0)],
            },
            ObjectKind::HighlightArea { rect: r },
            ObjectKind::Blur { rect: r },
            ObjectKind::Spotlight {
                rect: r,
                corners: Vec::new(),
            },
            ObjectKind::Magnify {
                rect: r,
                source: None,
            },
        ];
        for k in kinds {
            doc.add(k, Style::default());
        }
        let out = render(&doc, &RenderOptions::default());
        assert_eq!(out.image.dimensions(), (200, 200));
    }
}
