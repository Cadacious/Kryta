//! Manual movement follows a direction through adjacent cells. It never searches for a route.
//!
//! Ported from `ASURA/crates/asura-world/src/pathfind/directional.rs`, function for function. ASURA's
//! own header marks this **PROVISIONAL / NOT ACCEPTED** (owner client test, 2026-11-06: "movement is
//! better but not perfect"), and that caveat travels with the port. Where a live recording shows the live
//! server doing otherwise, the function says so and follows the recording.
//!
//! The two numbers the walk runs by are ASURA's own settings file
//! (`config/Server/directional_movement.json`): `edge_tolerance` 0.01 map units of contact precision,
//! and `distance_slack` 0.5 units added to the length of a direction offset. They arrive in
//! [`DirectionalSettings`] rather than being compiled in, because a setting is a file in this tree.

use crate::terrain::map_data::{Trapezoid, Vec2f};
use crate::terrain::pathfind::{PathContext, Pos, Waypoint};

/// The two numbers the directional walk runs by, from ASURA's `directional_movement.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalSettings {
    /// Map-unit precision for contact with connected walkable edges.
    pub edge_tolerance: f32,
    /// Distance added to the length of a manual movement direction offset, in map units.
    pub distance_slack: f32,
}

impl Default for DirectionalSettings {
    fn default() -> Self {
        Self {
            edge_tolerance: 0.01,
            distance_slack: 0.5,
        }
    }
}

fn sub(a: Vec2f, b: Vec2f) -> Vec2f {
    Vec2f {
        x: a.x - b.x,
        y: a.y - b.y,
    }
}

fn cross(a: Vec2f, b: Vec2f) -> f32 {
    (a.x * b.y) - (a.y * b.x)
}

fn dot(a: Vec2f, b: Vec2f) -> f32 {
    (a.x * b.x) + (a.y * b.y)
}

fn along(p: Vec2f, direction: Vec2f, distance: f32) -> Vec2f {
    Vec2f {
        x: p.x + (direction.x * distance),
        y: p.y + (direction.y * distance),
    }
}

fn length(v: Vec2f) -> f32 {
    v.x.hypot(v.y)
}

/// Clockwise edges: top, right, bottom, left. Interior points are on their right.
fn edges(t: Trapezoid) -> [(Vec2f, Vec2f); 4] {
    let tl = Vec2f { x: t.xtl, y: t.yt };
    let tr = Vec2f { x: t.xtr, y: t.yt };
    let bl = Vec2f { x: t.xbl, y: t.yb };
    let br = Vec2f { x: t.xbr, y: t.yb };
    [(tl, tr), (tr, br), (br, bl), (bl, tl)]
}

fn contains(t: Trapezoid, p: Vec2f, tolerance: f32) -> bool {
    // A zero-height cell's sides have no length, so its edges alone accept any x on its line: the live
    // server walks past such a line outside the cell's own span
    // (`recordings/client/feature/isle/arrive-and-tour.jsonl` seq 5839-5841).
    let left = t.xtl.min(t.xbl) - tolerance;
    let right = t.xtr.max(t.xbr) + tolerance;
    left <= p.x
        && p.x <= right
        && edges(t)
            .into_iter()
            .all(|(a, b)| cross(sub(b, a), sub(p, a)) <= tolerance * length(sub(b, a)))
}

/// Whether a walk that reached `contact` goes on into `t`, `probe` being one tolerance further on.
///
/// A plane's edge is a zero-height cell, which holds the contact and never the ground beyond it. Asking
/// it for the probe made the answer a rounding error, and a bridge met head on was a wall; the live
/// server crosses there (same recording, seq 1445-1448, 1538-1541 and 1653-1655).
fn enters(t: Trapezoid, contact: Vec2f, probe: Vec2f, tolerance: f32) -> bool {
    contains(t, if t.yt == t.yb { contact } else { probe }, tolerance)
}

/// The cell a walk starts in: the one it is known to stand on, or the one its plane has there. A point
/// on the edge between two cells is in either.
fn start_cell(context: &PathContext, source: Pos, known: Option<u32>, tolerance: f32) -> Option<u32> {
    let position = Vec2f {
        x: source.x,
        y: source.y,
    };
    let holds = |trap: &u32| {
        context.plane_of(*trap) == source.plane && contains(context.trap(*trap), position, tolerance)
    };
    known
        .filter(holds)
        .or_else(|| context.find_trapezoid(source).filter(holds))
        .or_else(|| {
            let plane = context.data.planes.get(usize::from(source.plane))?;
            plane.trapezoids.iter().map(|t| t.trap_id).find(holds)
        })
}

