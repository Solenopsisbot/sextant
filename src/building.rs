//! Find a place to stand and a support face for vanilla block placement.
use crate::observation::{self, WalkTerrain};
use crate::placement_aim::PlacementAim;
use crate::planner::Tile;
use crate::{NavigationSettings, Position};
use mod_api::prelude::BlockStatesHost;
use mod_api::{
    BlockFace, BlockState, ClientHost, CrosshairTarget, Host, HostBlockStates, LevelRef, PlayerRef,
};

/// Re-evaluated on arrival because either settings or terrain can change en route.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CellAction {
    Skip,
    Denied,
    Edit { from: Position, edit: Edit },
    Jump { from: Position },
    Unloaded,
    Wait,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Edit {
    Break,
    Place(BlockState),
}

#[derive(Clone, Copy)]
pub(super) enum Supply {
    Client(PlayerRef),
    Server(PlayerRef),
}

impl Supply {
    fn available(self, host: &dyn Host, state: BlockState, settings: &NavigationSettings) -> bool {
        let (player, limit) = match self {
            Self::Server(player) if player.is_creative(host) == Some(true) => {
                return BlockStatesHost::block_item(host, state.block())
                    .and_then(|item| item.id(host))
                    .is_some_and(|id| id != "minecraft:air");
            }
            Self::Server(player) => (player, u32::MAX),
            Self::Client(player) => (player, if settings.allow_inventory { 36 } else { 9 }),
        };
        material_slot(host, player, state, limit).is_some()
    }
}

pub(super) fn material_slot(
    host: &dyn Host,
    player: PlayerRef,
    state: BlockState,
    limit: u32,
) -> Option<u32> {
    let item = BlockStatesHost::block_item(host, state.block())?;
    player.with_inventory(host, |inv| {
        inv.iter()
            .find_map(|(slot, stack)| (slot < limit && stack.item() == item).then_some(slot))
    })?
}

fn substitute_state(host: &dyn Host, block: &str, template: &str) -> Option<BlockState> {
    let mut state = BlockStatesHost::block_state_id(host, block)?;
    if let Some((_, properties)) = template.split_once('[') {
        let metadata = host.block_states();
        for property in properties.trim_end_matches(']').split(',') {
            let (name, value) = property.split_once('=')?;
            if let Ok(updated) = state.with(&metadata, name, value) {
                state = updated;
            }
        }
    }
    Some(state)
}

// A name can describe several distinct Minecraft properties, such as horizontal
// facing and six-way facing. Match the serialized domain as well as the name.
fn orientation_property(name: &str, values: &[String]) -> bool {
    let domain: &[&str] = match name {
        "axis" => &["x", "y", "z"],
        "facing" => &["north", "south", "east", "west"],
        "half" => &["top", "bottom"],
        "shape" => &[
            "straight",
            "inner_left",
            "inner_right",
            "outer_left",
            "outer_right",
        ],
        "open" | "up" | "north" | "east" | "south" | "west" => &["true", "false"],
        _ => return false,
    };
    values.len() == domain.len() && values.iter().all(|value| domain.contains(&value.as_str()))
}

pub(crate) fn ignores_property(
    settings: &NavigationSettings,
    property: mod_api::StateProperty<'_>,
) -> bool {
    settings
        .build_ignore_properties
        .iter()
        .any(|name| name == property.name)
        || (settings.build_ignore_direction && orientation_property(property.name, property.values))
}

fn matches_state(
    host: &dyn Host,
    actual: BlockState,
    wanted: BlockState,
    settings: &NavigationSettings,
) -> bool {
    if actual == wanted {
        return true;
    }
    if actual.block() != wanted.block()
        || (!settings.build_ignore_direction && settings.build_ignore_properties.is_empty())
    {
        return false;
    }
    let metadata = host.block_states();
    metadata
        .definition(actual.block())
        .is_some_and(|definition| {
            definition.iter().all(|property| {
                ignores_property(settings, property)
                    || actual
                        .property(&metadata, property.name)
                        .ok()
                        .flatten()
                        .is_some_and(|value| {
                            wanted.property(&metadata, property.name).ok().flatten() == Some(value)
                        })
            })
        })
}

pub(super) fn cell_action(
    host: &dyn Host,
    level: LevelRef,
    placement: &super::BuildPlacement,
    settings: &NavigationSettings,
    supply: Supply,
    replacement: Option<&crate::replacement::Replacement>,
) -> CellAction {
    let (Supply::Client(player) | Supply::Server(player)) = supply;
    let Some(current) = player.entity().position(host) else {
        return CellAction::Wait;
    };
    assess(
        host,
        level,
        placement,
        settings,
        supply,
        replacement,
        |edit| {
            stance(
                host,
                level,
                current,
                placement.position,
                settings,
                edit,
                supply,
            )
        },
    )
}

