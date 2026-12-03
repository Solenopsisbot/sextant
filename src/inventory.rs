//! Move an auto-selected stack into the hotbar, preserving both stacks.
use std::cell::Cell;

use crate::NavigationSettings;
use mod_api::{ClientHost, Host, HostTransaction, MenuClick, PlayerRef, ServerHost, SwapWith};

pub(crate) fn transfer_ready(last: i32, now: i32, delay: u32) -> bool {
    now < last || now.abs_diff(last) > delay
}

fn destination(host: &dyn Host, player: PlayerRef) -> Option<u8> {
    let empty = player.with_inventory(host, |inv| (0..9).find(|&slot| inv.get(slot).is_none()))?;
    empty.map(|slot| slot as u8).or_else(|| {
        u8::try_from(player.selected_slot(host)?)
            .ok()
            .filter(|slot| *slot < 9)
    })
}

thread_local! {
    static CLIENT_TRANSFER: Cell<Option<(PlayerRef, i32)>> = const { Cell::new(None) };
}

// Sample the inventory again after a swap. The server may correct a predicted move.
pub(crate) fn client_hotbar_slot(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    slot: u8,
    settings: &NavigationSettings,
) -> Option<u8> {
    if slot < 9 {
        return Some(slot);
    }
    if slot >= 36 || !settings.allow_inventory {
        return None;
    }
    let hotbar = destination(client, player)?;
    click_inventory(client, player, settings, &[swap(usize::from(slot), hotbar)]);
    None
}

fn swap(slot: usize, hotbar: u8) -> MenuClick {
    MenuClick::Swap {
        slot,
        with: SwapWith::Hotbar(hotbar),
    }
}

pub(crate) fn equip_chest(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    slot: u8,
    settings: &NavigationSettings,
) -> bool {
    const CHEST: usize = 6;
    if slot < 9 {
        return click_inventory(client, player, settings, &[swap(CHEST, slot)]);
    }
    let Some(hotbar) = destination(client, player) else {
        return false;
    };
    // Use the hotbar as temporary storage and put its original contents back.
    let source = usize::from(slot);
    click_inventory(
        client,
        player,
        settings,
        &[
            swap(source, hotbar),
            swap(CHEST, hotbar),
            swap(source, hotbar),
        ],
    )
}

fn click_inventory(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    settings: &NavigationSettings,
    clicks: &[MenuClick],
) -> bool {
    let Some(tick) = player.entity().tick_count(client) else {
        return false;
    };
    if CLIENT_TRANSFER.get().is_some_and(|(who, last)| {
        who == player && !transfer_ready(last, tick, settings.ticks_between_inventory_moves)
    }) {
        return false;
    }
    let Some(menu) = player.container_menu(client) else {
        return false;
    };
    // Only manipulate the player's ordinary inventory while playing.
    if menu.kind(client) != Some(None)
        || menu.slot_count(client) != Some(46)
        || menu.slot_kinds(client).is_some()
        || !menu.click(client, clicks)
    {
        return false;
    }
    CLIENT_TRANSFER.set(Some((player, tick)));
    true
}

pub(crate) fn server_hotbar_slot(
    server: &mut dyn ServerHost,
    player: PlayerRef,
    slot: u8,
    settings: &NavigationSettings,
    last_transfer: &mut Option<i32>,
) -> Option<u8> {
    if slot < 9 {
        return Some(slot);
    }
    if slot >= 36 || !settings.allow_inventory {
        return None;
    }
    let tick = player.entity().tick_count(server)?;
    if last_transfer
        .is_some_and(|last| !transfer_ready(last, tick, settings.ticks_between_inventory_moves))
        || player.container_menu(server)?.container_id(server) != Some(0)
    {
        return None;
    }
    let hotbar = u32::from(destination(server, player)?);
    let source = u32::from(slot);
    let swapped = server.transaction(|host, _| {
        let (tool, displaced) = player
            .with_inventory(host, |inv| {
                let tool = inv.get(source)?.project()?;
                let displaced = match inv.get(hotbar) {
                    Some(stack) => Some(stack.project()?),
                    None => None,
                };
                Some((tool, displaced))
            })
            .flatten()
            .ok_or(())?;
        player
            .set_inventory_slot(host, source, displaced)
            .map_err(|_| ())?;
        player
            .set_inventory_slot(host, hotbar, Some(tool))
            .map_err(|_| ())
    });
    if swapped.is_ok() {
        *last_transfer = Some(tick);
    }
    None
}