fn neighbours(context: &PathContext, trap: u32, edge: usize) -> Vec<u32> {
    let t = context.trap(trap);
    if edge == 0 || edge == 2 {
        let links = if edge == 0 {
            [t.top_left, t.top_right]
        } else {
            [t.bottom_left, t.bottom_right]
        };
        return links
            .into_iter()
            .filter_map(|link| context.neighbour(trap, link))
            .collect();
    }
    let plane = context.plane_of(trap);
    let id = if edge == 3 {
        t.portal_left
    } else {
        t.portal_right
    };
    let Some(portal) = context.portal(plane, usize::from(id)) else {
        return Vec::new();
    };
    let Some((other_plane, other_id)) = portal.pair else {
        return Vec::new();
    };
    let Some(pair) = context.portal(other_plane, other_id) else {
        return Vec::new();
    };
    // Directional walking follows paired surface links; the A*'s route filters do not select its plane.
    context.portal_pair_traps(&pair)
}

fn emit(points: &mut Vec<Waypoint>, source: Pos, p: Vec2f, plane: u16, trap: u32, tolerance: f32) {
    let pos = Pos {
        x: p.x,
        y: p.y,
        plane,
    };
    if points.last().is_some_and(|point| point.pos == pos) {
        return;
    }
    if points.is_empty()
        && source.plane == plane
        && (source.x - p.x).hypot(source.y - p.y) <= tolerance
    {
        return;
    }
    points.push(Waypoint { pos, trap_id: trap });
}

/// Portion of an edge lying inside a neighbouring cell, in edge parameters `[0, 1]`.
fn coverage(t: Trapezoid, a: Vec2f, b: Vec2f, tolerance: f32) -> Option<(f32, f32)> {
    let delta = sub(b, a);
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for (origin, end) in edges(t) {
        let edge = sub(end, origin);
        let value = cross(edge, sub(a, origin));
        let slope = cross(edge, delta);
        let margin = tolerance * length(edge);
        if slope == 0.0 {
            if value > margin {
                return None;
            }
        } else {
            let at = (margin - value) / slope;
            if slope > 0.0 {
                high = high.min(at);
            } else {
                low = low.max(at);
            }
            if low > high {
                return None;
            }
        }
    }
    Some((low.max(0.0), high.min(1.0)))
}

/// The cell that takes a walk on from a corner where the wall of `trap` ends: of the cells that hold the
/// corner and are linked to `trap` through one another, the one the heading goes into, else the nearest
/// not `tried` yet, whose own wall the walk then follows.
///
/// ASURA's walk ends at such a corner, because the cell past it shares only the point. The client and the
/// live server go on: `recordings/client/feature/movement/click-unwalkable.jsonl` seq 681-684, one wall
/// to its end and the next from there, with the key held.
fn around_corner(
    context: &PathContext,
    trap: u32,
    corner: Vec2f,
    probe: Vec2f,
    tried: &[u32],
    tolerance: f32,
) -> Option<u32> {
    let mut around = vec![trap];
    let mut at = 0;
    while let Some(cell) = around.get(at).copied() {
        for edge in 0..edges(context.trap(cell)).len() {
            for next in neighbours(context, cell, edge) {
                if !around.contains(&next) && contains(context.trap(next), corner, tolerance) {
                    around.push(next);
                }
            }
        }
        at += 1;
    }
    around.retain(|cell| !tried.contains(cell));
    around
        .iter()
        .copied()
        .find(|cell| enters(context.trap(*cell), corner, probe, tolerance))
        .or_else(|| around.first().copied())
}

/// The cell a point is in, edges included.
pub fn cell_at(context: &PathContext, at: Pos, settings: DirectionalSettings) -> Option<u32> {
    start_cell(context, at, None, settings.edge_tolerance)
}

/// Trace the reported offset through connected cells, emitting plane transitions and wall bends.
///
/// A blocked direction slides along the exposed wall span; it does not navigate around the wall. Work is
/// bounded by the number of cell edges, so broken adjacency cannot loop indefinitely.
pub fn walk(
    context: &PathContext,
    source: Pos,
    offset: (f32, f32),
    settings: DirectionalSettings,
) -> Option<Vec<Waypoint>> {
    walk_from(context, source, None, offset, settings)
}

