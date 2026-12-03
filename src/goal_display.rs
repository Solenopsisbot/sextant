use crate::planner::{Coordinates, Goal};
use crate::{CLIENT_PLAYER_STATE, live_settings};
use mod_api::{
    ClientHost, Identifier, PipelineBlend, PipelineQuad, PipelineTexture,
    RegisterRenderPipelinesEvent, RenderPipeline, WorldDepth, WorldDrawContext, WorldLine,
    WorldRenderView,
};
use std::sync::LazyLock;

static BEAM_IDS: LazyLock<[Identifier; 2]> = LazyLock::new(|| {
    ["sextant:goal_beam", "sextant:goal_beam_through"].map(|s| Identifier::parse(s).unwrap())
});

static BEAMS: std::sync::Mutex<[Option<mod_api::RenderPipelineRef>; 2]> =
    std::sync::Mutex::new([None; 2]);

pub(crate) fn resolve_beams(assets: &dyn mod_api::RenderAssets) {
    *BEAMS.lock().expect("Sextant beam handles poisoned") =
        std::array::from_fn(|i| assets.render_pipeline(&BEAM_IDS[i]).ok());
}

pub(crate) fn register_beam(event: &mut RegisterRenderPipelinesEvent<'_>) {
    let sprite = Identifier::parse("sextant:block/goal_beam").unwrap();
    for (id, depth) in BEAM_IDS
        .iter()
        .zip([WorldDepth::Tested, WorldDepth::ThroughWalls])
    {
        event.register(
            RenderPipeline::new(
                id.clone(),
                BEAM_IDS[0].clone(),
                PipelineBlend::Translucent,
                depth,
            )
            .textured(PipelineTexture::Sprite(sprite.clone()))
            .optional(),
        );
    }
}

pub(crate) fn draw(host: &dyn ClientHost, view: &WorldRenderView, draw: &mut dyn WorldDrawContext) {
    let Some(state) = CLIENT_PLAYER_STATE.get() else {
        return;
    };
    let Some(goal) = state
        .lock()
        .expect("Sextant client player state poisoned")
        .goal
    else {
        return;
    };
    let style = live_settings().path_display;
    if !style.render_goal {
        return;
    }
    let (coords, [r, g, b]) = match goal {
        Goal::Toward(coords) => (coords, style.color_goal_box),
        Goal::Away { away_from } => (away_from, style.color_inverted_goal_box),
    };
    let color = u32::from_be_bytes([255, r, g, b]);
    let depth = if style.render_goal_ignore_depth {
        WorldDepth::ThroughWalls
    } else {
        WorldDepth::Tested
    };
    let line =
        |from, to| WorldLine::new(from, to, color, style.goal_render_line_width_pixels, depth);
    let time = if style.render_goal_animated {
        view.game_time.rem_euclid(80) as f64 + f64::from(view.partial_tick)
    } else {
        0.0
    };
    let pulse = style
        .render_goal_animated
        .then(|| (time * std::f64::consts::TAU / 40.0).cos());
    let [cx, _, cz] = view.camera;
    match coords {
        Coordinates::Position(p) => {
            let (x, y, z) = (f64::from(p.x), f64::from(p.y), f64::from(p.z));
            wire_box(draw, &line, [x, y, z], [x + 1.0, y + 2.0, z + 1.0], pulse);
        }
        Coordinates::Height { y } => {
            let half = style.y_level_box_size / 2.0;
            let y = f64::from(y);
            wire_box(
                draw,
                &line,
                [cx - half, y, cz - half],
                [cx + half, y + 1.0, cz + half],
                pulse,
            );
        }
        Coordinates::Column { x, z } | Coordinates::PreferredColumn { x, z, .. } => {
            let Some((bottom, height)) = host
                .local_player()
                .and_then(|p| p.level(host))
                .and_then(|l| l.height(host))
            else {
                return;
            };
            let (x, z) = (f64::from(x), f64::from(z));
            let low = f64::from(bottom);
            let high = low + f64::from(height);
            let beam_drawn = style.render_goal_xz_beacon
                && BEAMS.lock().expect("Sextant beam handles poisoned")
                    [usize::from(style.render_goal_ignore_depth)]
                .is_some_and(|pipeline| {
                    draw.pipeline_quads(pipeline, &beam(x + 0.5, z + 0.5, low, high, time, color))
                        .is_ok()
                });
            if !beam_drawn {
                wire_box(draw, &line, [x, low, z], [x + 1.0, high, z + 1.0], None);
            }
            if let Coordinates::PreferredColumn { preferred_y, .. } = coords {
                let y = f64::from(preferred_y);
                wire_box(draw, &line, [x, y, z], [x + 1.0, y + 2.0, z + 1.0], pulse);
            }
        }
        Coordinates::Axis { axis_height } => {
            let y = f64::from(axis_height) + 0.5;
            let radius = f64::from(host.graphics_options().render_distance) * 16.0;
            let x = cx - 0.5;
            let z = cz - 0.5;
            let diag = (x + z) / 2.0;
            let anti = (x - z) / 2.0;
            let segment = |x, z, dx, dz| {
                line(
                    [x + 0.5 - dx, y, z + 0.5 - dz],
                    [x + 0.5 + dx, y, z + 0.5 + dz],
                )
            };
            let _ = draw.lines(&[
                segment(x, 0.0, radius, 0.0),
                segment(0.0, z, 0.0, radius),
                segment(diag, diag, radius, radius),
                segment(anti, -anti, radius, -radius),
            ]);
        }
    }
}

// Four fixed corner posts. The two horizontal rings bound a static box or
// move in opposite directions inside it as the world clock advances.
fn wire_box(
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

fn beam(x: f64, z: f64, low: f64, high: f64, time: f64, color: u32) -> [PipelineQuad; 8] {
    // Vanilla's rotating 0.2-block core, stationary 0.25-block glow, and scrolling texture.
    let angle = (time * 2.25 - 45.0).to_radians();
    let offset = ((-time * 0.2) - (-time * 0.1).floor()).rem_euclid(1.0) as f32 - 1.0;
    std::array::from_fn(|i| {
        let core = i < 4;
        let corner = |j: usize| {
            if core {
                let a = angle + (j % 4) as f64 * std::f64::consts::FRAC_PI_2;
                [x + 0.2 * a.sin(), z + 0.2 * a.cos()]
            } else {
                let [dx, dz] = [[-0.25, -0.25], [0.25, -0.25], [0.25, 0.25], [-0.25, 0.25]][j % 4];
                [x + dx, z + dz]
            }
        };
        let [ax, az] = corner(i);
        let [bx, bz] = corner(i + 1);
        let end = offset + (high - low) as f32 * if core { 2.5 } else { 1.0 };
        PipelineQuad::new(
            [[ax, high, az], [ax, low, az], [bx, low, bz], [bx, high, bz]],
            [[0.0, end], [0.0, offset], [1.0, offset], [1.0, end]],
            if core {
                color
            } else {
                (color & 0xffffff) | 0x20000000
            },
        )
    })
}
