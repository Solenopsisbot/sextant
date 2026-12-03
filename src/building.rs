//! Find a place to stand and a support face for vanilla block placement.
use crate::observation::{self, WalkTerrain};
use crate::planner::Tile;
use crate::{NavigationSettings, Position};
use mod_api::{BlockFace, ClientHost, CrosshairTarget, Host, HostBlockStates, LevelRef, PlayerRef};

/// Re-evaluated on arrival because either settings or terrain can change en route.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CellAction {
    Skip,
    Break,
    Place(mod_api::BlockState),
    Unloaded,
}

pub(super) fn cell_action(
    host: &dyn Host,
    level: LevelRef,
    placement: &super::BuildPlacement,
    settings: &NavigationSettings,
) -> CellAction {
    use mod_api::prelude::BlockStatesHost;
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
    if (settings.build_ignore_existing && !empty)
        || (settings.ok_if_water && existing == "minecraft:water")
    {
        return CellAction::Skip;
    }
    let to_air = settings.ok_if_air.contains(wanted);
    if to_air
        || matches!(
            observation::block_key(wanted),
            "air" | "void_air" | "cave_air"
        )
    {
        if empty
            || !settings.can_break(existing)
            || (!to_air && settings.build_ignore_blocks.contains(existing))
        {
            return CellAction::Skip;
        }
        return CellAction::Break;
    }
    let Some(expected) = BlockStatesHost::block_state_id(host, &placement.block) else {
        return CellAction::Skip;
    };
    if actual == expected || !settings.allow_place {
        return CellAction::Skip;
    }
    if !empty && !settings.can_break(existing) {
        return CellAction::Skip;
    }
    if empty || host.block_states().replaceable(actual) == Some(true) {
        CellAction::Place(expected)
    } else {
        CellAction::Break
    }
}

struct Support {
    block: [i32; 3],
    normal: [i32; 3],
    point: [f64; 3],
}

fn support(
    host: &dyn Host,
    level: LevelRef,
    eye: [f64; 3],
    target: Position,
    state: &str,
) -> Option<Support> {
    let axis = state.split_once('[').and_then(|(_, properties)| {
        properties
            .trim_end_matches(']')
            .split(',')
            .find_map(|property| property.strip_prefix("axis="))
    });
    for (normal, face) in [
        ([0, 1, 0], BlockFace::Up),
        ([1, 0, 0], BlockFace::East),
        ([-1, 0, 0], BlockFace::West),
        ([0, 0, 1], BlockFace::South),
        ([0, 0, -1], BlockFace::North),
        ([0, -1, 0], BlockFace::Down),
    ] {
        if matches!(axis, Some("x") if normal[0] == 0)
            || matches!(axis, Some("y") if normal[1] == 0)
            || matches!(axis, Some("z") if normal[2] == 0)
        {
            continue;
        }
        let Some(anchor) = target.offset(-normal[0], -normal[1], -normal[2]) else {
            continue;
        };
        let block = [anchor.x, anchor.y, anchor.z];
        let point =
            std::array::from_fn(|i| f64::from(block[i]) + 0.5 + f64::from(normal[i]) * 0.499);
        if (0..3).map(|i| (eye[i] - point[i]).powi(2)).sum::<f64>() > 4.5_f64.powi(2) {
            continue;
        }
        if level
            .clip(
                host,
                eye,
                point,
                mod_api::ClipBlock::Outline,
                mod_api::ClipFluid::None,
            )
            .is_some_and(|hit| !hit.miss && hit.block == block && hit.face == face)
        {
            return Some(Support {
                block,
                normal,
                point,
            });
        }
    }
    None
}

pub(super) fn stance(
    host: &dyn Host,
    level: LevelRef,
    current: Position,
    target: Position,
    settings: &NavigationSettings,
    state: &str,
    occupied: bool,
) -> Option<Position> {
    let terrain = WalkTerrain::new(host, level, settings, None);
    let viable = |pos: Position| {
        if pos.x == target.x
            && pos.z == target.z
            && (pos.y == target.y || pos.y.checked_add(1) == Some(target.y))
        {
            return false;
        }
        let eye = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 1.62,
            f64::from(pos.z) + 0.5,
        ];
        if terrain.tile(pos) != Tile::Open {
            return false;
        }
        if occupied {
            let block = [target.x, target.y, target.z];
            let center = block.map(|v| f64::from(v) + 0.5);
            return (0..3).map(|i| (eye[i] - center[i]).powi(2)).sum::<f64>() <= 4.5_f64.powi(2)
                && level
                    .clip(
                        host,
                        eye,
                        center,
                        mod_api::ClipBlock::Outline,
                        mod_api::ClipFluid::None,
                    )
                    .is_some_and(|hit| !hit.miss && hit.block == block)
                && !(pos.x == target.x && pos.z == target.z);
        }
        support(host, level, eye, target, state).is_some()
    };
    if viable(current) {
        return Some(current);
    }
    let mut best = None;
    for dy in [0, -1, 1, -2] {
        for dz in -2..=2 {
            for dx in -2..=2 {
                let Some(pos) = target.offset(dx, dy, dz) else {
                    continue;
                };
                let distance = u64::from(current.x.abs_diff(pos.x))
                    + u64::from(current.y.abs_diff(pos.y))
                    + u64::from(current.z.abs_diff(pos.z));
                if best.is_none_or(|(cost, _)| distance < cost) && viable(pos) {
                    best = Some((distance, pos));
                }
            }
        }
    }
    best.map(|(_, pos)| pos)
}

pub(super) fn place(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    level: LevelRef,
    target: Position,
    state: &str,
    settings: &NavigationSettings,
) {
    let Some(eye) = player.entity().eye_position(client) else {
        return;
    };
    let Some(anchor) = support(client, level, eye, target, state) else {
        return;
    };
    let block = state.split('[').next().unwrap_or(state);
    let wanted = observation::block_key(block);
    let slot = player
        .with_inventory(client, |inv| {
            inv.iter().find_map(|(slot, stack)| {
                (slot < if settings.allow_inventory { 36 } else { 9 }
                    && stack
                        .item()
                        .id(client)
                        .is_some_and(|id| observation::block_key(id) == wanted))
                .then_some(slot as u8)
            })
        })
        .flatten();
    let Some(slot) =
        slot.and_then(|slot| crate::inventory::client_hotbar_slot(client, player, slot, settings))
    else {
        return;
    };
    if player.selected_slot(client) != Some(usize::from(slot)) {
        let _ = client.select_hotbar_slot(slot);
        return;
    }
    if super::aim_at_point(client, player, anchor.point)
        && matches!(client.crosshair_target(),
        Some(CrosshairTarget::Block { pos, hit, .. }) if [pos.x, pos.y, pos.z] == anchor.block && hit.face == anchor.normal)
    {
        super::set_client_key(client, "key.use", true);
    }
}