/// [`walk`], from a cell already known: a point reached on a plane's edge is in the cell it was
/// crossed into.
pub fn walk_from(
    context: &PathContext,
    source: Pos,
    known: Option<u32>,
    offset: (f32, f32),
    settings: DirectionalSettings,
) -> Option<Vec<Waypoint>> {
    let tolerance = settings.edge_tolerance;
    let distance = offset.0.hypot(offset.1);
    if !distance.is_finite() || !source.x.is_finite() || !source.y.is_finite() {
        return None;
    }
    if distance == 0.0 {
        return Some(Vec::new());
    }
    let direction = Vec2f {
        x: offset.0 / distance,
        y: offset.1 / distance,
    };
    let mut remaining = distance + settings.distance_slack;
    let mut position = Vec2f {
        x: source.x,
        y: source.y,
    };
    let mut trap = start_cell(context, source, known, tolerance)?;
    let mut points = Vec::new();
    let edge_count = edges(context.trap(trap)).len();
    let work_limit = (context.data.traps_count as usize).saturating_mul(edge_count);
    // The cells already tried from the corner the walk stands on.
    let mut tried: Vec<u32> = Vec::new();
    for _ in 0..work_limit {
        let current = context.trap(trap);
        let plane = context.plane_of(trap);
        let boundaries = edges(current);
        let mut exit_distance = f32::INFINITY;
        let mut exits = Vec::new();
        for (id, (a, b)) in boundaries.iter().copied().enumerate() {
            let edge = sub(b, a);
            let outward = cross(edge, direction);
            if outward <= 0.0 {
                continue;
            }
            let distance = -cross(edge, sub(position, a)) / outward;
            if distance < -tolerance {
                continue;
            }
            let distance = distance.max(0.0);
            if distance < exit_distance - tolerance {
                exit_distance = distance;
                exits.clear();
                exits.push(id);
            } else if (distance - exit_distance).abs() <= tolerance {
                exits.push(id);
            }
        }
        if remaining <= exit_distance {
            emit(
                &mut points,
                source,
                along(position, direction, remaining),
                plane,
                trap,
                tolerance,
            );
            return Some(points);
        }
        if !exit_distance.is_finite() {
            return None;
        }
        position = along(position, direction, exit_distance);
        remaining -= exit_distance;
        let probe = along(position, direction, tolerance);
        let next = exits
            .iter()
            .flat_map(|edge| neighbours(context, trap, *edge))
            .find(|next| *next != trap && enters(context.trap(*next), position, probe, tolerance));
        if let Some(next) = next {
            let next_plane = context.plane_of(next);
            if next_plane != plane {
                emit(&mut points, source, position, next_plane, next, tolerance);
            }
            trap = next;
            continue;
        }
        // No connected cell covers the crossing. Preserve the contact, then consume only the exposed
        // part of this edge while sliding at the movement speed.
        emit(&mut points, source, position, plane, trap, tolerance);
        let wall = *exits.first()?;
        let (a, b) = boundaries[wall];
        let edge = sub(b, a);
        let edge_length = length(edge);
        if edge_length == 0.0 {
            return Some(points);
        }
        let projection = dot(edge, direction);
        if projection.abs() <= f32::EPSILON {
            return Some(points);
        }
        let parameter = (dot(sub(position, a), edge) / (edge_length * edge_length)).clamp(0.0, 1.0);
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for neighbour in neighbours(context, trap, wall) {
            if let Some((start, end)) = coverage(context.trap(neighbour), a, b, tolerance) {
                if end <= parameter {
                    low = low.max(end);
                }
                if start >= parameter {
                    high = high.min(start);
                }
            }
        }
        let endpoint = if projection > 0.0 { high } else { low };
        let target = along(a, edge, endpoint);
        let slide_delta = sub(target, position);
        let slide_distance = length(slide_delta);
        if slide_distance <= tolerance {
            // The end of this cell's wall. The cells that meet at the corner take the walk on.
            tried.push(trap);
            let Some(next) = around_corner(context, trap, position, probe, &tried, tolerance) else {
                return Some(points);
            };
            tried.push(next);
            let next_plane = context.plane_of(next);
            if next_plane != plane {
                emit(&mut points, source, position, next_plane, next, tolerance);
            }
            trap = next;
            continue;
        }
        tried.clear();
        let slide_direction = Vec2f {
            x: slide_delta.x / slide_distance,
            y: slide_delta.y / slide_distance,
        };
        if remaining <= slide_distance {
            emit(
                &mut points,
                source,
                along(position, slide_direction, remaining),
                plane,
                trap,
                tolerance,
            );
            return Some(points);
        }
        position = target;
        remaining -= slide_distance;
        emit(&mut points, source, position, plane, trap, tolerance);
        // At the corner or opening, try the requested direction again in the current cell.
    }
    None
}
