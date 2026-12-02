use std::collections::HashSet;

use mod_api::HostBlockStates;
use mod_api::{Host, LevelRef};

use crate::planner::{Grid, Position, Tile};
use crate::settings::NavigationSettings;

/// Samples the loaded client world into a conservative walking grid.
///
/// A cell is open when its block is known air and the block below it is known non-air. Air cells describe known
/// traversable space without a floor so the planner can model a bounded fall. A missing block query stays blocked,
/// so route planning never treats unloaded terrain as empty space.
pub fn observe_walk_grid(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    horizontal_radius: i32,
    vertical_radius: i32,
    settings: &NavigationSettings,
) -> Grid {
    let mut grid = Grid::new();
    for x in center.x - horizontal_radius..=center.x + horizontal_radius {
        for y in center.y - vertical_radius..=center.y + vertical_radius {
            for z in center.z - horizontal_radius..=center.z + horizontal_radius {
                let position = Position { x, y, z };
                let tile = walk_tile(host, level, position, settings);
                if tile != Tile::Blocked {
                    grid.set(position, tile);
                }
            }
        }
    }
    grid
}

/// Finds the nearest loaded block whose registry id matches `wanted_id`.
pub fn find_block(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    radius: i32,
    wanted_id: &str,
    blacklist: &HashSet<String>,
    legit_mine: bool,
) -> Option<Position> {
    let mut nearest = None;
    let mut nearest_distance = i64::MAX;
    for x in center.x - radius..=center.x + radius {
        for y in center.y - radius..=center.y + radius {
            for z in center.z - radius..=center.z + radius {
                let position = Position { x, y, z };
                let Some(block) = level.block(host, [x, y, z]) else {
                    continue;
                };
                let Some(id) = block.id(host) else {
                    continue;
                };
                if !block_id_matches_any(id, wanted_id) {
                    continue;
                }
                if blacklist.contains(block_key(id)) {
                    continue;
                }
                if legit_mine && !has_known_air_face(host, level, position) {
                    continue;
                }
                let distance = i64::from((x - center.x).abs())
                    + i64::from((y - center.y).abs())
                    + i64::from((z - center.z).abs());
                if distance < nearest_distance {
                    nearest = Some(position);
                    nearest_distance = distance;
                }
            }
        }
    }
    nearest
}

fn has_known_air_face(host: &dyn Host, level: LevelRef, position: Position) -> bool {
    [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ]
    .into_iter()
    .any(|(x, y, z)| {
        is_air(
            host,
            level,
            Position {
                x: position.x.saturating_add(x),
                y: position.y.saturating_add(y),
                z: position.z.saturating_add(z),
            },
        )
    })
}

/// Finds the nearest loaded clearable block in a cubic area around `center`.
pub fn find_non_air(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    radius: i32,
) -> Option<Position> {
    find_non_air_matching(host, level, center, radius, |_| true)
}

pub(crate) fn find_non_air_matching(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    radius: i32,
    allowed: impl Fn(&str) -> bool,
) -> Option<Position> {
    let mut nearest = None;
    let mut nearest_distance = i64::MAX;
    for x in center.x - radius..=center.x + radius {
        for y in center.y - radius..=center.y + radius {
            for z in center.z - radius..=center.z + radius {
                let position = Position { x, y, z };
                let Some(block) = level.block(host, [x, y, z]) else {
                    continue;
                };
                let Some(id) = block.id(host) else {
                    continue;
                };
                if !allowed(id) {
                    continue;
                }
                if is_air_id(id) || id == "minecraft:bedrock" {
                    continue;
                }
                let distance = i64::from((x - center.x).abs())
                    + i64::from((y - center.y).abs())
                    + i64::from((z - center.z).abs());
                if distance < nearest_distance {
                    nearest = Some(position);
                    nearest_distance = distance;
                }
            }
        }
    }
    nearest
}

/// Finds the nearest loaded clearable block in an inclusive cuboid.
pub fn find_non_air_box(
    host: &dyn Host,
    level: LevelRef,
    min: Position,
    max: Position,
) -> Option<Position> {
    find_non_air_box_matching(host, level, min, max, |_| true)
}

pub(crate) fn find_non_air_box_matching(
    host: &dyn Host,
    level: LevelRef,
    min: Position,
    max: Position,
    allowed: impl Fn(&str) -> bool,
) -> Option<Position> {
    let mut nearest = None;
    let mut nearest_distance = i64::MAX;
    for x in min.x..=max.x {
        for y in min.y..=max.y {
            for z in min.z..=max.z {
                let Some(block) = level.block(host, [x, y, z]) else {
                    continue;
                };
                let Some(id) = block.id(host) else {
                    continue;
                };
                if !allowed(id) {
                    continue;
                }
                if is_air_id(id) || id == "minecraft:bedrock" {
                    continue;
                }
                let distance = i64::from(x.abs_diff(min.x))
                    + i64::from(y.abs_diff(min.y))
                    + i64::from(z.abs_diff(min.z));
                if distance < nearest_distance {
                    nearest = Some(Position { x, y, z });
                    nearest_distance = distance;
                }
            }
        }
    }
    nearest
}

