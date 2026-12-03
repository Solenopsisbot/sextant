//! Sparse, per-player records of notable blocks in observed terrain.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use mod_api::{BlockKey, Host, LevelRef, PlayerRef, Text, text::TextClick};

use crate::control::{FindReport, Landmark};
use crate::{Position, block_position, localized_text, observation::block_key};

type Key = (Option<u128>, LevelRef);
type Surveys = HashMap<Key, Arc<Mutex<Survey>>>;
static SURVEYS: LazyLock<Mutex<Surveys>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct Survey {
    blocks: HashMap<Position, BlockKey>,
    tracked: HashMap<BlockKey, bool>,
    layer: usize,
}

fn survey(key: Key) -> Arc<Mutex<Survey>> {
    SURVEYS.lock().unwrap().entry(key).or_default().clone()
}

pub(super) fn forget(scope: Option<u128>) {
    crate::control_hub().forget_find_results(scope);
    SURVEYS
        .lock()
        .unwrap()
        .retain(|(owner, _), _| *owner != scope);
}

fn tracked(id: &str) -> bool {
    let Some(name) = id.strip_prefix("minecraft:") else {
        return false;
    };
    matches!(
        name,
        "ender_chest"
            | "furnace"
            | "chest"
            | "trapped_chest"
            | "end_portal"
            | "end_portal_frame"
            | "spawner"
            | "barrier"
            | "observer"
            | "shulker_box"
            | "nether_portal"
            | "hopper"
            | "beacon"
            | "brewing_stand"
            | "enchanting_table"
            | "anvil"
            | "chipped_anvil"
            | "damaged_anvil"
            | "dragon_egg"
            | "jukebox"
            | "end_gateway"
            | "cobweb"
            | "nether_wart"
            | "ladder"
            | "vine"
    ) || ["_bed", "_shulker_box", "_head", "_skull"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

impl Survey {
    fn observe(&mut self, host: &dyn Host, level: LevelRef, pos: Position) {
        let Some(block) = level.block(host, [pos.x, pos.y, pos.z]) else {
            return;
        };
        if *self
            .tracked
            .entry(block)
            .or_insert_with(|| block.id(host).is_some_and(tracked))
        {
            self.blocks.insert(pos, block);
        } else {
            self.blocks.remove(&pos);
        }
    }

    fn matches(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        center: Position,
        wanted: &[&str],
    ) -> Vec<(Position, BlockKey)> {
        let accepts = |key: BlockKey| {
            key.id(host)
                .is_some_and(|id| wanted.contains(&block_key(id)))
        };
        let candidates: Vec<_> = self
            .blocks
            .iter()
            .filter_map(|(&pos, &key)| accepts(key).then_some(pos))
            .collect();
        let mut found = Vec::new();
        for pos in candidates {
            // Preserve the last observation while unloaded. A readable replacement supersedes it.
            self.observe(host, level, pos);
            if let Some(&key) = self.blocks.get(&pos)
                && accepts(key)
            {
                found.push((pos, key));
            }
        }
        found.sort_unstable_by_key(|&(p, _)| {
            let squared = |a: i32, b: i32| u128::from(a.abs_diff(b)).pow(2);
            (
                squared(p.x, center.x) + squared(p.y, center.y) + squared(p.z, center.z),
                p,
            )
        });
        found
    }
}

// Sweep one horizontal 16x16 layer per tick, visiting the player's height first.
// The independent cursor prevents a second player or side advancing the first one's survey.
pub(super) fn tick(host: &dyn Host, scope: Option<u128>, level: LevelRef, center: Position) {
    if !crate::live_settings().chunk_caching {
        return;
    }
    let handle = survey((scope, level));
    let mut cache = handle.lock().unwrap();
    const CHUNKS: [(i32, i32); 9] = [
        (0, 0),
        (0, -1),
        (1, 0),
        (0, 1),
        (-1, 0),
        (1, -1),
        (1, 1),
        (-1, 1),
        (-1, -1),
    ];
    let (cx, cz) = CHUNKS[cache.layer % CHUNKS.len()];
    let layer = (cache.layer / CHUNKS.len()) as i32;
    let dy = if layer % 2 == 0 {
        -layer / 2
    } else {
        (layer + 1) / 2
    };
    cache.layer = (cache.layer + 1) % (CHUNKS.len() * 17);
    let origin = Position {
        x: center.x & !15,
        y: center.y,
        z: center.z & !15,
    };
    if let Some(corner) = origin.offset(cx * 16, dy, cz * 16)
        && level.block(host, [corner.x, corner.y, corner.z]).is_some()
    {
        for x in corner.x..=corner.x.saturating_add(15) {
            for z in corner.z..=corner.z.saturating_add(15) {
                cache.observe(host, level, Position { x, y: corner.y, z });
            }
        }
    }
}

pub(super) fn locations(
    host: &dyn Host,
    scope: Option<u128>,
    level: LevelRef,
    center: Position,
    block: &str,
) -> Vec<(Position, BlockKey)> {
    if !crate::live_settings().chunk_caching {
        return Vec::new();
    }
    survey((scope, level))
        .lock()
        .unwrap()
        .matches(host, level, center, &[block_key(block)])
}

pub(super) fn find(
    host: &dyn Host,
    player: PlayerRef,
    scope: Option<u128>,
    args: &[String],
) -> FindReport {
    let mut names: Vec<_> = args
        .iter()
        .flat_map(|a| a.split_whitespace())
        .map(block_key)
        .collect();
    let page = names
        .last()
        .and_then(|s| s.parse::<usize>().ok())
        .inspect(|_| {
            names.pop();
        })
        .unwrap_or(1);
    if names.is_empty() || page == 0 {
        return FindReport::InvalidArguments;
    }
    if !crate::live_settings().chunk_caching {
        return FindReport::Disabled;
    }
    let Some((level, center)) = player
        .level(host)
        .zip(player.entity().position(host).map(block_position))
    else {
        return FindReport::WorldUnavailable;
    };
    let handle = survey((scope, level));
    let mut cache = handle.lock().unwrap();
    // Refresh the immediate neighborhood so a newly placed landmark is available on demand.
    for x in -8..=8 {
        for y in -8..=8 {
            for z in -8..=8 {
                if let Some(pos) = center.offset(x, y, z) {
                    cache.observe(host, level, pos);
                }
            }
        }
    }
    let matches = cache.matches(host, level, center, &names);
    drop(cache);
    let total = matches.len();
    let pages = total.div_ceil(8);
    if page > pages.max(1) {
        return FindReport::InvalidPage { pages };
    }
    let locations = matches
        .into_iter()
        .skip((page - 1) * 8)
        .take(8)
        .filter_map(|(position, block)| {
            Some(Landmark {
                position,
                block: block.id(host)?.to_owned(),
            })
        })
        .collect();
    FindReport::Matches {
        dimension: level.dimension().id(host).map(str::to_owned),
        page,
        pages,
        total,
        locations,
    }
}

pub(super) fn messages(report: &FindReport) -> Vec<Text> {
    let (page, pages, total, locations) = match report {
        FindReport::Matches { total: 0, .. } => {
            return vec![localized_text("sextant.find.none", vec![])];
        }
        FindReport::Matches {
            page,
            pages,
            total,
            locations,
            ..
        } => (page, pages, total, locations),
        FindReport::InvalidArguments => return vec![localized_text("sextant.find.usage", vec![])],
        FindReport::Disabled => return vec![localized_text("sextant.find.disabled", vec![])],
        FindReport::InvalidPage { pages: 0 } => {
            return vec![localized_text("sextant.find.none", vec![])];
        }
        FindReport::InvalidPage { pages } => {
            return vec![localized_text(
                "sextant.find.page",
                vec![Text::literal(pages.to_string())],
            )];
        }
        FindReport::WorldUnavailable => return Vec::new(),
    };
    let mut lines = vec![localized_text(
        "sextant.find.header",
        vec![
            Text::literal(total.to_string()),
            Text::literal(page.to_string()),
            Text::literal(pages.to_string()),
        ],
    )];
    for Landmark {
        block,
        position: pos,
    } in locations
    {
        let coords = format!("{} {} {}", pos.x, pos.y, pos.z);
        let mut line = localized_text(
            "sextant.find.result",
            vec![Text::literal(block), Text::literal(&coords)],
        );
        line.style.click = Some(TextClick::RunCommand(format!("/sextant goal {coords}")));
        lines.push(line);
    }
    lines
}
