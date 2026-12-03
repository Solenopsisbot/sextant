//! Horizontal schematic transforms in the bounding rectangle of the source cells.
use std::collections::BTreeMap;

use mod_api::{Host, prelude::BlockStatesHost};
use serde::{Deserialize, Serialize};

use crate::{NavigationSettings, Position};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Mirror {
    #[default]
    None,
    LeftRight,
    FrontBack,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Rotation {
    #[default]
    #[serde(rename = "NONE")]
    None,
    #[serde(rename = "CLOCKWISE_90")]
    Clockwise90,
    #[serde(rename = "CLOCKWISE_180")]
    Clockwise180,
    #[serde(rename = "COUNTERCLOCKWISE_90")]
    Counterclockwise90,
}

impl Rotation {
    fn turns(self) -> usize {
        match self {
            Self::None => 0,
            Self::Clockwise90 => 1,
            Self::Clockwise180 => 2,
            Self::Counterclockwise90 => 3,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Transform {
    mirror: Mirror,
    rotation: Rotation,
}

impl Transform {
    pub(crate) fn from_settings(settings: &NavigationSettings) -> Self {
        Self {
            mirror: settings.build_schematic_mirror,
            rotation: settings.build_schematic_rotation,
        }
    }

    pub(crate) fn active(self) -> bool {
        self.mirror != Mirror::None || self.rotation != Rotation::None
    }

    pub(crate) fn offset(
        self,
        p: Position,
        min: [i32; 2],
        max: [i32; 2],
        high: [bool; 3],
    ) -> [i64; 2] {
        let [ox, oz] = min.map(i64::from);
        let width = i64::from(max[0]) - ox;
        let depth = i64::from(max[1]) - oz;
        let mut x = i64::from(p.x) - ox;
        let mut z = i64::from(p.z) - oz;
        match self.mirror {
            Mirror::None => {}
            Mirror::FrontBack => x = width - x,
            Mirror::LeftRight => z = depth - z,
        }
        let (x, z) = match self.rotation {
            Rotation::None => (x, z),
            Rotation::Clockwise90 => (depth - z, x),
            Rotation::Clockwise180 => (width - x, depth - z),
            Rotation::Counterclockwise90 => (z, width - x),
        };
        let swap = self.rotation.turns() % 2 == 1;
        let anchor_x = if swap && high[0] { width - depth } else { 0 };
        let anchor_z = if swap && high[2] { depth - width } else { 0 };
        [ox + anchor_x + x, oz + anchor_z + z]
    }

    fn direction(self, value: &str) -> &str {
        const CARDINALS: [&str; 4] = ["north", "east", "south", "west"];
        let Some(mut i) = CARDINALS.iter().position(|&s| s == value) else {
            return value;
        };
        match self.mirror {
            Mirror::LeftRight if i % 2 == 0 => i ^= 2,
            Mirror::FrontBack if i % 2 == 1 => i ^= 2,
            _ => {}
        }
        CARDINALS[(i + self.rotation.turns()) % 4]
    }

    fn shape(self, shape: &str, facing: &str) -> String {
        if let Some(direction) = shape.strip_prefix("ascending_") {
            return format!("ascending_{}", self.direction(direction));
        }
        let Some((a, b)) = shape.split_once('_') else {
            return shape.into();
        };
        if a == "inner" || a == "outer" {
            let flip = match self.mirror {
                Mirror::LeftRight => matches!(facing, "north" | "south"),
                Mirror::FrontBack => a == "outer" && matches!(facing, "east" | "west"),
                Mirror::None => false,
            };
            return if flip {
                format!("{a}_{}", if b == "left" { "right" } else { "left" })
            } else {
                shape.into()
            };
        }
        let a = self.direction(a);
        let b = self.direction(b);
        match (a, b) {
            ("north", "south") | ("south", "north") => "north_south".into(),
            ("east", "west") | ("west", "east") => "east_west".into(),
            ("east" | "west", "north" | "south") => format!("{b}_{a}"),
            _ => format!("{a}_{b}"),
        }
    }

    fn properties(self, id: &str, input: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let facing = input.get("facing").map_or("", String::as_str);
        let vanilla = id.strip_prefix("minecraft:").unwrap_or(id);
        for (key, value) in input {
            let name = if matches!(vanilla, "chorus_plant" | "fire") {
                key
            } else {
                self.direction(key)
            };
            let value = match key.as_str() {
                "facing" if matches!(vanilla, "anvil" | "chipped_anvil" | "damaged_anvil") => {
                    Self {
                        mirror: Mirror::None,
                        ..self
                    }
                    .direction(value)
                    .into()
                }
                "facing" => self.direction(value).into(),
                "axis" if self.rotation.turns() % 2 == 1 && value == "x" => "z".into(),
                "axis" if self.rotation.turns() % 2 == 1 && value == "z" => "x".into(),
                "orientation" => value
                    .split('_')
                    .map(|s| self.direction(s))
                    .collect::<Vec<_>>()
                    .join("_"),
                "hinge" if self.mirror != Mirror::None && value == "left" => "right".into(),
                "hinge" if self.mirror != Mirror::None && value == "right" => "left".into(),
                "shape" => self.shape(value, facing),
                "rotation" if let Ok(n @ 0..=15) = value.parse::<i32>() => {
                    let reflected = match self.mirror {
                        Mirror::None => n,
                        Mirror::LeftRight => 8 - n,
                        Mirror::FrontBack => -n,
                    };
                    ((reflected + self.rotation.turns() as i32 * 4).rem_euclid(16)).to_string()
                }
                _ => value.clone(),
            };
            out.insert(name.to_owned(), value);
        }
        out
    }

    pub(crate) fn block(self, host: &dyn Host, name: &str) -> Result<String, String> {
        let state = BlockStatesHost::block_state_id(host, name)
            .and_then(|s| BlockStatesHost::block_state_string(host, s))
            .ok_or_else(|| format!("unknown schematic block state {name}"))?;
        let Some((id, suffix)) = state.split_once('[') else {
            return Ok(state);
        };
        let input = suffix
            .trim_end_matches(']')
            .split(',')
            .map(|p| {
                p.split_once('=')
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .ok_or_else(|| format!("invalid state {state}"))
            })
            .collect::<Result<_, _>>()?;
        let parts = self
            .properties(id, &input)
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>();
        let result = format!("{id}[{}]", parts.join(","));
        if BlockStatesHost::block_state_id(host, &result).is_none() {
            return Err(format!("invalid transformed block state {result}"));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::path::PathBuf;

    #[test]
    #[ignore = "requires a prepared Sunrise resource directory in SEXTANT_TEST_RESOURCES"]
    fn transforms_match_vanilla_structure_tables() {
        #[derive(Deserialize)]
        struct State {
            id: String,
            #[serde(default)]
            properties: BTreeMap<String, String>,
        }
        type Fact = (
            serde::de::IgnoredAny,
            serde::de::IgnoredAny,
            serde::de::IgnoredAny,
            serde::de::IgnoredAny,
            State,
        );
        #[derive(Deserialize)]
        struct Facts {
            states: Vec<Fact>,
        }
        #[derive(Deserialize)]
        struct Tables {
            rotate: Vec<[usize; 3]>,
            mirror: Vec<[usize; 2]>,
        }
        let base = PathBuf::from(std::env::var_os("SEXTANT_TEST_RESOURCES").unwrap());
        let facts: Facts = serde_json::from_reader(std::io::BufReader::new(
            File::open(base.join("facts.json")).unwrap(),
        ))
        .unwrap();
        let tables: Tables = serde_json::from_reader(std::io::BufReader::new(
            File::open(base.join("worldgen/blocks/structure-blocks.json")).unwrap(),
        ))
        .unwrap();
        assert_eq!(facts.states.len(), tables.rotate.len());
        assert_eq!(facts.states.len(), tables.mirror.len());
        for (i, (_, _, _, _, state)) in facts.states.iter().enumerate() {
            for (mirror, mi) in [
                (Mirror::None, None),
                (Mirror::LeftRight, Some(0)),
                (Mirror::FrontBack, Some(1)),
            ] {
                let m = mi.map_or(i, |j| tables.mirror[i][j]);
                for (rotation, ri) in [
                    (Rotation::None, None),
                    (Rotation::Clockwise90, Some(0)),
                    (Rotation::Clockwise180, Some(1)),
                    (Rotation::Counterclockwise90, Some(2)),
                ] {
                    let expected = &facts.states[ri.map_or(m, |j| tables.rotate[m][j])].4;
                    let actual =
                        Transform { mirror, rotation }.properties(&state.id, &state.properties);
                    assert_eq!(state.id, expected.id);
                    assert_eq!(
                        actual, expected.properties,
                        "{} {:?} {mirror:?} {rotation:?}",
                        state.id, state.properties
                    );
                }
            }
        }
    }
}
