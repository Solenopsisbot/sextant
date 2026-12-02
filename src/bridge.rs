//! Level bridge placements driven by the local player's ordinary use input.
use std::cell::Cell;

use crate::{NavigationSettings, Position};
use mod_api::{
    ClientHost, CrosshairTarget, Host, HostBlockStates, ItemKey, LevelRef, MenuClick, PlayerRef,
    SwapWith,
};

fn material(host: &dyn Host, item: ItemKey, settings: &NavigationSettings) -> bool {
    let Some(id) = item.id(host) else {
        return false;
    };
    if !settings.acceptable_throwaway_items.contains(id) {
        return false;
    }
    // Gravity blocks cannot provide a stable floor across an unsupported span.
    if matches!(
        id,
        "minecraft:sand"
            | "minecraft:red_sand"
            | "minecraft:gravel"
            | "minecraft:suspicious_sand"
            | "minecraft:suspicious_gravel"
            | "minecraft:dragon_egg"
    ) || id.ends_with("_concrete_powder")
    {
        return false;
    }
    let Some(block) = mod_api::prelude::BlockStatesHost::item_block(host, item) else {
        return false;
    };
    block
        .id(host)
        .and_then(|id| mod_api::prelude::BlockStatesHost::block_state_id(host, id))
        .and_then(|state| host.block_states().is_solid_render(state))
        == Some(true)
}

#[derive(Clone, Copy)]
enum Supply {
    Hotbar(u8),
    Backpack { source: u32, hotbar: u8 },
}

fn supplies(
    host: &dyn Host,
    player: PlayerRef,
    settings: &NavigationSettings,
) -> (u32, Option<Supply>) {
    if !settings.allow_place {
        return (0, None);
    }
    let selected = player.selected_slot(host);
    let (count, supply) = player
        .with_inventory(host, |inventory| {
            let mut count = 0u32;
            let mut hotbar = None;
            let mut backpack = None;
            // Main storage ends at 35. Equipment and the offhand stay with the player.
            let end = if settings.allow_inventory { 36 } else { 9 };
            for (slot, stack) in inventory.iter().take_while(|(slot, _)| *slot < end) {
                if !material(host, stack.item(), settings) {
                    continue;
                }
                count = count.saturating_add(stack.count());
                if slot < 9 {
                    if hotbar.is_none() || selected == Some(slot as usize) {
                        hotbar = Some(slot as u8);
                    }
                } else if backpack.is_none() {
                    backpack = Some(slot);
                }
            }
            let supply = hotbar.map(Supply::Hotbar).or_else(|| {
                let source = backpack?;
                let empty = (0..9).find(|&slot| inventory.get(slot).is_none());
                // Swap with the held slot if full. The displaced stack goes to the source slot.
                let hotbar = empty
                    .map(|slot| slot as u8)
                    .or(selected.map(|slot| slot as u8))?;
                Some(Supply::Backpack { source, hotbar })
            });
            (count, supply)
        })
        .unwrap_or_default();
    if count != 0 && player.is_creative(host) == Some(true) {
        (u32::MAX, supply)
    } else {
        (count, supply)
    }
}

pub(crate) fn budget(host: &dyn Host, player: PlayerRef, settings: &NavigationSettings) -> u32 {
    supplies(host, player, settings).0
}

thread_local! {
    static LAST_TRANSFER: Cell<Option<(PlayerRef, i32)>> = const { Cell::new(None) };
}

fn restock(client: &mut dyn ClientHost, player: PlayerRef, source: u32, hotbar: u8, delay: u32) {
    let Some(tick) = player.entity().tick_count(client) else {
        return;
    };
    if LAST_TRANSFER
        .get()
        .is_some_and(|(who, last)| who == player && tick >= last && tick.abs_diff(last) <= delay)
    {
        return;
    }
    let Some(menu) = player.container_menu(client) else {
        return;
    };
    // The inventory menu stays live while playing. Its main slots have the same
    // indices (9..=35) as player storage. Never send that index to another menu
    // or interrupt a player interacting with an open inventory screen.
    if menu.kind(client) != Some(None)
        || menu.slot_count(client) != Some(46)
        || menu.slot_kinds(client).is_some()
    {
        return;
    }
    let slot = source as usize;
    if menu.click(
        client,
        &[MenuClick::Swap {
            slot,
            with: SwapWith::Hotbar(hotbar),
        }],
    ) {
        LAST_TRANSFER.set(Some((player, tick)));
    }
}

// A player's center can extend beyond the support while the feet still overlap
// its top. Keep this edge approach on its actual supporting route node.
pub(crate) fn supported_origin(
    host: &dyn Host,
    level: LevelRef,
    player: PlayerRef,
    current: [f64; 3],
    mut pos: Position,
) -> Position {
    if player.entity().on_ground(host) != Some(true)
        || level.block_floor_height(host, [pos.x, pos.y, pos.z]) != Some(f64::NEG_INFINITY)
    {
        return pos;
    }
    for (dx, dz, overhang) in [
        (-1, 0, current[0] - f64::from(pos.x)),
        (1, 0, f64::from(pos.x) + 1.0 - current[0]),
        (0, -1, current[2] - f64::from(pos.z)),
        (0, 1, f64::from(pos.z) + 1.0 - current[2]),
    ] {
        if overhang <= 0.3
            && let Some(adjacent) = pos.offset(dx, 0, dz)
            && level.block_floor_height(host, [adjacent.x, adjacent.y, adjacent.z]) == Some(0.0)
        {
            pos = adjacent;
            break;
        }
    }
    pos
}

