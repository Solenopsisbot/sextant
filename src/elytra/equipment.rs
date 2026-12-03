//! Replace worn flight equipment through the player's inventory menu.
use std::sync::LazyLock;

use crate::NavigationSettings;
use mod_api::{
    ClientHost, ComponentId, EquipmentSlot, Host, ItemResource, ItemStack, PlayerRef, Tag,
};

static GLIDER: LazyLock<ComponentId> =
    LazyLock::new(|| ComponentId::new("minecraft:glider").unwrap());
static MAX_DAMAGE: LazyLock<ComponentId> =
    LazyLock::new(|| ComponentId::new("minecraft:max_damage").unwrap());

fn durability(host: &dyn Host, stack: &ItemStack) -> Option<u32> {
    let item = ItemResource::of(stack);
    item.value(host, &GLIDER)?;
    if !item.damageable(host) {
        return Some(u32::MAX);
    }
    match item.value(host, &MAX_DAMAGE)? {
        Tag::Int(max) => Some(u32::try_from(max).ok()?.saturating_sub(stack.damage())),
        _ => None,
    }
}

pub(super) fn remaining(host: &dyn Host, player: PlayerRef) -> Option<u32> {
    host.living(player.entity())?
        .with_equipment(host, EquipmentSlot::Chest, |view| {
            durability(host, &view.project()?)
        })?
}

fn spare(host: &dyn Host, player: PlayerRef, minimum: u32) -> Option<u8> {
    player.with_inventory(host, |inventory| {
        inventory
            .iter()
            .take_while(|(i, _)| *i < 36)
            .filter_map(|(i, view)| {
                // One number-key swap exchanges one wearable stack in each direction.
                if view.count() != 1 {
                    return None;
                }
                let stack = view.project()?;
                let left = durability(host, &stack)?;
                (left >= minimum
                    && ItemResource::of(&stack).equippable_slot(host).as_deref() == Some("chest"))
                .then_some((left, i as u8))
            })
            .max_by_key(|&(left, slot)| (left, std::cmp::Reverse(slot)))
            .map(|(_, slot)| slot)
    })?
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WingStatus {
    Ready,
    Changing,
    Low,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Equipment {
    retry_in: u8,
    confirm_in: u8,
}

impl Equipment {
    pub(super) fn check(
        &mut self,
        client: &mut dyn ClientHost,
        player: PlayerRef,
        settings: &NavigationSettings,
    ) -> WingStatus {
        let minimum = settings.elytra_minimum_durability.max(2);
        let left = remaining(client, player);
        if left.is_some_and(|n| n >= minimum) {
            *self = Self::default();
            return WingStatus::Ready;
        }
        if left.is_none() || !settings.elytra_auto_swap {
            *self = Self::default();
            return WingStatus::Low;
        }
        if self.retry_in == 0 {
            self.retry_in = 20;
            if let Some(slot) = spare(client, player, minimum)
                && crate::inventory::equip_chest(client, player, slot, settings)
            {
                self.confirm_in = 5;
            }
        }
        self.retry_in -= 1;
        if self.confirm_in > 0 {
            self.confirm_in -= 1;
            WingStatus::Changing
        } else {
            WingStatus::Low
        }
    }
}
