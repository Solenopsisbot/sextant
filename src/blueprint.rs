use serde::{Deserialize, Serialize};
use std::path::Path;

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

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .map_err(|error| format!("blueprint {}: {error}", path.display()))?;
        Self::load_bytes(&bytes)
    }

    pub fn load_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes
            .iter()
            .copied()
            .find(|byte| !byte.is_ascii_whitespace())
            .is_some_and(|byte| byte == b'{' || byte == b'[')
        {
            return Self::parse(
                std::str::from_utf8(bytes).map_err(|error| format!("blueprint JSON: {error}"))?,
            );
        }
        Self::parse_schematic(bytes)
    }

    fn parse_schematic(bytes: &[u8]) -> Result<Self, String> {
        let root = nbt::parse(bytes)?;
        let view = root
            .get("Width")
            .map(|_| &root)
            .or_else(|| root.get("Schematic"))
            .ok_or_else(|| "schematic root is not a compound".to_owned())?;
        let width = view
            .get("Width")
            .and_then(Nbt::as_i32)
            .ok_or_else(|| "schematic missing Width".to_owned())?;
        let height = view
            .get("Height")
            .and_then(Nbt::as_i32)
            .ok_or_else(|| "schematic missing Height".to_owned())?;
        let length = view
            .get("Length")
            .and_then(Nbt::as_i32)
            .ok_or_else(|| "schematic missing Length".to_owned())?;
        if width <= 0 || height <= 0 || length <= 0 {
            return Err("schematic has invalid dimensions".to_owned());
        }
        let palette = view
            .get("Palette")
            .and_then(Nbt::as_compound)
            .ok_or_else(|| "schematic has no block palette".to_owned())?;
        let palette_len = palette
            .values()
            .filter_map(Nbt::as_i32)
            .filter_map(|index| usize::try_from(index).ok())
            .max()
            .map_or(0, |index| index.saturating_add(1));
        let mut names = vec![None; palette_len];
        for (name, index) in palette {
            let index = index
                .as_i32()
                .and_then(|index| usize::try_from(index).ok())
                .ok_or_else(|| "schematic palette index is not an integer".to_owned())?;
            let slot = names
                .get_mut(index)
                .ok_or_else(|| "schematic palette index is out of range".to_owned())?;
            *slot = Some(if name.contains(':') {
                name.clone()
            } else {
                format!("minecraft:{name}")
            });
        }
        let names = names
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "schematic palette has gaps".to_owned())?;
        let data = view
            .get("BlockData")
            .and_then(Nbt::as_bytes)
            .ok_or_else(|| "schematic has no BlockData palette stream".to_owned())?;
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .and_then(|area| {
                usize::try_from(length)
                    .ok()
                    .and_then(|length| area.checked_mul(length))
            })
            .ok_or_else(|| "schematic dimensions overflow".to_owned())?;
        let mut cursor = 0;
        let mut blocks = Vec::with_capacity(expected);
        for index in 0..expected {
            let palette_index = nbt::read_varint(data, &mut cursor)?;
            let name = names
                .get(palette_index)
                .ok_or_else(|| format!("schematic block {index} palette index is out of range"))?;
            if name != "minecraft:air" {
                let x = (index as i32) % width;
                let z = (index as i32 / width) % length;
                let y = index as i32 / (width * length);
                blocks.push(BlueprintBlock {
                    offset: Position { x, y, z },
                    block: name.clone(),
                });
            }
        }
        let blueprint = Self {
            name: String::new(),
            blocks,
        };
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

#[derive(Clone, Debug)]
enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long,
    Float,
    Double,
    ByteArray(Vec<u8>),
    String,
    List,
    Compound(std::collections::BTreeMap<String, Nbt>),
    IntArray,
    LongArray,
}

impl Nbt {
    fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Compound(values) => values.get(key),
            _ => None,
        }
    }

    fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Byte(value) => Some(i32::from(*value)),
            Self::Short(value) => Some(i32::from(*value)),
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::ByteArray(bytes) => Some(bytes),
            _ => None,
        }
    }

    fn as_compound(&self) -> Option<&std::collections::BTreeMap<String, Self>> {
        match self {
            Self::Compound(values) => Some(values),
            _ => None,
        }
    }
}

mod nbt {
    use super::Nbt;
    use std::collections::BTreeMap;