#[derive(Clone, Copy)]
pub(crate) struct Attempt {
    from: Position,
    to: Position,
    ticks: u16,
    aimed: bool,
}
thread_local! {
    pub(crate) static ATTEMPT: Cell<Option<Attempt>> = const { Cell::new(None) };
    static SNEAK_TICKS: Cell<u8> = const { Cell::new(0) };
    static PRESSED_SNEAK: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn sneaking() -> bool {
    SNEAK_TICKS.get() != 0
}

pub(crate) fn tick_sneak(client: &mut dyn ClientHost) {
    let ticks = SNEAK_TICKS.get().saturating_sub(1);
    SNEAK_TICKS.set(ticks);
    if ticks == 0 {
        release_sneak(client);
    }
}

pub(crate) fn release_sneak(client: &mut dyn ClientHost) {
    SNEAK_TICKS.set(0);
    if PRESSED_SNEAK.take() {
        super::set_client_key(client, "key.sneak", false);
    }
}

pub(crate) fn place(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    from: Position,
    to: Position,
    previous: Option<Attempt>,
) {
    let Some(anchor) = from.offset(0, -1, 0) else {
        return;
    };
    let Some(floor) = to.offset(0, -1, 0) else {
        return;
    };
    let Some(level) = player.level(client) else {
        return;
    };
    if player.entity().on_ground(client) != Some(true)
        || !super::block_id_at(client, level, floor).is_some_and(crate::observation::is_air_id)
    {
        return;
    }
    let settings = super::navigation_settings();
    let mut attempt = previous
        .filter(|a| a.from == from && a.to == to)
        .unwrap_or(Attempt {
            from,
            to,
            ticks: 0,
            aimed: false,
        });
    let Some(supply) = supplies(client, player, &settings).1 else {
        super::client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .replan();
        return;
    };
    let slot = match supply {
        Supply::Hotbar(slot) => slot,
        Supply::Backpack { source, hotbar } => {
            restock(
                client,
                player,
                source,
                hotbar,
                settings.ticks_between_inventory_moves,
            );
            // Sample the hotbar again on the next tick before using the item.
            return;
        }
    };
    if attempt.ticks >= 80 {
        super::client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .refuse_block(floor);
        return;
    }
    attempt.ticks += 1;
    let was_aimed = attempt.aimed;
    attempt.aimed = false;
    ATTEMPT.set(Some(attempt));
    let dir = [to.x - from.x, 0, to.z - from.z];
    let edge = [
        f64::from(from.x) + 0.5 + 0.63 * f64::from(dir[0]),
        f64::from(from.z) + 0.5 + 0.63 * f64::from(dir[2]),
    ];
    let Some(pos) = player.entity().position(client) else {
        return;
    };
    let offset = [edge[0] - pos[0], edge[1] - pos[2]];
    let distance = offset[0].hypot(offset[1]);
    if distance > 0.015 {
        let scale = (0.18 / distance).min(1.0);
        let _ = client.move_local_player_by([offset[0] * scale, 0.0, offset[1] * scale]);
        return;
    }
    // Use the held block even when the support has its own interaction.
    let Ok(sneak) = client.vanilla_key_mapping("key.sneak") else {
        return;
    };
    if sneak.is_down(client) == Ok(false) {
        if sneak.set_down(client, true).is_err() {
            return;
        }
        PRESSED_SNEAK.set(true);
    }
    // Keep secondary use held through the click and its predicted block update.
    SNEAK_TICKS.set(3);
    let point = [
        f64::from(anchor.x) + 0.5 + 0.5 * f64::from(dir[0]),
        f64::from(anchor.y) + 0.5,
        f64::from(anchor.z) + 0.5 + 0.5 * f64::from(dir[2]),
    ];
    if !super::aim_at_point(client, player, point) {
        return;
    }
    if player.selected_slot(client) != Some(usize::from(slot))
        && client.select_hotbar_slot(slot).is_err()
    {
        return;
    }
    let on_face = matches!(
        client.crosshair_target(), Some(CrosshairTarget::Block { pos, hit, .. })
        if [pos.x, pos.y, pos.z] == [anchor.x, anchor.y, anchor.z] && hit.face == dir
    );
    // Hold secondary use through a movement update before sending use-on-block.
    attempt.aimed = on_face;
    ATTEMPT.set(Some(attempt));
    if was_aimed
        && on_face
        && attempt.ticks.is_multiple_of(5)
        && let Ok(mapping) = client.vanilla_key_mapping("key.use")
    {
        let _ = mapping.click(client);
    }
}
