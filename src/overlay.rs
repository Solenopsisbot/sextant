use crate::{NAVIGATION_SETTINGS, goal_display, path_display, selections};
use mod_api::{ClientHost, WorldDrawContext, WorldLine, WorldRenderView};

pub(super) fn draw(host: &dyn ClientHost, view: &WorldRenderView, draw: &mut dyn WorldDrawContext) {
    let Some(settings) = NAVIGATION_SETTINGS.get() else {
        return;
    };
    let (style, water, lava) = {
        let settings = settings.lock().expect("Sextant settings poisoned");
        (
            settings.path_display,
            settings.allow_water,
            settings.allow_lava,
        )
    };
    if style.render_goal {
        goal_display::draw(host, view, draw, style);
    }
    if style.render_path || style.render_selection_boxes {
        path_display::draw(host, draw, style, water, lava);
    }
    if style.render_selection && style.selection_opacity > 0.0 {
        selections::draw(draw, style);
    }
}

pub(super) fn block_box(
    draw: &mut dyn WorldDrawContext,
    min: crate::Position,
    max: crate::Position,
    color: u32,
    width: f32,
    depth: mod_api::WorldDepth,
) {
    // The high endpoint is inclusive. Keep depth-tested edges visible on solid faces.
    let low = [min.x, min.y, min.z].map(|v| f64::from(v) - 0.002);
    let high = [max.x, max.y, max.z].map(|v| f64::from(v) + 1.002);
    wire_box(
        draw,
        &|a, b| WorldLine::new(a, b, color, width, depth),
        low,
        high,
        None,
    );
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
