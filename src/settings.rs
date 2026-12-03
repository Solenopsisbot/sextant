use std::collections::BTreeMap;
use std::sync::Arc;

use crate::transform::{Mirror, Rotation};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct SchematicExtension(Arc<str>);

impl TryFrom<String> for SchematicExtension {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s.is_empty()
            || !s
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err("expected a filename extension without a dot or path separator");
        }
        Ok(Self(s.into()))
    }
}

impl Serialize for SchematicExtension {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl AsRef<str> for SchematicExtension {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Sorted resource locations. Settings snapshots share the list between player ticks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct BlockList(Arc<Vec<String>>);

impl Serialize for BlockList {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl TryFrom<Vec<String>> for BlockList {
    type Error = &'static str;

    fn try_from(mut entries: Vec<String>) -> Result<Self, Self::Error> {
        for id in &mut entries {
            normalize_block_id(id)?;
        }
        entries.sort_unstable();
        entries.dedup();
        Ok(Self(entries.into()))
    }
}

fn normalize_block_id(id: &mut String) -> Result<(), &'static str> {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id.as_str()));
    let valid = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b);
    if namespace.is_empty()
        || path.is_empty()
        || !namespace.bytes().all(valid)
        || !path.bytes().all(|b| valid(b) || b == b'/')
    {
        return Err("invalid block resource location");
    }
    if namespace == "minecraft" && id.contains(':') {
        *id = path.to_owned();
    }
    Ok(())
}

/// Source block to ordered material choices. Keys use the same names as block list settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "BTreeMap<String, Vec<String>>")]
pub struct BlockMap(Arc<BTreeMap<String, Vec<String>>>);

impl TryFrom<BTreeMap<String, Vec<String>>> for BlockMap {
    type Error = &'static str;

    fn try_from(entries: BTreeMap<String, Vec<String>>) -> Result<Self, Self::Error> {
        let mut normalized = BTreeMap::new();
        for (mut source, mut choices) in entries {
            normalize_block_id(&mut source)?;
            if choices.is_empty() {
                return Err("expected at least one substitute");
            }
            for choice in &mut choices {
                normalize_block_id(choice)?;
            }
            if normalized.insert(source, choices).is_some() {
                return Err("duplicate substitution source");
            }
        }
        Ok(Self(Arc::new(normalized)))
    }
}

impl Serialize for BlockMap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl BlockMap {
    fn parse(value: &str) -> Option<Self> {
        if matches!(value.trim(), "{}" | "[]" | "") {
            return Some(Self::default());
        }
        let mut entries = BTreeMap::new();
        let mut choices = None;
        for token in value.split(',') {
            let block = if let Some((source, first)) = token.split_once("->") {
                let std::collections::btree_map::Entry::Vacant(entry) =
                    entries.entry(source.trim().to_owned())
                else {
                    return None;
                };
                choices = Some(entry.insert(Vec::new()));
                first
            } else {
                token
            };
            choices.as_mut()?.push(block.trim().to_owned());
        }
        Self::try_from(entries).ok()
    }

    pub(crate) fn choices(&self, source: &str) -> &[String] {
        self.0
            .get(source.strip_prefix("minecraft:").unwrap_or(source))
            .map_or(&[], Vec::as_slice)
    }
}

impl std::fmt::Display for BlockMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            return f.write_str("{}");
        }
        for (index, (source, choices)) in self.0.iter().enumerate() {
            if index != 0 {
                f.write_str(",")?;
            }
            write!(f, "{source}->{}", choices.join(","))?;
        }
        Ok(())
    }
}

impl BlockList {
    pub(crate) fn contains(&self, id: &str) -> bool {
        let key = id.strip_prefix("minecraft:").unwrap_or(id);
        self.0
            .binary_search_by(|entry| entry.as_str().cmp(key))
            .is_ok()
    }
}

/// Appearance of the client’s selected goal and remaining route.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PathDisplay {
    pub render_selection_boxes: bool,
    pub render_selection_boxes_ignore_depth: bool,
    pub color_blocks_to_break: [u8; 3],
    pub color_blocks_to_place: [u8; 3],
    pub color_blocks_to_walk_into: [u8; 3],
    pub render_selection: bool,
    pub render_selection_corners: bool,
    pub render_selection_ignore_depth: bool,
    pub color_selection: [u8; 3],
    pub color_selection_pos1: [u8; 3],
    pub color_selection_pos2: [u8; 3],
    pub selection_opacity: f32,
    pub selection_line_width: f32,
    pub render_goal: bool,
    pub render_goal_animated: bool,
    pub render_goal_ignore_depth: bool,
    #[serde(rename = "renderGoalXZBeacon")]
    pub render_goal_xz_beacon: bool,
    pub color_goal_box: [u8; 3],
    pub color_inverted_goal_box: [u8; 3],
    pub goal_render_line_width_pixels: f32,
    pub y_level_box_size: f64,
    pub render_path: bool,
    pub render_path_as_line: bool,
    pub render_path_ignore_depth: bool,
    pub fade_path: bool,
    pub color_current_path: [u8; 3],
    pub path_render_line_width_pixels: f32,
}

impl Default for PathDisplay {
    fn default() -> Self {
        Self {
            render_selection_boxes: true,
            render_selection_boxes_ignore_depth: true,
            color_blocks_to_break: [255, 0, 0],
            color_blocks_to_place: [0, 255, 0],
            color_blocks_to_walk_into: [255, 0, 255],
            render_selection: true,
            render_selection_corners: true,
            render_selection_ignore_depth: true,
            color_selection: [0, 255, 255],
            color_selection_pos1: [0, 0, 0],
            color_selection_pos2: [255, 200, 0],
            selection_opacity: 0.5,
            selection_line_width: 2.0,
            render_goal: true,
            render_goal_animated: true,
            render_goal_ignore_depth: true,
            render_goal_xz_beacon: false,
            color_goal_box: [0, 255, 0],
            color_inverted_goal_box: [255, 0, 0],
            goal_render_line_width_pixels: 3.0,
            y_level_box_size: 15.0,
            render_path: true,
            render_path_as_line: false,
            render_path_ignore_depth: true,
            fade_path: false,
            color_current_path: [255, 0, 0],
            path_render_line_width_pixels: 5.0,
        }
    }
}

