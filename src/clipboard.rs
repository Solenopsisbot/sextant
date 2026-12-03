//! An in-memory block-state clipboard per player. A completed copy replaces the old one.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use mod_api::prelude::BlockStatesHost;
use mod_api::{Host, PlayerRef, Text};

use crate::{
    Blueprint, BlueprintBlock, Position, block_position, localized_text, navigation_settings,
    parse_relative_position, queue_blueprint, selection_bounds, selection_volume,
};

type Clipboards = HashMap<Option<u128>, Arc<Blueprint>>;
static COPIES: LazyLock<Mutex<Clipboards>> = LazyLock::new(Mutex::default);

pub(super) fn forget(scope: Option<u128>) {
    COPIES
        .lock()
        .expect("Sextant clipboard poisoned")
        .remove(&scope);
}

pub(super) fn handles(name: &str, args: &[String]) -> bool {
    matches!(name, "sel" | "selection" | "s")
        && matches!(
            args.first().map(String::as_str),
            Some("copy" | "cp" | "paste" | "p")
        )
}

pub(super) fn command(
    host: &dyn Host,
    player: PlayerRef,
    scope: Option<u128>,
    args: &[String],
) -> Text {
    let current = player.entity().position(host).map(block_position);
    let anchor = if args.len() == 1 {
        current
    } else {
        parse_relative_position(&args[1..], current)
    };
    let Some(anchor) = anchor else {
        return localized_text("sextant.clipboard.anchor", vec![]);
    };
    if matches!(args[0].as_str(), "paste" | "p") {
        let copy = COPIES
            .lock()
            .expect("Sextant clipboard poisoned")
            .get(&scope)
            .cloned();
        let Some(copy) = copy else {
            return localized_text("sextant.clipboard.empty", vec![]);
        };
        return match queue_blueprint(&copy, anchor, scope, &navigation_settings()) {
            Ok(()) => localized_text("sextant.clipboard.paste", vec![]),
            Err(e) => localized_text("sextant.build.error", vec![Text::literal(e)]),
        };
    }

    let Some((min, max)) = selection_bounds(scope) else {
        return localized_text("sextant.selection.none", vec![]);
    };
    let Some(volume) = selection_volume(min, max) else {
        return localized_text("sextant.clipboard.size", vec![]);
    };
    let Some(level) = player.level(host) else {
        return localized_text("sextant.clipboard.unloaded", vec![]);
    };
    let mut blocks = Vec::with_capacity(volume);
    let mut palette = HashMap::new();
    for y in min.y..=max.y {
        for z in min.z..=max.z {
            for x in min.x..=max.x {
                let Some(offset) = relative_offset(Position { x, y, z }, anchor) else {
                    return localized_text("sextant.clipboard.range", vec![]);
                };
                let Some(state) = level.block_state(host, [x, y, z]) else {
                    return localized_text("sextant.clipboard.unloaded", vec![]);
                };
                let name = match palette.entry(state) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let Some(name) = BlockStatesHost::block_state_string(host, state) else {
                            return localized_text("sextant.clipboard.unloaded", vec![]);
                        };
                        entry.insert(name)
                    }
                };
                blocks.push(BlueprintBlock {
                    offset,
                    block: name.clone(),
                });
            }
        }
    }
    let copied = Blueprint {
        name: String::new(),
        blocks,
    };
    COPIES
        .lock()
        .expect("Sextant clipboard poisoned")
        .insert(scope, Arc::new(copied));
    localized_text(
        "sextant.clipboard.copy",
        vec![Text::literal(volume.to_string())],
    )
}

fn relative_offset(p: Position, origin: Position) -> Option<Position> {
    Some(Position {
        x: p.x.checked_sub(origin.x)?,
        y: p.y.checked_sub(origin.y)?,
        z: p.z.checked_sub(origin.z)?,
    })
}
