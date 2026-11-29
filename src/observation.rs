use mod_api::{ClientHost, LevelRef};

use crate::planner::{Grid, Position, Tile};

/// Samples the loaded client world into a conservative walking grid.
///
/// A cell is walkable only when its block is known air and the block below it is known non-air. A missing block
/// query stays blocked, so route planning never treats unloaded terrain as empty space.
pub fn observe_walk_grid(
    host: &dyn ClientHost,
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

fn is_air(host: &dyn ClientHost, level: LevelRef, position: Position) -> bool {
    level
        .block(host, [position.x, position.y, position.z])
        .and_then(|block| block.id(host))
        .is_some_and(is_air_id)
}

fn is_known_solid(host: &dyn ClientHost, level: LevelRef, position: [i32; 3]) -> bool {
    level
        .block(host, position)
        .and_then(|block| block.id(host))
        .is_some_and(|id| !is_air_id(id))
}

fn is_air_id(id: &str) -> bool {
    matches!(
        id,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

#[cfg(test)]
mod tests {
    use super::is_air_id;

    #[test]
    fn recognizes_only_vanilla_air_blocks_as_empty() {
        assert!(is_air_id("minecraft:air"));
        assert!(is_air_id("minecraft:cave_air"));
        assert!(is_air_id("minecraft:void_air"));
        assert!(!is_air_id("minecraft:water"));
        assert!(!is_air_id("minecraft:stone"));
    }
}