/// Navigation settings use Baritone-compatible names so existing profiles can be translated without a
/// second vocabulary. The values are consumed by the clean-room planner and action executor.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct NavigationSettings {
    #[serde(flatten)]
    pub path_display: PathDisplay,
    #[serde(rename = "chatControl")]
    pub chat_control: bool,
    #[serde(rename = "chatControlAnyway")]
    pub chat_control_anyway: bool,
    pub prefix: Arc<str>,
    #[serde(rename = "prefixControl")]
    pub prefix_control: bool,
    #[serde(rename = "allowBreak")]
    pub allow_break: bool,
    #[serde(rename = "allowBreakAnyway")]
    pub allow_break_anyway: BlockList,
    #[serde(rename = "blocksToDisallowBreaking")]
    pub blocks_to_disallow_breaking: BlockList,
    #[serde(rename = "blocksToAvoid")]
    pub blocks_to_avoid: BlockList,
    #[serde(rename = "blocksToAvoidBreaking")]
    pub blocks_to_avoid_breaking: BlockList,
    #[serde(rename = "avoidBreakingMultiplier")]
    pub avoid_breaking_multiplier: f64,
    #[serde(rename = "assumeExternalAutoTool")]
    pub assume_external_auto_tool: bool,
    #[serde(rename = "autoTool")]
    pub auto_tool: bool,
    #[serde(rename = "useSwordToMine")]
    pub use_sword_to_mine: bool,
    #[serde(rename = "itemSaver")]
    pub item_saver: bool,
    #[serde(rename = "itemSaverThreshold")]
    pub item_saver_threshold: u32,
    #[serde(rename = "acceptableThrowawayItems")]
    pub acceptable_throwaway_items: BlockList,
    #[serde(rename = "blockPlacementPenalty")]
    pub block_placement_penalty: f64,
    #[serde(rename = "jumpPenalty")]
    pub jump_penalty: f64,
    #[serde(rename = "buildSubstitutes")]
    pub build_substitutes: BlockMap,
    #[serde(rename = "buildValidSubstitutes")]
    pub build_valid_substitutes: BlockMap,
    #[serde(rename = "buildSchematicMirror")]
    pub build_schematic_mirror: Mirror,
    #[serde(rename = "buildSchematicRotation")]
    pub build_schematic_rotation: Rotation,
    #[serde(rename = "schematicFallbackExtension")]
    pub schematic_fallback_extension: SchematicExtension,
    #[serde(rename = "schematicOrientationX")]
    pub schematic_orientation_x: bool,
    #[serde(rename = "schematicOrientationY")]
    pub schematic_orientation_y: bool,
    #[serde(rename = "schematicOrientationZ")]
    pub schematic_orientation_z: bool,
    #[serde(rename = "buildRepeat")]
    pub build_repeat: [i32; 3],
    #[serde(rename = "buildRepeatCount")]
    pub build_repeat_count: i32,
    #[serde(rename = "buildRepeatSneaky")]
    pub build_repeat_sneaky: bool,
    #[serde(rename = "buildInLayers")]
    pub build_in_layers: bool,
    #[serde(rename = "layerOrder")]
    pub layer_order: bool,
    #[serde(rename = "layerHeight")]
    pub layer_height: u32,
    #[serde(rename = "startAtLayer")]
    pub start_at_layer: u32,
    #[serde(rename = "skipFailedLayers")]
    pub skip_failed_layers: bool,
    #[serde(rename = "buildOnlySelection")]
    pub build_only_selection: bool,
    #[serde(rename = "mapArtMode")]
    pub map_art_mode: bool,
    #[serde(rename = "buildIgnoreProperties")]
    pub build_ignore_properties: Arc<[String]>,
    #[serde(rename = "buildIgnoreDirection")]
    pub build_ignore_direction: bool,
    #[serde(rename = "buildIgnoreExisting")]
    pub build_ignore_existing: bool,
    #[serde(rename = "buildSkipBlocks")]
    pub build_skip_blocks: BlockList,
    #[serde(rename = "buildIgnoreBlocks")]
    pub build_ignore_blocks: BlockList,
    #[serde(rename = "okIfAir")]
    pub ok_if_air: BlockList,
    #[serde(rename = "okIfWater")]
    pub ok_if_water: bool,
    #[serde(rename = "allowPlace")]
    pub allow_place: bool,
    pub backfill: bool,
    #[serde(rename = "allowInventory")]
    pub allow_inventory: bool,
    #[serde(rename = "ticksBetweenInventoryMoves")]
    pub ticks_between_inventory_moves: u32,
    #[serde(rename = "allowSprint")]
    pub allow_sprint: bool,
    #[serde(rename = "sprintAscends")]
    pub sprint_ascends: bool,
    #[serde(rename = "sprintJumping")]
    pub sprint_jumping: bool,
    #[serde(rename = "sprintJumpingDiagonals")]
    pub sprint_jumping_diagonals: bool,
    #[serde(rename = "allowJump")]
    pub allow_jump: bool,
    #[serde(rename = "assumeStep")]
    pub assume_step: bool,
    #[serde(rename = "allowWalkOnBottomSlab")]
    pub allow_walk_on_bottom_slab: bool,
    #[serde(rename = "allowParkour")]
    pub allow_parkour: bool,
    #[serde(rename = "allowParkourAscend")]
    pub allow_parkour_ascend: bool,
    #[serde(rename = "allowDownward")]
    pub allow_downward: bool,
    #[serde(rename = "allowDiagonalAscend")]
    pub allow_diagonal_ascend: bool,
    #[serde(rename = "allowDiagonalDescend")]
    pub allow_diagonal_descend: bool,
    #[serde(rename = "allowWater")]
    pub allow_water: bool,
    #[serde(rename = "allowLava")]
    pub allow_lava: bool,
    #[serde(rename = "blacklistClosestOnFailure")]
    pub blacklist_closest_on_failure: bool,
    #[serde(rename = "mineDropLoiterDurationMSThanksLouca")]
    pub mine_drop_loiter_ms: u64,
    #[serde(rename = "replantCrops")]
    pub replant_crops: bool,
    #[serde(rename = "replantNetherWart")]
    pub replant_nether_wart: bool,
    #[serde(rename = "doBedWaypoints")]
    pub do_bed_waypoints: bool,
    #[serde(rename = "doDeathWaypoints")]
    pub do_death_waypoints: bool,
    #[serde(rename = "chunkCaching")]
    pub chunk_caching: bool,
    #[serde(rename = "minYLevelWhileMining")]
    pub min_y_level_while_mining: i32,
    #[serde(rename = "maxYLevelWhileMining")]
    pub max_y_level_while_mining: i32,
    #[serde(rename = "allowOnlyExposedOres")]
    pub allow_only_exposed_ores: bool,
    #[serde(rename = "allowOnlyExposedOresDistance")]
    pub allow_only_exposed_ores_distance: i32,
    #[serde(rename = "legitMine")]
    pub legit_mine: bool,
    #[serde(rename = "mineScanDroppedItems")]
    pub mine_scan_dropped_items: bool,
    #[serde(rename = "exploreForBlocks")]
    pub explore_for_blocks: bool,
    #[serde(rename = "legitMineYLevel")]
    pub legit_mine_y_level: i32,
    #[serde(rename = "legitMineIncludeDiagonals")]
    pub legit_mine_include_diagonals: bool,
    #[serde(rename = "maxFallHeightNoWater", alias = "maxFallHeight")]
    pub max_fall_height: u32,
    #[serde(rename = "maxSearchNodes")]
    pub max_search_nodes: usize,
    #[serde(rename = "followRadius")]
    pub follow_radius: u32,
    #[serde(rename = "followOffsetDistance")]
    pub follow_offset_distance: f64,
    #[serde(rename = "elytraAutoSwap")]
    pub elytra_auto_swap: bool,
    #[serde(rename = "elytraMinimumDurability")]
    pub elytra_minimum_durability: u32,
    #[serde(rename = "elytraAutoJump")]
    pub elytra_auto_jump: bool,
    #[serde(rename = "elytraFireworkSpeed")]
    pub elytra_firework_speed: f64,
    #[serde(rename = "elytraMinFireworksBeforeLanding")]
    pub elytra_min_fireworks: u32,
    #[serde(rename = "followOffsetDirection")]
    pub follow_offset_direction: f32,
    #[serde(rename = "followTargetMaxDistance")]
    pub follow_target_max_distance: u32,
    #[serde(rename = "exploreChunkSetMinimumSize")]
    pub explore_chunk_set_minimum_size: u32,
    #[serde(rename = "exploreMaintainY")]
    pub explore_maintain_y: i32,
    #[serde(rename = "worldExploringChunkOffset")]
    pub world_exploring_chunk_offset: i32,
    #[serde(rename = "axisHeight")]
    pub axis_height: i32,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        Self {
            path_display: PathDisplay::default(),
            chat_control: true,
            chat_control_anyway: false,
            prefix: Arc::from("#"),
            prefix_control: true,
            allow_break: true,
            allow_break_anyway: BlockList::default(),
            blocks_to_disallow_breaking: BlockList::default(),
            blocks_to_avoid: BlockList::try_from(vec!["tripwire".into()])
                .expect("valid default block"),
            blocks_to_avoid_breaking: BlockList::try_from(
                ["crafting_table", "furnace", "chest", "trapped_chest"]
                    .map(String::from)
                    .to_vec(),
            )
            .expect("valid default block ids"),
            avoid_breaking_multiplier: 0.1,
            assume_external_auto_tool: false,
            auto_tool: true,
            use_sword_to_mine: true,
            item_saver: false,
            item_saver_threshold: 10,
            block_placement_penalty: 20.0,
            jump_penalty: 2.0,
            acceptable_throwaway_items: BlockList::try_from(
                ["dirt", "cobblestone", "netherrack", "stone"]
                    .map(String::from)
                    .to_vec(),
            )
            .unwrap(),
            build_substitutes: BlockMap::default(),
            build_valid_substitutes: BlockMap::default(),
            build_schematic_mirror: Mirror::None,
            build_schematic_rotation: Rotation::None,
            schematic_fallback_extension: SchematicExtension("schematic".into()),
            schematic_orientation_x: false,
            schematic_orientation_y: false,
            schematic_orientation_z: false,
            build_repeat: [0; 3],
            build_repeat_count: -1,
            build_repeat_sneaky: true,
            build_in_layers: false,
            layer_order: false,
            layer_height: 1,
            start_at_layer: 0,
            skip_failed_layers: false,
            build_only_selection: false,
            map_art_mode: false,
            build_ignore_existing: false,
            build_ignore_properties: Arc::default(),
            build_ignore_direction: false,
            build_skip_blocks: BlockList::default(),
            build_ignore_blocks: BlockList::default(),
            ok_if_air: BlockList::default(),
            ok_if_water: false,
            allow_place: true,
            backfill: false,
            allow_inventory: false,
            ticks_between_inventory_moves: 1,
            allow_sprint: true,
            sprint_ascends: true,
            sprint_jumping: false,
            sprint_jumping_diagonals: true,
            allow_jump: true,
            assume_step: false,
            allow_walk_on_bottom_slab: true,
            allow_parkour: false,
            allow_parkour_ascend: true,
            allow_downward: true,
            allow_diagonal_ascend: false,
            allow_diagonal_descend: false,
            allow_water: false,
            allow_lava: false,
            blacklist_closest_on_failure: true,
            mine_drop_loiter_ms: 250,
            replant_crops: true,
            replant_nether_wart: false,
            do_bed_waypoints: true,
            do_death_waypoints: true,
            chunk_caching: true,
            min_y_level_while_mining: 0,
            max_y_level_while_mining: 2031,
            allow_only_exposed_ores: false,
            allow_only_exposed_ores_distance: 1,
            legit_mine: false,
            mine_scan_dropped_items: true,
            explore_for_blocks: true,
            legit_mine_y_level: -59,
            legit_mine_include_diagonals: false,
            max_fall_height: 3,
            max_search_nodes: 100_000,
            follow_radius: 3,
            follow_offset_distance: 0.0,
            elytra_auto_swap: true,
            elytra_minimum_durability: 5,
            elytra_auto_jump: false,
            elytra_firework_speed: 1.2,
            elytra_min_fireworks: 5,
            follow_offset_direction: 0.0,
            follow_target_max_distance: 0,
            explore_chunk_set_minimum_size: 10,
            explore_maintain_y: 64,
            world_exploring_chunk_offset: 0,
            axis_height: 120,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    Text(Arc<str>),
    Bool(bool),
    Vector([i32; 3]),
    Number(f64),
    Mirror(Mirror),
    Rotation(Rotation),
    Extension(SchematicExtension),
    Blocks(BlockList),
    Properties(Arc<[String]>),
    Map(BlockMap),
}

