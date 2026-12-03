//! Explore unseen columns in increasing Manhattan distance from a fixed origin.
use std::collections::{BTreeSet, BinaryHeap};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mod_api::LevelRef;

use crate::landmark_store::{Chunk, Coverage};
use crate::{Coordinates, Goal, NavigationSettings, Position};

// Minecraft's horizontal block bounds are [-30,000,000, 30,000,000).
const MIN: i32 = -1_875_000;
const MAX: i32 = 1_874_999;
const PER_TICK: usize = 1024;

#[derive(Debug, Default)]
pub(super) struct Filter {
    pub(super) chunks: BTreeSet<Chunk>,
    pub(super) invert: bool,
}

fn valid(chunk: Chunk) -> bool {
    chunk.into_iter().all(|axis| (MIN..=MAX).contains(&axis))
}

fn distance(a: Chunk, b: Chunk) -> u32 {
    a[0].abs_diff(b[0]) + a[1].abs_diff(b[1])
}

#[derive(Clone, Debug, Default)]
struct Search {
    ring: i32,
    edge: i32,
    after: Option<Chunk>,
    closest: Arc<BinaryHeap<(u32, u32, Chunk)>>,
}

// The four edges of the diamond have no duplicate corners.
fn on_ring(origin: Chunk, ring: i32, edge: i32) -> Chunk {
    if ring == 0 {
        return origin;
    }
    let i = edge % ring;
    let [dx, dz] = match edge / ring {
        0 => [-ring + i, -i],
        1 => [i, -ring + i],
        2 => [ring - i, i],
        _ => [-i, ring - i],
    };
    [origin[0] + dx, origin[1] + dz]
}

enum Choice {
    Pending,
    Found(Chunk),
    Done,
}

impl Search {
    fn consider(
        &mut self,
        chunk: Chunk,
        origin: Chunk,
        actor: Chunk,
        minimum: usize,
        seen: &mut dyn FnMut(Chunk) -> bool,
    ) {
        if valid(chunk) && !seen(chunk) {
            let rank = (distance(chunk, origin), distance(chunk, actor), chunk);
            if self.closest.len() < minimum {
                Arc::make_mut(&mut self.closest).push(rank);
            } else if self.closest.peek().is_some_and(|&farthest| rank < farthest) {
                *Arc::make_mut(&mut self.closest).peek_mut().unwrap() = rank;
            }
        }
    }

    fn choose(&mut self) -> Choice {
        if let Some(first) = self.closest.iter().map(|rank| rank.0).min() {
            self.ring = first as i32;
        }
        let choice = self
            .closest
            .iter()
            .min_by_key(|&&(origin, actor, c)| (actor, origin, c))
            .map_or(Choice::Done, |&(_, _, c)| Choice::Found(c));
        self.closest = Arc::default();
        choice
    }