/// Finds the nearest fully grown vanilla crop in the loaded observation radius.
pub fn find_mature_crop(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    radius: i32,
    crop: &str,
) -> Option<Position> {
    find_mature_crop_matching(host, level, center, radius, crop, |_| true)
}

pub(crate) fn find_mature_crop_matching(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    radius: i32,
    crop: &str,
    allowed: impl Fn(&str) -> bool,
) -> Option<Position> {
    let requested = crop.strip_prefix("minecraft:").unwrap_or(crop);
    let mut nearest = None;
    let mut nearest_distance = i64::MAX;
    for x in center.x - radius..=center.x + radius {
        for y in center.y - radius..=center.y + radius {
            for z in center.z - radius..=center.z + radius {
                let position = Position { x, y, z };
                let Some(actual) = level.block(host, [x, y, z]) else {
                    continue;
                };
                let Some(id) = actual.id(host) else {
                    continue;
                };
                if !allowed(id) {
                    continue;
                }
                let Some((_block, maximum_age, _seed)) = mature_crop_spec(requested, id) else {
                    continue;
                };
                let age = level
                    .block_property(host, [x, y, z], "age")
                    .and_then(|value| value.parse::<u8>().ok());
                if age != Some(maximum_age) {
                    continue;
                }
                let distance = i64::from((x - center.x).abs())
                    + i64::from((y - center.y).abs())
                    + i64::from((z - center.z).abs());
                if distance < nearest_distance {
                    nearest = Some(position);
                    nearest_distance = distance;
                }
            }
        }
    }
    nearest
}

/// Returns the canonical crop block, mature age, and planting item for a supported vanilla crop.
pub fn crop_spec(crop: &str) -> Option<(&'static str, u8, &'static str)> {
    match crop.strip_prefix("minecraft:").unwrap_or(crop) {
        "wheat" => Some(("wheat", 7, "wheat_seeds")),
        "carrots" | "carrot" => Some(("carrots", 7, "carrot")),
        "potatoes" | "potato" => Some(("potatoes", 7, "potato")),
        "beetroots" | "beetroot" => Some(("beetroots", 3, "beetroot_seeds")),
        "nether_wart" | "nether_wart_crop" => Some(("nether_wart", 3, "nether_wart")),
        "melon_stem" | "melon" => Some(("melon_stem", 7, "melon_seeds")),
        "pumpkin_stem" | "pumpkin" => Some(("pumpkin_stem", 7, "pumpkin_seeds")),
        "torchflower" => Some(("torchflower", 1, "torchflower_seeds")),
        "pitcher_crop" | "pitcher" => Some(("pitcher_crop", 4, "pitcher_pod")),
        "sweet_berry_bush" | "sweet_berries" => Some(("sweet_berry_bush", 3, "sweet_berries")),
        _ => None,
    }
}

const SUPPORTED_CROPS: &[(&str, u8, &str)] = &[
    ("wheat", 7, "wheat_seeds"),
    ("carrots", 7, "carrot"),
    ("potatoes", 7, "potato"),
    ("beetroots", 3, "beetroot_seeds"),
    ("nether_wart", 3, "nether_wart"),
    ("melon_stem", 7, "melon_seeds"),
    ("pumpkin_stem", 7, "pumpkin_seeds"),
    ("torchflower", 1, "torchflower_seeds"),
    ("pitcher_crop", 4, "pitcher_pod"),
    ("sweet_berry_bush", 3, "sweet_berries"),
];

fn mature_crop_spec(crop: &str, actual: &str) -> Option<(&'static str, u8, &'static str)> {
    if matches!(crop, "*" | "all") {
        return SUPPORTED_CROPS
            .iter()
            .find(|(candidate, _, _)| block_id_matches(actual, candidate))
            .copied();
    }
    let spec = crop_spec(crop)?;
    block_id_matches(actual, spec.0).then_some(spec)
}

pub fn crop_name_for_block(block: &str) -> Option<&'static str> {
    let block = block.strip_prefix("minecraft:").unwrap_or(block);
    SUPPORTED_CROPS
        .iter()
        .find(|(candidate, _, _)| *candidate == block)
        .map(|(candidate, _, _)| *candidate)
}

/// Finds the first walkable air block above the highest solid block in the current column.
pub fn surface_position(host: &dyn Host, level: LevelRef, center: Position) -> Option<Position> {
    let (min_y, height) = level.height(host)?;
    let top = min_y.saturating_add(height).saturating_sub(1);
    let settings = NavigationSettings::default();
    (min_y..=top)
        .rev()
        .map(|y| Position {
            x: center.x,
            y,
            z: center.z,
        })
        .find(|position| walk_tile(host, level, *position, &settings) == Tile::Open)
}

fn is_air(host: &dyn Host, level: LevelRef, position: Position) -> bool {
    level
        .block(host, [position.x, position.y, position.z])
        .and_then(|block| block.id(host))
        .is_some_and(is_air_id)
}

