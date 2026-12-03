//! World edits and occupied passages on the chosen client route segment.
use crate::observation::WalkContents;
use crate::planner::{Position, Route, parkour_span};
use crate::settings::PathDisplay;
use mod_api::{WorldDepth, WorldDrawContext};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Break,
    Place,
    WalkInto,
}

impl Action {
    fn needed(self, contents: Option<WalkContents>) -> bool {
        matches!(
            (self, contents),
            (Self::Break, Some(WalkContents::Solid))
                | (Self::Place, Some(WalkContents::Air))
                | (Self::WalkInto, Some(WalkContents::PassableFluid))
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Marker {
    pub(crate) movement: usize,
    position: Position,
    action: Action,
}

// Inspect only the chosen path when planning succeeds. Ordinary air-to-air
// walking needs no extra world reads when fluid traversal is disabled.
pub(crate) fn forecast(
    route: &Route,
    fluids: bool,
    observe: impl Fn(Position) -> Option<WalkContents>,
) -> Vec<Marker> {
    let mut markers = Vec::new();
    for (movement, edge) in route.positions.windows(2).enumerate() {
        let (from, to) = (edge[0], edge[1]);
        let start = markers.len();
        let mut add = |position, action| {
            let marker = Marker {
                movement,
                position,
                action,
            };
            if !markers[start..].contains(&marker) {
                markers.push(marker);
            }
        };
        if route.bridges.contains(&to)
            && let Some(floor) = to.offset(0, -1, 0)
        {
            add(floor, Action::Place);
        }
        if route
            .shafts
            .get(&from)
            .is_some_and(|shaft| shaft.landing == to)
            && let Some(floor) = from.offset(0, -1, 0)
        {
            add(floor, Action::Break);
        }

        let excavate = route.excavation_costs.contains_key(&to);
        if !excavate && !fluids {
            continue;
        }
        let mut body = |feet: Position, may_break| {
            for position in [Some(feet), feet.offset(0, 1, 0)].into_iter().flatten() {
                match observe(position) {
                    Some(WalkContents::Solid) if may_break => add(position, Action::Break),
                    Some(WalkContents::PassableFluid) => add(position, Action::WalkInto),
                    _ => {}
                }
            }
        };
        body(to, excavate);
        if !fluids {
            continue;
        }
        if from.x != to.x && from.z != to.z {
            let y = from.y.max(to.y);
            body(
                Position {
                    x: to.x,
                    y,
                    z: from.z,
                },
                false,
            );
            body(
                Position {
                    x: from.x,
                    y,
                    z: to.z,
                },
                false,
            );
            if from.y != to.y {
                let lower = if from.y < to.y { from } else { to };
                body(Position { y, ..lower }, false);
            }
        } else if let Some(span) = parkour_span(from, to) {
            let dx = (to.x - from.x).signum();
            let dz = (to.z - from.z).signum();
            for n in 1..span as i32 {
                if let Some(crossing) = from.offset(dx * n, 1, dz * n) {
                    body(crossing, false);
                }
            }
        } else if to.y < from.y {
            // A falling player passes through the column above its landing.
            for y in to.y.saturating_add(1)..=from.y {
                body(Position { y, ..to }, false);
            }
        }
    }
    markers
}

pub(crate) fn draw(
    draw: &mut dyn WorldDrawContext,
    markers: &[Marker],
    style: PathDisplay,
    observe: impl Fn(Position) -> Option<WalkContents>,
) {
    let usage = draw.usage();
    let boxes = usage.line_capacity.saturating_sub(usage.lines) / 12;
    let depth = if style.render_selection_boxes_ignore_depth {
        WorldDepth::ThroughWalls
    } else {
        WorldDepth::Tested
    };
    for m in markers
        .iter()
        .filter(|m| m.action.needed(observe(m.position)))
        .take(boxes as usize)
    {
        let [r, g, b] = match m.action {
            Action::Break => style.color_blocks_to_break,
            Action::Place => style.color_blocks_to_place,
            Action::WalkInto => style.color_blocks_to_walk_into,
        };
        crate::overlay::block_box(
            draw,
            m.position,
            m.position,
            u32::from_be_bytes([255, r, g, b]),
            style.path_render_line_width_pixels,
            depth,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::Shaft;

    #[test]
    fn vertical_route_marks_the_dug_support_and_pillar_base() {
        let top = Position { x: 0, y: 8, z: 0 };
        let landing = Position { x: 0, y: 5, z: 0 };
        let side = Position { x: 1, ..landing };
        let raised = Position { y: 6, ..side };
        let route = Route {
            positions: vec![top, landing, side, raised],
            remaining_cost: vec![5000, 2000, 1000, 0],
            shafts: [(top, Shaft { landing, cost: 8 })].into(),
            bridges: [raised].into(),
            excavation_costs: Default::default(),
            actions: Vec::new(),
        };
        assert_eq!(
            forecast(&route, false, |_| panic!(
                "dry vertical moves need no body scan"
            )),
            [
                Marker {
                    movement: 0,
                    position: Position { y: 7, ..top },
                    action: Action::Break
                },
                Marker {
                    movement: 2,
                    position: side,
                    action: Action::Place
                }
            ]
        );
    }
}
