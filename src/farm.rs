//! A bounded farm stays anchored as the player moves between crops.
use mod_api::{
    BlockFace, ClientHost, CrosshairTarget, Host, HostTransaction, LevelRef, PlayerRef, ServerHost,
};
use std::sync::Arc;

use crate::{Position, observation, settings::NavigationSettings};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    Cane,
    Cactus,
}

impl Column {
    pub fn from_id(id: &str) -> Option<Self> {
        match observation::block_key(id) {
            "sugar_cane" => Some(Self::Cane),
            "cactus" => Some(Self::Cactus),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Cane => "sugar_cane",
            Self::Cactus => "cactus",
        }
    }

    pub fn can_cut(
        self,
        host: &dyn Host,
        level: LevelRef,
        pos: Position,
        settings: &NavigationSettings,
        field: Option<&Field>,
    ) -> bool {
        let Some(below) = pos.offset(0, -1, 0) else {
            return false;
        };
        let soil = if settings.replant_crops {
            if super::block_id_at(host, level, below).and_then(Self::from_id) != Some(self) {
                return false;
            }
            let Some(soil) = below.offset(0, -1, 0) else {
                return false;
            };
            soil
        } else {
            below
        };
        let tag = match self {
            Self::Cane => "minecraft:supports_sugar_cane",
            Self::Cactus => "minecraft:supports_cactus",
        };
        if !level
            .block(host, [soil.x, soil.y, soil.z])
            .is_some_and(|b| host.block_in_tag(b, tag) == Some(true))
        {
            return false;
        }
        // Every segment above a cut can drop through vanilla neighbor updates.
        // Bound the whole affected portion, including a cactus flower on top.
        let protect_flower = self == Self::Cactus && !settings.can_break("minecraft:cactus_flower");
        if field.is_some() || protect_flower {
            let mut next = pos;
            while let Some(above) = next.offset(0, 1, 0) {
                let Some(id) = super::block_id_at(host, level, above) else {
                    return level.in_world_bounds(host, [above.x, above.y, above.z]) == Some(false);
                };
                if Self::from_id(id) != Some(self) {
                    return self != Self::Cactus
                        || id != "minecraft:cactus_flower"
                        || (!protect_flower && field.is_none_or(|f| f.contains(above)));
                }
                if field.is_some_and(|f| !f.contains(above)) {
                    return false;
                }
                next = above;
            }
        }
        true
    }
}

#[derive(Clone, Debug)]
pub(super) struct Field {
    pub center: Position,
    radius: i32,
    sections: Arc<[[i32; 3]]>,
    next_section: usize,
}

impl Field {
    pub fn new(center: Position, radius: i32) -> Self {
        let axes = [center.x, center.y, center.z];
        let [xs, ys, zs] =
            axes.map(|n| (n.saturating_sub(radius) >> 4)..=(n.saturating_add(radius) >> 4));
        let mut sections = Vec::new();
        for x in xs {
            for y in ys.clone() {
                for z in zs.clone() {
                    let start = [x, y, z].map(|n| n << 4);
                    let d2: i32 = axes
                        .iter()
                        .zip(start)
                        .map(|(&n, s)| (n - n.clamp(s, s + 15)).pow(2))
                        .sum();
                    if d2 <= radius * radius {
                        sections.push((d2, start));
                    }
                }
            }
        }
        sections.sort_unstable();
        Self {
            center,
            radius,
            sections: sections.into_iter().map(|(_, start)| start).collect(),
            next_section: 0,
        }
    }

    pub fn contains(&self, p: Position) -> bool {
        let delta = [
            p.x.abs_diff(self.center.x),
            p.y.abs_diff(self.center.y),
            p.z.abs_diff(self.center.z),
        ];
        let radius = self.radius as u32;
        delta.iter().all(|&d| d <= radius)
            && delta.iter().map(|d| d * d).sum::<u32>() <= radius * radius
    }

    /// Spread a large field across ticks. Unloaded sections are revisited on the next sweep.
    pub fn scan(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        current: Position,
        crop: &str,
        settings: &NavigationSettings,
    ) -> Scan {
        for _ in 0..4 {
            let Some(&[sx, sy, sz]) = self.sections.get(self.next_section) else {
                self.next_section = 0;
                return Scan::Exhausted;
            };
            self.next_section += 1;
            if level.block_state(host, [sx, sy, sz]).is_none() {
                continue;
            }
            let mut nearest = None;
            let bounds = |start: i32, center: i32| {
                start.max(center.saturating_sub(self.radius))
                    ..=(start + 15).min(center.saturating_add(self.radius))
            };
            for x in bounds(sx, self.center.x) {
                for y in bounds(sy, self.center.y) {
                    for z in bounds(sz, self.center.z) {
                        let pos = Position { x, y, z };
                        if !self.contains(pos)
                            || !observation::harvestable_crop(
                                host,
                                level,
                                pos,
                                crop,
                                settings,
                                Some(self),
                            )
                        {
                            continue;
                        }
                        let distance = u64::from(current.x.abs_diff(x))
                            + u64::from(current.y.abs_diff(y))
                            + u64::from(current.z.abs_diff(z));
                        if nearest.is_none_or(|(best, _)| distance < best) {
                            nearest = Some((distance, pos));
                        }
                    }
                }
            }
            if let Some((_, pos)) = nearest {
                // Revisit the rest of this section after harvesting.
                self.next_section -= 1;
                return Scan::Found(pos);
            }
        }
        Scan::Pending
    }
}

pub(super) enum Scan {
    Found(Position),
    Pending,
    Exhausted,
}

#[derive(Clone, Debug)]
pub(super) struct Planting {
    level: LevelRef,
    pub position: Position,
    crop: &'static str,
    ticks: u8,
}