fn is_traversable(
    host: &dyn Host,
    level: LevelRef,
    position: Position,
    settings: &NavigationSettings,
) -> bool {
    if is_air(host, level, position) {
        return true;
    }
    let Some(fluid) = level.fluid_state(host, [position.x, position.y, position.z]) else {
        return false;
    };
    let Some(id) = fluid.fluid.id(host) else {
        return false;
    };
    (id == "minecraft:water" && settings.allow_water)
        || (id == "minecraft:lava" && settings.allow_lava)
}

pub(crate) fn walk_tile(
    host: &dyn Host,
    level: LevelRef,
    position: Position,
    settings: &NavigationSettings,
) -> Tile {
    let head = Position {
        y: position.y.saturating_add(1),
        ..position
    };
    let feet_clear = is_traversable(host, level, position, settings);
    let head_clear = is_traversable(host, level, head, settings);
    if !feet_clear || !head_clear {
        if !settings.may_excavate() {
            return Tile::Blocked;
        }
        let Some(below) = position.y.checked_sub(1) else {
            return Tile::Blocked;
        };
        if level.block_floor_height(host, [position.x, below, position.z]) != Some(1.0) {
            return Tile::Blocked;
        }
        let mut cost = 0u32;
        for (pos, clear) in [(position, feet_clear), (head, head_clear)] {
            if !clear {
                let Some(penalty) = break_cost(host, level, pos, settings) else {
                    return Tile::Blocked;
                };
                cost = cost.saturating_add(penalty);
            }
        }
        return Tile::Excavate {
            head_first: !head_clear,
            cost,
        };
    }
    match level.block_floor_height(host, [position.x, position.y, position.z]) {
        Some(0.0) => Tile::Open,
        Some(f64::NEG_INFINITY) => Tile::Air,
        _ => Tile::Blocked,
    }
}

// Use native hardness to rank routes before the player's held tool is known.
fn break_cost(
    host: &dyn Host,
    level: LevelRef,
    pos: Position,
    settings: &NavigationSettings,
) -> Option<u32> {
    let at = [pos.x, pos.y, pos.z];
    let id = level.block(host, at)?.id(host)?;
    if !settings.can_break(id) {
        return None;
    }
    let multiplier = settings.break_speed_multiplier(id);
    if multiplier == 0.0 {
        return None;
    }
    let fluid = level.fluid_state(host, at)?;
    if fluid.fluid.id(host)? != "minecraft:empty" {
        return None;
    }
    let state = level.block_state(host, at)?;
    let hardness = host.block_states().destroy_speed(state)?;
    if !hardness.is_finite() || hardness < 0.0 {
        return None;
    }
    // One block of walking costs 1000. A positive base cost favors open ground;
    // harder blocks make a longer walking detour worthwhile.
    Some(1000u32.saturating_add((f64::from(hardness) * 6_000.0 / multiplier).ceil() as u32))
}

pub(crate) fn is_air_id(id: &str) -> bool {
    matches!(
        id,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

fn block_id_matches(actual: &str, wanted: &str) -> bool {
    let wanted = wanted.strip_prefix("minecraft:").unwrap_or(wanted);
    actual.strip_prefix("minecraft:").unwrap_or(actual) == wanted
}

fn block_id_matches_any(actual: &str, wanted: &str) -> bool {
    wanted
        .split('\0')
        .any(|wanted| block_id_matches(actual, wanted))
}

pub(crate) fn block_key(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::{
        block_id_matches, block_id_matches_any, crop_name_for_block, crop_spec, is_air_id,
    };

    #[test]
    fn recognizes_only_vanilla_air_blocks_as_empty() {
        assert!(is_air_id("minecraft:air"));
        assert!(is_air_id("minecraft:cave_air"));
        assert!(is_air_id("minecraft:void_air"));
        assert!(!is_air_id("minecraft:water"));
        assert!(!is_air_id("minecraft:stone"));
    }

    #[test]
    fn matches_namespaced_and_short_block_ids() {
        assert!(block_id_matches("minecraft:diamond_ore", "diamond_ore"));
        assert!(block_id_matches(
            "minecraft:diamond_ore",
            "minecraft:diamond_ore"
        ));
        assert!(!block_id_matches("minecraft:deepslate", "diamond_ore"));
        assert!(block_id_matches_any(
            "minecraft:iron_ore",
            "diamond_ore\0iron_ore"
        ));
    }

    #[test]
    fn normalizes_supported_crop_names_and_maturity() {
        assert_eq!(
            crop_spec("minecraft:wheat"),
            Some(("wheat", 7, "wheat_seeds"))
        );
        assert_eq!(crop_spec("potato"), Some(("potatoes", 7, "potato")));
        assert_eq!(
            crop_spec("nether_wart"),
            Some(("nether_wart", 3, "nether_wart"))
        );
        assert_eq!(
            crop_spec("pumpkin"),
            Some(("pumpkin_stem", 7, "pumpkin_seeds"))
        );
        assert_eq!(
            crop_spec("pitcher"),
            Some(("pitcher_crop", 4, "pitcher_pod"))
        );
        assert_eq!(crop_spec("unknown"), None);
        assert_eq!(crop_name_for_block("minecraft:wheat"), Some("wheat"));
        assert_eq!(crop_name_for_block("minecraft:stone"), None);
    }
}
