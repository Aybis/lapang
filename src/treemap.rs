//! The box map: every folder is a rectangle sized by its bytes, with its contents inside.

use crate::model::{self, Id, human};
use crate::scan::Node;
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, epaint::Hsva,
};

const DEPTH: usize = 3;
const HEADER: f32 = 20.0;
/// Boxes with less area than this are lumped into one "others" box.
const MIN_AREA: f32 = 500.0;

#[derive(Default)]
pub struct Output {
    pub hovered: Option<Id>,
    pub clicked: Option<Id>,
    pub secondary: Option<Id>,
    pub up: bool,
}

struct Cell {
    /// `None` for the lumped remainder.
    id: Option<Id>,
    rect: Rect,
    depth: usize,
    hue: f32,
    is_dir: bool,
    /// Has its children drawn inside, so the label sits in a header strip.
    open: bool,
}

/// Squarified layout: rows are filled along the short side for as long as that keeps the
/// boxes closer to square. `values` must be sorted, largest first.
fn squarify(values: &[f32], mut free: Rect) -> Vec<Rect> {
    let total: f32 = values.iter().sum();
    let mut out = Vec::with_capacity(values.len());
    if total <= 0.0 || !free.is_positive() {
        return out;
    }
    let scale = free.area() / total;
    let mut start = 0;
    while start < values.len() {
        let side = free.width().min(free.height()).max(f32::EPSILON);
        // Worst aspect ratio of a row with this total area, first and last box.
        let worst = |sum: f32, max: f32, min: f32| {
            let s2 = sum * sum;
            (side * side * max / s2).max(s2 / (side * side * min))
        };
        let max = values[start] * scale;
        let (mut end, mut sum) = (start + 1, max);
        while end < values.len() {
            let next = values[end] * scale;
            if worst(sum + next, max, next) > worst(sum, max, values[end - 1] * scale) {
                break;
            }
            sum += next;
            end += 1;
        }
        let thickness = sum / side;
        let wide = free.width() >= free.height();
        let mut at = if wide { free.top() } else { free.left() };
        for value in &values[start..end] {
            let length = value * scale / thickness;
            out.push(if wide {
                Rect::from_min_size(Pos2::new(free.left(), at), Vec2::new(thickness, length))
            } else {
                Rect::from_min_size(Pos2::new(at, free.top()), Vec2::new(length, thickness))
            });
            at += length;
        }
        if wide {
            free.min.x += thickness;
        } else {
            free.min.y += thickness;
        }
        start = end;
    }
    out
}

fn layout(node: &Node, id: &mut Id, area: Rect, depth: usize, hue: f32, out: &mut Vec<Cell>) {
    if node.size == 0 {
        return;
    }
    let per_byte = area.area() / node.size as f32;
    let shown = node
        .children
        .iter()
        .take_while(|c| c.size as f32 * per_byte >= MIN_AREA)
        .count();
    let mut values: Vec<f32> = node.children[..shown]
        .iter()
        .map(|c| c.size as f32)
        .collect();
    let rest: f32 = node.children[shown..].iter().map(|c| c.size as f32).sum();
    // The remainder can outweigh single boxes; it still goes last, in the corner.
    if rest * per_byte >= MIN_AREA {
        values.push(rest);
    }
    for (i, rect) in squarify(&values, area).into_iter().enumerate() {
        let rect = rect.shrink(1.0);
        let Some(child) = node.children[..shown].get(i) else {
            out.push(Cell {
                id: None,
                rect,
                depth,
                hue,
                is_dir: false,
                open: false,
            });
            continue;
        };
        // Each top-level box gets its own colour, which its contents inherit.
        let hue = if depth == 0 {
            (0.58 + i as f32 * 0.137).fract()
        } else {
            hue
        };
        let open = child.is_dir
            && depth + 1 < DEPTH
            && rect.width() > 60.0
            && rect.height() > HEADER + 24.0;
        id.push(i);
        out.push(Cell {
            id: Some(id.clone()),
            rect,
            depth,
            hue,
            is_dir: child.is_dir,
            open,
        });
        if open {
            let inner = Rect::from_min_max(
                rect.min + Vec2::new(3.0, HEADER),
                rect.max - Vec2::new(3.0, 3.0),
            );
            layout(child, id, inner, depth + 1, hue, out);
        }
        id.pop();
    }
}

fn color(cell: &Cell) -> Color32 {
    if cell.id.is_none() {
        return Color32::from_gray(62);
    }
    if !cell.is_dir {
        return Color32::from_gray(150 - 18 * cell.depth as u8);
    }
    let d = cell.depth as f32;
    Hsva::new(cell.hue, 0.62 - 0.14 * d, 0.55 + 0.17 * d, 1.0).into()
}

