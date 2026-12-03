//! Schedule schematic cells in vertical bands, with bounded work per game tick.
use crate::{BuildPlacement, NavigationSettings, Position};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct BuildQueue {
    cells: Arc<[BuildPlacement]>,
    index: usize,
    copies_started: u64,
    offset: [i64; 3],
    bounds: Option<([i32; 3], [i32; 3])>,
    layer: Option<Layer>,
}

#[derive(Clone, Debug)]
struct Layer {
    edge: i32,
    height: u32,
    first_deferred: Option<usize>,
    changed: bool,
    targeting_edit: bool,
}

impl Layer {
    fn number(&self, y: i32) -> u32 {
        self.edge.abs_diff(y) / self.height
    }
}

impl BuildQueue {
    pub(super) fn new(
        mut cells: Vec<BuildPlacement>,
        edge: Option<i32>,
        settings: &NavigationSettings,
    ) -> Self {
        let layer = edge.filter(|_| settings.build_in_layers).map(|edge| {
            let layer = Layer {
                edge,
                height: settings.layer_height,
                first_deferred: None,
                changed: false,
                targeting_edit: false,
            };
            cells.retain(|c| layer.number(c.position.y) >= settings.start_at_layer);
            // Retain the existing deterministic order within a multi-block layer.
            cells.sort_by_key(|c| layer.number(c.position.y));
            layer
        });
        let bounds = cells
            .iter()
            .map(|cell| {
                let Position { x, y, z } = cell.position;
                ([x, y, z], [x, y, z])
            })
            .reduce(|(lo, hi), (p, _)| {
                (
                    std::array::from_fn(|i| lo[i].min(p[i])),
                    std::array::from_fn(|i| hi[i].max(p[i])),
                )
            });
        Self {
            cells: cells.into(),
            index: 0,
            copies_started: 1,
            offset: [0; 3],
            bounds,
            layer,
        }
    }

    pub(super) fn current(&self) -> Option<BuildPlacement> {
        let cell = self.cells.get(self.index)?;
        // The whole translated bounding box is checked before starting a copy.
        let [x, y, z] = [cell.position.x, cell.position.y, cell.position.z].map(i64::from);
        let [dx, dy, dz] = self.offset;
        Some(BuildPlacement {
            position: Position {
                x: (x + dx) as i32,
                y: (y + dy) as i32,
                z: (z + dz) as i32,
            },
            block: cell.block.clone(),
        })
    }

    /// Share one template across copies. A caller starts at most one copy per tick,
    /// including when every block in the preceding copy was already correct.
    pub(super) fn next_copy(
        &mut self,
        settings: &NavigationSettings,
        height: Option<(i32, i32)>,
    ) -> Option<[i64; 3]> {
        if settings.build_repeat == [0; 3]
            || (settings.build_repeat_count >= 0
                && self.copies_started >= settings.build_repeat_count as u64)
        {
            return None;
        }
        let (lo, hi) = self.bounds?;
        let next: [i64; 3] =
            std::array::from_fn(|i| self.offset[i] + i64::from(settings.build_repeat[i]));
        let (bottom, top) = height.map_or(
            (i64::from(i32::MIN), i64::from(i32::MAX)),
            |(bottom, size)| (i64::from(bottom), i64::from(bottom) + i64::from(size) - 1),
        );
        let min = [-30_000_000, bottom, -30_000_000];
        let max = [29_999_999, top, 29_999_999];
        if (0..3)
            .any(|i| i64::from(lo[i]) + next[i] < min[i] || i64::from(hi[i]) + next[i] > max[i])
        {
            return None;
        }
        self.offset = next;
        self.copies_started += 1;
        self.index = 0;
        Some(next)
    }

    pub(super) fn layered(&self) -> bool {
        self.layer.is_some()
    }

    pub(super) fn target_edit(&mut self) {
        if let Some(layer) = &mut self.layer {
            layer.targeting_edit = true;
        }
    }

    /// On an unavailable cell, try its peers before retrying this layer. When a
    /// whole pass makes no changes, skip the remaining work only if requested.
    pub(super) fn advance(&mut self, deferred: bool, skip_failed: bool) {
        let index = self.index;
        self.index += 1;
        let Some(layer) = self.layer.as_mut() else {
            return;
        };
        layer.changed |= !deferred && layer.targeting_edit;
        layer.targeting_edit = false;
        if deferred {
            layer.first_deferred.get_or_insert(index);
        }
        let band = layer.number(self.cells[index].position.y);
        if self
            .cells
            .get(self.index)
            .is_some_and(|cell| layer.number(cell.position.y) == band)
        {
            return;
        }
        if let Some(again) = layer.first_deferred.take()
            && (layer.changed || !skip_failed)
        {
            self.index = again;
        }
        layer.changed = false;
    }
}

pub(super) fn extend_edge(previous: Option<i32>, y: i32, top_down: bool) -> i32 {
    previous.map_or(y, |p| if top_down { p.max(y) } else { p.min(y) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Position;

    #[test]
    fn repeated_copy_cannot_partially_cross_the_build_limit() {
        let cells = [95, 96].map(|y| BuildPlacement {
            position: Position { x: -5, y, z: 0 },
            block: "bricks".into(),
        });
        let settings = NavigationSettings {
            build_repeat: [-2, 2, 1],
            ..Default::default()
        };
        let mut queue = BuildQueue::new(cells.into(), None, &settings);
        let mut observed = Vec::new();
        loop {
            while let Some(cell) = queue.current() {
                let Position { x, y, z } = cell.position;
                observed.push((x, y, z));
                queue.advance(false, false);
            }
            if queue.next_copy(&settings, Some((0, 100))).is_none() {
                break;
            }
        }
        assert_eq!(
            observed,
            [(-5, 95, 0), (-5, 96, 0), (-7, 97, 1), (-7, 98, 1)]
        );
    }

    #[test]
    fn masked_top_down_layers_start_from_the_original_schematic_edge() {
        let cells = [-5, -4, -3, -1, 0, 1].map(|y| BuildPlacement {
            position: Position { x: 0, y, z: 0 },
            block: "stone".into(),
        });
        let settings = NavigationSettings {
            build_in_layers: true,
            layer_order: true,
            layer_height: 2,
            start_at_layer: 1,
            ..Default::default()
        };
        let mut queue = BuildQueue::new(cells.into(), Some(2), &settings);
        let mut order = Vec::new();
        while let Some(c) = queue.current() {
            order.push(c.position.y);
            queue.advance(false, false);
        }
        assert_eq!(order, [-1, 0, -3, -5, -4]);
    }
}