    struct Reader<'a> {
        bytes: &'a [u8],
        cursor: usize,
    }

    impl<'a> Reader<'a> {
        fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
            let end = self
                .cursor
                .checked_add(length)
                .ok_or_else(|| "NBT length overflow".to_owned())?;
            let bytes = self
                .bytes
                .get(self.cursor..end)
                .ok_or_else(|| "truncated NBT".to_owned())?;
            self.cursor = end;
            Ok(bytes)
        }

        fn u8(&mut self) -> Result<u8, String> {
            Ok(self.take(1)?[0])
        }

        fn i8(&mut self) -> Result<i8, String> {
            Ok(self.u8()? as i8)
        }

        fn i16(&mut self) -> Result<i16, String> {
            Ok(i16::from_be_bytes(
                self.take(2)?
                    .try_into()
                    .map_err(|_| "NBT short".to_owned())?,
            ))
        }

        fn i32(&mut self) -> Result<i32, String> {
            Ok(i32::from_be_bytes(
                self.take(4)?.try_into().map_err(|_| "NBT int".to_owned())?,
            ))
        }

        fn i64(&mut self) -> Result<i64, String> {
            Ok(i64::from_be_bytes(
                self.take(8)?
                    .try_into()
                    .map_err(|_| "NBT long".to_owned())?,
            ))
        }

        fn string(&mut self) -> Result<String, String> {
            let length = usize::try_from(u16::from_be_bytes(
                self.take(2)?
                    .try_into()
                    .map_err(|_| "NBT string length".to_owned())?,
            ))
            .map_err(|_| "NBT string length overflow".to_owned())?;
            String::from_utf8(self.take(length)?.to_vec())
                .map_err(|_| "NBT string is not UTF-8".to_owned())
        }

        fn value(&mut self, tag: u8) -> Result<Nbt, String> {
            match tag {
                1 => Ok(Nbt::Byte(self.i8()?)),
                2 => Ok(Nbt::Short(self.i16()?)),
                3 => Ok(Nbt::Int(self.i32()?)),
                4 => {
                    let _ = self.i64()?;
                    Ok(Nbt::Long)
                }
                5 => {
                    let _ = self.take(4)?;
                    Ok(Nbt::Float)
                }
                6 => {
                    let _ = self.take(8)?;
                    Ok(Nbt::Double)
                }
                7 => {
                    let length = self.i32()?;
                    if length < 0 {
                        return Err("negative NBT byte-array length".to_owned());
                    }
                    Ok(Nbt::ByteArray(self.take(length as usize)?.to_vec()))
                }
                8 => {
                    let _ = self.string()?;
                    Ok(Nbt::String)
                }
                9 => {
                    let element = self.u8()?;
                    let length = self.i32()?;
                    if length < 0 {
                        return Err("negative NBT list length".to_owned());
                    }
                    for _ in 0..length {
                        let _ = self.value(element)?;
                    }
                    Ok(Nbt::List)
                }
                10 => {
                    let mut values = BTreeMap::new();
                    loop {
                        let tag = self.u8()?;
                        if tag == 0 {
                            break;
                        }
                        let name = self.string()?;
                        values.insert(name, self.value(tag)?);
                    }
                    Ok(Nbt::Compound(values))
                }
                11 => {
                    let length = self.i32()?;
                    if length < 0 {
                        return Err("negative NBT int-array length".to_owned());
                    }
                    let _ = self.take((length as usize).saturating_mul(4))?;
                    Ok(Nbt::IntArray)
                }
                12 => {
                    let length = self.i32()?;
                    if length < 0 {
                        return Err("negative NBT long-array length".to_owned());
                    }
                    let _ = self.take((length as usize).saturating_mul(8))?;
                    Ok(Nbt::LongArray)
                }
                _ => Err(format!("unsupported NBT tag {tag}")),
            }
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Nbt, String> {
        let mut reader = Reader { bytes, cursor: 0 };
        let tag = reader.u8()?;
        if tag != 10 {
            return Err("schematic root is not a compound".to_owned());
        }
        let _name = reader.string()?;
        reader.value(tag)
    }

    pub fn read_varint(bytes: &[u8], cursor: &mut usize) -> Result<usize, String> {
        let mut value = 0_u32;
        for shift in (0..35).step_by(7) {
            let byte = *bytes
                .get(*cursor)
                .ok_or_else(|| "truncated schematic BlockData".to_owned())?;
            *cursor += 1;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return usize::try_from(value).map_err(|_| "BlockData index overflow".to_owned());
            }
        }
        Err("schematic BlockData varint is too long".to_owned())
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

    #[test]
    fn load_bytes_accepts_json_and_decodes_palette_varints() {
        let json = br#"{"blocks":[{"offset":{"x":0,"y":0,"z":0},"block":"minecraft:stone"}]}"#;
        assert_eq!(Blueprint::load_bytes(json).unwrap().blocks.len(), 1);
        let mut cursor = 0;
        assert_eq!(nbt::read_varint(&[0x80, 0x01], &mut cursor).unwrap(), 128);
    }
}
