//! Vector icons painted with egui shapes, plus the generated app icon.

use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

/// The Varvis pointer: a rounded arrowhead pointing up-left, with its tip
/// at `tip`. Drawn as two convex halves so it can be filled.
pub fn pointer(p: &Painter, tip: Pos2, size: f32, fill: Color32, outline: Option<Stroke>) {
    let s = size / 20.0;
    let pt = |x: f32, y: f32| tip + vec2(x * s, y * s);
    let a = pt(0.0, 0.0);
    let right = pt(18.0, 7.0);
    let notch = pt(9.5, 9.5);
    let bottom = pt(7.0, 18.0);
    if let Some(o) = outline {
        p.add(Shape::closed_line(vec![a, right, notch, bottom], o));
    }
    p.add(Shape::convex_polygon(vec![a, right, notch], fill, Stroke::NONE));
    p.add(Shape::convex_polygon(vec![a, notch, bottom], fill, Stroke::NONE));
    // Soften the joins.
    p.add(Shape::line(vec![a, right, notch, bottom, a], Stroke::new(1.6 * s, fill)));
}

pub fn mic(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let w = size * 0.36;
    let h = size * 0.56;
    let body = Rect::from_center_size(c - vec2(0.0, size * 0.12), vec2(w, h));
    p.rect_filled(body, w / 2.0, color);
    let st = Stroke::new(size * 0.09, color);
    let r = size * 0.32;
    let cy = c.y - size * 0.05;
    let arc: Vec<Pos2> = (0..=16)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 16.0);
            pos2(c.x + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    p.add(Shape::line(arc, st));
    p.line_segment([pos2(c.x, cy + r), pos2(c.x, c.y + size * 0.42)], st);
}

pub fn arrow_up(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.12, color);
    let top = c - vec2(0.0, size * 0.34);
    p.line_segment([c + vec2(0.0, size * 0.34), top], st);
    p.add(Shape::line(
        vec![top + vec2(-size * 0.28, size * 0.28), top, top + vec2(size * 0.28, size * 0.28)],
        st,
    ));
}

pub fn stop_square(p: &Painter, c: Pos2, size: f32, color: Color32) {
    p.rect_filled(Rect::from_center_size(c, vec2(size * 0.36, size * 0.36)), size * 0.06, color);
}

/// Two rounded bars.
pub fn pause(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let bar = vec2(size * 0.15, size * 0.46);
    for dx in [-size * 0.13, size * 0.13] {
        p.rect_filled(Rect::from_center_size(c + vec2(dx, 0.0), bar), bar.x * 0.45, color);
    }
}

pub fn sliders(p: &Painter, c: Pos2, size: f32, color: Color32, bg: Color32) {
    let st = Stroke::new(size * 0.08, color);
    for (dy, kx) in [(-0.2, 0.15), (0.2, -0.18)] {
        let y = c.y + dy * size;
        p.line_segment([pos2(c.x - size * 0.36, y), pos2(c.x + size * 0.36, y)], st);
        let k = pos2(c.x + kx * size, y);
        p.circle_filled(k, size * 0.11, bg);
        p.circle_stroke(k, size * 0.11, st);
    }
}

pub fn chevron(p: &Painter, c: Pos2, size: f32, color: Color32, up: bool) {
    let st = Stroke::new(size * 0.1, color);
    let d = if up { -1.0 } else { 1.0 };
    p.add(Shape::line(
        vec![
            c + vec2(-size * 0.25, -d * size * 0.12),
            c + vec2(0.0, d * size * 0.13),
            c + vec2(size * 0.25, -d * size * 0.12),
        ],
        st,
    ));
}

pub fn plus(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.09, color);
    p.line_segment([c - vec2(size * 0.3, 0.0), c + vec2(size * 0.3, 0.0)], st);
    p.line_segment([c - vec2(0.0, size * 0.3), c + vec2(0.0, size * 0.3)], st);
}

pub fn close(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.09, color);
    let d = size * 0.22;
    p.line_segment([c + vec2(-d, -d), c + vec2(d, d)], st);
    p.line_segment([c + vec2(-d, d), c + vec2(d, -d)], st);
}

/// A speech bubble (open the chat window).
pub fn chat_bubble(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.085, color);
    let r = Rect::from_center_size(c - vec2(0.0, size * 0.06), vec2(size * 0.7, size * 0.52));
    p.rect_stroke(r, size * 0.16, st, egui::StrokeKind::Middle);
    let tail = vec![
        pos2(r.left() + size * 0.14, r.bottom() - size * 0.02),
        pos2(r.left() + size * 0.08, r.bottom() + size * 0.17),
        pos2(r.left() + size * 0.3, r.bottom() - size * 0.02),
    ];
    p.add(Shape::convex_polygon(tail, color, Stroke::NONE));
}

