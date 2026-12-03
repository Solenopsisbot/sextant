//! Ordered cuboids, including the separate first corner of an unfinished selection.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use crate::{Position, selection_volume};

#[derive(Clone, Default)]
struct Selections {
    pending: Option<Position>,
    regions: Arc<Vec<Region>>,
}

static SCOPES: LazyLock<Mutex<HashMap<Option<u128>, Selections>>> = LazyLock::new(Mutex::default);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Region {
    first: Position,
    second: Position,
}

impl Region {
    pub(super) fn new(first: Position, second: Position) -> Self {
        Self { first, second }
    }

    pub(super) fn bounds(self) -> (Position, Position) {
        let a = self.first;
        let b = self.second;
        (
            Position {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                z: a.z.min(b.z),
            },
            Position {
                x: a.x.max(b.x),
                y: a.y.max(b.y),
                z: a.z.max(b.z),
            },
        )
    }

    pub(super) fn contains(self, position: Position) -> bool {
        let (min, max) = self.bounds();
        (min.x..=max.x).contains(&position.x)
            && (min.y..=max.y).contains(&position.y)
            && (min.z..=max.z).contains(&position.z)
    }

    fn transform(&mut self, operation: &str, direction: [i32; 3], blocks: i32) {
        let (first, second, sign) = match direction {
            [d, 0, 0] => (&mut self.first.x, &mut self.second.x, d),
            [0, d, 0] => (&mut self.first.y, &mut self.second.y, d),
            [0, 0, d] => (&mut self.first.z, &mut self.second.z, d),
            _ => return,
        };
        let (low, high) = if *first <= *second {
            (first, second)
        } else {
            (second, first)
        };
        let delta = sign * blocks;
        match operation {
            "shift" => {
                if let (Some(a), Some(b)) = (low.checked_add(delta), high.checked_add(delta)) {
                    *low = a;
                    *high = b;
                }
            }
            "expand" | "contract" => {
                let move_high = (operation == "expand") == (sign > 0);
                let (edge, other) = if move_high {
                    (high, *low)
                } else {
                    (low, *high)
                };
                if let Some(next) = edge.checked_add(delta)
                    && (if move_high {
                        next >= other
                    } else {
                        next <= other
                    })
                {
                    *edge = next;
                }
            }
            _ => {}
        }
    }
}

/// Snapshot the client selection so submitting a frame never holds the edit lock.
pub(super) fn draw(draw: &mut dyn mod_api::WorldDrawContext, style: crate::settings::PathDisplay) {
    let selection = SCOPES
        .lock()
        .expect("Sextant selection state poisoned")
        .get(&None)
        .cloned();
    let Some(selection) = selection else { return };
    let corners = style.render_selection_corners;
    let pending = selection.pending.filter(|_| corners);
    let usage = draw.usage();
    // Each wire box submits twelve lines. Give the pending corner and newest cuboids priority.
    let boxes = (usage.line_capacity.saturating_sub(usage.lines) / 12) as usize;
    if boxes == 0 {
        return;
    }
    let mut available = boxes - usize::from(pending.is_some());
    let alpha = (style.selection_opacity * 255.0).round() as u8;
    let depth = if style.render_selection_ignore_depth {
        mod_api::WorldDepth::ThroughWalls
    } else {
        mod_api::WorldDepth::Tested
    };
    let mut outline = |min: Position, max: Position, [r, g, b]: [u8; 3]| {
        let color = u32::from_be_bytes([alpha, r, g, b]);
        let line = |a, b| mod_api::WorldLine::new(a, b, color, style.selection_line_width, depth);
        // The high endpoint is inclusive. Expand slightly so a depth-tested face on stone stays visible.
        let low = [min.x, min.y, min.z].map(|v| f64::from(v) - 0.002);
        let high = [max.x, max.y, max.z].map(|v| f64::from(v) + 1.002);
        crate::overlay::wire_box(draw, &line, low, high, None);
    };
    for region in selection.regions.iter().rev() {
        if available == 0 {
            break;
        }
        let (min, max) = region.bounds();
        outline(min, max, style.color_selection);
        available -= 1;
        if corners && available >= 2 {
            outline(region.first, region.first, style.color_selection_pos1);
            outline(region.second, region.second, style.color_selection_pos2);
            available -= 2;
        }
    }
    if let Some(pos) = pending {
        outline(pos, pos, style.color_selection_pos1);
    }
}

pub(super) fn regions(scope: Option<u128>) -> Vec<Region> {
    SCOPES
        .lock()
        .expect("Sextant selection state poisoned")
        .get(&scope)
        .map(|s| s.regions.as_ref().clone())
        .unwrap_or_default()
}

pub(super) fn clear(scope: Option<u128>) {
    SCOPES
        .lock()
        .expect("Sextant selection state poisoned")
        .remove(&scope);
}

pub(super) fn corner(scope: Option<u128>, first: bool, pos: Position) {
    let mut scopes = SCOPES.lock().expect("Sextant selection state poisoned");
    let selections = scopes.entry(scope).or_default();
    if first {
        selections.pending = Some(pos);
    } else if let Some(first) = selections.pending.take() {
        Arc::make_mut(&mut selections.regions).push(Region::new(first, pos));
    }
}

