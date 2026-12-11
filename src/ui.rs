//! Small painting helpers: size bars, folder/file icons, chevrons, elided text and the
//! category donut chart. All drawing is done with the egui painter so the UI stays crisp
//! at any DPI and needs no image assets.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2};

use crate::theme::{Palette, RegionFont};

/// Truncates `text` with an ellipsis so it fits into `max_width`.
pub fn elide(painter: &Painter, text: &str, font: &FontId, max_width: f32) -> String {
    if max_width <= 1.0 {
        return String::new();
    }
    let full = painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE);
    if full.size().x <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len().saturating_sub(1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        let width = painter
            .layout_no_wrap(candidate, font.clone(), Color32::WHITE)
            .size()
            .x;
        if width <= max_width {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
        }
    }
    let out: String = chars[..lo].iter().collect::<String>() + "…";
    out
}

/// Like [`elide`], but keeps the end of the string: useful for file paths where the last
/// component carries the meaning.
pub fn elide_left(painter: &Painter, text: &str, font: &FontId, max_width: f32) -> String {
    if max_width <= 1.0 {
        return String::new();
    }
    let full = painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE);
    if full.size().x <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len().saturating_sub(1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String =
            "…".to_owned() + &chars[chars.len() - mid..].iter().collect::<String>();
        let width = painter
            .layout_no_wrap(candidate, font.clone(), Color32::WHITE)
            .size()
            .x;
        if width <= max_width {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
        }
    }
    let out: String = "…".to_owned() + &chars[chars.len() - lo..].iter().collect::<String>();
    out
}

/// A rounded horizontal bar showing `frac` (0..=1) of `track`, like the size bars in the
/// folder tree.
pub fn bar(painter: &Painter, rect: Rect, frac: f32, fill: Color32, track: Color32) {
    painter.rect_filled(rect, 3.0, track);
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    let width = (rect.width() * frac).max(3.0).min(rect.width());
    let filled = Rect::from_min_size(rect.min, Vec2::new(width, rect.height()));
    painter.rect_filled(filled, 3.0, fill);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Chevron {
    Right,
    Down,
    Up,
}

pub fn chevron(painter: &Painter, center: Pos2, size: f32, dir: Chevron, color: Color32) {
    let s = size * 0.5;
    let points = match dir {
        Chevron::Right => vec![
            center + Vec2::new(-s * 0.6, -s),
            center + Vec2::new(-s * 0.6, s),
            center + Vec2::new(s * 0.9, 0.0),
        ],
        Chevron::Down => vec![
            center + Vec2::new(-s, -s * 0.55),
            center + Vec2::new(s, -s * 0.55),
            center + Vec2::new(0.0, s * 0.8),
        ],
        Chevron::Up => vec![
            center + Vec2::new(-s, s * 0.55),
            center + Vec2::new(s, s * 0.55),
            center + Vec2::new(0.0, -s * 0.8),
        ],
    };
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

pub fn folder_icon(painter: &Painter, rect: Rect, color: Color32) {
    let w = rect.width();
    let tab = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + 3.0),
        Vec2::new(w * 0.5, 3.0),
    );
    painter.rect_filled(tab, 1.0, color);
    let body = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + 5.0),
        Vec2::new(w, rect.height() - 6.0),
    );
    painter.rect_filled(body, 2.0, color);
}

pub fn file_icon(painter: &Painter, rect: Rect, color: Color32) {
    // A page with a folded corner: reads as "file" even at 11 px.
    let body = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * 0.78, rect.height() * 0.9),
    );
    let fold = (body.width() * 0.38).max(3.0);
    let points = vec![
        Pos2::new(body.left(), body.top()),
        Pos2::new(body.right() - fold, body.top()),
        Pos2::new(body.right(), body.top() + fold),
        Pos2::new(body.right(), body.bottom()),
        Pos2::new(body.left(), body.bottom()),
    ];
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    let corner = vec![
        Pos2::new(body.right() - fold, body.top()),
        Pos2::new(body.right(), body.top() + fold),
        Pos2::new(body.right() - fold, body.top() + fold),
    ];
    painter.add(Shape::convex_polygon(
        corner,
        Color32::from_white_alpha(90),
        Stroke::NONE,
    ));
}