fn assess(
    host: &dyn Host,
    level: LevelRef,
    placement: &super::BuildPlacement,
    settings: &NavigationSettings,
    supply: Supply,
    replacement: Option<&crate::replacement::Replacement>,
    reachable: impl Fn(Edit) -> Option<CellAction>,
) -> CellAction {
    let wanted = placement
        .block
        .split('[')
        .next()
        .unwrap_or(&placement.block);
    if settings.build_skip_blocks.contains(wanted) {
        return CellAction::Skip;
    }
    let Position { x, y, z } = placement.position;
    let Some(actual) = level.block_state(host, [x, y, z]) else {
        return CellAction::Unloaded;
    };
    let Some(existing) = actual.block().id(host) else {
        return CellAction::Unloaded;
    };
    let empty = observation::is_air_id(existing);
    if replacement.is_some_and(|filter| !filter.accepts(host, placement.position, actual, empty)) {
        return CellAction::Skip;
    }
    if (settings.build_ignore_existing && !empty)
        || (settings.ok_if_water && existing == "minecraft:water")
    {
        return CellAction::Skip;
    }
    let substitutions = settings.build_substitutes.choices(wanted);
    let to_air = settings.ok_if_air.contains(wanted);
    if !to_air
        && settings
            .build_valid_substitutes
            .choices(wanted)
            .iter()
            .any(|block| observation::block_key(existing) == block)
    {
        return CellAction::Skip;
    }
    if to_air || (substitutions.is_empty() && observation::is_air_id(wanted)) {
        if empty || (!to_air && settings.build_ignore_blocks.contains(existing)) {
            return CellAction::Skip;
        }
        if !settings.can_break(existing) {
            return CellAction::Denied;
        }
        return reachable(Edit::Break).unwrap_or(CellAction::Wait);
    }
    let replaceable = empty || host.block_states().replaceable(actual) == Some(true);
    let prepare = |state| {
        if !settings.allow_place || (!empty && !settings.can_break(existing)) {
            return Some(CellAction::Denied);
        }
        if !supply.available(host, state, settings) {
            return None;
        }
        reachable(if replaceable {
            Edit::Place(state)
        } else {
            Edit::Break
        })
    };
    if substitutions.is_empty() {
        let Some(state) = BlockStatesHost::block_state_id(host, &placement.block) else {
            return CellAction::Denied;
        };
        if matches_state(host, actual, state, settings) {
            return CellAction::Skip;
        }
        return prepare(state).unwrap_or(CellAction::Wait);
    }
    let mut next = None;
    for block in substitutions {
        let Some(state) = substitute_state(host, block, &placement.block) else {
            continue;
        };
        if matches_state(host, actual, state, settings) {
            return CellAction::Skip;
        }
        if next.is_none() {
            next = prepare(state);
        }
    }
    next.unwrap_or(CellAction::Wait)
}

struct Support {
    block: [i32; 3],
    normal: [i32; 3],
    point: [f64; 3],
}

// Use a small patch of visible surface. A ray that only grazes a neighboring
// block can change targets when its direction is converted to yaw and pitch.
fn visible_point(
    eye: [f64; 3],
    center: [f64; 3],
    u: usize,
    v: usize,
    visible: impl Fn([f64; 3]) -> bool,
) -> Option<[f64; 3]> {
    let margin = 1.0 / 64.0;
    for (du, dv) in [
        (0.0, 0.0),
        (0.25, -0.25),
        (-0.25, 0.25),
        (0.25, 0.25),
        (-0.25, -0.25),
    ] {
        let mut point = center;
        point[u] += du;
        point[v] += dv;
        if (0..3).map(|i| (eye[i] - point[i]).powi(2)).sum::<f64>() > 4.5_f64.powi(2)
            || !visible(point)
        {
            continue;
        }
        if [
            (-margin, -margin),
            (margin, -margin),
            (-margin, margin),
            (margin, margin),
        ]
        .into_iter()
        .all(|(a, b)| {
            let mut sample = point;
            sample[u] += a;
            sample[v] += b;
            visible(sample)
        }) {
            return Some(point);
        }
    }
    None
}

