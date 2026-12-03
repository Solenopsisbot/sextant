//! Resolve a counted mining job's possible drop items without rolling world loot.
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::Position;

use mod_api::{Host, Identifier, ItemKey, LevelRef, PackType, PlayerRef, TagMembers};
use serde_json::Value;

/// Stay within pickup reach while the normal ten-tick block-drop delay runs.
#[derive(Clone, Debug)]
pub(crate) struct PickupWindow {
    pub(crate) position: Position,
    started: Instant,
    ticks: u8,
}

impl PickupWindow {
    pub(crate) fn new(position: Position) -> Self {
        Self {
            position,
            started: Instant::now(),
            ticks: 0,
        }
    }

    pub(crate) fn waiting(&mut self, counted: bool, loiter_ms: u64) -> bool {
        self.ticks = self.ticks.saturating_add(1);
        (counted && self.ticks <= 11) || self.started.elapsed() < Duration::from_millis(loiter_ms)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ItemGoal {
    pub(crate) total: u32,
    drops: Option<(LevelRef, Arc<HashSet<ItemKey>>)>,
}

impl ItemGoal {
    pub(crate) fn new(total: u32) -> Self {
        Self { total, drops: None }
    }

    pub(crate) fn reached(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        player: PlayerRef,
        targets: &str,
    ) -> bool {
        if self
            .drops
            .as_ref()
            .is_none_or(|(cached, _)| *cached != level)
        {
            let first = targets.split('\0').next().unwrap_or(targets);
            self.drops = Some((level, Arc::new(drop_items(host, first))));
        }
        let (_, items) = self.drops.as_ref().expect("drop items were resolved");
        player.with_inventory(host, |inventory| {
            inventory
                .iter()
                .filter(|(_, stack)| items.contains(&stack.item()))
                .fold(0u32, |count, (_, stack)| {
                    count.saturating_add(stack.count())
                })
                >= self.total
        }) == Some(true)
    }
}

fn drop_items(host: &dyn Host, block: &str) -> HashSet<ItemKey> {
    let mut items = HashSet::new();
    let Ok(block) = Identifier::parse(block) else {
        return items;
    };
    let Ok(root) = Identifier::from_parts(block.namespace(), &format!("blocks/{}", block.path()))
    else {
        return items;
    };
    let mut pending = vec![root.clone()];
    let mut seen = BTreeSet::new();
    while let Some(table) = pending.pop() {
        if !seen.insert(table.clone()) {
            continue;
        }
        let Ok(resource) = Identifier::from_parts(
            table.namespace(),
            &format!("loot_table/{}.json", table.path()),
        ) else {
            continue;
        };
        let Some(bytes) = host.resource(PackType::ServerData, &resource) else {
            // A block supplied by a mod may have an item but no local loot table.
            if table == root
                && let Some(key) = host.item_key(&block)
            {
                items.insert(key);
            }
            continue;
        };
        let Ok(data) = serde_json::from_slice(&bytes) else {
            continue;
        };
        visit_table(&data, &mut |kind, name| {
            let Ok(id) = Identifier::parse(name) else {
                return;
            };
            match kind {
                "item" => {
                    if let Some(key) = host.item_key(&id) {
                        items.insert(key);
                    }
                }
                "tag" => {
                    if let Some(tag) = host.tags().key(&id)
                        && let TagMembers::Members(keys) = host.tags().items(tag)
                    {
                        items.extend(keys);
                    }
                }
                "loot_table" => pending.push(id),
                _ => {}
            }
        });
    }
    items
}

fn visit_table(table: &Value, found: &mut impl FnMut(&str, &str)) {
    if let Some(pools) = table["pools"].as_array() {
        for pool in pools {
            if let Some(entries) = pool["entries"].as_array() {
                for entry in entries {
                    visit_entry(entry, found);
                }
            }
        }
    }
}

fn visit_entry(entry: &Value, found: &mut impl FnMut(&str, &str)) {
    let Some(kind) = entry["type"].as_str() else {
        return;
    };
    let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
    match kind {
        "item" | "tag" => {
            if let Some(name) = entry["name"].as_str() {
                found(kind, name);
            }
        }
        "loot_table" => {
            let value = &entry["value"];
            if let Some(name) = value.as_str() {
                found(kind, name);
            } else {
                visit_table(value, found);
            }
        }
        "group" | "sequence" | "alternatives" => {
            if let Some(children) = entry["children"].as_array() {
                for child in children {
                    visit_entry(child, found);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_item_outputs_across_conditional_entries_and_table_references() {
        let table = serde_json::json!({"pools":[{"entries":[
            {"type":"minecraft:alternatives","children":[
                {"type":"item","name":"demo:ore","condition":{"type":"match_tool","name":"demo:pick"}},
                {"type":"group","children":[{"type":"item","name":"demo:gem"},{"type":"tag","name":"demo:dust"}]}
            ]},
            {"type":"loot_table","value":"demo:byproduct"},
            {"type":"loot_table","value":{"pools":[{"entries":[{"type":"item","name":"demo:shard"}]}]}}
        ]}]});
        let mut actual = Vec::new();
        visit_table(&table, &mut |kind, name| {
            actual.push(format!("{kind} {name}"))
        });
        assert_eq!(
            actual,
            [
                "item demo:ore",
                "item demo:gem",
                "tag demo:dust",
                "loot_table demo:byproduct",
                "item demo:shard"
            ]
        );
    }
}