    fn next(
        &mut self,
        origin: Chunk,
        actor: Chunk,
        filter: Option<&Filter>,
        minimum: usize,
        seen: &mut dyn FnMut(Chunk) -> bool,
    ) -> Choice {
        if let Some(only) = filter.filter(|f| f.invert) {
            let mut candidates = only
                .chunks
                .range((self.after.map_or(Unbounded, Excluded), Unbounded));
            for _ in 0..PER_TICK {
                let Some(&chunk) = candidates.next() else {
                    self.after = None;
                    return self.choose();
                };
                self.after = Some(chunk);
                self.consider(chunk, origin, actor, minimum, seen);
            }
            return Choice::Pending;
        }
        for _ in 0..PER_TICK {
            let chunk = on_ring(origin, self.ring, self.edge);
            if filter.is_none_or(|f| !f.chunks.contains(&chunk)) {
                self.consider(chunk, origin, actor, minimum, seen);
            }
            self.edge += 1;
            if self.edge == (4 * self.ring).max(1) {
                self.edge = 0;
                if self.closest.len() >= minimum {
                    return self.choose();
                }
                self.ring += 1;
                if self.ring > 2 * (MAX - MIN) {
                    return self.choose();
                }
            }
        }
        Choice::Pending
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Explorer {
    requested: Option<Chunk>,
    origin: Chunk,
    level: Option<LevelRef>,
    filter: Option<Arc<Filter>>,
    target: Option<Chunk>,
    approach_raw: bool,
    minimum: u32,
    search: Search,
    // Keep in-job progress when disk caching is disabled.
    visited: Arc<Coverage>,
    refused: Arc<BTreeSet<Chunk>>,
    retry_at: Option<Instant>,
}

pub(super) enum Directive {
    Wait,
    Walk(Goal),
    Finished,
}

impl Explorer {
    pub(super) fn new(origin: Option<[i32; 2]>) -> Self {
        Self {
            requested: origin.map(|p| p.map(|a| (a >> 4).clamp(MIN, MAX))),
            ..Self::default()
        }
    }

    /// Give each block job a starting direction. The frontier then expands to
    /// unsearched columns around that origin, trying another route when refused.
    pub(super) fn for_blocks(pos: Position) -> Self {
        use rand::seq::SliceRandom;

        let &[dx, dz] = [
            [0, 1],
            [1, 1],
            [1, 0],
            [1, -1],
            [0, -1],
            [-1, -1],
            [-1, 0],
            [-1, 1],
        ]
        .choose(&mut rand::thread_rng())
        .unwrap();
        Self::new(Some([
            pos.x.saturating_add(dx * 32),
            pos.z.saturating_add(dz * 32),
        ]))
    }

    pub(super) fn next_block_search(
        &mut self,
        level: LevelRef,
        pos: Position,
        settings: &NavigationSettings,
    ) -> Option<Goal> {
        let actor = [pos.x >> 4, pos.z >> 4];
        // A loaded or disk-cached column can still be outside the block scanner.
        // Remember the columns this particular job has actually searched.
        let result = self.update(level, pos, None, settings, &mut |c| c == actor);
        if !self.visited.contains(actor) {
            Arc::make_mut(&mut self.visited).insert(actor);
        }
        match result {
            Directive::Walk(goal) => Some(goal),
            Directive::Wait | Directive::Finished => None,
        }
    }

    pub(super) fn reset_targets(&mut self) {
        self.search = Search::default();
        self.target = None;
        self.refused = Arc::default();
        self.retry_at = None;
    }

    pub(super) fn refuse_target(&mut self) {
        if let Some(c) = self.target.take() {
            Arc::make_mut(&mut self.refused).insert(c);
            self.retry_at
                .get_or_insert_with(|| Instant::now() + Duration::from_secs(3));
            self.search = Search::default();
        }
    }

    pub(super) fn update(
        &mut self,
        level: LevelRef,
        pos: Position,
        filter: Option<Arc<Filter>>,
        settings: &NavigationSettings,
        observed: &mut dyn FnMut(Chunk) -> bool,
    ) -> Directive {
        let actor = [pos.x >> 4, pos.z >> 4];
        if self.level != Some(level) {
            self.level = Some(level);
            self.origin = self.requested.unwrap_or(actor.map(|a| a.clamp(MIN, MAX)));
            self.reset_targets();
            self.visited = Arc::default();
        }
        let same = match (&self.filter, &filter) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same || self.minimum != settings.explore_chunk_set_minimum_size {
            self.minimum = settings.explore_chunk_set_minimum_size;
            self.filter = filter;
            self.reset_targets();
        }
        if self.retry_at.is_some_and(|t| Instant::now() >= t) {
            self.refused = Arc::default();
            self.retry_at = None;
            self.search = Search::default();
        }
        let mut seen = |c| {
            if self.refused.contains(&c) || self.visited.contains(c) {
                return true;
            }
            if observed(c) {
                if !settings.chunk_caching {
                    Arc::make_mut(&mut self.visited).insert(c);
                }
                return true;
            }
            false
        };
        if self.target.is_none_or(&mut seen) {
            self.target = None;
            match self.search.next(
                self.origin,
                actor,
                self.filter.as_deref(),
                settings.explore_chunk_set_minimum_size as usize,
                &mut seen,
            ) {
                Choice::Pending => return Directive::Wait,
                Choice::Done if self.retry_at.is_some() => return Directive::Wait,
                Choice::Done => return Directive::Finished,
                Choice::Found(chunk) => {
                    self.target = Some(chunk);
                    self.approach_raw = false;
                }
            }
        }
        let target = self.target.expect("exploration has a target");
        let axis = |i: usize| {
            let direction = (target[i] - self.origin[i]).signum();
            let chunk = target[i]
                .saturating_add(direction.saturating_mul(settings.world_exploring_chunk_offset))
                .clamp(MIN, MAX);
            chunk * 16 + 8
        };
        let (mut x, mut z) = (axis(0), axis(1));
        self.approach_raw |= [x >> 4, z >> 4] == actor;
        if self.approach_raw {
            // A negative offset can land short of the unseen column. Finish the approach.
            x = target[0] * 16 + 8;
            z = target[1] * 16 + 8;
        }
        let coords = if settings.explore_maintain_y == -1 {
            Coordinates::Column { x, z }
        } else {
            Coordinates::PreferredColumn {
                x,
                z,
                preferred_y: settings.explore_maintain_y,
            }
        };
        Directive::Walk(coords.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_frontier_continues_beyond_one_tick_and_skips_filtered_chunks() {
        let mut search = Search::default();
        let filter = Filter {
            chunks: BTreeSet::from([[33, 0]]),
            invert: false,
        };
        let mut seen = |p| distance(p, [0, 0]) < 33;
        assert!(matches!(
            search.next([0, 0], [34, 0], Some(&filter), 1, &mut seen),
            Choice::Pending
        ));
        loop {
            match search.next([0, 0], [34, 0], Some(&filter), 1, &mut seen) {
                Choice::Found(c) => {
                    assert_eq!(c, [32, -1]);
                    break;
                }
                Choice::Pending => (),
                Choice::Done => panic!("missing frontier"),
            }
        }
    }
    #[test]
    fn larger_candidate_set_can_favor_a_frontier_closer_to_the_player() {
        let filter = Filter {
            chunks: BTreeSet::from([[-1, 0], [2, 0], [3, 0]]),
            invert: true,
        };
        for (minimum, expected) in [(1, [-1, 0]), (2, [2, 0])] {
            assert!(matches!(
                Search::default().next([0, 0], [4, 0], Some(&filter), minimum, &mut |_| false),
                Choice::Found(chunk) if chunk == expected
            ));
        }
    }

    #[test]
    fn finite_filter_exhaustion_never_generates_an_unlisted_goal() {
        let filter = Filter {
            chunks: BTreeSet::from([[-400, 70], [1000, 1000], [i32::MAX, i32::MIN]]),
            invert: true,
        };
        let mut search = Search::default();
        assert!(matches!(
            search.next([0, 0], [1000, 0], Some(&filter), 1, &mut |p| p
                == [-400, 70]),
            Choice::Found([1000, 1000])
        ));
        assert!(matches!(
            search.next([0, 0], [0, 0], Some(&filter), 1, &mut |_| true),
            Choice::Done
        ));
    }
}
