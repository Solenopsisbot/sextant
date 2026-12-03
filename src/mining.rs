//! Mining tools and strip search movement.
use std::cmp::Ordering;
use std::sync::LazyLock;

use mod_api::{
    BlockState, ComponentId, Host, HostBlockStates, Identifier, ItemResource, LevelRef, PlayerRef,
    Tag,
};

use crate::{Coordinates, Goal, LOCAL_PLAN_RADIUS, NavigationSettings, Position};

static ENCHANTMENTS: LazyLock<ComponentId> =
    LazyLock::new(|| ComponentId::new("minecraft:enchantments").unwrap());
static MAX_DAMAGE: LazyLock<ComponentId> =
    LazyLock::new(|| ComponentId::new("minecraft:max_damage").unwrap());
static TOOL: LazyLock<ComponentId> = LazyLock::new(|| ComponentId::new("minecraft:tool").unwrap());
static SWORDS: LazyLock<Identifier> =
    LazyLock::new(|| Identifier::parse("minecraft:swords").unwrap());

fn integer(tag: &Tag) -> Option<u32> {
    let n = match tag {
        Tag::Int(n) => *n,
        Tag::Short(n) => i32::from(*n),
        Tag::Byte(n) => i32::from(*n),
        _ => return None,
    };
    u32::try_from(n).ok()
}

#[derive(Clone, Copy)]
pub(crate) struct ToolScore {
    harvests: bool,
    speed: f32,
    wears: bool,
}

impl ToolScore {
    pub(crate) fn relative_break_speed(self) -> f64 {
        f64::from(self.speed) * if self.harvests { 1.0 } else { 0.3 }
    }

    fn compare(self, other: Self) -> Ordering {
        self.harvests
            .cmp(&other.harvests)
            .then_with(|| self.speed.total_cmp(&other.speed))
            .then_with(|| other.wears.cmp(&self.wears))
    }
}

// Start with the held slot, so a tie never interrupts a break.
fn choose_slot(
    held: u8,
    slots: u8,
    mut score: impl FnMut(u8) -> Option<ToolScore>,
) -> Option<(u8, ToolScore)> {
    let mut best = score(held).map(|s| (held, s));
    for slot in (0..slots).filter(|slot| *slot != held) {
        if let Some(candidate) = score(slot)
            && best.is_none_or(|(_, old)| candidate.compare(old).is_gt())
        {
            best = Some((slot, candidate));
        }
    }
    best
}

pub(crate) fn tool_choice(
    host: &dyn Host,
    player: PlayerRef,
    level: LevelRef,
    target: Position,
    state: BlockState,
    settings: &NavigationSettings,
    auto_tool: bool,
) -> Option<(u8, ToolScore)> {
    let held = u8::try_from(player.selected_slot(host)?)
        .ok()
        .filter(|slot| *slot < 9)?;
    let pos = [target.x, target.y, target.z];
    let facts = host.block_states();
    let requires_tool = facts.requires_correct_tool(state)?;
    let swords = (!settings.use_sword_to_mine)
        .then(|| host.tags().key(&SWORDS))
        .flatten();
    player
        .with_inventory(host, |view| {
            let slots = if !auto_tool {
                0
            } else if settings.allow_inventory && !settings.assume_external_auto_tool {
                36
            } else {
                9
            };
            choose_slot(held, slots, |slot| {
                let Some(item) = view.get(u32::from(slot)) else {
                    return (slot < 9).then_some(ToolScore {
                        harvests: !requires_tool,
                        speed: 1.0,
                        wears: false,
                    });
                };
                if swords.is_some_and(|tag| host.tags().is_in_tag(item.item(), tag) == Some(true)) {
                    return None;
                }
                let stack = item.project()?;
                let resource = ItemResource::of(&stack);
                let wears = resource.damageable(host);
                if settings.item_saver && wears {
                    let max = integer(&resource.value(host, &MAX_DAMAGE)?)?;
                    let wear = resource
                        .value(host, &TOOL)
                        .and_then(|tool| tool.get("damage_per_block").and_then(integer))
                        .unwrap_or(1);
                    if wear > 0
                        && max.saturating_sub(stack.damage())
                            < settings.item_saver_threshold.saturating_add(wear)
                    {
                        return None;
                    }
                }
                let base = level.block_break_speed(host, pos, Some(&stack))?;
                if !base.is_finite() || base < 0.0 {
                    return None;
                }
                let mut speed = base;
                if base > 1.0
                    && let Some(level) = resource
                        .value(host, &ENCHANTMENTS)
                        .and_then(|tag| tag.get("minecraft:efficiency").and_then(integer))
                        .filter(|n| *n > 0)
                {
                    speed += (level as f32).powi(2) + 1.0;
                }
                Some(ToolScore {
                    harvests: !requires_tool || facts.is_correct_tool_for_drops(&stack, state)?,
                    speed,
                    wears,
                })
            })
        })
        .flatten()
}

