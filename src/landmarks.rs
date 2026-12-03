//! Sparse, per-player records of notable blocks in observed terrain.
use crate::landmark_store::{Blocks, Chunk, Coverage, Store};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use mod_api::{BlockKey, Host, LevelRef, PlayerRef, Text, text::TextClick};

use crate::control::{FindReport, Landmark};
use crate::{Position, block_position, localized_text, observation::block_key};

type Key = (Option<u128>, LevelRef);
type Slot = Arc<OnceLock<Mutex<Survey>>>;
type Surveys = HashMap<Key, Slot>;
static SURVEYS: LazyLock<Mutex<Surveys>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct Survey {
    blocks: Blocks,
    seen: Coverage,
    view_cursor: usize,
    tracked: HashMap<BlockKey, Option<Arc<str>>>,
    store: Option<Store>,
    near_layer: usize,
    wide_layer: usize,
    scan_wide: bool,
    repack: Option<Repack>,
    last_chunk: Option<(i32, i32)>,
}

fn current(key: Key) -> Option<Slot> {
    SURVEYS.lock().unwrap().get(&key).cloned()
}

fn remove_surveys(mut matches: impl FnMut(Option<u128>) -> bool) {
    // A store joins its outstanding write and saves remaining observations on drop.
    // Release the shared map before doing this I/O.
    let removed: Vec<_> = SURVEYS
        .lock()
        .unwrap()
        .extract_if(|(owner, _), _| matches(*owner))
        .collect();
    drop(removed);
}

pub(super) fn forget(scope: Option<u128>) {
    crate::control_hub().forget_find_results(scope);
    remove_surveys(|owner| owner == scope);
}

pub(super) fn stop_server() {
    remove_surveys(|owner| owner.is_some());
}

fn tracked(id: &str) -> bool {
    let Some(name) = id.strip_prefix("minecraft:") else {
        return false;
    };
    tracked_key(name)
}

fn tracked_key(name: &str) -> bool {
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

struct Repack {
    columns: Vec<(i32, i32)>,
    heights: Vec<i32>,
    cursor: usize,
}

impl Repack {
    fn new(
        host: &dyn Host,
        level: LevelRef,
        center: Position,
        radius: i32,
        bottom: i32,
        height: i32,
    ) -> Self {
        let radius = radius.max(0);
        let mut columns = Vec::new();
        let (cx, cz) = (center.x >> 4, center.z >> 4);
        let mut heights: Vec<_> = (bottom..bottom.saturating_add(height)).collect();
        heights.sort_unstable_by_key(|y| (y.abs_diff(center.y), *y));
        if let Some(&y) = heights.first() {
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let x = (cx + dx).saturating_mul(16);
                    let z = (cz + dz).saturating_mul(16);
                    if level.block(host, [x, y, z]).is_some() {
                        columns.push((x, z));
                    }
                }
            }
        }
        columns.sort_unstable_by_key(|&(x, z)| {
            (
                (x >> 4).abs_diff(cx).pow(2) + (z >> 4).abs_diff(cz).pow(2),
                x,
                z,
            )
        });
        Self {
            columns,
            heights,
            cursor: 0,
        }
    }

    fn next(&mut self) -> Option<Position> {
        if self.columns.is_empty() {
            return None;
        }
        let y = *self.heights.get(self.cursor / self.columns.len())?;
        let (x, z) = self.columns[self.cursor % self.columns.len()];
        self.cursor += 1;
        Some(Position { x, y, z })
    }
}

impl Survey {
    fn mark_chunk(&mut self, chunk: Chunk) {
        if self.seen.insert(chunk)
            && let Some(store) = &mut self.store
        {
            store.saw_chunk(chunk);
        }
    }

    // Bound discovery work on worlds with a long render distance. Repeat the sweep as
    // streamed columns can arrive after the player stops moving.
    fn survey_view(&mut self, host: &dyn Host, level: LevelRef, center: Position, radius: i32) {
        let width = (radius * 2 + 1) as usize;
        let total = width * width;
        for _ in 0..total.min(32) {
            let at = self.view_cursor % total;
            self.view_cursor = (at + 1) % total;
            let chunk = [
                (center.x >> 4) + (at % width) as i32 - radius,
                (center.z >> 4) + (at / width) as i32 - radius,
            ];
            if !self.seen.contains(chunk) && column_loaded(host, level, chunk, center.y) {
                self.mark_chunk(chunk);
            }
        }
    }

