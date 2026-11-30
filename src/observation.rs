use mod_api::{Host, LevelRef};

use crate::planner::{Grid, Position, Tile};

/// Samples the loaded client world into a conservative walking grid.
///
/// A cell is walkable only when its block is known air and the block below it is known non-air. A missing block
/// query stays blocked, so route planning never treats unloaded terrain as empty space.
pub fn observe_walk_grid(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    horizontal_radius: i32,
    vertical_radius: i32,
) -> Grid {
    let mut grid = Grid::new();
    for x in center.x - horizontal_radius..=center.x + horizontal_radius {
        for y in center.y - vertical_radius..=center.y + vertical_radius {
            for z in center.z - horizontal_radius..=center.z + horizontal_radius {
                let position = Position { x, y, z };
                if is_air(host, level, position) && is_known_solid(host, level, [x, y - 1, z]) {
                    grid.set(position, Tile::Open);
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
                if !block_id_matches(id, wanted_id) {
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

/// Finds the first walkable air block above the highest solid block in the current column.
pub fn surface_position(host: &dyn Host, level: LevelRef, center: Position) -> Option<Position> {
    let (min_y, height) = level.height(host)?;
    let top = min_y.saturating_add(height).saturating_sub(1);
    (min_y..=top)
        .rev()
        .map(|y| Position {
            x: center.x,
            y,
            z: center.z,
        })
        .find(|position| walkable(host, level, *position))
}

fn is_air(host: &dyn Host, level: LevelRef, position: Position) -> bool {
    level
        .block(host, [position.x, position.y, position.z])
        .and_then(|block| block.id(host))
        .is_some_and(is_air_id)
}

fn is_known_solid(host: &dyn Host, level: LevelRef, position: [i32; 3]) -> bool {
    level
        .block(host, position)
        .and_then(|block| block.id(host))
        .is_some_and(|id| !is_air_id(id))
}

fn walkable(host: &dyn Host, level: LevelRef, position: Position) -> bool {
    is_air(host, level, position)
        && is_known_solid(host, level, [position.x, position.y - 1, position.z])
}

fn is_air_id(id: &str) -> bool {
    matches!(
        id,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

fn block_id_matches(actual: &str, wanted: &str) -> bool {
    let wanted = wanted.strip_prefix("minecraft:").unwrap_or(wanted);
    actual.strip_prefix("minecraft:").unwrap_or(actual) == wanted
}

#[cfg(test)]
mod tests {
    use super::{block_id_matches, is_air_id};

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
    }
}