impl std::fmt::Display for SettingValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => f.write_str(text),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Vector([x, y, z]) => write!(f, "{x},{y},{z}"),
            Self::Number(n) => write!(f, "{n}"),
            Self::Mirror(v) => f.write_str(match v {
                Mirror::None => "NONE",
                Mirror::FrontBack => "FRONT_BACK",
                Mirror::LeftRight => "LEFT_RIGHT",
            }),
            Self::Rotation(v) => f.write_str(match v {
                Rotation::None => "NONE",
                Rotation::Clockwise90 => "CLOCKWISE_90",
                Rotation::Clockwise180 => "CLOCKWISE_180",
                Rotation::Counterclockwise90 => "COUNTERCLOCKWISE_90",
            }),
            Self::Extension(ext) => f.write_str(ext.as_ref()),
            Self::Properties(names) if names.is_empty() => f.write_str("[]"),
            Self::Properties(names) => f.write_str(&names.join(",")),
            Self::Map(map) => write!(f, "{map}"),
            Self::Blocks(items) if items.0.is_empty() => f.write_str("[]"),
            Self::Blocks(items) => f.write_str(&items.0.join(",")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingError {
    Unknown,
    InvalidValue,
}

impl NavigationSettings {
    pub(crate) fn may_excavate(&self) -> bool {
        self.allow_break || !self.allow_break_anyway.0.is_empty()
    }

    pub(crate) fn can_break(&self, id: &str) -> bool {
        !self.blocks_to_disallow_breaking.contains(id)
            && (self.allow_break || self.allow_break_anyway.contains(id))
    }

    pub(crate) fn break_speed_multiplier(&self, id: &str) -> f64 {
        if self.blocks_to_avoid_breaking.contains(id) {
            self.avoid_breaking_multiplier
        } else {
            1.0
        }
    }

    pub(crate) fn parse_value(name: &str, text: &str) -> Option<SettingValue> {
        match canonical_name(name)? {
            "prefix" => {
                let value = if text.starts_with('"') {
                    serde_json::from_str::<String>(text).ok()?.into()
                } else {
                    Arc::from(text)
                };
                Some(SettingValue::Text(value))
            }
            "buildRepeat"
            | "colorCurrentPath"
            | "colorGoalBox"
            | "colorInvertedGoalBox"
            | "colorSelection"
            | "colorBlocksToBreak"
            | "colorBlocksToPlace"
            | "colorBlocksToWalkInto"
            | "colorSelectionPos1"
            | "colorSelectionPos2" => {
                let mut parts = text.split(',').map(|part| part.trim().parse::<i32>().ok());
                let value = [parts.next()??, parts.next()??, parts.next()??];
                parts
                    .next()
                    .is_none()
                    .then_some(SettingValue::Vector(value))
            }
            "buildSchematicMirror" => {
                serde_json::from_value(serde_json::Value::String(text.to_ascii_uppercase()))
                    .ok()
                    .map(SettingValue::Mirror)
            }
            "buildSchematicRotation" => {
                serde_json::from_value(serde_json::Value::String(text.to_ascii_uppercase()))
                    .ok()
                    .map(SettingValue::Rotation)
            }
            "schematicFallbackExtension" => SchematicExtension::try_from(text.to_owned())
                .ok()
                .map(SettingValue::Extension),
            "buildSubstitutes" | "buildValidSubstitutes" => {
                BlockMap::parse(text).map(SettingValue::Map)
            }
            "buildIgnoreProperties"
            | "acceptableThrowawayItems"
            | "buildSkipBlocks"
            | "buildIgnoreBlocks"
            | "okIfAir"
            | "allowBreakAnyway"
            | "blocksToDisallowBreaking"
            | "blocksToAvoid"
            | "blocksToAvoidBreaking" => {
                let ids = if text.is_empty() || text == "[]" {
                    Vec::new()
                } else {
                    text.split(',').map(|s| s.trim().to_owned()).collect()
                };
                if name.eq_ignore_ascii_case("buildIgnoreProperties") {
                    Some(SettingValue::Properties(ids.into()))
                } else {
                    BlockList::try_from(ids).ok().map(SettingValue::Blocks)
                }
            }
            _ if text.eq_ignore_ascii_case("true") => Some(SettingValue::Bool(true)),
            _ if text.eq_ignore_ascii_case("false") => Some(SettingValue::Bool(false)),
            _ => text.parse().ok().map(SettingValue::Number),
        }
    }

    pub fn validate(&self) -> Result<(), SettingError> {
        if !(0.0..=1.0).contains(&self.path_display.selection_opacity)
            || !self.path_display.selection_line_width.is_finite()
            || self.path_display.selection_line_width <= 0.0
            || !self.path_display.goal_render_line_width_pixels.is_finite()
            || self.path_display.goal_render_line_width_pixels <= 0.0
            || self.path_display.y_level_box_size < 0.0
            || !(self.path_display.y_level_box_size as f32).is_finite()
            || !self.path_display.path_render_line_width_pixels.is_finite()
            || self.path_display.path_render_line_width_pixels <= 0.0
            || !self.jump_penalty.is_finite()
            || self.jump_penalty < 0.0
            || !self.block_placement_penalty.is_finite()
            || self.block_placement_penalty < 0.0
            || !self.avoid_breaking_multiplier.is_finite()
            || self.avoid_breaking_multiplier < 0.0
            || self.build_repeat_count < -1
            || self.explore_chunk_set_minimum_size == 0
            || !(1..=i32::MAX as u32).contains(&self.layer_height)
            || self.start_at_layer > i32::MAX as u32
            || self.max_search_nodes == 0
            || !self.follow_offset_distance.is_finite()
            || self.follow_offset_distance < 0.0
            || !self.elytra_firework_speed.is_finite()
            || self.elytra_firework_speed < 0.0
            || !self.follow_offset_direction.is_finite()
        {
            return Err(SettingError::InvalidValue);
        }
        Ok(())
    }

    pub fn names() -> &'static [&'static str] {
        SETTING_NAMES
    }

    pub fn modified_names(&self) -> Vec<&'static str> {
        let defaults = Self::default();
        SETTING_NAMES
            .iter()
            .copied()
            .filter(|name| self.get(name) != defaults.get(name))
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<SettingValue> {
        match canonical_name(name)? {
            "renderSelectionBoxes" => {
                Some(SettingValue::Bool(self.path_display.render_selection_boxes))
            }
            "renderSelectionBoxesIgnoreDepth" => Some(SettingValue::Bool(
                self.path_display.render_selection_boxes_ignore_depth,
            )),
            "colorBlocksToBreak" => Some(SettingValue::Vector(
                self.path_display.color_blocks_to_break.map(i32::from),
            )),
            "colorBlocksToPlace" => Some(SettingValue::Vector(
                self.path_display.color_blocks_to_place.map(i32::from),
            )),
            "colorBlocksToWalkInto" => Some(SettingValue::Vector(
                self.path_display.color_blocks_to_walk_into.map(i32::from),
            )),
            "renderSelection" => Some(SettingValue::Bool(self.path_display.render_selection)),
            "renderSelectionCorners" => Some(SettingValue::Bool(
                self.path_display.render_selection_corners,
            )),
            "renderSelectionIgnoreDepth" => Some(SettingValue::Bool(
                self.path_display.render_selection_ignore_depth,
            )),
            "colorSelection" => Some(SettingValue::Vector(
                self.path_display.color_selection.map(i32::from),
            )),
            "colorSelectionPos1" => Some(SettingValue::Vector(
                self.path_display.color_selection_pos1.map(i32::from),
            )),
            "colorSelectionPos2" => Some(SettingValue::Vector(
                self.path_display.color_selection_pos2.map(i32::from),
            )),
            "selectionOpacity" => Some(SettingValue::Number(f64::from(
                self.path_display.selection_opacity,
            ))),
            "selectionLineWidth" => Some(SettingValue::Number(f64::from(
                self.path_display.selection_line_width,
            ))),
            "renderGoal" => Some(SettingValue::Bool(self.path_display.render_goal)),
            "renderGoalAnimated" => {
                Some(SettingValue::Bool(self.path_display.render_goal_animated))
            }
            "renderGoalIgnoreDepth" => Some(SettingValue::Bool(
                self.path_display.render_goal_ignore_depth,
            )),
            "renderGoalXZBeacon" => {
                Some(SettingValue::Bool(self.path_display.render_goal_xz_beacon))
            }
            "colorGoalBox" => Some(SettingValue::Vector(
                self.path_display.color_goal_box.map(i32::from),
            )),
            "colorInvertedGoalBox" => Some(SettingValue::Vector(
                self.path_display.color_inverted_goal_box.map(i32::from),
            )),
            "goalRenderLineWidthPixels" => Some(SettingValue::Number(f64::from(
                self.path_display.goal_render_line_width_pixels,
            ))),
            "yLevelBoxSize" => Some(SettingValue::Number(self.path_display.y_level_box_size)),
            "renderPath" => Some(SettingValue::Bool(self.path_display.render_path)),
            "renderPathAsLine" => Some(SettingValue::Bool(self.path_display.render_path_as_line)),
            "renderPathIgnoreDepth" => Some(SettingValue::Bool(
                self.path_display.render_path_ignore_depth,
            )),
            "fadePath" => Some(SettingValue::Bool(self.path_display.fade_path)),
            "colorCurrentPath" => Some(SettingValue::Vector(
                self.path_display.color_current_path.map(i32::from),
            )),
            "pathRenderLineWidthPixels" => Some(SettingValue::Number(f64::from(
                self.path_display.path_render_line_width_pixels,
            ))),
            "chatControl" => Some(SettingValue::Bool(self.chat_control)),
            "prefix" => Some(SettingValue::Text(self.prefix.clone())),
            "chatControlAnyway" => Some(SettingValue::Bool(self.chat_control_anyway)),
            "prefixControl" => Some(SettingValue::Bool(self.prefix_control)),
            "allowBreak" => Some(SettingValue::Bool(self.allow_break)),
            "allowBreakAnyway" => Some(SettingValue::Blocks(self.allow_break_anyway.clone())),
            "blocksToAvoid" => Some(SettingValue::Blocks(self.blocks_to_avoid.clone())),
            "blocksToAvoidBreaking" => {
                Some(SettingValue::Blocks(self.blocks_to_avoid_breaking.clone()))
            }
            "blocksToDisallowBreaking" => Some(SettingValue::Blocks(
                self.blocks_to_disallow_breaking.clone(),
            )),
            "avoidBreakingMultiplier" => Some(SettingValue::Number(self.avoid_breaking_multiplier)),
            "assumeExternalAutoTool" => Some(SettingValue::Bool(self.assume_external_auto_tool)),
            "autoTool" => Some(SettingValue::Bool(self.auto_tool)),
            "useSwordToMine" => Some(SettingValue::Bool(self.use_sword_to_mine)),
            "itemSaver" => Some(SettingValue::Bool(self.item_saver)),
            "itemSaverThreshold" => Some(SettingValue::Number(self.item_saver_threshold as f64)),
            "acceptableThrowawayItems" => Some(SettingValue::Blocks(
                self.acceptable_throwaway_items.clone(),
            )),
            "jumpPenalty" => Some(SettingValue::Number(self.jump_penalty)),
            "blockPlacementPenalty" => Some(SettingValue::Number(self.block_placement_penalty)),
            "buildSubstitutes" => Some(SettingValue::Map(self.build_substitutes.clone())),
            "buildValidSubstitutes" => {
                Some(SettingValue::Map(self.build_valid_substitutes.clone()))
            }
            "buildSchematicMirror" => Some(SettingValue::Mirror(self.build_schematic_mirror)),
            "buildSchematicRotation" => Some(SettingValue::Rotation(self.build_schematic_rotation)),
            "schematicFallbackExtension" => Some(SettingValue::Extension(
                self.schematic_fallback_extension.clone(),
            )),
            "schematicOrientationX" => Some(SettingValue::Bool(self.schematic_orientation_x)),
            "schematicOrientationY" => Some(SettingValue::Bool(self.schematic_orientation_y)),
            "schematicOrientationZ" => Some(SettingValue::Bool(self.schematic_orientation_z)),
            "buildRepeat" => Some(SettingValue::Vector(self.build_repeat)),
            "buildRepeatCount" => Some(SettingValue::Number(self.build_repeat_count as f64)),
            "buildRepeatSneaky" => Some(SettingValue::Bool(self.build_repeat_sneaky)),
            "buildInLayers" => Some(SettingValue::Bool(self.build_in_layers)),
            "layerOrder" => Some(SettingValue::Bool(self.layer_order)),
            "layerHeight" => Some(SettingValue::Number(self.layer_height as f64)),
            "startAtLayer" => Some(SettingValue::Number(self.start_at_layer as f64)),
            "skipFailedLayers" => Some(SettingValue::Bool(self.skip_failed_layers)),
            "buildOnlySelection" => Some(SettingValue::Bool(self.build_only_selection)),
            "mapArtMode" => Some(SettingValue::Bool(self.map_art_mode)),
            "buildIgnoreDirection" => Some(SettingValue::Bool(self.build_ignore_direction)),
            "buildIgnoreProperties" => Some(SettingValue::Properties(
                self.build_ignore_properties.clone(),
            )),
            "buildIgnoreExisting" => Some(SettingValue::Bool(self.build_ignore_existing)),
            "buildSkipBlocks" => Some(SettingValue::Blocks(self.build_skip_blocks.clone())),
            "buildIgnoreBlocks" => Some(SettingValue::Blocks(self.build_ignore_blocks.clone())),
            "okIfAir" => Some(SettingValue::Blocks(self.ok_if_air.clone())),
            "okIfWater" => Some(SettingValue::Bool(self.ok_if_water)),
            "allowPlace" => Some(SettingValue::Bool(self.allow_place)),
            "backfill" => Some(SettingValue::Bool(self.backfill)),
            "ticksBetweenInventoryMoves" => Some(SettingValue::Number(
                self.ticks_between_inventory_moves as f64,
            )),
            "allowInventory" => Some(SettingValue::Bool(self.allow_inventory)),
            "allowSprint" => Some(SettingValue::Bool(self.allow_sprint)),
            "sprintAscends" => Some(SettingValue::Bool(self.sprint_ascends)),
            "sprintJumping" => Some(SettingValue::Bool(self.sprint_jumping)),
            "sprintJumpingDiagonals" => Some(SettingValue::Bool(self.sprint_jumping_diagonals)),
            "allowJump" => Some(SettingValue::Bool(self.allow_jump)),
            "assumeStep" => Some(SettingValue::Bool(self.assume_step)),
            "allowWalkOnBottomSlab" => Some(SettingValue::Bool(self.allow_walk_on_bottom_slab)),
            "allowParkour" => Some(SettingValue::Bool(self.allow_parkour)),
            "allowParkourAscend" => Some(SettingValue::Bool(self.allow_parkour_ascend)),
            "allowDownward" => Some(SettingValue::Bool(self.allow_downward)),
            "allowDiagonalAscend" => Some(SettingValue::Bool(self.allow_diagonal_ascend)),
            "allowDiagonalDescend" => Some(SettingValue::Bool(self.allow_diagonal_descend)),
            "allowWater" => Some(SettingValue::Bool(self.allow_water)),
            "allowLava" => Some(SettingValue::Bool(self.allow_lava)),
            "blacklistClosestOnFailure" => {
                Some(SettingValue::Bool(self.blacklist_closest_on_failure))
            }
            "mineDropLoiterDurationMSThanksLouca" => {
                Some(SettingValue::Number(self.mine_drop_loiter_ms as f64))
            }
            "replantCrops" => Some(SettingValue::Bool(self.replant_crops)),
            "replantNetherWart" => Some(SettingValue::Bool(self.replant_nether_wart)),
            "doBedWaypoints" => Some(SettingValue::Bool(self.do_bed_waypoints)),
            "doDeathWaypoints" => Some(SettingValue::Bool(self.do_death_waypoints)),
            "chunkCaching" => Some(SettingValue::Bool(self.chunk_caching)),
            "minYLevelWhileMining" => {
                Some(SettingValue::Number(self.min_y_level_while_mining.into()))
            }
            "maxYLevelWhileMining" => {
                Some(SettingValue::Number(self.max_y_level_while_mining.into()))
            }
            "allowOnlyExposedOres" => Some(SettingValue::Bool(self.allow_only_exposed_ores)),
            "allowOnlyExposedOresDistance" => Some(SettingValue::Number(
                self.allow_only_exposed_ores_distance.into(),
            )),
            "legitMine" => Some(SettingValue::Bool(self.legit_mine)),
            "mineScanDroppedItems" => Some(SettingValue::Bool(self.mine_scan_dropped_items)),
            "exploreForBlocks" => Some(SettingValue::Bool(self.explore_for_blocks)),
            "legitMineYLevel" => Some(SettingValue::Number(self.legit_mine_y_level.into())),
            "legitMineIncludeDiagonals" => {
                Some(SettingValue::Bool(self.legit_mine_include_diagonals))
            }
            "maxFallHeightNoWater" => Some(SettingValue::Number(self.max_fall_height as f64)),
            "maxSearchNodes" => Some(SettingValue::Number(self.max_search_nodes as f64)),
            "followRadius" => Some(SettingValue::Number(self.follow_radius as f64)),
            "followOffsetDistance" => Some(SettingValue::Number(self.follow_offset_distance)),
            "elytraAutoSwap" => Some(SettingValue::Bool(self.elytra_auto_swap)),
            "elytraMinimumDurability" => {
                Some(SettingValue::Number(self.elytra_minimum_durability.into()))
            }
            "elytraAutoJump" => Some(SettingValue::Bool(self.elytra_auto_jump)),
            "elytraFireworkSpeed" => Some(SettingValue::Number(self.elytra_firework_speed)),
            "elytraMinFireworksBeforeLanding" => {
                Some(SettingValue::Number(self.elytra_min_fireworks as f64))
            }
            "followOffsetDirection" => {
                Some(SettingValue::Number(self.follow_offset_direction as f64))
            }
            "followTargetMaxDistance" => {
                Some(SettingValue::Number(self.follow_target_max_distance as f64))
            }
            "exploreChunkSetMinimumSize" => Some(SettingValue::Number(
                self.explore_chunk_set_minimum_size as f64,
            )),
            "exploreMaintainY" => Some(SettingValue::Number(self.explore_maintain_y as f64)),
            "worldExploringChunkOffset" => Some(SettingValue::Number(
                self.world_exploring_chunk_offset as f64,
            )),
            "axisHeight" => Some(SettingValue::Number(self.axis_height as f64)),
            _ => None,
        }
    }

    pub fn set(&mut self, name: &str, value: SettingValue) -> Result<(), SettingError> {
        let name = canonical_name(name).ok_or(SettingError::Unknown)?;
        match (name, value) {
            ("renderSelectionBoxes", SettingValue::Bool(value)) => {
                self.path_display.render_selection_boxes = value
            }
            ("renderSelectionBoxesIgnoreDepth", SettingValue::Bool(value)) => {
                self.path_display.render_selection_boxes_ignore_depth = value
            }
            ("renderSelection", SettingValue::Bool(value)) => {
                self.path_display.render_selection = value
            }
            ("renderSelectionCorners", SettingValue::Bool(value)) => {
                self.path_display.render_selection_corners = value
            }
            ("renderSelectionIgnoreDepth", SettingValue::Bool(value)) => {
                self.path_display.render_selection_ignore_depth = value
            }
            ("selectionOpacity", SettingValue::Number(alpha)) if (0.0..=1.0).contains(&alpha) => {
                self.path_display.selection_opacity = alpha as f32
            }
            ("renderGoal", SettingValue::Bool(value)) => self.path_display.render_goal = value,
            ("renderGoalAnimated", SettingValue::Bool(value)) => {
                self.path_display.render_goal_animated = value
            }
            ("renderGoalIgnoreDepth", SettingValue::Bool(value)) => {
                self.path_display.render_goal_ignore_depth = value
            }
            ("renderGoalXZBeacon", SettingValue::Bool(value)) => {
                self.path_display.render_goal_xz_beacon = value
            }
            ("renderPath", SettingValue::Bool(value)) => self.path_display.render_path = value,
            ("renderPathAsLine", SettingValue::Bool(value)) => {
                self.path_display.render_path_as_line = value
            }
            ("renderPathIgnoreDepth", SettingValue::Bool(value)) => {
                self.path_display.render_path_ignore_depth = value
            }
            ("fadePath", SettingValue::Bool(value)) => self.path_display.fade_path = value,
            (
                name @ ("colorCurrentPath"
                | "colorGoalBox"
                | "colorInvertedGoalBox"
                | "colorSelection"
                | "colorBlocksToBreak"
                | "colorBlocksToPlace"
                | "colorBlocksToWalkInto"
                | "colorSelectionPos1"
                | "colorSelectionPos2"),
                SettingValue::Vector(rgb),
            ) if rgb.iter().all(|c| (0..=255).contains(c)) => {
                let target = match name {
                    "colorSelection" => &mut self.path_display.color_selection,
                    "colorBlocksToBreak" => &mut self.path_display.color_blocks_to_break,
                    "colorBlocksToPlace" => &mut self.path_display.color_blocks_to_place,
                    "colorBlocksToWalkInto" => &mut self.path_display.color_blocks_to_walk_into,
                    "colorSelectionPos1" => &mut self.path_display.color_selection_pos1,
                    "colorSelectionPos2" => &mut self.path_display.color_selection_pos2,
                    "colorGoalBox" => &mut self.path_display.color_goal_box,
                    "colorInvertedGoalBox" => &mut self.path_display.color_inverted_goal_box,
                    _ => &mut self.path_display.color_current_path,
                };
                *target = rgb.map(|c| c as u8);
            }
            (
                name @ ("goalRenderLineWidthPixels"
                | "pathRenderLineWidthPixels"
                | "selectionLineWidth"),
                SettingValue::Number(width),
            ) if (width as f32).is_finite() && (width as f32) > 0.0 => {
                let target = match name {
                    "goalRenderLineWidthPixels" => {
                        &mut self.path_display.goal_render_line_width_pixels
                    }
                    "selectionLineWidth" => &mut self.path_display.selection_line_width,
                    _ => &mut self.path_display.path_render_line_width_pixels,
                };
                *target = width as f32;
            }
            ("yLevelBoxSize", SettingValue::Number(size))
                if size >= 0.0 && (size as f32).is_finite() =>
            {
                self.path_display.y_level_box_size = size
            }
            ("chatControl", SettingValue::Bool(value)) => self.chat_control = value,
            ("prefix", SettingValue::Text(value)) => self.prefix = value,
            ("chatControlAnyway", SettingValue::Bool(value)) => self.chat_control_anyway = value,
            ("prefixControl", SettingValue::Bool(value)) => self.prefix_control = value,
            ("allowBreak", SettingValue::Bool(value)) => self.allow_break = value,
            ("allowBreakAnyway", SettingValue::Blocks(items)) => self.allow_break_anyway = items,
            ("blocksToAvoid", SettingValue::Blocks(items)) => self.blocks_to_avoid = items,
            ("blocksToAvoidBreaking", SettingValue::Blocks(items)) => {
                self.blocks_to_avoid_breaking = items
            }
            ("blocksToDisallowBreaking", SettingValue::Blocks(items)) => {
                self.blocks_to_disallow_breaking = items
            }
            ("avoidBreakingMultiplier", SettingValue::Number(n)) if n.is_finite() && n >= 0.0 => {
                self.avoid_breaking_multiplier = n
            }
            ("assumeExternalAutoTool", SettingValue::Bool(v)) => self.assume_external_auto_tool = v,
            ("autoTool", SettingValue::Bool(value)) => self.auto_tool = value,
            ("useSwordToMine", SettingValue::Bool(value)) => self.use_sword_to_mine = value,
            ("itemSaver", SettingValue::Bool(value)) => self.item_saver = value,
            ("itemSaverThreshold", SettingValue::Number(value))
                if (0.0..=u32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.item_saver_threshold = value as u32
            }
            ("acceptableThrowawayItems", SettingValue::Blocks(ids)) => {
                self.acceptable_throwaway_items = ids
            }
            ("jumpPenalty", SettingValue::Number(n)) if n.is_finite() && n >= 0.0 => {
                self.jump_penalty = n
            }
            ("blockPlacementPenalty", SettingValue::Number(n)) if n.is_finite() && n >= 0.0 => {
                self.block_placement_penalty = n
            }
            ("buildSubstitutes", SettingValue::Map(value)) => self.build_substitutes = value,
            ("buildValidSubstitutes", SettingValue::Map(value)) => {
                self.build_valid_substitutes = value
            }
            ("buildSchematicMirror", SettingValue::Mirror(v)) => self.build_schematic_mirror = v,
            ("buildSchematicRotation", SettingValue::Rotation(v)) => {
                self.build_schematic_rotation = v
            }
            ("schematicFallbackExtension", SettingValue::Extension(value)) => {
                self.schematic_fallback_extension = value
            }
            ("schematicOrientationX", SettingValue::Bool(value)) => {
                self.schematic_orientation_x = value
            }
            ("schematicOrientationY", SettingValue::Bool(value)) => {
                self.schematic_orientation_y = value
            }
            ("schematicOrientationZ", SettingValue::Bool(value)) => {
                self.schematic_orientation_z = value
            }
            ("buildRepeat", SettingValue::Vector(vector)) => self.build_repeat = vector,
            ("buildRepeatCount", SettingValue::Number(n))
                if (-1.0..=i32::MAX as f64).contains(&n) && n.fract() == 0.0 =>
            {
                self.build_repeat_count = n as i32
            }
            ("buildRepeatSneaky", SettingValue::Bool(value)) => self.build_repeat_sneaky = value,
            ("buildInLayers", SettingValue::Bool(value)) => self.build_in_layers = value,
            ("layerOrder", SettingValue::Bool(value)) => self.layer_order = value,
            ("layerHeight", SettingValue::Number(value))
                if (1.0..=i32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.layer_height = value as u32
            }
            ("startAtLayer", SettingValue::Number(value))
                if (0.0..=i32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.start_at_layer = value as u32
            }
            ("skipFailedLayers", SettingValue::Bool(value)) => self.skip_failed_layers = value,
            ("buildOnlySelection", SettingValue::Bool(value)) => self.build_only_selection = value,
            ("mapArtMode", SettingValue::Bool(value)) => self.map_art_mode = value,
            ("buildIgnoreDirection", SettingValue::Bool(value)) => {
                self.build_ignore_direction = value
            }
            ("buildIgnoreProperties", SettingValue::Properties(names)) => {
                self.build_ignore_properties = names
            }
            ("buildIgnoreExisting", SettingValue::Bool(value)) => {
                self.build_ignore_existing = value
            }
            ("buildSkipBlocks", SettingValue::Blocks(value)) => self.build_skip_blocks = value,
            ("buildIgnoreBlocks", SettingValue::Blocks(value)) => self.build_ignore_blocks = value,
            ("okIfAir", SettingValue::Blocks(value)) => self.ok_if_air = value,
            ("okIfWater", SettingValue::Bool(value)) => self.ok_if_water = value,
            ("allowPlace", SettingValue::Bool(value)) => self.allow_place = value,
            ("backfill", SettingValue::Bool(value)) => self.backfill = value,
            ("ticksBetweenInventoryMoves", SettingValue::Number(value))
                if (0.0..=u32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.ticks_between_inventory_moves = value as u32;
            }
            ("allowInventory", SettingValue::Bool(value)) => self.allow_inventory = value,
            ("allowSprint", SettingValue::Bool(value)) => self.allow_sprint = value,
            ("sprintAscends", SettingValue::Bool(value)) => self.sprint_ascends = value,
            ("sprintJumping", SettingValue::Bool(value)) => self.sprint_jumping = value,
            ("sprintJumpingDiagonals", SettingValue::Bool(value)) => {
                self.sprint_jumping_diagonals = value
            }
            ("allowJump", SettingValue::Bool(value)) => self.allow_jump = value,
            ("assumeStep", SettingValue::Bool(value)) => self.assume_step = value,
            ("allowWalkOnBottomSlab", SettingValue::Bool(value)) => {
                self.allow_walk_on_bottom_slab = value
            }
            ("allowParkour", SettingValue::Bool(value)) => self.allow_parkour = value,
            ("allowParkourAscend", SettingValue::Bool(value)) => self.allow_parkour_ascend = value,
            ("allowDownward", SettingValue::Bool(value)) => self.allow_downward = value,
            ("allowDiagonalAscend", SettingValue::Bool(value)) => {
                self.allow_diagonal_ascend = value
            }
            ("allowDiagonalDescend", SettingValue::Bool(value)) => {
                self.allow_diagonal_descend = value
            }
            ("allowWater", SettingValue::Bool(value)) => self.allow_water = value,
            ("allowLava", SettingValue::Bool(value)) => self.allow_lava = value,
            ("blacklistClosestOnFailure", SettingValue::Bool(value)) => {
                self.blacklist_closest_on_failure = value
            }
            ("mineDropLoiterDurationMSThanksLouca", SettingValue::Number(n))
                if n >= 0.0 && n < i64::MAX as f64 && n.fract() == 0.0 =>
            {
                self.mine_drop_loiter_ms = n as u64
            }
            ("replantCrops", SettingValue::Bool(value)) => self.replant_crops = value,
            ("replantNetherWart", SettingValue::Bool(value)) => self.replant_nether_wart = value,
            ("doBedWaypoints", SettingValue::Bool(value)) => self.do_bed_waypoints = value,
            ("doDeathWaypoints", SettingValue::Bool(value)) => self.do_death_waypoints = value,
            ("chunkCaching", SettingValue::Bool(value)) => self.chunk_caching = value,
            ("allowOnlyExposedOres", SettingValue::Bool(value)) => {
                self.allow_only_exposed_ores = value
            }
            ("legitMine", SettingValue::Bool(value)) => self.legit_mine = value,
            ("exploreForBlocks", SettingValue::Bool(value)) => self.explore_for_blocks = value,
            ("mineScanDroppedItems", SettingValue::Bool(value)) => {
                self.mine_scan_dropped_items = value
            }
            ("legitMineIncludeDiagonals", SettingValue::Bool(value)) => {
                self.legit_mine_include_diagonals = value
            }
            ("maxFallHeightNoWater", SettingValue::Number(value))
                if value.is_finite()
                    && (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.max_fall_height = value as u32
            }
            ("maxSearchNodes", SettingValue::Number(value))
                if value.is_finite()
                    && (1.0..=usize::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.max_search_nodes = value as usize
            }
            ("followRadius", SettingValue::Number(value))
                if value.is_finite()
                    && (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.follow_radius = value as u32
            }
            ("elytraAutoSwap", SettingValue::Bool(value)) => self.elytra_auto_swap = value,
            ("elytraMinimumDurability", SettingValue::Number(value))
                if (0.0..=u32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.elytra_minimum_durability = value as u32
            }
            ("elytraAutoJump", SettingValue::Bool(value)) => self.elytra_auto_jump = value,
            ("elytraFireworkSpeed", SettingValue::Number(value))
                if value.is_finite() && value >= 0.0 =>
            {
                self.elytra_firework_speed = value
            }
            ("elytraMinFireworksBeforeLanding", SettingValue::Number(value))
                if (0.0..=u32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.elytra_min_fireworks = value as u32
            }
            ("followOffsetDistance", SettingValue::Number(value))
                if value.is_finite() && value >= 0.0 =>
            {
                self.follow_offset_distance = value
            }
            ("followOffsetDirection", SettingValue::Number(value))
                if value.is_finite() && (f32::MIN as f64..=f32::MAX as f64).contains(&value) =>
            {
                self.follow_offset_direction = value as f32
            }
            ("followTargetMaxDistance", SettingValue::Number(value))
                if value.is_finite()
                    && (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.follow_target_max_distance = value as u32
            }
            ("exploreChunkSetMinimumSize", SettingValue::Number(value))
                if (1.0..=u32::MAX as f64).contains(&value) && value.fract() == 0.0 =>
            {
                self.explore_chunk_set_minimum_size = value as u32
            }
            ("exploreMaintainY", SettingValue::Number(value))
                if value.is_finite()
                    && (i32::MIN as f64..=i32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.explore_maintain_y = value as i32
            }
            ("worldExploringChunkOffset", SettingValue::Number(value))
                if value.is_finite()
                    && (i32::MIN as f64..=i32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.world_exploring_chunk_offset = value as i32
            }
            (
                name @ ("axisHeight"
                | "allowOnlyExposedOresDistance"
                | "minYLevelWhileMining"
                | "legitMineYLevel"
                | "maxYLevelWhileMining"),
                SettingValue::Number(value),
            ) if value.is_finite()
                && (i32::MIN as f64..=i32::MAX as f64).contains(&value)
                && value.fract() == 0.0 =>
            {
                let field = match name {
                    "allowOnlyExposedOresDistance" => &mut self.allow_only_exposed_ores_distance,
                    "minYLevelWhileMining" => &mut self.min_y_level_while_mining,
                    "legitMineYLevel" => &mut self.legit_mine_y_level,
                    "maxYLevelWhileMining" => &mut self.max_y_level_while_mining,
                    _ => &mut self.axis_height,
                };
                *field = value as i32
            }
            (name, _) if self.get(name).is_some() => return Err(SettingError::InvalidValue),
            _ => return Err(SettingError::Unknown),
        }
        Ok(())
    }

    pub fn toggle(&mut self, name: &str) -> Result<(), SettingError> {
        match self.get(name) {
            Some(SettingValue::Bool(value)) => self.set(name, SettingValue::Bool(!value)),
            Some(_) => Err(SettingError::InvalidValue),
            None => Err(SettingError::Unknown),
        }
    }
}