pub(super) fn break_point(
    host: &dyn Host,
    level: LevelRef,
    eye: [f64; 3],
    target: Position,
) -> Option<[f64; 3]> {
    let block = [target.x, target.y, target.z];
    let center = block.map(|i| f64::from(i) + 0.5);
    let delta: [f64; 3] = std::array::from_fn(|i| (center[i] - eye[i]).abs());
    let (u, v) = if delta[0] >= delta[1] && delta[0] >= delta[2] {
        (1, 2)
    } else if delta[1] >= delta[2] {
        (0, 2)
    } else {
        (0, 1)
    };
    visible_point(eye, center, u, v, |point| {
        level
            .clip(
                host,
                eye,
                point,
                mod_api::ClipBlock::Outline,
                mod_api::ClipFluid::None,
            )
            .is_some_and(|hit| !hit.miss && hit.block == block)
    })
}

fn support(
    host: &dyn Host,
    level: LevelRef,
    eye: [f64; 3],
    target: Position,
    aim: &PlacementAim,
) -> Option<Support> {
    for (normal, face) in [
        ([0, 1, 0], BlockFace::Up),
        ([1, 0, 0], BlockFace::East),
        ([-1, 0, 0], BlockFace::West),
        ([0, 0, 1], BlockFace::South),
        ([0, 0, -1], BlockFace::North),
        ([0, -1, 0], BlockFace::Down),
    ] {
        if !aim.allows_face(normal) {
            continue;
        }
        let Some(anchor) = target.offset(-normal[0], -normal[1], -normal[2]) else {
            continue;
        };
        let block = [anchor.x, anchor.y, anchor.z];
        let Some(support_state) = level.block_state(host, block) else {
            continue;
        };
        if support_state
            .block()
            .id(host)
            .is_none_or(observation::is_air_id)
        {
            continue;
        }
        let center: [f64; 3] =
            std::array::from_fn(|i| f64::from(block[i]) + 0.5 + f64::from(normal[i]) * 0.499);
        let (u, v) = match normal {
            [0, _, 0] => (0, 2),
            [0, 0, _] => (0, 1),
            _ => (1, 2),
        };
        let visible = |point| {
            level
                .clip(
                    host,
                    eye,
                    point,
                    mod_api::ClipBlock::Outline,
                    mod_api::ClipFluid::None,
                )
                .is_some_and(|hit| {
                    !hit.miss
                        && hit.block == block
                        && hit.face == face
                        && aim.allows_hit(eye, target, normal, hit.location)
                })
        };
        if let Some(point) = visible_point(eye, center, u, v, visible) {
            return Some(Support {
                block,
                normal,
                point,
            });
        }
    }
    None
}

// Check the space swept above a standing player's head before considering an
// elevated ray. The predicted ray only selects a takeoff position.
fn jump_face(
    host: &dyn Host,
    level: LevelRef,
    feet: [f64; 3],
    eye: [f64; 3],
    target: Position,
    aim: &PlacementAim,
) -> bool {
    let [x, y, z] = feet;
    if f64::from(target.y) <= eye[1] || player_overlaps_column(x, z, target) {
        return false;
    }
    let raised = [eye[0], eye[1] + 1.0, eye[2]];
    level.has_collisions(host, [x - 0.3, y + 1.8, z - 0.3, x + 0.3, y + 2.8, z + 0.3])
        == Some(false)
        && support(host, level, raised, target, aim).is_some()
}

fn player_overlaps_column(x: f64, z: f64, target: Position) -> bool {
    (x - (f64::from(target.x) + 0.5)).abs() < 0.8 && (z - (f64::from(target.z) + 0.5)).abs() < 0.8
}