pub(super) fn undo(scope: Option<u128>) {
    let mut scopes = SCOPES.lock().expect("Sextant selection state poisoned");
    if let Some(s) = scopes.get_mut(&scope)
        && s.pending.take().is_none()
    {
        s.pending = Arc::make_mut(&mut s.regions).pop().map(|r| r.first);
    }
}

pub(super) fn transform(
    scope: Option<u128>,
    operation: &str,
    target: &str,
    direction: [i32; 3],
    blocks: i32,
) {
    let mut scopes = SCOPES.lock().expect("Sextant selection state poisoned");
    let Some(s) = scopes.get_mut(&scope) else {
        return;
    };
    let regions = Arc::make_mut(&mut s.regions);
    match target {
        "all" | "a" => {
            for region in regions {
                region.transform(operation, direction, blocks);
            }
        }
        "oldest" | "o" => {
            if let Some(region) = regions.first_mut() {
                region.transform(operation, direction, blocks);
            }
        }
        "newest" | "n" => {
            if let Some(region) = regions.last_mut() {
                region.transform(operation, direction, blocks);
            }
        }
        _ => {}
    }
}

/// Merge only selected cells. Gaps between regions cost no memory and overlaps count once.
pub(super) fn positions(regions: &[Region], mode: &str, axis: &str) -> Option<Vec<Position>> {
    let mut unique = HashSet::new();
    for region in regions {
        let (min, max) = region.bounds();
        selection_volume(min, max)?;
        let center = |a, b| (f64::from(a) + f64::from(b)) * 0.5;
        let radius = |a, b| (f64::from(b) - f64::from(a) + 1.0) * 0.5;
        let mid = [
            center(min.x, max.x),
            center(min.y, max.y),
            center(min.z, max.z),
        ];
        let radii = [
            radius(min.x, max.x),
            radius(min.y, max.y),
            radius(min.z, max.z),
        ];
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                for x in min.x..=max.x {
                    let wall = x == min.x || x == max.x || z == min.z || z == max.z;
                    let include = match mode {
                        "set" => true,
                        "walls" => wall,
                        "shell" => wall || y == min.y || y == max.y,
                        "sphere" | "hsphere" | "cylinder" | "hcylinder" => {
                            let [dx, dy, dz] = std::array::from_fn(|i| {
                                ((f64::from([x, y, z][i]) - mid[i]) / radii[i]).powi(2)
                            });
                            let distance = match mode {
                                "sphere" | "hsphere" => dx + dy + dz,
                                _ if axis.eq_ignore_ascii_case("x") => dy + dz,
                                _ if axis.eq_ignore_ascii_case("y") => dx + dz,
                                _ if axis.eq_ignore_ascii_case("z") => dx + dy,
                                _ => return None,
                            };
                            distance <= 1.0 && (!mode.starts_with('h') || distance >= 0.55)
                        }
                        _ => return None,
                    };
                    if include {
                        unique.insert(Position { x, y, z });
                        if unique.len() > crate::MAX_SELECTION_BUILD_BLOCKS as usize {
                            return None;
                        }
                    }
                }
            }
        }
    }
    let mut positions: Vec<_> = unique.into_iter().collect();
    positions.sort_unstable_by_key(|p| (p.y, p.z, p.x));
    Some(positions)
}

/// Walk one snapshot without expanding a distant or very large cuboid into a list.
#[derive(Clone, Debug)]
pub(super) struct Scan {
    regions: std::sync::Arc<[Region]>,
    index: usize,
    next: Option<Position>,
}

impl Scan {
    pub(super) fn new(regions: Vec<Region>) -> Self {
        Self {
            regions: regions.into(),
            index: 0,
            next: None,
        }
    }

    pub(super) fn next_matching(
        &mut self,
        mut matches: impl FnMut(Position) -> bool,
    ) -> (Option<Position>, bool) {
        for _ in 0..256 {
            let Some(region) = self.regions.get(self.index) else {
                self.index = 0;
                return (None, true);
            };
            let (min, max) = region.bounds();
            let pos = self.next.unwrap_or(min);
            self.next = if pos.z < max.z {
                Some(Position {
                    z: pos.z + 1,
                    ..pos
                })
            } else if pos.y < max.y {
                Some(Position {
                    y: pos.y + 1,
                    z: min.z,
                    ..pos
                })
            } else if pos.x < max.x {
                Some(Position {
                    x: pos.x + 1,
                    ..min
                })
            } else {
                self.index += 1;
                None
            };
            if matches(pos) {
                return (Some(pos), false);
            }
        }
        (None, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_scan_resumes_across_a_long_region_and_jumps_over_the_gap() {
        let point = |z| Position { x: 3, y: 5, z };
        let last = point(i32::MAX);
        let mut scan = Scan::new(vec![
            Region::new(point(i32::MIN + 300), point(i32::MIN)),
            Region::new(last, last),
        ]);
        assert_eq!(scan.next_matching(|p| p == last), (None, false));
        let mut seen = Vec::new();
        assert_eq!(
            scan.next_matching(|p| {
                seen.push(p);
                p == last
            }),
            (Some(last), false)
        );
        assert_eq!(seen.first(), Some(&point(i32::MIN + 256)));
        assert_eq!(seen.len(), 46);
        assert_eq!(scan.next_matching(|_| true), (None, true));
        assert_eq!(scan.next_matching(|_| true), (Some(point(i32::MIN)), false));
    }
}