/// `highlight` is the row hovered in the list, so both views point at the same item.
pub fn show(ui: &mut egui::Ui, root: &Node, current: &Id, highlight: Option<&Id>) -> Output {
    let node = model::get(root, current);
    let mut out = Output::default();

    // Title strip: what is on screen, and the way up.
    ui.horizontal(|ui| {
        out.up = ui
            .add_enabled(!current.is_empty(), egui::Button::new("⬆ Naik"))
            .clicked();
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!(
                    "{}  ·  {}  ·  {} file",
                    node.name,
                    human(node.size),
                    node.files
                ))
                .strong(),
            )
            .truncate(),
        );
    });

    let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
    let mut cells = Vec::new();
    layout(
        node,
        &mut current.clone(),
        response.rect.shrink(4.0),
        0,
        0.0,
        &mut cells,
    );

    // Children are pushed after their parent, so the last hit is the innermost box.
    let pointer = response.hover_pos();
    let hit = pointer.and_then(|p| cells.iter().rev().find(|c| c.rect.contains(p)));
    out.hovered = hit.and_then(|c| c.id.clone());
    let focus = out.hovered.as_ref().or(highlight);

    for cell in &cells {
        let lit = cell.id.is_some() && cell.id.as_ref() == focus;
        let mut fill = color(cell);
        if lit {
            fill = fill.lerp_to_gamma(Color32::WHITE, 0.3);
        }
        painter.rect_filled(cell.rect, 3.0, fill);
        if lit {
            painter.rect_stroke(
                cell.rect,
                3.0,
                Stroke::new(2.0, Color32::WHITE),
                StrokeKind::Inside,
            );
        }

        let (w, h) = (cell.rect.width(), cell.rect.height());
        if w < 44.0 || h < 16.0 {
            continue;
        }
        let text = painter.with_clip_rect(cell.rect.shrink(3.0));
        let ink = if cell.id.is_none() {
            Color32::from_gray(200)
        } else {
            Color32::from_gray(15)
        };
        // The top level is darker than what it holds.
        let ink = if cell.depth == 0 && cell.is_dir && !lit {
            Color32::WHITE
        } else {
            ink
        };
        let (name, size) = match &cell.id {
            Some(id) => {
                let n = model::get(root, id);
                (n.name.as_str(), human(n.size))
            }
            None => ("lainnya", String::new()),
        };
        if cell.open {
            let line = format!("{name}  {size}");
            text.text(
                cell.rect.min + Vec2::new(5.0, 3.0),
                Align2::LEFT_TOP,
                line,
                FontId::proportional(12.5),
                ink,
            );
        } else {
            let two_lines = h >= 34.0 && !size.is_empty();
            let at = cell.rect.center() - Vec2::new(0.0, if two_lines { 7.0 } else { 0.0 });
            // Long names start at the left edge so their beginning stays readable.
            let galley = text.layout_no_wrap(name.to_owned(), FontId::proportional(12.5), ink);
            let x = (at.x - galley.size().x / 2.0).max(cell.rect.left() + 4.0);
            text.galley(Pos2::new(x, at.y - galley.size().y / 2.0), galley, ink);
            if two_lines {
                text.text(
                    at + Vec2::new(0.0, 15.0),
                    Align2::CENTER_CENTER,
                    size,
                    FontId::proportional(11.0),
                    ink,
                );
            }
        }
    }

    if response.clicked()
        && let Some(cell) = hit
    {
        // A file cannot be opened, so clicking one opens the folder that holds it.
        out.clicked = cell.id.clone().map(|mut id| {
            if !cell.is_dir && id.len() > current.len() + 1 {
                id.pop();
            }
            id
        });
    }
    if response.secondary_clicked() {
        out.secondary = out.hovered.clone();
    }
    if let Some(id) = &out.hovered {
        let n = model::get(root, id);
        response.on_hover_text_at_pointer(format!(
            "{}\n{}  ·  {} file",
            n.name,
            human(n.size),
            n.files
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_are_proportional_and_do_not_overlap() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0));
        let values = [60.0, 60.0, 40.0, 30.0, 20.0, 20.0, 10.0];
        let total: f32 = values.iter().sum();
        let boxes = squarify(&values, area);
        assert_eq!(boxes.len(), values.len());
        for (i, (r, v)) in boxes.iter().zip(values).enumerate() {
            assert!((r.area() - area.area() * v / total).abs() < 1.0, "{r:?}");
            assert!(area.expand(0.1).contains_rect(*r), "{r:?}");
            assert!(
                r.width().max(r.height()) / r.width().min(r.height()) < 3.0,
                "{r:?}"
            );
            for other in &boxes[i + 1..] {
                assert!(
                    !r.shrink(0.1).intersects(other.shrink(0.1)),
                    "{r:?} {other:?}"
                );
            }
        }
    }
}
