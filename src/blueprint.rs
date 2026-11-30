use serde::{Deserialize, Serialize};

use crate::planner::Position;

/// A portable block blueprint used by the `build` command.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Blueprint {
    #[serde(default)]
    pub name: String,
    pub blocks: Vec<BlueprintBlock>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BlueprintBlock {
    pub offset: Position,
    pub block: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildAction<'a> {
    pub position: Position,
    pub block: &'a str,
}

impl Blueprint {
    pub fn parse(text: &str) -> Result<Self, String> {
        let blueprint: Self =
            serde_json::from_str(text).map_err(|error| format!("blueprint JSON: {error}"))?;
        blueprint.validate()?;
        Ok(blueprint)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.blocks.len() > 1_000_000 {
            return Err("blueprint has too many blocks".to_owned());
        }
        let mut offsets = std::collections::HashSet::with_capacity(self.blocks.len());
        for (index, block) in self.blocks.iter().enumerate() {
            if block.block.trim().is_empty() {
                return Err(format!("blueprint block {index} has an empty block state"));
            }
            if !offsets.insert(block.offset) {
                return Err(format!("blueprint has duplicate offset {:?}", block.offset));
            }
        }
        Ok(())
    }

    /// Returns world-space placements in deterministic low-to-high support order.
    pub fn actions(&self, origin: Position) -> Vec<BuildAction<'_>> {
        let mut blocks: Vec<_> = self.blocks.iter().collect();
        blocks.sort_by_key(|block| (block.offset.y, block.offset.z, block.offset.x));
        blocks
            .into_iter()
            .map(|block| BuildAction {
                position: Position {
                    x: origin.x.saturating_add(block.offset.x),
                    y: origin.y.saturating_add(block.offset.y),
                    z: origin.z.saturating_add(block.offset.z),
                },
                block: &block.block,
            })
            .collect()
    }

    pub fn rotate_y(&mut self, quarter_turns: u8) {
        for block in &mut self.blocks {
            for _ in 0..quarter_turns % 4 {
                let Position { x, y, z } = block.offset;
                block.offset = Position { x: -z, y, z: x };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_orders_supports_before_upper_blocks() {
        let blueprint = Blueprint::parse(
            r#"{"name":"tower","blocks":[
                {"offset":{"x":0,"y":1,"z":0},"block":"minecraft:glass"},
                {"offset":{"x":0,"y":0,"z":0},"block":"minecraft:stone"}
            ]}"#,
        )
        .unwrap();
        let actions = blueprint.actions(Position {
            x: 10,
            y: 64,
            z: -2,
        });
        assert_eq!(
            actions[0].position,
            Position {
                x: 10,
                y: 64,
                z: -2
            }
        );
        assert_eq!(
            actions[1].position,
            Position {
                x: 10,
                y: 65,
                z: -2
            }
        );
    }

    #[test]
    fn rejects_duplicate_offsets_and_rotates_around_y() {
        let duplicate = Blueprint {
            name: String::new(),
            blocks: vec![
                BlueprintBlock {
                    offset: Position { x: 0, y: 0, z: 0 },
                    block: "minecraft:stone".to_owned(),
                },
                BlueprintBlock {
                    offset: Position { x: 0, y: 0, z: 0 },
                    block: "minecraft:dirt".to_owned(),
                },
            ],
        };
        assert!(duplicate.validate().is_err());

        let mut rotated = Blueprint {
            name: String::new(),
            blocks: vec![BlueprintBlock {
                offset: Position { x: 2, y: 3, z: 1 },
                block: "minecraft:stone".to_owned(),
            }],
        };
        rotated.rotate_y(1);
        assert_eq!(rotated.blocks[0].offset, Position { x: -1, y: 3, z: 2 });
    }
}