const SETTING_NAMES: &[&str] = &[
    "renderSelectionBoxes",
    "renderSelectionBoxesIgnoreDepth",
    "colorBlocksToBreak",
    "colorBlocksToPlace",
    "colorBlocksToWalkInto",
    "renderSelection",
    "renderSelectionCorners",
    "renderSelectionIgnoreDepth",
    "colorSelection",
    "colorSelectionPos1",
    "colorSelectionPos2",
    "selectionOpacity",
    "selectionLineWidth",
    "renderGoal",
    "renderGoalAnimated",
    "renderGoalIgnoreDepth",
    "renderGoalXZBeacon",
    "colorGoalBox",
    "colorInvertedGoalBox",
    "goalRenderLineWidthPixels",
    "yLevelBoxSize",
    "renderPath",
    "renderPathAsLine",
    "renderPathIgnoreDepth",
    "fadePath",
    "colorCurrentPath",
    "pathRenderLineWidthPixels",
    "chatControl",
    "prefixControl",
    "prefix",
    "chatControlAnyway",
    "allowBreak",
    "allowBreakAnyway",
    "blocksToAvoid",
    "blocksToAvoidBreaking",
    "blocksToDisallowBreaking",
    "avoidBreakingMultiplier",
    "assumeExternalAutoTool",
    "autoTool",
    "useSwordToMine",
    "itemSaver",
    "itemSaverThreshold",
    "acceptableThrowawayItems",
    "blockPlacementPenalty",
    "jumpPenalty",
    "buildSubstitutes",
    "buildValidSubstitutes",
    "buildSchematicMirror",
    "buildSchematicRotation",
    "schematicFallbackExtension",
    "schematicOrientationX",
    "schematicOrientationY",
    "schematicOrientationZ",
    "buildRepeat",
    "buildRepeatCount",
    "buildRepeatSneaky",
    "buildInLayers",
    "layerOrder",
    "layerHeight",
    "startAtLayer",
    "skipFailedLayers",
    "buildOnlySelection",
    "mapArtMode",
    "buildIgnoreExisting",
    "buildIgnoreDirection",
    "buildIgnoreProperties",
    "buildSkipBlocks",
    "buildIgnoreBlocks",
    "okIfAir",
    "okIfWater",
    "allowPlace",
    "backfill",
    "allowInventory",
    "ticksBetweenInventoryMoves",
    "allowSprint",
    "sprintAscends",
    "sprintJumping",
    "sprintJumpingDiagonals",
    "allowJump",
    "assumeStep",
    "allowWalkOnBottomSlab",
    "allowParkour",
    "allowParkourAscend",
    "allowDownward",
    "allowDiagonalAscend",
    "allowDiagonalDescend",
    "allowWater",
    "allowLava",
    "blacklistClosestOnFailure",
    "mineDropLoiterDurationMSThanksLouca",
    "replantCrops",
    "replantNetherWart",
    "doBedWaypoints",
    "doDeathWaypoints",
    "chunkCaching",
    "allowOnlyExposedOres",
    "allowOnlyExposedOresDistance",
    "legitMine",
    "mineScanDroppedItems",
    "exploreForBlocks",
    "legitMineYLevel",
    "legitMineIncludeDiagonals",
    "minYLevelWhileMining",
    "maxYLevelWhileMining",
    "maxFallHeightNoWater",
    "maxSearchNodes",
    "followRadius",
    "followOffsetDistance",
    "elytraAutoSwap",
    "elytraMinimumDurability",
    "elytraAutoJump",
    "elytraFireworkSpeed",
    "elytraMinFireworksBeforeLanding",
    "followOffsetDirection",
    "followTargetMaxDistance",
    "exploreChunkSetMinimumSize",
    "exploreMaintainY",
    "worldExploringChunkOffset",
    "axisHeight",
];