/// Sidebar toggle: a rounded window with a left pane.
pub fn sidebar(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.08, color);
    let r = Rect::from_center_size(c, vec2(size * 0.72, size * 0.6));
    p.rect_stroke(r, size * 0.12, st, egui::StrokeKind::Middle);
    let x = r.left() + size * 0.25;
    p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], st);
}

/// New chat: a square with a pencil.
pub fn compose(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.08, color);
    let r = Rect::from_center_size(c + vec2(-size * 0.04, size * 0.04), vec2(size * 0.6, size * 0.6));
    p.add(Shape::line(
        vec![
            pos2(r.center().x, r.top()),
            pos2(r.left(), r.top()),
            pos2(r.left(), r.bottom()),
            pos2(r.right(), r.bottom()),
            pos2(r.right(), r.center().y),
        ],
        st,
    ));
    let a = c + vec2(size * 0.32, -size * 0.32);
    let b = c + vec2(-size * 0.02, size * 0.02);
    p.line_segment([a, b], Stroke::new(size * 0.11, color));
}

/// A small monitor with a pointer: "use the computer".
pub fn computer(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let st = Stroke::new(size * 0.08, color);
    let r = Rect::from_center_size(c - vec2(0.0, size * 0.08), vec2(size * 0.72, size * 0.48));
    p.rect_stroke(r, size * 0.07, st, egui::StrokeKind::Middle);
    p.line_segment([pos2(c.x, r.bottom()), pos2(c.x, r.bottom() + size * 0.14)], st);
    p.line_segment(
        [pos2(c.x - size * 0.18, r.bottom() + size * 0.16), pos2(c.x + size * 0.18, r.bottom() + size * 0.16)],
        st,
    );
    pointer(p, r.center() - vec2(size * 0.08, size * 0.1), size * 0.3, color, None);
}

/// A gear (settings).
pub fn gear(p: &Painter, c: Pos2, size: f32, color: Color32, bg: Color32) {
    let teeth = 8;
    let (ro, ri) = (size * 0.4, size * 0.29);
    let n = teeth * 4;
    let pts: Vec<Pos2> = (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32 + 0.5) / n as f32;
            let r = if (i / 2) % 2 == 0 { ro } else { ri };
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(Shape::closed_line(pts, Stroke::new(size * 0.075, color)));
    p.circle_filled(c, size * 0.13, bg);
    p.circle_stroke(c, size * 0.13, Stroke::new(size * 0.075, color));
}

/// The application icon (Dock / taskbar): the V mark on a white tile, 1024px.
const APP_ICON: &[u8] = include_bytes!("../../assets/icon.png");

fn app_icon_image(size: u32) -> image::RgbaImage {
    let icon = image::load_from_memory(APP_ICON).expect("assets/icon.png is a valid PNG").into_rgba8();
    if icon.width() == size {
        return icon;
    }
    image::imageops::resize(&icon, size, size, image::imageops::FilterType::Lanczos3)
}

pub fn app_icon(size: u32) -> egui::IconData {
    egui::IconData { rgba: app_icon_image(size).into_raw(), width: size, height: size }
}

/// The V tile, `size` points across.
pub fn brand(ui: &egui::Ui, center: Pos2, size: f32) {
    let id = egui::Id::unique("varvis-brand");
    let kept: Option<egui::TextureHandle> = ui.data(|d| d.get_temp(id));
    let tex = kept.unwrap_or_else(|| {
        let img = app_icon_image(192);
        let color = egui::ColorImage::from_rgba_unmultiplied([192, 192], img.as_raw());
        let tex = ui.ctx().load_texture("varvis-brand", color, egui::TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, tex.clone()));
        tex
    });
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(tex.id(), Rect::from_center_size(center, vec2(size, size)), uv, Color32::WHITE);
}

/// The home-screen icon for the phone page, as a PNG. Phones cut their own
/// corners and paint see-through parts black, so this one is square and opaque.
pub fn phone_icon() -> Vec<u8> {
    let mut img = app_icon_image(180);
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 255 * (255 - a)) / 255) as u8;
        }
        p[3] = 255;
    }
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).expect("PNG into memory");
    out.into_inner()
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_has_opaque_center_and_clear_corner() {
        let icon = super::app_icon(64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        let alpha = |x: usize, y: usize| icon.rgba[(y * 64 + x) * 4 + 3];
        assert_eq!(alpha(32, 32), 255);
        assert_eq!(alpha(0, 0), 0);
    }

    #[test]
    fn phone_icon_is_opaque_to_the_corners() {
        let img = image::load_from_memory(&super::phone_icon()).unwrap().into_rgba8();
        assert_eq!(img.dimensions(), (180, 180));
        assert!(img.pixels().all(|p| p[3] == 255));
        assert_eq!(img.get_pixel(0, 0).0, [255; 4]);
    }
}
