//! Schedule schematic cells in vertical bands, with bounded work per game tick.
use crate::{BuildPlacement, NavigationSettings};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct BuildQueue {
    cells: Arc<[BuildPlacement]>,
    index: usize,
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
        Self {
            cells: cells.into(),
            index: 0,
            layer,
        }
    }

    pub(super) fn current(&self) -> Option<&BuildPlacement> {
        self.cells.get(self.index)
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