pub(super) enum PlantStep {
    Wait,
    Collect,
    Done,
}

fn can_plant(
    host: &dyn Host,
    level: LevelRef,
    pos: Position,
    crop: &str,
    settings: &NavigationSettings,
) -> bool {
    if !settings.replant_crops || crop == "nether_wart" && !settings.replant_nether_wart {
        return false;
    }
    let soil = match crop {
        "nether_wart" => "minecraft:supports_nether_wart",
        "melon_stem" | "pumpkin_stem" => "minecraft:supports_stem_crops",
        "sweet_berry_bush" => "minecraft:supports_vegetation",
        _ => "minecraft:supports_crops",
    };
    let Some(below) = pos.offset(0, -1, 0) else {
        return false;
    };
    super::block_id_at(host, level, pos).is_some_and(observation::is_air_id)
        && level
            .block(host, [below.x, below.y, below.z])
            .is_some_and(|block| host.block_in_tag(block, soil) == Some(true))
}

fn seed_slot(
    host: &dyn Host,
    player: PlayerRef,
    crop: &str,
    settings: &NavigationSettings,
) -> Option<u32> {
    let (_, _, seed) = observation::crop_spec(crop)?;
    let seed = host.item_key(&mod_api::Identifier::parse(seed).ok()?)?;
    let limit = if settings.allow_inventory { 36 } else { 9 };
    player.with_inventory(host, |inv| {
        inv.iter()
            .find_map(|(slot, stack)| (slot < limit && stack.item() == seed).then_some(slot))
    })?
}

impl Planting {
    pub fn new(level: LevelRef, position: Position, crop: &'static str) -> Self {
        Self {
            level,
            position,
            crop,
            ticks: 0,
        }
    }

    pub fn tick(
        &mut self,
        client: &mut dyn ClientHost,
        player: PlayerRef,
        level: Option<LevelRef>,
    ) -> PlantStep {
        // Allow pickup delay and delayed block/inventory updates, then move on if the plot stays empty.
        self.ticks += 1;
        let settings = super::navigation_settings();
        if self.ticks > 60
            || level != Some(self.level)
            || !can_plant(client, self.level, self.position, self.crop, &settings)
        {
            return PlantStep::Done;
        }
        let pos = self.position;
        let Some(slot) = seed_slot(client, player, self.crop, &settings) else {
            if matches!(
                observation::walk_tile(client, self.level, pos, &settings),
                super::Tile::Open | super::Tile::LowStep
            ) {
                return PlantStep::Collect;
            }
            return PlantStep::Wait;
        };
        let Some(hotbar) =
            super::inventory::client_hotbar_slot(client, player, slot as u8, &settings)
        else {
            return PlantStep::Wait;
        };
        if player.selected_slot(client) != Some(usize::from(hotbar)) {
            let _ = client.select_hotbar_slot(hotbar);
            return PlantStep::Wait;
        }
        // Aim inside the soil so shortened blocks such as farmland and soul sand are hit.
        let point = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) - 0.2,
            f64::from(pos.z) + 0.5,
        ];
        if super::aim_at_point(client, player, point)
            && matches!(client.crosshair_target(), Some(CrosshairTarget::Block {pos:hit, hit: face,..}) if [hit.x,hit.y,hit.z]==[pos.x,pos.y-1,pos.z] && face.face == [0,1,0])
        {
            super::set_client_key(client, "key.use", true);
        }
        PlantStep::Wait
    }
}

pub(super) fn replant_server(
    host: &mut dyn ServerHost,
    level: LevelRef,
    player: PlayerRef,
    pos: Position,
    crop: &str,
) {
    let settings = super::navigation_settings();
    if !can_plant(host, level, pos, crop, &settings) {
        return;
    }
    let Some(slot) = seed_slot(host, player, crop, &settings) else {
        return;
    };
    let Some(mut stack) = player
        .with_inventory(host, |inv| inv.get(slot)?.project())
        .flatten()
    else {
        return;
    };
    let at = [pos.x, pos.y, pos.z];
    if player.may_use_item_at(host, at, BlockFace::Up, &stack) != Some(true) {
        return;
    }
    let Some(state) = mod_api::prelude::BlockStatesHost::block_state_id(
        host,
        &format!("minecraft:{crop}[age=0]"),
    ) else {
        return;
    };
    let creative = player.is_creative(host) == Some(true);
    // Inventory writes roll back if Sunrise refuses the placement.
    let _ = host.transaction(|host, _| {
        if !creative {
            let remainder = if stack.count() > 1 {
                stack.set_count(stack.count() - 1).map_err(|_| ())?;
                Some(stack)
            } else {
                None
            };
            player
                .set_inventory_slot(host, slot, remainder)
                .map_err(|_| ())?;
        }
        player
            .place_block(host, level, at, state, true)
            .map_err(|_| ())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_includes_radius_boundary_and_visits_all_intersecting_sections() {
        let center = Position {
            x: -16,
            y: 64,
            z: 15,
        };
        let f = Field::new(center, 5);
        assert!(f.contains(Position {
            x: -19,
            y: 64,
            z: 19
        }));
        assert!(!f.contains(Position {
            x: -20,
            y: 64,
            z: 19
        }));
        assert!(!f.contains(Position {
            x: i32::MAX,
            ..center
        }));
        for x in -21..=-11 {
            for y in 59..=69 {
                for z in 10..=20 {
                    if (x + 16_i32).pow(2) + (y - 64_i32).pow(2) + (z - 15_i32).pow(2) <= 25 {
                        assert!(f.sections.contains(&[x & !15, y & !15, z & !15]));
                    }
                }
            }
        }
    }
}
