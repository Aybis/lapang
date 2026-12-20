//! The DaisyDisk-style ring chart: the current folder in the middle, one ring per level.

use crate::model::{self, Id, human};
use crate::scan::Node;
use eframe::egui::{self, Color32, Pos2, Sense, Vec2, epaint::Hsva};
use std::f32::consts::{FRAC_PI_2, TAU};

const RINGS: usize = 5;
/// Slices thinner than this are lumped into one grey remainder.
const MIN_SWEEP: f32 = 0.012;

struct Arc {
    /// `None` for the grey remainder.
    id: Option<Id>,
    ring: usize,
    start: f32,
    sweep: f32,
    color: Color32,
}

#[derive(Default)]
pub struct Output {
    pub hovered: Option<Id>,
    pub clicked: Option<Id>,
    pub secondary: Option<Id>,
    pub up: bool,
}

fn layout(node: &Node, id: &mut Id, ring: usize, start: f32, sweep: f32, out: &mut Vec<Arc>) {
    if ring >= RINGS || node.size == 0 {
        return;
    }
    let mut at = start;
    for (i, child) in node.children.iter().enumerate() {
        let part = sweep * child.size as f32 / node.size as f32;
        // Children are sorted by size, so everything after this one is thinner too.
        if part < MIN_SWEEP {
            let rest = start + sweep - at;
            if rest >= MIN_SWEEP {
                out.push(Arc {
                    id: None,
                    ring,
                    start: at,
                    sweep: rest,
                    color: Color32::from_gray(75),
                });
            }
            break;
        }
        id.push(i);
        let hue = ((at + part / 2.0) / TAU).rem_euclid(1.0);
        let color = if child.is_dir {
            Hsva::new(hue, 0.68 - 0.08 * ring as f32, 0.88, 1.0).into()
        } else {
            Color32::from_gray(150 - 12 * ring as u8)
        };
        out.push(Arc {
            id: Some(id.clone()),
            ring,
            start: at,
            sweep: part,
            color,
        });
        layout(child, id, ring + 1, at, part, out);
        id.pop();
        at += part;
    }
}

fn point(center: Pos2, radius: f32, angle: f32) -> Pos2 {
    center + radius * Vec2::angled(angle - FRAC_PI_2)
}

fn fill_arc(painter: &egui::Painter, center: Pos2, r0: f32, r1: f32, arc: &Arc, color: Color32) {
    // A hairline gap separates neighbours.
    let gap = (0.7 / r1).min(arc.sweep / 4.0);
    let (a0, a1) = (arc.start + gap, arc.start + arc.sweep - gap);
    let steps = ((a1 - a0) * r1 / 4.0).ceil().max(1.0) as u32;
    let mut mesh = egui::Mesh::default();
    for i in 0..=steps {
        let a = a0 + (a1 - a0) * i as f32 / steps as f32;
        mesh.colored_vertex(point(center, r0, a), color);
        mesh.colored_vertex(point(center, r1, a), color);
        if i > 0 {
            let b = i * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    painter.add(mesh);
}

/// `highlight` is the row hovered in the list, so both views point at the same item.
pub fn show(ui: &mut egui::Ui, root: &Node, current: &Id, highlight: Option<&Id>) -> Output {
    let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
    let center = response.rect.center();
    let radius = response.rect.size().min_elem() / 2.0 - 8.0;
    let hole = radius * 0.28;
    let width = (radius - hole) / RINGS as f32;

    let node = model::get(root, current);
    let mut arcs = Vec::new();
    layout(node, &mut current.clone(), 0, 0.0, TAU, &mut arcs);

    let pointer = response.hover_pos();
    let hit = pointer.and_then(|p| {
        let v = p - center;
        let r = v.length();
        if r < hole {
            return None;
        }
        let ring = ((r - hole) / width) as usize;
        let angle = (v.angle() + FRAC_PI_2).rem_euclid(TAU);
        arcs.iter()
            .find(|a| a.ring == ring && angle >= a.start && angle < a.start + a.sweep)
    });

    let mut out = Output {
        hovered: hit.and_then(|a| a.id.clone()),
        ..Default::default()
    };
    let focus = out.hovered.as_ref().or(highlight);
    for arc in &arcs {
        let r0 = hole + arc.ring as f32 * width;
        let lit = arc.id.as_ref().is_some_and(|id| Some(id) == focus);
        let color = if lit {
            arc.color.lerp_to_gamma(Color32::WHITE, 0.45)
        } else {
            arc.color
        };
        fill_arc(&painter, center, r0, r0 + width - 1.5, arc, color);
    }

    let shown = focus.map_or(node, |id| model::get(root, id));
    let visuals = ui.visuals();
    let line = |dy: f32, text: String, size: f32, color: Color32| {
        let galley = painter.layout(text, egui::FontId::proportional(size), color, hole * 1.7);
        // Long names wrap; keep only what fits in the hole.
        let pos = center + Vec2::new(-galley.size().x / 2.0, dy - galley.size().y / 2.0);
        painter.galley(pos, galley, color);
    };
    let mut name = shown.name.clone();
    if name.chars().count() > 36 {
        name = format!(
            "…{}",
            name.chars()
                .skip(name.chars().count() - 35)
                .collect::<String>()
        );
    }
    line(-hole * 0.3, name, 13.0, visuals.weak_text_color());
    line(
        hole * 0.08,
        human(shown.size),
        (hole * 0.24).clamp(16.0, 34.0),
        visuals.strong_text_color(),
    );
    line(
        hole * 0.42,
        format!("{} file", shown.files),
        12.0,
        visuals.weak_text_color(),
    );

    let in_hole = pointer.is_some_and(|p| (p - center).length() < hole);
    if response.clicked() {
        if in_hole {
            out.up = true;
        } else {
            out.clicked = out.hovered.clone();
        }
    }
    if response.secondary_clicked() {
        out.secondary = out.hovered.clone();
    }
    out
}