fn stance(
    host: &dyn Host,
    level: LevelRef,
    feet: [f64; 3],
    target: Position,
    settings: &NavigationSettings,
    edit: Edit,
    supply: Supply,
) -> Option<CellAction> {
    let (Supply::Client(player) | Supply::Server(player)) = supply;
    let current = super::block_position(feet);
    let aim = match edit {
        Edit::Place(state) => Some(PlacementAim::new(
            host,
            state,
            settings,
            matches!(supply, Supply::Client(_)),
        )),
        Edit::Break => None,
    };
    let terrain = WalkTerrain::new(host, level, settings, None);
    let viable = |pos: Position| -> Option<CellAction> {
        if pos.x == target.x
            && pos.z == target.z
            && (pos.y == target.y || pos.y.checked_add(1) == Some(target.y))
        {
            return None;
        }
        if terrain.tile(pos) != Tile::Open {
            return None;
        }
        let center = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        ];
        let feet = if pos == current { feet } else { center };
        let center_eye = [center[0], center[1] + 1.62, center[2]];
        // Client clicks must line up with the player's actual crosshair. Ground
        // stances for server edits and breaking retain their centered sight line.
        let eye = if pos == current && aim.is_some() && matches!(supply, Supply::Client(_)) {
            player.entity().eye_position(host).unwrap_or(center_eye)
        } else {
            center_eye
        };
        let normal = match &aim {
            Some(aim) => support(host, level, eye, target, aim).is_some(),
            None => {
                (pos.x != target.x || pos.z != target.z)
                    && break_point(host, level, eye, target).is_some()
            }
        };
        if normal {
            Some(CellAction::Edit { from: pos, edit })
        } else if settings.allow_jump
            && aim
                .as_ref()
                .is_some_and(|aim| jump_face(host, level, feet, eye, target, aim))
        {
            Some(CellAction::Jump { from: pos })
        } else {
            None
        }
    };
    let here = viable(current);
    if matches!(here, Some(CellAction::Edit { .. })) {
        return here;
    }
    let mut best = here.map(|action| ((true, 0), action));
    for dy in [0, -1, 1, -2] {
        for dz in -2..=2 {
            for dx in -2..=2 {
                let Some(pos) = target.offset(dx, dy, dz) else {
                    continue;
                };
                let distance = u64::from(current.x.abs_diff(pos.x))
                    + u64::from(current.y.abs_diff(pos.y))
                    + u64::from(current.z.abs_diff(pos.z));
                if pos == current || best.is_some_and(|(key, _)| (false, distance) >= key) {
                    continue;
                }
                if let Some(action) = viable(pos) {
                    let key = (matches!(action, CellAction::Jump { .. }), distance);
                    if best.is_none_or(|(prior, _)| key < prior) {
                        best = Some((key, action));
                    }
                }
            }
        }
    }
    best.map(|(_, action)| action)
}

pub(super) fn jump_action(
    host: &dyn Host,
    level: LevelRef,
    placement: &super::BuildPlacement,
    settings: &NavigationSettings,
    supply: Supply,
    replacement: Option<&crate::replacement::Replacement>,
    from: Position,
) -> CellAction {
    let (Supply::Client(player) | Supply::Server(player)) = supply;
    let entity = player.entity();
    let Some((feet, eye)) = entity.position(host).zip(entity.eye_position(host)) else {
        return CellAction::Wait;
    };
    let target = placement.position;
    assess(
        host,
        level,
        placement,
        settings,
        supply,
        replacement,
        |edit| {
            let Edit::Place(state) = edit else {
                return None;
            };
            if player_overlaps_column(feet[0], feet[2], target) {
                return None;
            }
            let aim = PlacementAim::new(host, state, settings, matches!(supply, Supply::Client(_)));
            if support(host, level, eye, target, &aim).is_some() {
                Some(CellAction::Edit { from, edit })
            } else if entity.on_ground(host) == Some(true)
                && jump_face(host, level, feet, eye, target, &aim)
            {
                Some(CellAction::Jump { from })
            } else {
                None
            }
        },
    )
}

pub(super) fn can_reach_support(
    host: &dyn Host,
    level: LevelRef,
    eye: [f64; 3],
    target: Position,
    state: BlockState,
    settings: &NavigationSettings,
) -> bool {
    support(
        host,
        level,
        eye,
        target,
        &PlacementAim::new(host, state, settings, false),
    )
    .is_some()
}

pub(super) fn place(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    level: LevelRef,
    target: Position,
    state: BlockState,
    settings: &NavigationSettings,
) {
    let Some(eye) = player.entity().eye_position(client) else {
        return;
    };
    let aim = PlacementAim::new(client, state, settings, true);
    let Some(anchor) = support(client, level, eye, target, &aim) else {
        return;
    };
    let limit = if settings.allow_inventory { 36 } else { 9 };
    let Some(slot) = material_slot(client, player, state, limit).and_then(|slot| {
        crate::inventory::client_hotbar_slot(client, player, slot as u8, settings)
    }) else {
        return;
    };
    if player.selected_slot(client) != Some(usize::from(slot)) {
        let _ = client.select_hotbar_slot(slot);
        return;
    }
    if super::aim_at_point(client, player, anchor.point)
        && matches!(client.crosshair_target(),
        Some(CrosshairTarget::Block { pos, hit, .. }) if [pos.x, pos.y, pos.z] == anchor.block && hit.face == anchor.normal && aim.allows_hit(eye,target,anchor.normal,hit.point))
    {
        super::set_client_key(client, "key.use", true);
    }
}
