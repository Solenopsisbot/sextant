use crate::{NAVIGATION_SETTINGS, goal_display, path_display, selections};
use mod_api::{ClientHost, WorldDrawContext, WorldLine, WorldRenderView};

pub(super) fn draw(host: &dyn ClientHost, view: &WorldRenderView, draw: &mut dyn WorldDrawContext) {
    let Some(settings) = NAVIGATION_SETTINGS.get() else {
        return;
    };
    let style = settings
        .lock()
        .expect("Sextant settings poisoned")
        .path_display;
    if style.render_goal {
        goal_display::draw(host, view, draw, style);
    }
    if style.render_path {
        path_display::draw(draw, style);
    }
    if style.render_selection && style.selection_opacity > 0.0 {
        selections::draw(draw, style);
    }
}

// Four fixed corner posts. The two horizontal rings bound a static box or
// move in opposite directions inside it as the world clock advances.
pub(super) fn wire_box(
    draw: &mut dyn WorldDrawContext,
    line: &impl Fn([f64; 3], [f64; 3]) -> WorldLine,
    [x0, y0, z0]: [f64; 3],
    [x1, y1, z1]: [f64; 3],
    pulse: Option<f64>,
) {
    let corners = [[x0, z0], [x1, z0], [x1, z1], [x0, z1]];
    let inset = pulse.map_or(0.0, |phase| (1.0 + phase) * 0.25 * (y1 - y0));
    let lines: [_; 12] = std::array::from_fn(|i| {
        let [x, z] = corners[i % 4];
        let [nx, nz] = corners[(i + 1) % 4];
        match i / 4 {
            0 => line([x, y0, z], [x, y1, z]),
            1 => line([x, y0 + inset, z], [nx, y0 + inset, nz]),
            _ => line([x, y1 - inset, z], [nx, y1 - inset, nz]),
        }
    });
    let _ = draw.lines(&lines);
}