pub(crate) fn canonical_name(name: &str) -> Option<&'static str> {
    if name.eq_ignore_ascii_case("maxFallHeight") {
        return Some("maxFallHeightNoWater");
    }
    SETTING_NAMES
        .iter()
        .copied()
        .into_iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_maps_keep_priority_across_chat_and_json() {
        let mut settings = NavigationSettings::default();
        let value = NavigationSettings::parse_value(
            "buildSubstitutes",
            "minecraft:stone->granite,diorite,oak_log->minecraft:birch_log",
        )
        .unwrap();
        settings.set("buildSubstitutes", value).unwrap();
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["buildSubstitutes"],
            serde_json::json!({"stone":["granite","diorite"],"oak_log":["birch_log"]})
        );
        let restored: NavigationSettings = serde_json::from_value(json).unwrap();
        let printed = restored.get("buildSubstitutes").unwrap().to_string();
        assert_eq!(
            NavigationSettings::parse_value("buildSubstitutes", &printed),
            settings.get("buildSubstitutes")
        );
        for invalid in [
            "stone",
            "a->",
            "a->b,minecraft:a->c",
            "a->b,a->c",
            "a->b,!",
            "a->b,",
        ] {
            assert!(NavigationSettings::parse_value("buildValidSubstitutes", invalid).is_none());
        }
    }

    #[test]
    fn block_lists_round_trip_and_disallow_takes_precedence() {
        let mut settings: NavigationSettings = serde_json::from_str(
            r#"{
            "allowBreak":false,
            "allowBreakAnyway":["dirt","minecraft:dirt","example:rock"],
            "blocksToDisallowBreaking":["example:rock"]
        }"#,
        )
        .unwrap();
        assert!(settings.can_break("minecraft:dirt"));
        assert!(!settings.can_break("stone"));
        assert!(!settings.can_break("example:rock"));
        assert_eq!(
            settings.get("allowBreakAnyway").unwrap().to_string(),
            "dirt,example:rock"
        );
        settings
            .set(
                "blocksToDisallowBreaking",
                NavigationSettings::parse_value("blocksToDisallowBreaking", "minecraft:dirt,chest")
                    .unwrap(),
            )
            .unwrap();
        assert!(!settings.can_break("dirt"));
        assert!(settings.can_break("example:rock"));
        settings
            .set("allowBreak", SettingValue::Bool(true))
            .unwrap();
        assert!(settings.can_break("stone"));
        assert!(!settings.can_break("minecraft:chest"));
        assert_eq!(
            settings,
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap()
        );
        assert!(
            serde_json::from_str::<NavigationSettings>(r#"{"allowBreakAnyway":["a::b"]}"#).is_err()
        );
        assert!(NavigationSettings::parse_value("blocksToAvoidBreaking", "dirt,,stone").is_none());
        settings
            .set(
                "blocksToDisallowBreaking",
                NavigationSettings::parse_value("BLOCKSTODISALLOWBREAKING", "[]").unwrap(),
            )
            .unwrap();
        assert!(settings.can_break("chest"));
    }

    #[test]
    fn avoidance_changes_only_the_speed_estimate_for_listed_blocks() {
        let mut settings = NavigationSettings::default();
        assert_eq!(settings.break_speed_multiplier("minecraft:chest"), 0.1);
        assert_eq!(settings.break_speed_multiplier("minecraft:stone"), 1.0);
        assert!(settings.can_break("chest"));
        settings
            .set("avoidBreakingMultiplier", SettingValue::Number(2.0))
            .unwrap();
        assert_eq!(settings.break_speed_multiplier("chest"), 2.0);
        assert_eq!(settings.break_speed_multiplier("stone"), 1.0);
        assert_eq!(
            settings.set("avoidBreakingMultiplier", SettingValue::Number(-1.0)),
            Err(SettingError::InvalidValue)
        );
    }

    #[test]
    fn settings_round_trip_with_baritone_names() {
        let mut settings = NavigationSettings::default();
        settings
            .set("allowBreak", SettingValue::Bool(false))
            .unwrap();
        assert_eq!(settings.get("allowBreak"), Some(SettingValue::Bool(false)));
        assert_eq!(settings.get("allowWater"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("allowInventory"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(settings.get("legitMine"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("sprintAscends"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            settings.get("sprintJumping"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(
            settings.get("sprintJumpingDiagonals"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(settings.get("assumeStep"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("allowParkour"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(
            settings.get("allowParkourAscend"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            settings.get("followRadius"),
            Some(SettingValue::Number(3.0))
        );
        assert_eq!(
            settings.get("followOffsetDistance"),
            Some(SettingValue::Number(0.0))
        );
        assert_eq!(
            settings.get("followTargetMaxDistance"),
            Some(SettingValue::Number(0.0))
        );
        assert_eq!(
            settings.get("axisHeight"),
            Some(SettingValue::Number(120.0))
        );
        assert_eq!(settings.get("chatControl"), Some(SettingValue::Bool(true)));
        assert_eq!(
            settings.get("allowDownward"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            settings.get("allowDiagonalDescend"),
            Some(SettingValue::Bool(false))
        );
        settings
            .set("allowWater", SettingValue::Bool(true))
            .unwrap();
        assert_eq!(settings.get("allowWater"), Some(SettingValue::Bool(true)));
        settings.set("legitMine", SettingValue::Bool(true)).unwrap();
        assert_eq!(settings.get("legitMine"), Some(SettingValue::Bool(true)));
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains("allowBreak"));
        assert!(!json.contains("allow_break"));
    }

    #[test]
    fn unknown_and_wrong_type_settings_are_rejected() {
        let mut settings = NavigationSettings::default();
        assert_eq!(
            settings.set("unknown", SettingValue::Bool(true)),
            Err(SettingError::Unknown)
        );
        assert_eq!(
            settings.set("allowBreak", SettingValue::Number(1.0)),
            Err(SettingError::InvalidValue)
        );
        assert_eq!(
            settings.set("maxSearchNodes", SettingValue::Number(1.5)),
            Err(SettingError::InvalidValue)
        );
        settings.toggle("allowBreak").unwrap();
        assert_eq!(settings.get("allowBreak"), Some(SettingValue::Bool(false)));
        assert!(settings.modified_names().contains(&"allowBreak"));
        assert_eq!(
            settings.toggle("maxSearchNodes"),
            Err(SettingError::InvalidValue)
        );
        settings
            .set("followRadius", SettingValue::Number(5.0))
            .unwrap();
        assert_eq!(
            settings.get("followRadius"),
            Some(SettingValue::Number(5.0))
        );
        assert!(settings.modified_names().contains(&"followRadius"));
        settings
            .set("followOffsetDistance", SettingValue::Number(4.5))
            .unwrap();
        settings
            .set("followOffsetDirection", SettingValue::Number(90.0))
            .unwrap();
        assert_eq!(
            settings.get("followOffsetDirection"),
            Some(SettingValue::Number(90.0))
        );
        settings
            .set("followTargetMaxDistance", SettingValue::Number(24.0))
            .unwrap();
        assert_eq!(
            settings.get("followTargetMaxDistance"),
            Some(SettingValue::Number(24.0))
        );
        settings
            .set("axisHeight", SettingValue::Number(-32.0))
            .unwrap();
        assert_eq!(
            settings.get("axisHeight"),
            Some(SettingValue::Number(-32.0))
        );
        settings
            .set("ALLOWBREAK", SettingValue::Bool(true))
            .unwrap();
        assert_eq!(settings.get("allowbreak"), Some(SettingValue::Bool(true)));
    }

    #[test]
    fn full_settings_validation_rejects_invalid_search_and_offset_values() {
        let mut settings = NavigationSettings::default();
        assert!(settings.validate().is_ok());
        settings.max_search_nodes = 0;
        assert_eq!(settings.validate(), Err(SettingError::InvalidValue));
        settings.max_search_nodes = 1;
        settings.follow_offset_distance = -1.0;
        assert_eq!(settings.validate(), Err(SettingError::InvalidValue));
        settings.follow_offset_distance = f64::NAN;
        assert_eq!(settings.validate(), Err(SettingError::InvalidValue));
    }
}