    fn scan_layer(&mut self, host: &dyn Host, level: LevelRef, corner: Position) {
        if level.block(host, [corner.x, corner.y, corner.z]).is_none() {
            return;
        }
        self.mark_chunk([corner.x >> 4, corner.z >> 4]);
        for x in corner.x..=corner.x.saturating_add(15) {
            for z in corner.z..=corner.z.saturating_add(15) {
                self.observe(host, level, Position { x, y: corner.y, z });
            }
        }
    }

    fn observe(&mut self, host: &dyn Host, level: LevelRef, pos: Position) {
        let Some(block) = level.block(host, [pos.x, pos.y, pos.z]) else {
            return;
        };
        let id = self
            .tracked
            .entry(block)
            .or_insert_with(|| block.id(host).filter(|name| tracked(name)).map(Arc::from));
        if self.blocks.get(&pos) == id.as_ref() {
            return;
        }
        if let Some(id) = id {
            self.blocks.insert(pos, id.clone());
        } else {
            self.blocks.remove(&pos);
        }
        if let Some(store) = &mut self.store {
            store.changed(pos, id.clone());
        }
    }

    fn matches(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        center: Position,
        wanted: &[&str],
    ) -> Vec<(Position, Arc<str>)> {
        let accepts = |id: &str| wanted.contains(&block_key(id));
        let candidates: Vec<_> = self
            .blocks
            .iter()
            .filter_map(|(&pos, key)| accepts(key).then_some(pos))
            .collect();
        let mut found = Vec::new();
        for pos in candidates {
            // Preserve the last observation while unloaded. A readable replacement supersedes it.
            self.observe(host, level, pos);
            if let Some(key) = self.blocks.get(&pos)
                && accepts(key)
            {
                found.push((pos, key.clone()));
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
pub(super) fn tick(
    host: &dyn Host,
    scope: Option<u128>,
    level: LevelRef,
    center: Position,
    radius: i32,
    root: impl FnOnce() -> Option<PathBuf>,
) {
    if !crate::live_settings().chunk_caching {
        if let Some(slot) = current((scope, level))
            && let Some(cache) = slot.get()
            && let Some(store) = &mut cache.lock().unwrap().store
        {
            store.tick();
        }
        return;
    }
    let slot = SURVEYS
        .lock()
        .unwrap()
        .entry((scope, level))
        .or_default()
        .clone();
    let cache = slot.get_or_init(|| {
        let mut cache = Survey::default();
        if let Some(dir) = root()
            && let Some(dimension) = level.dimension().id(host)
        {
            let owner = scope.map_or_else(|| "client".to_owned(), |id| format!("player-{id}"));
            let (store, blocks) =
                Store::open(dir.join(crate::world_data::digest(dimension)).join(owner));
            cache.store = Some(store);
            cache.blocks = blocks.blocks;
            cache.seen = blocks.seen;
        }
        Mutex::new(cache)
    });
    let mut cache = cache.lock().unwrap();
    cache.survey_view(host, level, center, radius.max(0));
    if let Some(store) = &mut cache.store {
        store.tick();
    }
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
    let chunk = (center.x >> 4, center.z >> 4);
    if cache.last_chunk.replace(chunk) != Some(chunk) {
        cache.near_layer = 0;
    }
    // Alternate a frequently refreshed band near the player with a sweep of the
    // dimension's entire build height. A moving player cannot reset the wide cursor.
    let wide = cache
        .scan_wide
        .then(|| level.height(host))
        .flatten()
        .filter(|(_, h)| *h > 0);
    cache.scan_wide = !cache.scan_wide;
    let (column, y) = if let Some((bottom, height)) = wide {
        let step = cache.wide_layer;
        cache.wide_layer = (step + 1) % (CHUNKS.len() * height as usize);
        (
            step % CHUNKS.len(),
            bottom.saturating_add((step / CHUNKS.len()) as i32),
        )
    } else {
        let step = cache.near_layer;
        cache.near_layer = (step + 1) % (CHUNKS.len() * 17);
        let distance = (step / CHUNKS.len()) as i32;
        let dy = if distance % 2 == 0 {
            -distance / 2
        } else {
            (distance + 1) / 2
        };
        (step % CHUNKS.len(), center.y.saturating_add(dy))
    };
    let (cx, cz) = CHUNKS[column];
    let origin = Position {
        x: center.x & !15,
        y,
        z: center.z & !15,
    };
    if let Some(corner) = origin.offset(cx * 16, 0, cz * 16) {
        cache.scan_layer(host, level, corner);
    }
    if let Some(mut work) = cache.repack.take() {
        let started = Instant::now();
        for _ in 0..16 {
            let Some(corner) = work.next() else { return };
            cache.scan_layer(host, level, corner);
            if started.elapsed() >= Duration::from_millis(1) {
                break;
            }
        }
        cache.repack = Some(work);
    }
}

fn column_loaded(host: &dyn Host, level: LevelRef, [x, z]: Chunk, y: i32) -> bool {
    level
        .block(host, [x.saturating_mul(16), y, z.saturating_mul(16)])
        .is_some()
}

// A server may keep chunks alive for another player. Only probe live columns in
// this player's view. Saved observations belong to this player and this level.
pub(super) fn with_known_chunks<T>(
    host: &dyn Host,
    level: LevelRef,
    scope: Option<u128>,
    center: Position,
    radius: i32,
    caching: bool,
    f: impl FnOnce(&mut dyn FnMut(Chunk) -> bool) -> T,
) -> T {
    let slot = caching.then(|| current((scope, level))).flatten();
    let mut cache = slot
        .as_ref()
        .and_then(|s| s.get())
        .map(|c| c.lock().unwrap());
    f(&mut |chunk| {
        if cache.as_ref().is_some_and(|c| c.seen.contains(chunk)) {
            return true;
        }
        let near = chunk[0]
            .abs_diff(center.x >> 4)
            .max(chunk[1].abs_diff(center.z >> 4))
            <= radius.max(0) as u32;
        let loaded = near && column_loaded(host, level, chunk, center.y);
        if loaded && let Some(c) = &mut cache {
            c.mark_chunk(chunk);
        }
        loaded
    })
}

pub(super) fn maintenance(
    host: &dyn Host,
    actor: PlayerRef,
    scope: Option<u128>,
    name: &str,
    distance: i32,
) -> Text {
    let Some((level, center)) = actor
        .level(host)
        .zip(actor.entity().position(host).map(block_position))
    else {
        return localized_text("sextant.cache.unavailable", vec![]);
    };
    if !crate::live_settings().chunk_caching {
        return localized_text("sextant.cache.disabled", vec![]);
    }
    let Some(slot) = current((scope, level)) else {
        return localized_text("sextant.cache.unavailable", vec![]);
    };
    let Some(cache) = slot.get() else {
        return localized_text("sextant.cache.unavailable", vec![]);
    };
    let mut cache = cache.lock().unwrap();
    if name == "repack" {
        let Some((bottom, height)) = level.height(host) else {
            return localized_text("sextant.cache.unavailable", vec![]);
        };
        let work = Repack::new(host, level, center, distance, bottom, height);
        let count = work.columns.len();
        cache.repack = Some(work);
        return localized_text(
            "sextant.cache.repacking",
            vec![Text::literal(count.to_string())],
        );
    }
    let Some(store) = &mut cache.store else {
        return localized_text("sextant.cache.session", vec![]);
    };
    let result = if name == "saveall" {
        store.flush().map(|()| "sextant.cache.saved")
    } else {
        store.reload().map(|blocks| {
            cache.blocks = blocks.blocks;
            cache.seen = blocks.seen;
            "sextant.cache.reloaded"
        })
    };
    match result {
        Ok(key) => localized_text(key, vec![]),
        Err(err) => localized_text("sextant.cache.error", vec![Text::literal(err.to_string())]),
    }
}

pub(super) fn locations(
    host: &dyn Host,
    scope: Option<u128>,
    level: LevelRef,
    center: Position,
    wanted: &[&str],
) -> Vec<(Position, Arc<str>)> {
    if !wanted.iter().any(|id| tracked_key(id)) {
        return Vec::new();
    }
    let Some(slot) = current((scope, level)) else {
        return Vec::new();
    };
    let Some(cache) = slot.get() else {
        return Vec::new();
    };
    cache.lock().unwrap().matches(host, level, center, wanted)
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
    let Some(slot) = current((scope, level)) else {
        return FindReport::WorldUnavailable;
    };
    let Some(cache) = slot.get() else {
        return FindReport::WorldUnavailable;
    };
    let mut cache = cache.lock().unwrap();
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
        .map(|(position, block)| Landmark {
            position,
            block: block.to_string(),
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
