use serde::{Deserialize, Serialize};
use std::io::Read;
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

    pub(crate) fn from_argument(
        argument: &str,
        host: &dyn mod_api::Host,
        extension: &str,
    ) -> Result<Self, String> {
        if let Some(path) = argument.strip_prefix('@') {
            return Self::load_named(Path::new(path), host, extension);
        }
        if argument.trim_start().starts_with('{') {
            return Self::parse(argument);
        }
        let path = Path::new(argument);
        if path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err("expected a filename in schematics/".to_owned());
        }
        Self::load_named(
            &host.instance_dir().join("schematics").join(path),
            host,
            extension,
        )
    }

    fn load_named(path: &Path, host: &dyn mod_api::Host, extension: &str) -> Result<Self, String> {
        let (bytes, source) = match std::fs::read(path) {
            Ok(bytes) => (bytes, path.to_owned()),
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && path.extension().is_none()
                    && path.file_name().is_some() =>
            {
                let fallback = path.with_extension(extension);
                let bytes = std::fs::read(&fallback)
                    .map_err(|e| format!("blueprint {}: {e}", fallback.display()))?;
                (bytes, fallback)
            }
            Err(e) => return Err(format!("blueprint {}: {e}", path.display())),
        };
        Self::decode(&bytes, Some(host)).map_err(|e| format!("blueprint {}: {e}", source.display()))
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .map_err(|error| format!("blueprint {}: {error}", path.display()))?;
        Self::load_bytes(&bytes)
    }

    pub fn load_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::decode(bytes, None)
    }

    fn decode(bytes: &[u8], host: Option<&dyn mod_api::Host>) -> Result<Self, String> {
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
        Self::parse_schematic(bytes, host)
    }

    fn parse_schematic(bytes: &[u8], host: Option<&dyn mod_api::Host>) -> Result<Self, String> {
        let bytes = decompress_litematic(bytes)?;
        let root = nbt::parse(&bytes)?;
        if root.get("Regions").is_some() {
            return Self::parse_litematic(root);
        }
        let view = root
            .get("Width")
            .map(|_| &root)
            .or_else(|| root.get("Schematic"))
            .ok_or_else(|| "schematic root is not a compound".to_owned())?;
        if matches!(view.get("Blocks"), Some(Nbt::ByteArray(_))) {
            return Self::parse_classic(
                view,
                host.ok_or("classic schematics require Sunrise's legacy block registry")?,
            );
        }
        Self::parse_sponge(view)
    }

    fn parse_classic(view: &Nbt, host: &dyn mod_api::Host) -> Result<Self, String> {
        if view.get("Materials").and_then(Nbt::as_string) != Some("Alpha") {
            return Err("expected an Alpha-materials classic schematic".into());
        }
        let ([width, _, length], volume) = schematic_size(view)?;
        let array = |name: &str, length: usize| {
            view.get(name)
                .and_then(Nbt::as_bytes)
                .filter(|data| data.len() == length)
                .ok_or_else(|| format!("invalid classic schematic {name} length"))
        };
        let blocks = array("Blocks", volume)?;
        let metadata = array("Data", volume)?;
        let high = view
            .get("AddBlocks")
            .map(|_| array("AddBlocks", volume.div_ceil(2)))
            .transpose()?;
        let offset = |key: &str| match view.get(key) {
            Some(Nbt::Int(x)) => Ok(*x),
            None => Ok(0),
            _ => Err(format!("invalid classic schematic {key}")),
        };
        let origin = Position {
            x: offset("WEOffsetX")?,
            y: offset("WEOffsetY")?,
            z: offset("WEOffsetZ")?,
        };
        let mut aliases = std::collections::HashMap::new();
        if let Some(mapping) = view.get("SchematicaMapping") {
            for (name, value) in mapping.as_compound().ok_or("invalid SchematicaMapping")? {
                let id = value
                    .as_i32()
                    .filter(|id| (0..4096).contains(id))
                    .ok_or("invalid mapped block ID")? as u16;
                if aliases.insert(id, name.as_str()).is_some() {
                    return Err(format!("duplicate mapped block ID {id}"));
                }
            }
        }
        let mut states = std::collections::HashMap::new();
        let mut decoded = Vec::with_capacity(volume);
        for (i, (&low, &data)) in blocks.iter().zip(metadata).enumerate() {
            let upper = high.map_or(0, |n| {
                if i % 2 == 0 {
                    n[i / 2] >> 4
                } else {
                    n[i / 2] & 15
                }
            });
            let id = (u16::from(upper) << 8) | u16::from(low);
            let state = match states.entry((id, data & 15)) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => entry.insert(
                    legacy_block_state(host, id, data & 15, aliases.get(&id).copied())?,
                ),
            };
            let i = i as i32;
            let offset = origin
                .offset(i % width, i / (width * length), (i / width) % length)
                .ok_or("classic schematic offset overflows")?;
            decoded.push(BlueprintBlock {
                offset,
                block: state.clone(),
            });
        }
        Ok(Self {
            name: String::new(),
            blocks: decoded,
        })
    }

    fn parse_sponge(view: &Nbt) -> Result<Self, String> {
        let ([width, _, length], volume) = schematic_size(view)?;
        let (container, data_key, offset) = if view.get("Version").and_then(Nbt::as_i32) == Some(3)
        {
            let offset = match view.get("Offset") {
                None => [0; 3],
                Some(Nbt::IntArray(values)) => values
                    .as_slice()
                    .try_into()
                    .map_err(|_| "schematic Offset must contain three coordinates")?,
                Some(_) => return Err("invalid schematic Offset".to_owned()),
            };
            let Some(blocks) = view.get("Blocks") else {
                return Ok(Self {
                    name: String::new(),
                    blocks: Vec::new(),
                });
            };
            (blocks, "Data", offset)
        } else {
            (view, "BlockData", [0; 3])
        };
        let palette = container
            .get("Palette")
            .and_then(Nbt::as_compound)
            .ok_or_else(|| "schematic has no block palette".to_owned())?;
        let mut names = std::collections::HashMap::with_capacity(palette.len());
        for (name, index) in palette {
            let index = index
                .as_i32()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(|| "invalid schematic palette index".to_owned())?;
            let state = if name.contains(':') {
                name.clone()
            } else {
                format!("minecraft:{name}")
            };
            if names.insert(index, state).is_some() {
                return Err("duplicate schematic palette index".to_owned());
            }
        }
        let data = container
            .get(data_key)
            .and_then(Nbt::as_bytes)
            .ok_or_else(|| format!("schematic has no {data_key} palette stream"))?;
        let mut cursor = 0;
        let mut blocks = Vec::new();
        for index in 0..volume as i32 {
            let palette_index = nbt::read_varint(data, &mut cursor)?;
            let name = names
                .get(&palette_index)
                .ok_or_else(|| format!("schematic block {index} palette index is out of range"))?;
            let relative = [
                index % width,
                index / (width * length),
                (index / width) % length,
            ];
            let mut coords = offset;
            for (coord, delta) in coords.iter_mut().zip(relative) {
                *coord = coord
                    .checked_add(delta)
                    .ok_or("schematic Offset overflow")?;
            }
            let [x, y, z] = coords;
            blocks.push(BlueprintBlock {
                offset: Position { x, y, z },
                block: name.clone(),
            });
        }
        if cursor != data.len() {
            return Err("extra schematic block data".to_owned());
        }
        let blueprint = Self {
            name: String::new(),
            blocks,
        };
        blueprint.validate()?;
        Ok(blueprint)
    }

    fn parse_litematic(root: Nbt) -> Result<Self, String> {
        let regions = root
            .get("Regions")
            .and_then(Nbt::as_compound)
            .ok_or_else(|| "litematic has no regions compound".to_owned())?;
        if regions.is_empty() {
            return Err("litematic has no regions".to_owned());
        }
        let mut decoded = Vec::with_capacity(regions.len());
        let mut minimum = [i32::MAX; 3];
        for (name, region) in regions {
            let region = region
                .as_compound()
                .ok_or_else(|| format!("litematic region {name} is not a compound"))?;
            let position = region_position(region)?;
            let size = region_size(region)?;
            let origin = [
                effective_origin(position[0], size[0])?,
                effective_origin(position[1], size[1])?,
                effective_origin(position[2], size[2])?,
            ];
            minimum[0] = minimum[0].min(origin[0]);
            minimum[1] = minimum[1].min(origin[1]);
            minimum[2] = minimum[2].min(origin[2]);
            decoded.push((name, region, origin, size));
        }
        let mut blocks = Vec::new();
        // Overlapping regions can describe the same cell. Preserve a solid
        // block when another region covers it with air.
        let mut occupied = (decoded.len() > 1).then(std::collections::HashMap::new);
        for (name, region, origin, size) in decoded {
            let palette = region
                .get("BlockStatePalette")
                .and_then(Nbt::as_list)
                .ok_or_else(|| format!("litematic region {name} has no block palette"))?;
            let palette = palette
                .iter()
                .map(block_state_name)
                .collect::<Result<Vec<_>, _>>()?;
            let block_states = region
                .get("BlockStates")
                .and_then(Nbt::as_long_array)
                .ok_or_else(|| format!("litematic region {name} has no BlockStates"))?;
            let dimensions = size.map(|value| value.unsigned_abs() as usize);
            let volume = dimensions[0]
                .checked_mul(dimensions[1])
                .and_then(|value| value.checked_mul(dimensions[2]))
                .ok_or_else(|| format!("litematic region {name} dimensions overflow"))?;
            if volume > 1_000_000 {
                return Err(format!("litematic region {name} is too large"));
            }
            let bits = bits_per_palette_entry(palette.len())?;
            for index in 0..volume {
                let palette_index = packed_palette_index(block_states, bits, index)?;
                let Some(block) = palette.get(palette_index) else {
                    continue;
                };
                let x = index % dimensions[0];
                let z = (index / dimensions[0]) % dimensions[2];
                let y = index / (dimensions[0] * dimensions[2]);
                let x = i32::try_from(x).map_err(|_| "litematic x index overflow".to_owned())?;
                let y = i32::try_from(y).map_err(|_| "litematic y index overflow".to_owned())?;
                let z = i32::try_from(z).map_err(|_| "litematic z index overflow".to_owned())?;
                let offset = Position {
                    x: origin[0]
                        .checked_add(x)
                        .and_then(|value| value.checked_sub(minimum[0]))
                        .ok_or_else(|| "litematic x position overflow".to_owned())?,
                    y: origin[1]
                        .checked_add(y)
                        .and_then(|value| value.checked_sub(minimum[1]))
                        .ok_or_else(|| "litematic y position overflow".to_owned())?,
                    z: origin[2]
                        .checked_add(z)
                        .and_then(|value| value.checked_sub(minimum[2]))
                        .ok_or_else(|| "litematic z position overflow".to_owned())?,
                };
                if let Some(occupied) = &mut occupied {
                    if let Some(&slot) = occupied.get(&offset) {
                        let previous: &mut BlueprintBlock = &mut blocks[slot];
                        if is_air_block(block) {
                            continue;
                        }
                        if !is_air_block(&previous.block) {
                            return Err(format!(
                                "litematic has duplicate solid blocks at {offset:?}"
                            ));
                        }
                        previous.block.clone_from(block);
                        continue;
                    }
                    occupied.insert(offset, blocks.len());
                }
                if blocks.len() == 1_000_000 {
                    return Err("litematic exceeds the build volume limit".into());
                }
                blocks.push(BlueprintBlock {
                    offset,
                    block: block.clone(),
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
        self.ordered_blocks()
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

    fn ordered_blocks(&self) -> Vec<&BlueprintBlock> {
        let mut blocks: Vec<_> = self.blocks.iter().collect();
        blocks.sort_unstable_by_key(|block| (block.offset.y, block.offset.z, block.offset.x));
        blocks
    }

    /// Index only columns containing a block. Sparse schematics can span distant coordinates.
    pub(crate) fn map_art_mask(&self) -> impl Fn(Position) -> bool + use<> {
        let mut tops = std::collections::HashMap::<_, i32>::new();
        for cell in &self.blocks {
            let id = cell.block.split('[').next().unwrap_or(&cell.block);
            if !crate::observation::is_air_id(id) {
                let p = cell.offset;
                let top = tops.entry((p.x, p.z)).or_insert(p.y);
                *top = (*top).max(p.y);
            }
        }
        move |p| tops.get(&(p.x, p.z)).is_some_and(|top| p.y >= *top)
    }

    fn oriented_origin(&self, origin: Position, high: [bool; 3]) -> [i64; 3] {
        let mut base = [origin.x, origin.y, origin.z].map(i64::from);
        if !self.blocks.is_empty() && high.contains(&true) {
            let max = self.blocks.iter().fold([i32::MIN; 3], |max, b| {
                let p = b.offset;
                [max[0].max(p.x), max[1].max(p.y), max[2].max(p.z)]
            });
            for i in 0..3 {
                if high[i] {
                    base[i] -= i64::from(max[i]);
                }
            }
        }
        base
    }

    pub(crate) fn oriented_actions(
        &self,
        origin: Position,
        high: [bool; 3],
        transform: crate::transform::Transform,
        mut include: impl FnMut(Position, Position) -> bool,
    ) -> Result<Vec<BuildAction<'_>>, String> {
        let base = self.oriented_origin(origin, high);
        let bounds = transform.active().then(|| {
            self.blocks
                .iter()
                .fold(([i32::MAX; 2], [i32::MIN; 2]), |(lo, hi), cell| {
                    let p = cell.offset;
                    (
                        [lo[0].min(p.x), lo[1].min(p.z)],
                        [hi[0].max(p.x), hi[1].max(p.z)],
                    )
                })
        });
        let coordinate = |i: usize, delta: i64| {
            i32::try_from(base[i] + delta)
                .map_err(|_| "schematic exceeds the world coordinate range".to_owned())
        };
        let mut actions = Vec::new();
        for cell in &self.blocks {
            let p = cell.offset;
            let position = Position {
                x: coordinate(0, p.x.into())?,
                y: coordinate(1, p.y.into())?,
                z: coordinate(2, p.z.into())?,
            };
            if include(p, position) {
                let position = if let Some((min, max)) = bounds {
                    let [x, z] = transform.offset(p, min, max, high);
                    Position {
                        x: coordinate(0, x)?,
                        z: coordinate(2, z)?,
                        ..position
                    }
                } else {
                    position
                };
                actions.push(BuildAction {
                    position,
                    block: &cell.block,
                });
            }
        }
        actions.sort_unstable_by_key(|action| {
            let p = action.position;
            (p.y, p.z, p.x)
        });
        Ok(actions)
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

// A saved 1.12 falling block carries both the numeric block ID and metadata.
// Let Sunrise resolve each distinct pair using the installed game's data fixers.
fn legacy_block_state(
    host: &dyn mod_api::Host,
    id: u16,
    data: u8,
    mapped: Option<&str>,
) -> Result<String, String> {
    use mod_api::{Compound, NbtDataType, Tag};
    if mapped == Some("minecraft:air") || (id == 0 && mapped.is_none()) {
        return Ok("minecraft:air".into());
    }
    let unknown = || {
        format!(
            "unsupported classic block {id}:{data} ({})",
            mapped.unwrap_or("numeric ID")
        )
    };
    let mut saved = Compound::new();
    saved.insert("id".into(), Tag::String("minecraft:falling_block".into()));
    match mapped {
        Some(name) if name.starts_with("minecraft:") => {
            saved.insert("Block".into(), Tag::String(name.into()));
        }
        Some(_) => return Err(unknown()),
        None if id <= 255 => {
            saved.insert("TileID".into(), Tag::Int(i32::from(id)));
        }
        None => return Err(unknown()),
    }
    saved.insert("Data".into(), Tag::Byte(data as i8));
    let fixed = host
        .upgrade_nbt(NbtDataType::Entity, 1343, saved)
        .map_err(|e| format!("upgrading classic block {id}:{data}: {e:?}"))?;
    let tag = Tag::Compound(fixed);
    let state = tag
        .get("block_state")
        .or_else(|| tag.get("BlockState"))
        .ok_or_else(unknown)?;
    let Some(Tag::String(name)) = state.get("id").or_else(|| state.get("Name")) else {
        return Err(unknown());
    };
    let mut name = String::from_utf16(&name.0).map_err(|_| unknown())?;
    if name == "minecraft:air" {
        return Err(unknown());
    }
    if let Some(Tag::Compound(props)) = state.get("properties").or_else(|| state.get("Properties"))
    {
        let mut properties = Vec::new();
        for (key, value) in props {
            let Tag::String(value) = value else {
                return Err(unknown());
            };
            properties.push(format!(
                "{}={}",
                String::from_utf16(&key.0).map_err(|_| unknown())?,
                String::from_utf16(&value.0).map_err(|_| unknown())?
            ));
        }
        if !properties.is_empty() {
            properties.sort_unstable();
            name.push('[');
            name.push_str(&properties.join(","));
            name.push(']');
        }
    }
    Ok(name)
}

fn schematic_size(view: &Nbt) -> Result<([i32; 3], usize), String> {
    let dimension = |key| match view.get(key) {
        Some(Nbt::Short(value)) if *value != 0 => Ok(i32::from(*value as u16)),
        Some(Nbt::Int(value)) if (1..=65535).contains(value) => Ok(*value),
        _ => Err(format!("invalid schematic {key}")),
    };
    let size = [
        dimension("Width")?,
        dimension("Height")?,
        dimension("Length")?,
    ];
    let volume = size.map(i64::from).into_iter().product::<i64>();
    if volume > 1_000_000 {
        return Err("schematic exceeds the build volume limit".into());
    }
    Ok((size, volume as usize))
}

fn decompress_litematic(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = flate2::read::GzDecoder::new(bytes);
        let mut decompressed = Vec::new();
        decoder
            .read_to_end(&mut decompressed)
            .map_err(|error| format!("litematic gzip: {error}"))?;
        Ok(decompressed)
    } else {
        Ok(bytes.to_vec())
    }
}

fn region_position(region: &std::collections::BTreeMap<String, Nbt>) -> Result<[i32; 3], String> {
    let Some(position) = region.get("Position").and_then(Nbt::as_compound) else {
        return Ok([0; 3]);
    };
    Ok([
        compound_coordinate(position, "x")?,
        compound_coordinate(position, "y")?,
        compound_coordinate(position, "z")?,
    ])
}

fn region_size(region: &std::collections::BTreeMap<String, Nbt>) -> Result<[i32; 3], String> {
    let size = region
        .get("Size")
        .and_then(Nbt::as_compound)
        .ok_or_else(|| "litematic region has no Size compound".to_owned())?;
    let size = [
        compound_coordinate(size, "x")?,
        compound_coordinate(size, "y")?,
        compound_coordinate(size, "z")?,
    ];
    if size.contains(&0) || size.contains(&i32::MIN) {
        return Err("litematic region has invalid Size".to_owned());
    }
    Ok(size)
}

fn compound_coordinate(
    values: &std::collections::BTreeMap<String, Nbt>,
    name: &str,
) -> Result<i32, String> {
    values
        .get(name)
        .and_then(Nbt::as_i32)
        .ok_or_else(|| format!("litematic vector missing {name}"))
}

fn effective_origin(position: i32, size: i32) -> Result<i32, String> {
    if size < 0 {
        position
            .checked_add(size)
            .and_then(|value| value.checked_add(1))
            .ok_or_else(|| "litematic region origin overflow".to_owned())
    } else {
        Ok(position)
    }
}

fn block_state_name(state: &Nbt) -> Result<String, String> {
    let state = state
        .as_compound()
        .ok_or_else(|| "litematic palette entry is not a compound".to_owned())?;
    let name = state
        .get("Name")
        .and_then(Nbt::as_string)
        .ok_or_else(|| "litematic palette entry has no Name".to_owned())?;
    let name = if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    };
    let Some(properties) = state.get("Properties").and_then(Nbt::as_compound) else {
        return Ok(name);
    };
    let mut result = name;
    let mut first = true;
    for (key, value) in properties {
        let Some(value) = value.as_string() else {
            continue;
        };
        result.push(if first { '[' } else { ',' });
        first = false;
        result.push_str(key);
        result.push('=');
        result.push_str(value);
    }
    if !first {
        result.push(']');
    }
    Ok(result)
}

fn is_air_block(block: &str) -> bool {
    matches!(
        block.split_once('[').map_or(block, |(name, _)| name),
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

fn bits_per_palette_entry(palette_len: usize) -> Result<u32, String> {
    if palette_len == 0 {
        return Err("litematic block palette is empty".to_owned());
    }
    let bits = usize::BITS - (palette_len.saturating_sub(1)).leading_zeros();
    if bits >= 64 {
        return Err("litematic block palette is too large".to_owned());
    }
    Ok(bits.max(2))
}

fn packed_palette_index(values: &[i64], bits: u32, index: usize) -> Result<usize, String> {
    let start = index
        .checked_mul(bits as usize)
        .ok_or_else(|| "litematic BlockStates index overflow".to_owned())?;
    let word = start / 64;
    let shift = start % 64;
    let first = values
        .get(word)
        .copied()
        .ok_or_else(|| "litematic BlockStates is truncated".to_owned())? as u64;
    let mut value = first >> shift;
    if shift + bits as usize > 64 {
        let second = values
            .get(word + 1)
            .copied()
            .ok_or_else(|| "litematic BlockStates is truncated".to_owned())?
            as u64;
        value |= second << (64 - shift);
    }
    let mask = (1_u64 << bits) - 1;
    usize::try_from(value & mask).map_err(|_| "litematic palette index overflow".to_owned())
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
    String(String),
    List(Vec<Nbt>),
    Compound(std::collections::BTreeMap<String, Nbt>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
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

    fn as_string(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[Nbt]> {
        match self {
            Self::List(values) => Some(values),
            _ => None,
        }
    }

    fn as_long_array(&self) -> Option<&[i64]> {
        match self {
            Self::LongArray(values) => Some(values),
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
                8 => Ok(Nbt::String(self.string()?)),
                9 => {
                    let element = self.u8()?;
                    let length = self.i32()?;
                    if length < 0 {
                        return Err("negative NBT list length".to_owned());
                    }
                    let mut values = Vec::with_capacity(length as usize);
                    for _ in 0..length {
                        values.push(self.value(element)?);
                    }
                    Ok(Nbt::List(values))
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
                    let bytes = self.take((length as usize).saturating_mul(4))?;
                    Ok(Nbt::IntArray(
                        bytes
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .copied()
                            .map(i32::from_be_bytes)
                            .collect(),
                    ))
                }
                12 => {
                    let length = self.i32()?;
                    if length < 0 {
                        return Err("negative NBT long-array length".to_owned());
                    }
                    let mut values = Vec::with_capacity(length as usize);
                    for _ in 0..length {
                        values.push(self.i64()?);
                    }
                    Ok(Nbt::LongArray(values))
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
            if shift == 28 && byte > 7 {
                return Err("invalid schematic palette index".to_owned());
            }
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
    use std::io::Write;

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
    fn high_origin_aligns_selected_axes_without_reflecting_or_clamping() {
        let bp = Blueprint::parse(r#"{"blocks":[{"offset":{"x":-3,"y":4,"z":6},"block":"oak_log[axis=x]"},{"offset":{"x":-1,"y":7,"z":9},"block":"air"}]}"#).unwrap();
        let origin = Position {
            x: 10,
            y: 20,
            z: 30,
        };
        let actions = bp
            .oriented_actions(origin, [true, false, true], Default::default(), |_, _| true)
            .unwrap();
        assert_eq!(
            actions[0],
            BuildAction {
                position: Position { x: 8, y: 24, z: 27 },
                block: "oak_log[axis=x]"
            }
        );
        assert_eq!(
            actions[1].position,
            Position {
                x: 10,
                y: 27,
                z: 30
            }
        );
        assert!(
            bp.oriented_actions(
                Position {
                    x: i32::MIN,
                    ..origin
                },
                [true, false, false],
                Default::default(),
                |_, _| true,
            )
            .is_err()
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

    #[test]
    fn sponge_versions_decode_their_own_palette_stream_and_origin() {
        let palette = Nbt::Compound(
            [
                ("minecraft:air".into(), Nbt::Int(2)),
                ("oak_log[axis=z]".into(), Nbt::Int(180)),
            ]
            .into(),
        );
        for version in [2, 3] {
            let mut root = std::collections::BTreeMap::from([
                ("Version".to_owned(), Nbt::Int(version)),
                ("Width".to_owned(), Nbt::Short(1)),
                ("Length".to_owned(), Nbt::Short(2)),
                ("Height".to_owned(), Nbt::Short(1)),
            ]);
            let data = Nbt::ByteArray(vec![2, 0xb4, 1]);
            let expected = if version == 2 {
                root.insert("Palette".into(), palette.clone());
                root.insert("BlockData".into(), data);
                Position { x: 0, y: 0, z: 1 }
            } else {
                root.insert("Offset".into(), Nbt::IntArray(vec![-2, 7, 9]));
                root.insert(
                    "Blocks".into(),
                    Nbt::Compound(
                        [("Palette".into(), palette.clone()), ("Data".into(), data)].into(),
                    ),
                );
                Position { x: -2, y: 7, z: 10 }
            };
            let schematic = Blueprint::parse_sponge(&Nbt::Compound(root)).unwrap();
            assert_eq!(
                schematic.blocks,
                [
                    BlueprintBlock {
                        block: "minecraft:air".into(),
                        offset: Position {
                            z: expected.z - 1,
                            ..expected
                        }
                    },
                    BlueprintBlock {
                        block: "minecraft:oak_log[axis=z]".into(),
                        offset: expected
                    }
                ]
            );
        }
    }

    #[test]
    fn parses_litematic_regions_and_packed_block_states() {
        let mut air = std::collections::BTreeMap::new();
        air.insert("Name".to_owned(), Nbt::String("minecraft:air".to_owned()));
        let mut stone = std::collections::BTreeMap::new();
        stone.insert("Name".to_owned(), Nbt::String("minecraft:stone".to_owned()));
        let mut properties = std::collections::BTreeMap::new();
        properties.insert("axis".to_owned(), Nbt::String("x".to_owned()));
        stone.insert("Properties".to_owned(), Nbt::Compound(properties));

        let mut region = std::collections::BTreeMap::new();
        region.insert(
            "Position".to_owned(),
            Nbt::Compound(
                [("x", 4), ("y", 8), ("z", -2)]
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), Nbt::Int(value)))
                    .collect(),
            ),
        );
        region.insert(
            "Size".to_owned(),
            Nbt::Compound(
                [("x", 2), ("y", 1), ("z", 1)]
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), Nbt::Int(value)))
                    .collect(),
            ),
        );
        region.insert(
            "BlockStatePalette".to_owned(),
            Nbt::List(vec![Nbt::Compound(air), Nbt::Compound(stone)]),
        );
        region.insert("BlockStates".to_owned(), Nbt::LongArray(vec![4]));
        let mut regions = std::collections::BTreeMap::new();
        // These empty regions overlap the solid region in both load orders.
        let mut empty_region = region.clone();
        empty_region.insert("BlockStates".to_owned(), Nbt::LongArray(vec![0]));
        regions.insert("first".to_owned(), Nbt::Compound(empty_region.clone()));
        regions.insert("middle".to_owned(), Nbt::Compound(region));
        regions.insert("third".to_owned(), Nbt::Compound(empty_region));
        let root = Nbt::Compound(
            [("Regions".to_owned(), Nbt::Compound(regions))]
                .into_iter()
                .collect(),
        );

        let blueprint = Blueprint::parse_litematic(root).unwrap();
        assert_eq!(blueprint.blocks.len(), 2);
        assert_eq!(blueprint.blocks[0].block, "minecraft:air");
        assert_eq!(blueprint.blocks[1].offset, Position { x: 1, y: 0, z: 0 });
        assert_eq!(blueprint.blocks[1].block, "minecraft:stone[axis=x]");
    }

    #[test]
    fn litematic_packed_indices_cross_long_boundaries() {
        let index = 9;
        let bits = 7;
        let start = index * bits as usize;
        let value = 93_u64;
        let mut words = vec![0_i64; 2];
        words[start / 64] |= (value << (start % 64)) as i64;
        words[1] |= (value >> (64 - start % 64)) as i64;
        assert_eq!(
            packed_palette_index(&words, bits, index).unwrap(),
            value as usize
        );
    }

    #[test]
    fn decompresses_gzip_litematic_payloads() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(b"litematic").unwrap();
        let compressed = encoder.finish().unwrap();
        assert_eq!(decompress_litematic(&compressed).unwrap(), b"litematic");
    }

    #[test]
    fn rejects_oversized_litematic_regions_and_palettes() {
        assert!(bits_per_palette_entry(usize::MAX).is_err());
        let mut region = std::collections::BTreeMap::new();
        region.insert(
            "Size".to_owned(),
            Nbt::Compound(
                [("x", 1_001), ("y", 1_000), ("z", 1_000)]
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), Nbt::Int(value)))
                    .collect(),
            ),
        );
        region.insert(
            "BlockStatePalette".to_owned(),
            Nbt::List(vec![Nbt::Compound(
                [("Name".to_owned(), Nbt::String("minecraft:air".to_owned()))]
                    .into_iter()
                    .collect(),
            )]),
        );
        region.insert("BlockStates".to_owned(), Nbt::LongArray(vec![0]));
        let mut regions = std::collections::BTreeMap::new();
        regions.insert("large".to_owned(), Nbt::Compound(region));
        let root = Nbt::Compound(
            [("Regions".to_owned(), Nbt::Compound(regions))]
                .into_iter()
                .collect(),
        );
        assert!(Blueprint::parse_litematic(root).is_err());
    }
}