pub(crate) fn tool_slot(
    host: &dyn Host,
    player: PlayerRef,
    level: LevelRef,
    target: Position,
    state: BlockState,
    settings: &NavigationSettings,
) -> Option<u8> {
    let select = settings.auto_tool && !settings.assume_external_auto_tool;
    if !select && !settings.item_saver && settings.use_sword_to_mine {
        return u8::try_from(player.selected_slot(host)?)
            .ok()
            .filter(|slot| *slot < 9);
    }
    tool_choice(host, player, level, target, state, settings, select).map(|(slot, _)| slot)
}

/// The heading belongs to the job. Aiming the pickaxe while mining must not turn
/// the next strip toward the block the player just broke.
#[derive(Clone, Debug)]
pub(crate) struct StripMine {
    heading: [i32; 2],
    end: Option<Position>,
}

impl StripMine {
    pub(crate) fn new(yaw: f32) -> Self {
        let heading = match ((yaw / 90.0).round() as i32).rem_euclid(4) {
            0 => [0, 1],
            1 => [-1, 0],
            2 => [0, -1],
            _ => [1, 0],
        };
        Self { heading, end: None }
    }

    pub(crate) fn goal(&mut self, current: Position, y: i32) -> Goal {
        if let Some(end) = self.end
            && end.y == y
            && end != current
        {
            return end.into();
        }
        self.end = None;
        if current.y != y {
            return Coordinates::Height { y }.into();
        }
        let [dx, dz] = self.heading;
        let end = Position {
            x: current.x.saturating_add(dx * LOCAL_PLAN_RADIUS),
            y,
            z: current.z.saturating_add(dz * LOCAL_PLAN_RADIUS),
        };
        self.end = Some(end);
        end.into()
    }

    pub(crate) fn turn_from(&mut self, refused: Goal) -> bool {
        if self.end.map(Goal::from) != Some(refused) {
            return false;
        }
        self.end = None;
        self.heading = [-self.heading[1], self.heading[0]];
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_a_harvesting_tool_and_keeps_equal_held_tools() {
        let slots = |slot| {
            Some(match slot {
                1 | 7 => ToolScore {
                    harvests: true,
                    speed: 6.0,
                    wears: true,
                },
                2 => ToolScore {
                    harvests: false,
                    speed: 12.0,
                    wears: true,
                },
                _ => ToolScore {
                    harvests: false,
                    speed: 1.0,
                    wears: false,
                },
            })
        };
        assert_eq!(choose_slot(2, 9, slots).map(|(slot, _)| slot), Some(1));
        assert_eq!(choose_slot(7, 9, slots).map(|(slot, _)| slot), Some(7));
        assert_eq!(choose_slot(2, 0, slots).map(|(slot, _)| slot), Some(2));
        assert_eq!(choose_slot(3, 9, |_| None).map(|(slot, _)| slot), None);
    }
}
