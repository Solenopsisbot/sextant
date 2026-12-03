use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use mod_api::HostBlockStates;
use mod_api::{Host, LevelRef};

use crate::planner::{Grid, Position, Shaft, Tile};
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
    WalkTerrain::new(host, level, settings, None).grid(center, horizontal_radius, vertical_radius)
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
    BlockSearch::new(wanted_id).nearest(
        host,
        level,
        center,
        radius,
        blacklist,
        &SearchMode::Mine {
            sight: legit_mine.then_some(OreSight {
                eye: Some([
                    center.x as f64 + 0.5,
                    center.y as f64 + 1.62,
                    center.z as f64 + 0.5,
                ]),
                diagonals: false,
            }),
            air_distance: None,
            heights: i32::MIN..=i32::MAX,
        },
    )
}

pub(crate) struct OreSight {
    pub(crate) eye: Option<[f64; 3]>,
    pub(crate) diagonals: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Discovery {
    Seen,
    Neighbor,
}

pub(crate) enum SearchMode {
    Mine {
        air_distance: Option<i32>,
        sight: Option<OreSight>,
        heights: std::ops::RangeInclusive<i32>,
    },
    Find,
}

impl SearchMode {
    pub(crate) fn accepts_cached(
        &self,
        host: &dyn Host,
        level: LevelRef,
        pos: Position,
        center: Position,
    ) -> bool {
        match self {
            Self::Find => true,
            Self::Mine {
                heights,
                air_distance,
                sight,
            } => {
                sight.is_none()
                    && heights.contains(&pos.y)
                    && air_distance.is_none_or(|d| near_known_air(host, level, pos, center, d))
            }
        }
    }
}

pub(crate) fn mining_air_distance(settings: &NavigationSettings) -> Option<i32> {
    settings
        .allow_only_exposed_ores
        .then_some(settings.allow_only_exposed_ores_distance)
}

pub(crate) fn mining_heights(
    (bottom, height): (i32, i32),
    settings: &NavigationSettings,
) -> std::ops::RangeInclusive<i32> {
    let min = bottom.saturating_add(settings.min_y_level_while_mining.max(0));
    let top = bottom.saturating_add(height.saturating_sub(1));
    min..=top.min(settings.max_y_level_while_mining)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct BlockSearch {
    pub(crate) block: String,
    pub(crate) target: Option<Position>,
    // The block must be observed again before a mining action can use this target.
    pub(crate) unconfirmed_id: Option<Arc<str>>,
    pub(crate) last_scan: Option<Instant>,
    // Tick snapshots share the exclusions until a new failure changes them.
    rejected: Arc<HashSet<Position>>,
    discovered: Arc<HashMap<Position, Discovery>>,
    failed_stances: Arc<Vec<Position>>,
    pub(crate) roaming: Option<Arc<crate::exploration::Explorer>>,
    pub(crate) ground: crate::ground_items::GroundItems,
    pub(crate) strip: Option<crate::mining::StripMine>,
    level: Option<LevelRef>,
}

impl BlockSearch {
    pub(crate) fn new(block: impl Into<String>) -> Self {
        Self {
            block: block.into(),
            ..Default::default()
        }
    }

    pub(crate) fn enter_level(&mut self, level: LevelRef) -> bool {
        if self
            .level
            .replace(level)
            .is_some_and(|previous| previous != level)
        {
            self.target = None;
            self.unconfirmed_id = None;
            self.last_scan = None;
            self.rejected = Default::default();
            self.discovered = Default::default();
            self.strip = None;
            self.roaming = None;
            self.ground = Default::default();
            return true;
        }
        false
    }

    pub(crate) fn known_ore(&self, pos: Position, diagonals: bool) -> bool {
        self.discovered
            .get(&pos)
            .is_some_and(|how| *how == Discovery::Seen || diagonals)
    }

    pub(crate) fn confirmed_target(&self) -> Option<Position> {
        self.target.filter(|_| self.unconfirmed_id.is_none())
    }

    pub(crate) fn forget_ore(&mut self, pos: Position) {
        if self.discovered.contains_key(&pos) {
            Arc::make_mut(&mut self.discovered).remove(&pos);
        }
    }

    pub(crate) fn excludes(&self, pos: Position) -> bool {
        self.rejected.contains(&pos)
    }

    pub(crate) fn reject(&mut self) -> bool {
        let Some(target) = self.target.take() else {
            return false;
        };
        Arc::make_mut(&mut self.rejected).insert(target);
        true
    }

    pub(crate) fn alternate_stance(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        current: Position,
        failed: Position,
        settings: &NavigationSettings,
    ) -> Option<Position> {
        let target = self.confirmed_target()?;
        Arc::make_mut(&mut self.failed_stances).push(failed);
        select_stance(host, level, current, target, settings, &self.failed_stances)
    }

    pub(crate) fn nearest(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        center: Position,
        radius: i32,
        blacklist: &HashSet<String>,
        mode: &SearchMode,
    ) -> Option<Position> {
        self.failed_stances = Arc::default();
        let mut vein =
            (matches!(mode, SearchMode::Find) && !self.rejected.is_empty()).then(HashSet::new);
        let rank = |p: Position| {
            (
                u64::from(center.x.abs_diff(p.x))
                    + u64::from(center.y.abs_diff(p.y))
                    + u64::from(center.z.abs_diff(p.z)),
                p,
            )
        };
        let mut low = center.y.saturating_sub(radius);
        let mut high = center.y.saturating_add(radius);
        if let SearchMode::Mine { heights, .. } = mode {
            low = low.max(*heights.start());
            high = high.min(*heights.end());
        }
        let mut sightings = Vec::new();
        let mut best = None;
        for x in center.x.saturating_sub(radius)..=center.x.saturating_add(radius) {
            for y in low..=high {
                for z in center.z.saturating_sub(radius)..=center.z.saturating_add(radius) {
                    let pos = Position { x, y, z };
                    let Some(id) = level.block(host, [x, y, z]).and_then(|b| b.id(host)) else {
                        continue;
                    };
                    if !block_id_matches_any(id, &self.block) {
                        if !self.discovered.is_empty() {
                            self.forget_ore(pos);
                        }
                        continue;
                    }
                    if blacklist.contains(block_key(id)) {
                        continue;
                    }
                    if let Some(candidates) = &mut vein {
                        candidates.insert(pos);
                    } else if !self.rejected.contains(&pos) {
                        let candidate = rank(pos);
                        if best.is_some_and(|old| candidate >= old) {
                            continue;
                        }
                        if let SearchMode::Mine {
                            air_distance: Some(distance),
                            ..
                        } = mode
                            && !near_known_air(host, level, pos, center, *distance)
                        {
                            continue;
                        }
                        if let SearchMode::Mine {
                            sight: Some(sight), ..
                        } = mode
                        {
                            if self.discovered.get(&pos) != Some(&Discovery::Seen)
                                && sight.eye.is_some_and(|eye| {
                                    ore_aim_point(host, level, eye, pos).is_some()
                                })
                            {
                                Arc::make_mut(&mut self.discovered).insert(pos, Discovery::Seen);
                            }
                            sightings.push(candidate);
                        } else {
                            best = Some(candidate);
                        }
                    }
                }
            }
        }
        if let SearchMode::Mine {
            sight: Some(sight), ..
        } = mode
        {
            // Record neighbors after testing every sight line. Coordinate iteration order must
            // not decide whether a hidden block touching a later visible one is discovered.
            for (distance, pos) in sightings {
                if !self.known_ore(pos, sight.diagonals) {
                    if !sight.diagonals || !touches_seen_ore(pos, &self.discovered) {
                        continue;
                    }
                    Arc::make_mut(&mut self.discovered).insert(pos, Discovery::Neighbor);
                }
                best = Some(best.map_or((distance, pos), |old| old.min((distance, pos))));
            }
        }
        if let Some(mut candidates) = vein {
            exclude_connected(&mut candidates, &mut self.rejected);
            return candidates.into_iter().min_by_key(|pos| rank(*pos));
        }
        best.map(|(_, pos)| pos)
    }
}

fn touches_seen_ore(pos: Position, discoveries: &HashMap<Position, Discovery>) -> bool {
    (-1..=1).any(|dx| {
        (-1..=1).any(|dy| {
            (-1..=1).any(|dz| {
                pos.offset(dx, dy, dz)
                    .is_some_and(|p| discoveries.get(&p) == Some(&Discovery::Seen))
            })
        })
    })
}

pub(crate) fn ore_aim_point(
    host: &dyn Host,
    level: LevelRef,
    eye: [f64; 3],
    ore: Position,
) -> Option<[f64; 3]> {
    let block = [ore.x, ore.y, ore.z];
    let center = block.map(|n| f64::from(n) + 0.5);
    if eye
        .iter()
        .zip(center)
        .all(|(eye, c)| (*eye - c).abs() < 0.5)
    {
        return Some(center);
    }
    let visible = |point| {
        level
            .clip(
                host,
                eye,
                point,
                mod_api::ClipBlock::Outline,
                mod_api::ClipFluid::None,
            )
            .is_some_and(|hit| !hit.miss && hit.block == block)
    };
    let mut open_face = false;
    for axis in 0..3 {
        let offset = eye[axis] - center[axis];
        if offset.abs() < 0.5 {
            continue;
        }
        let dir = if offset > 0.0 { 1 } else { -1 };
        let mut neighbor = block;
        let Some(n) = block[axis].checked_add(dir) else {
            continue;
        };
        neighbor[axis] = n;
        let Some(state) = level.block_state(host, neighbor) else {
            continue;
        };
        if host.block_states().is_solid_render(state) == Some(true) {
            continue;
        }
        if !open_face && visible(center) {
            return Some(center);
        }
        open_face = true;
        // Aim just inside the face. The extra samples cover partially occluded blocks.
        for (u, v) in [
            (0.0, 0.0),
            (-0.4, -0.4),
            (-0.4, 0.4),
            (0.4, -0.4),
            (0.4, 0.4),
        ] {
            let mut point = center;
            point[axis] += f64::from(dir) * 0.499;
            point[(axis + 1) % 3] += u;
            point[(axis + 2) % 3] += v;
            if visible(point) {
                return Some(point);
            }
        }
    }
    // Small targets such as dust lie wholly inside the cell. Aim within their
    // actual outline when neither the cell center nor its faces intersect them.
    if open_face {
        let state = level.block_state(host, block)?;
        if host.block_states().is_solid_render(state) != Some(true) {
            for bounds in level.block_shape(host, state, block, mod_api::BlockShapeKind::Outline)? {
                let point = std::array::from_fn(|i| {
                    f64::from(block[i]) + (bounds[i] + bounds[i + 3]) * 0.5
                });
                if visible(point) {
                    return Some(point);
                }
            }
        }
    }
    None
}

fn adjacent(pos: Position) -> impl Iterator<Item = Position> {
    [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ]
    .into_iter()
    .filter_map(move |(x, y, z)| pos.offset(x, y, z))
}

// Expand only through matching, loaded blocks. On a later scan, newly visible
// members touching an excluded vein join it without crossing an air gap.
fn exclude_connected(candidates: &mut HashSet<Position>, rejected: &mut Arc<HashSet<Position>>) {
    let mut queue: Vec<_> = candidates
        .iter()
        .copied()
        .filter(|p| rejected.contains(p) || adjacent(*p).any(|n| rejected.contains(&n)))
        .collect();
    while let Some(p) = queue.pop() {
        if candidates.remove(&p) {
            if !rejected.contains(&p) {
                Arc::make_mut(rejected).insert(p);
            }
            queue.extend(adjacent(p).filter(|n| candidates.contains(n)));
        }
    }
}

pub(crate) fn near_known_air(
    host: &dyn Host,
    level: LevelRef,
    ore: Position,
    player: Position,
    distance: i32,
) -> bool {
    if distance <= 0 {
        return false;
    }
    if adjacent(ore).any(|pos| is_air(host, level, pos)) {
        return true;
    }
    if distance == 1 {
        return false;
    }
    let radius = i64::from(distance);
    let delta = |a: i32, b: i32| i64::from(a.abs_diff(b));
    // A distant search commonly contains the miner's own air cell.
    if delta(ore.x, player.x) + delta(ore.y, player.y) + delta(ore.z, player.z) <= radius
        && is_air(host, level, player)
    {
        return true;
    }
    let Some((bottom, height)) = level.height(host) else {
        return false;
    };
    let top = bottom.saturating_add(height.saturating_sub(1));
    let scan = |min_x: i32, max_x: i32, min_z: i32, max_z: i32| {
        for x in
            min_x.max(ore.x.saturating_sub(distance))..=max_x.min(ore.x.saturating_add(distance))
        {
            let z_span = distance - ore.x.abs_diff(x) as i32;
            for z in
                min_z.max(ore.z.saturating_sub(z_span))..=max_z.min(ore.z.saturating_add(z_span))
            {
                let y_span = z_span - ore.z.abs_diff(z) as i32;
                let low = bottom.max(ore.y.saturating_sub(y_span));
                let high = top.min(ore.y.saturating_add(y_span));
                if (low..=high).any(|y| is_air(host, level, Position { x, y, z })) {
                    return true;
                }
            }
        }
        false
    };
    if distance <= 16 {
        return scan(i32::MIN, i32::MAX, i32::MIN, i32::MAX);
    }
    // Bound work by the loaded world even for an i32::MAX distance.
    level.loaded_chunks(host).is_some_and(|chunks| {
        chunks.into_iter().any(|chunk| {
            let [x, z] = chunk.pos().map(|n| n.saturating_mul(16));
            scan(x, x.saturating_add(15), z, z.saturating_add(15))
        })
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
    find_mature_crop_matching(
        host,
        level,
        center,
        radius,
        crop,
        &NavigationSettings::default(),
    )
}

pub(crate) fn find_mature_crop_matching(
    host: &dyn Host,
    level: LevelRef,
    center: Position,
    radius: i32,
    crop: &str,
    settings: &NavigationSettings,
) -> Option<Position> {
    let mut nearest = None;
    let mut nearest_distance = i64::MAX;
    for x in center.x - radius..=center.x + radius {
        for y in center.y - radius..=center.y + radius {
            for z in center.z - radius..=center.z + radius {
                let position = Position { x, y, z };
                if !harvestable_crop(host, level, position, crop, settings, None) {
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

pub(super) fn harvestable_crop(
    host: &dyn Host,
    level: LevelRef,
    position: Position,
    crop: &str,
    settings: &NavigationSettings,
    field: Option<&crate::farm::Field>,
) -> bool {
    let pos = [position.x, position.y, position.z];
    let Some(id) = level.block(host, pos).and_then(|block| block.id(host)) else {
        return false;
    };
    if let Some(column) = crate::farm::Column::from_id(id) {
        return (matches!(crop, "*" | "all") || crate::farm::Column::from_id(crop) == Some(column))
            && settings.can_break(id)
            && column.can_cut(host, level, position, settings, field);
    }
    let Some((_, age, _)) = mature_crop_spec(crop, id) else {
        return false;
    };
    settings.can_break(id)
        && level
            .block_property(host, pos, "age")
            .and_then(|value| value.parse::<u8>().ok())
            == Some(age)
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

pub(super) fn farm_crop_name(crop: &str) -> Option<&'static str> {
    crate::farm::Column::from_id(crop)
        .map(|column| column.id())
        .or_else(|| crop_spec(crop).map(|spec| spec.0))
}

pub fn crop_name_for_block(block: &str) -> Option<&'static str> {
    if let Some(column) = crate::farm::Column::from_id(block) {
        return Some(column.id());
    }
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

pub(crate) fn bed_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    level
        .block(host, pos)
        .is_some_and(|block| host.block_in_tag(block, "minecraft:beds") == Some(true))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WalkContents {
    Air,
    Passable,
    PassableFluid,
    Solid,
}

pub(crate) fn walk_contents(
    host: &dyn Host,
    level: LevelRef,
    position: Position,
    allow_water: bool,
    allow_lava: bool,
) -> Option<WalkContents> {
    let at = [position.x, position.y, position.z];
    let block = level.block(host, at)?.id(host)?;
    Some(classify_walk_contents(
        host,
        level,
        at,
        block,
        allow_water,
        allow_lava,
    ))
}

fn classify_walk_contents(
    host: &dyn Host,
    level: LevelRef,
    at: [i32; 3],
    block: &str,
    allow_water: bool,
    allow_lava: bool,
) -> WalkContents {
    if is_air_id(block) {
        return WalkContents::Air;
    }
    // These have an outline for picking, but leave the player's collision space clear.
    if matches!(
        block,
        "minecraft:tripwire"
            | "minecraft:torch"
            | "minecraft:wall_torch"
            | "minecraft:soul_torch"
            | "minecraft:soul_wall_torch"
            | "minecraft:redstone_torch"
            | "minecraft:redstone_wall_torch"
            | "minecraft:short_grass"
            | "minecraft:tall_grass"
    ) {
        return WalkContents::Passable;
    }
    if allow_water || allow_lava {
        let fluid = level.fluid_state(host, at).and_then(|f| f.fluid.id(host));
        if (allow_water && fluid == Some("minecraft:water"))
            || (allow_lava && fluid == Some("minecraft:lava"))
        {
            return WalkContents::PassableFluid;
        }
    }
    WalkContents::Solid
}

/// Prefer the top of a solid mining target for pickup. Blocks such as crops and
/// cobwebs need a supported neighboring stance with a clear ray to the target.
pub(crate) fn mining_stance(
    host: &dyn Host,
    level: LevelRef,
    current: Position,
    target: Position,
    settings: &NavigationSettings,
) -> Position {
    select_stance(host, level, current, target, settings, &[])
        .expect("the unrestricted search includes the block above the target")
}

fn select_stance(
    host: &dyn Host,
    level: LevelRef,
    current: Position,
    target: Position,
    settings: &NavigationSettings,
    failed: &[Position],
) -> Option<Position> {
    let above = Position {
        y: target.y.saturating_add(1),
        ..target
    };
    let terrain = WalkTerrain::new(host, level, settings, None);
    if !failed.contains(&above) && terrain.tile(above) == Tile::Open {
        return Some(above);
    }
    let mut best = None;
    for dy in [0, 1, -1] {
        for (dx, dz) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let Some(pos) = target.offset(dx, dy, dz) else {
                continue;
            };
            let distance = u64::from(pos.x.abs_diff(current.x))
                + u64::from(pos.y.abs_diff(current.y))
                + u64::from(pos.z.abs_diff(current.z));
            if failed.contains(&pos)
                || best.is_some_and(|(d, _)| d <= distance)
                || terrain.tile(pos) != Tile::Open
            {
                continue;
            }
            let eye = [
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 1.62,
                f64::from(pos.z) + 0.5,
            ];
            if ore_aim_point(host, level, eye, target).is_some() {
                best = Some((distance, pos));
            }
        }
    }
    best.map(|(_, pos)| pos)
        .or_else(|| (!failed.contains(&above)).then_some(above))
}

// The walking surface of these blocks is just below the next grid layer.
pub(crate) fn soil_height(host: &dyn Host, level: LevelRef, position: Position) -> Option<f64> {
    let at = [position.x, position.y, position.z];
    let block = level.block(host, at)?;
    if !matches!(
        block.id(host)?,
        "minecraft:farmland" | "minecraft:soul_sand"
    ) {
        return None;
    }
    level
        .block_floor_height(host, at)
        .filter(|height| matches!(height, 0.9375 | 0.875))
}

pub(crate) fn walk_tile(
    host: &dyn Host,
    level: LevelRef,
    position: Position,
    settings: &NavigationSettings,
) -> Tile {
    WalkTerrain::new(host, level, settings, None).tile(position)
}

// A planning window ranks each distinct block state once using this player's
// current hotbar. The next player tick takes a fresh view for revalidation.
pub(crate) struct WalkTerrain<'a> {
    host: &'a dyn Host,
    level: LevelRef,
    settings: &'a NavigationSettings,
    actor: Option<mod_api::PlayerRef>,
    pub(crate) bridges: bool,
    pub(crate) farming: bool,
    costs: RefCell<HashMap<mod_api::BlockState, Option<u32>>>,
}

impl<'a> WalkTerrain<'a> {
    pub(crate) fn new(
        host: &'a dyn Host,
        level: LevelRef,
        settings: &'a NavigationSettings,
        actor: Option<mod_api::PlayerRef>,
    ) -> Self {
        Self {
            host,
            level,
            settings,
            actor,
            bridges: false,
            farming: false,
            costs: RefCell::default(),
        }
    }

    pub(crate) fn grid(
        &self,
        center: Position,
        horizontal_radius: i32,
        vertical_radius: i32,
    ) -> Grid {
        let mut grid = Grid::new();
        for x in center.x - horizontal_radius..=center.x + horizontal_radius {
            for y in center.y - vertical_radius..=center.y + vertical_radius {
                for z in center.z - horizontal_radius..=center.z + horizontal_radius {
                    let position = Position { x, y, z };
                    let tile = self.tile_at(position, position == center);
                    if matches!(tile, Tile::Open | Tile::Excavate { .. })
                        && let Some(shaft) = self.shaft(position)
                        && shaft.landing.y >= center.y - vertical_radius
                    {
                        grid.shafts.insert(position, shaft);
                    }
                    if tile != Tile::Blocked {
                        grid.set(position, tile);
                    }
                }
            }
        }
        grid
    }
    pub(crate) fn tile(&self, position: Position) -> Tile {
        self.tile_at(position, false)
    }

    // A player who is already inside an avoided block can still plan a way out.
    pub(crate) fn tile_at(&self, position: Position, occupied: bool) -> Tile {
        let (host, level, settings) = (self.host, self.level, self.settings);
        let head = Position {
            y: position.y.saturating_add(1),
            ..position
        };
        let contents = |p: Position| {
            let at = [p.x, p.y, p.z];
            let id = level.block(host, at)?.id(host)?;
            if !occupied && settings.blocks_to_avoid.contains(id) {
                return None;
            }
            Some(classify_walk_contents(
                host,
                level,
                at,
                id,
                settings.allow_water,
                settings.allow_lava,
            ))
        };
        let (Some(feet), Some(head_contents)) = (contents(position), contents(head)) else {
            return Tile::Blocked;
        };
        let feet_clear = feet != WalkContents::Solid;
        let head_clear = head_contents != WalkContents::Solid;
        // Beds and bottom slabs offer a stable top within the player's normal
        // step height. The raised body also needs space in the third block.
        let at = [position.x, position.y, position.z];
        if matches!(feet, WalkContents::Solid | WalkContents::PassableFluid)
            && let Some(height) = level.block_floor_height(host, at)
            && matches!(height, 0.5 | 0.5625)
            && let Some(block) = level.block(host, at)
        {
            let bottom_slab =
                height == 0.5 && host.block_in_tag(block, "minecraft:slabs") == Some(true);
            let bed = height == 0.5625 && host.block_in_tag(block, "minecraft:beds") == Some(true);
            if bottom_slab && !occupied && !settings.allow_walk_on_bottom_slab {
                return Tile::Blocked;
            }
            if bottom_slab || bed {
                return if head_clear
                    && position
                        .offset(0, 2, 0)
                        .is_some_and(|pos| contents(pos).is_some_and(|c| c != WalkContents::Solid))
                {
                    Tile::LowStep
                } else {
                    Tile::Blocked
                };
            }
        }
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
                    let Some(penalty) = self.break_cost(pos) else {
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
            Some(height)
                if height < 0.0
                    && position
                        .offset(0, -1, 0)
                        .and_then(|soil| soil_height(host, level, soil))
                        .is_some() =>
            {
                Tile::LowStep
            }
            Some(f64::NEG_INFINITY)
                if self.bridges
                    && position.offset(0, -1, 0).is_some_and(|below| {
                        level.in_world_bounds(host, [below.x, below.y, below.z]) == Some(true)
                            && is_air(host, level, below)
                    }) =>
            {
                Tile::Bridgeable
            }
            Some(f64::NEG_INFINITY) => Tile::Air,
            _ => Tile::Blocked,
        }
    }

    pub(crate) fn shaft(&self, from: Position) -> Option<Shaft> {
        if !self.settings.allow_downward
            || !self.settings.may_excavate()
            || self.settings.max_fall_height == 0
        {
            return None;
        }
        let (host, level) = (self.host, self.level);
        let floor = from.offset(0, -1, 0)?;
        if level.block_floor_height(host, [floor.x, floor.y, floor.z]) != Some(1.0) {
            return None;
        }
        let cost = self.break_cost(floor)?;
        let mut landing = floor;
        for _ in 0..self.settings.max_fall_height {
            let below = landing.offset(0, -1, 0)?;
            let at = [below.x, below.y, below.z];
            if level.in_world_bounds(host, at) != Some(true) {
                return None;
            }
            let id = level.block(host, at)?.id(host)?;
            if !matches!(id, "minecraft:air" | "minecraft:cave_air") {
                // Require a continuous solid landing surface at normal floor height.
                return (id != "minecraft:magma_block"
                    && level.block_face_sturdy(
                        host,
                        at,
                        mod_api::BlockFace::Up,
                        mod_api::SupportType::Full,
                    ) == Some(true)
                    && level.block_floor_height(host, at) == Some(1.0))
                .then_some(Shaft { landing, cost });
            }
            if self.settings.blocks_to_avoid.contains(id) {
                return None;
            }
            landing = below;
        }
        None
    }

    fn break_cost(&self, pos: Position) -> Option<u32> {
        let state = self.level.block_state(self.host, [pos.x, pos.y, pos.z])?;
        // Harvest through the farm task. Excavating this cell or the soil beneath
        // a column during an approach could topple the plant before reaching it.
        if self.farming
            && (state
                .block()
                .id(self.host)
                .and_then(crate::farm::Column::from_id)
                .is_some()
                || pos
                    .offset(0, 1, 0)
                    .and_then(|above| super::block_id_at(self.host, self.level, above))
                    .and_then(crate::farm::Column::from_id)
                    .is_some())
        {
            return None;
        }
        if let Some(cost) = self.costs.borrow().get(&state) {
            return *cost;
        }
        let cost = self.estimate(pos, state);
        self.costs.borrow_mut().insert(state, cost);
        cost
    }
    fn estimate(&self, pos: Position, state: mod_api::BlockState) -> Option<u32> {
        let (host, level, settings) = (self.host, self.level, self.settings);
        let at = [pos.x, pos.y, pos.z];
        let id = level.block(host, at)?.id(host)?;
        if !settings.can_break(id) || settings.blocks_to_avoid.contains(id) {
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

        let hardness = host.block_states().destroy_speed(state)?;
        if !hardness.is_finite() || hardness < 0.0 {
            return None;
        }
        // One block of walking costs 1000. A positive base cost favors open ground;
        // harder blocks make a longer walking detour worthwhile.
        let speed = match self.actor {
            Some(player) => crate::mining::tool_choice(
                host,
                player,
                level,
                pos,
                state,
                settings,
                settings.auto_tool || settings.assume_external_auto_tool,
            )?
            .1
            .relative_break_speed(),
            None => 1.0,
        };
        if speed == 0.0 {
            return None;
        }
        Some(
            1000u32.saturating_add(
                (f64::from(hardness) * 6_000.0 / (multiplier * speed)).ceil() as u32,
            ),
        )
    }
}

pub(crate) fn is_air_id(id: &str) -> bool {
    matches!(block_key(id), "air" | "cave_air" | "void_air")
}

fn block_id_matches(actual: &str, wanted: &str) -> bool {
    let wanted = wanted.strip_prefix("minecraft:").unwrap_or(wanted);
    actual.strip_prefix("minecraft:").unwrap_or(actual) == wanted
}

pub(crate) fn block_id_matches_any(actual: &str, wanted: &str) -> bool {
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
    fn block_navigation_excludes_connected_matches_as_the_scan_window_moves() {
        use super::{HashSet, Position, exclude_connected};

        let at = |x, z| Position { x, y: 16, z };
        let mut skipped = std::sync::Arc::new(HashSet::from([at(1, 2)]));
        let mut matches = HashSet::from([at(1, 2), at(2, 2), at(2, 3), at(3, 4)]);
        exclude_connected(&mut matches, &mut skipped);
        assert_eq!(matches, HashSet::from([at(3, 4)]));
        let mut next_window = HashSet::from([at(2, 4), at(2, 5), at(6, 2)]);
        exclude_connected(&mut next_window, &mut skipped);
        assert_eq!(next_window, HashSet::from([at(6, 2)]));
    }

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
