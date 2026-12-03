use crate::{CLIENT_NAVIGATION, planner::Position, settings::PathDisplay};
use mod_api::{WorldDepth, WorldDrawContext, WorldLine};

pub(crate) fn draw(
    host: &dyn mod_api::ClientHost,
    draw: &mut dyn WorldDrawContext,
    settings: PathDisplay,
    water: bool,
    lava: bool,
) {
    let Some(engine) = CLIENT_NAVIGATION.get() else {
        return;
    };
    let engine = engine.lock().expect("Sextant navigation state poisoned");
    let path = engine.remaining_path();
    if settings.render_path && path.len() >= 2 {
        draw_path(draw, path, settings);
    }
    let actions = engine.remaining_actions();
    if settings.render_selection_boxes
        && !actions.is_empty()
        && let Some(level) = host.local_player().and_then(|p| p.level(host))
    {
        crate::route_actions::draw(draw, actions, settings, |p| {
            crate::observation::walk_contents(host, level, p, water, lava)
        });
    }
}

fn draw_path(draw: &mut dyn WorldDrawContext, path: &[Position], settings: PathDisplay) {
    let usage = draw.usage();
    let budget = usage.line_capacity.saturating_sub(usage.lines) as usize;
    let per_move = if settings.render_path_as_line { 1 } else { 4 };
    let limit = (budget / per_move).min(if settings.fade_path { 30 } else { usize::MAX });
    let depth = if settings.render_path_ignore_depth {
        WorldDepth::ThroughWalls
    } else {
        WorldDepth::Tested
    };
    let [red, green, blue] = settings.color_current_path;
    let width = settings.path_render_line_width_pixels;
    let line = |a, b, color| WorldLine::new(a, b, color, width, depth);
    let mut batch = [line([0.0; 3], [0.0; 3], 0); 64];
    let mut used = 0;
    for (index, pair) in path.windows(2).take(limit).enumerate() {
        let alpha = if settings.fade_path && index >= 20 {
            (255 * (30 - index) / 10) as u8
        } else {
            255
        };
        let color = u32::from_be_bytes([alpha, red, green, blue]);
        let center = |p: Position| {
            [
                f64::from(p.x) + 0.5,
                f64::from(p.y) + 0.5,
                f64::from(p.z) + 0.5,
            ]
        };
        let a = center(pair[0]);
        let b = center(pair[1]);
        batch[used] = line(a, b, color);
        if !settings.render_path_as_line {
            let above = |[x, y, z]: [f64; 3]| [x, y + 0.12, z];
            batch[used + 1] = line(b, above(b), color);
            batch[used + 2] = line(above(b), above(a), color);
            batch[used + 3] = line(above(a), a, color);
        }
        used += per_move;
        if used == batch.len() {
            if draw.lines(&batch).is_err() {
                return;
            }
            used = 0;
        }
    }
    if used > 0 {
        let _ = draw.lines(&batch[..used]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::{DrawError, WorldDrawUsage};

    struct View {
        occupied: u32,
        lines: Vec<WorldLine>,
    }

    impl WorldDrawContext for View {
        fn usage(&self) -> WorldDrawUsage {
            WorldDrawUsage::new(self.occupied + self.lines.len() as u32, 180, 0, 0, 0, 0)
        }

        fn lines(&mut self, batch: &[WorldLine]) -> Result<(), DrawError> {
            assert!(self.usage().lines + batch.len() as u32 <= 180);
            self.lines.extend_from_slice(batch);
            Ok(())
        }
    }

    #[test]
    fn faded_route_uses_remaining_steps_and_shares_the_view_budget() {
        let path: Vec<_> = (0..90).map(|x| Position { x, y: 2, z: -5 }).collect();
        let style = PathDisplay {
            fade_path: true,
            render_path_as_line: true,
            ..Default::default()
        };
        let mut view = View {
            occupied: 56,
            lines: Vec::new(),
        };
        draw_path(&mut view, &path[8..], style);
        assert_eq!(view.lines.len(), 30);
        assert_eq!(view.lines[0].from, [8.5, 2.5, -4.5]);
        assert_eq!(view.lines[19].color, 0xffff0000);
        assert_eq!(view.lines[25].color, 0x7fff0000);
        assert_eq!(view.lines[29].to, [38.5, 2.5, -4.5]);
        view.lines.clear();
        view.occupied = 113;
        draw_path(&mut view, &path, PathDisplay::default());
        // The residual three lines cannot outline another movement.
        assert_eq!(view.lines.len(), 64);
        assert!(view.lines.iter().all(|line| line.to[0] <= 16.5));
    }
}