pub fn line(color: Color32) -> Stroke {
    Stroke::new(1.0_f32, color)
}

pub fn line_w(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

/// A cogwheel icon: eight teeth around a disc with a hole in the middle. Painted
/// rather than drawn from a font so it renders identically everywhere.
pub fn gear(painter: &Painter, rect: Rect, color: Color32, hole: Color32) {
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;
    let body = radius * 0.70;
    let teeth = 8;
    for index in 0..teeth {
        let angle = index as f32 / teeth as f32 * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        let dir = Vec2::new(cos, sin);
        let side = Vec2::new(-sin, cos);
        let points = vec![
            center + dir * (body * 0.86) + side * (radius * 0.22),
            center + dir * radius + side * (radius * 0.12),
            center + dir * radius - side * (radius * 0.12),
            center + dir * (body * 0.86) - side * (radius * 0.22),
        ];
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    }
    painter.circle_filled(center, body, color);
    painter.circle_filled(center, radius * 0.30, hole);
}

/// Readable text colour for a filled area: dark ink on light/pastel fills, white on
/// genuinely dark ones. Uses relative luminance, so the light category colours used by
/// the chart all get dark labels.
pub fn contrast_text(bg: Color32) -> Color32 {
    let channel = |v: u8| {
        let c = v as f32 / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * channel(bg.r()) + 0.7152 * channel(bg.g()) + 0.0722 * channel(bg.b());
    if luminance > 0.22 {
        Color32::from_rgb(0x14, 0x18, 0x1D)
    } else {
        Color32::WHITE
    }
}

fn lighten(c: Color32, amount: f32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * amount).round() as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

fn slice_at(data: &[(usize, u64)], total: u64, start: f32, angle: f32) -> Option<usize> {
    if total == 0 {
        return None;
    }
    let mut acc = 0.0f32;
    for (i, (_, size)) in data.iter().enumerate() {
        let sweep = *size as f32 / total as f32 * std::f32::consts::TAU;
        let next = acc + sweep;
        let mut a = angle - start;
        while a < 0.0 {
            a += std::f32::consts::TAU;
        }
        while a >= std::f32::consts::TAU {
            a -= std::f32::consts::TAU;
        }
        if a >= acc && a < next {
            return Some(i);
        }
        acc = next;
    }
    None
}

/// Draws a donut chart of `data` (category index, bytes) and returns the hovered category.
#[allow(clippy::too_many_arguments)]
pub fn donut(
    ui: &mut Ui,
    rect: Rect,
    data: &[(usize, u64)],
    total: u64,
    pal: &Palette,
    center_title: &str,
    center_sub: &str,
    font: &RegionFont,
) -> Option<usize> {
    let painter = ui.painter();
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.46;
    let r_out = radius;
    let r_in = radius * 0.62;
    let start = -std::f32::consts::FRAC_PI_2;

    let hovered = if ui.rect_contains_pointer(rect) {
        ui.ctx().pointer_hover_pos().and_then(|pos| {
            let d = pos.distance(center);
            if d < r_in - 2.0 || d > r_out + 4.0 {
                return None;
            }
            let angle = (pos.y - center.y).atan2(pos.x - center.x);
            slice_at(data, total, start, angle).map(|i| data[i].0)
        })
    } else {
        None
    };

    if total == 0 {
        painter.circle_stroke(center, radius * 0.9, line(pal.border));
        painter.text(
            center,
            Align2::CENTER_CENTER,
            "no data",
            font.at(12.0),
            pal.text_weak,
        );
        return None;
    }

    let mut angle = start;
    let mut labels: Vec<(Pos2, String, Color32)> = Vec::new();
    for (cat, size) in data {
        let sweep = *size as f32 / total as f32 * std::f32::consts::TAU;
        if sweep <= 0.0 {
            continue;
        }
        let is_hovered = hovered == Some(*cat);
        let base = pal.cat[(*cat).min(pal.cat.len() - 1)];
        let color = if is_hovered {
            lighten(base, 0.18)
        } else {
            base
        };
        let outer = if is_hovered { r_out + 3.0 } else { r_out };

        let steps = (((sweep / std::f32::consts::TAU) * 180.0).ceil() as usize).max(2);
        let mut mesh = egui::Mesh::default();
        let mut prev: Option<(Pos2, Pos2)> = None;
        for step in 0..=steps {
            let a = angle + sweep * (step as f32 / steps as f32);
            let (sin, cos) = a.sin_cos();
            let po = Pos2::new(center.x + cos * outer, center.y + sin * outer);
            let pi = Pos2::new(center.x + cos * r_in, center.y + sin * r_in);
            if let Some((po0, pi0)) = prev {
                let base_index = mesh.vertices.len() as u32;
                mesh.colored_vertex(po0, color);
                mesh.colored_vertex(pi0, color);
                mesh.colored_vertex(po, color);
                mesh.colored_vertex(pi, color);
                mesh.add_triangle(base_index, base_index + 1, base_index + 2);
                mesh.add_triangle(base_index + 2, base_index + 1, base_index + 3);
            }
            prev = Some((po, pi));
        }
        painter.add(Shape::mesh(mesh));

        let frac = *size as f32 / total as f32;
        let arc = sweep * ((r_out + r_in) * 0.5);
        if arc > 34.0 && frac > 0.04 {
            let mid = angle + sweep * 0.5;
            let (sin, cos) = mid.sin_cos();
            let r = (r_out + r_in) * 0.5;
            let pos = Pos2::new(center.x + cos * r, center.y + sin * r);
            labels.push((pos, format!("{:.0}%", frac * 100.0), contrast_text(color)));
        }
        angle += sweep;
    }

    for (pos, text, color) in labels {
        painter.text(
            pos,
            Align2::CENTER_CENTER,
            text,
            font.at(11.0),
            color,
        );
    }

    painter.circle_filled(center, r_in - 1.0, pal.panel);
    let (title_text, sub_text) = match hovered {
        Some(cat) => {
            let size = data
                .iter()
                .find(|(index, _)| *index == cat)
                .map(|(_, size)| *size)
                .unwrap_or(0);
            (
                crate::scan::human_size(size),
                crate::scan::CATEGORIES[cat].to_owned(),
            )
        }
        None => (center_title.to_owned(), center_sub.to_owned()),
    };
    let mut title_font = font.at(17.0);
    let mut sub_font = font.at(11.0);
    // The centre text sits inside a fixed-size hole: shrink it when the chosen font is
    // too large to fit rather than letting it run over the ring.
    let avail_w = 2.0 * r_in - 18.0;
    let widest = painter
        .layout_no_wrap(title_text.clone(), title_font.clone(), pal.text)
        .size()
        .x
        .max(
            painter
                .layout_no_wrap(sub_text.clone(), sub_font.clone(), pal.text)
                .size()
                .x,
        );
    if widest > avail_w && widest > 0.0 {
        let f = (avail_w / widest).clamp(0.5, 1.0);
        title_font.size *= f;
        sub_font.size *= f;
    }
    painter.text(
        center + Vec2::new(0.0, -title_font.size * 0.47),
        Align2::CENTER_CENTER,
        title_text,
        title_font,
        pal.text,
    );
    painter.text(
        center + Vec2::new(0.0, sub_font.size * 0.91),
        Align2::CENTER_CENTER,
        sub_text,
        sub_font,
        pal.text_weak,
    );

    hovered
}

/// Draws left- or right-aligned text that never overflows `rect`.
pub fn label(
    painter: &Painter,
    rect: Rect,
    text: &str,
    font: &FontId,
    color: Color32,
    align: Align2,
) {
    let elided = elide(painter, text, font, rect.width());
    let pos = match align {
        Align2::LEFT_CENTER => Pos2::new(rect.left() - 1.0, rect.center().y),
        Align2::RIGHT_CENTER => Pos2::new(rect.right(), rect.center().y),
        _ => rect.center(),
    };
    painter.text(pos, align, elided, font.clone(), color);
}
