//! Route a mining job to matching drops. Actual pickup and counting stay with the game.
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mod_api::{EntityRef, Host, HostSide, ItemKey, ItemStack, LevelRef, PlayerRef};

use crate::{Goal, Position, block_position, mine_quantity::drop_items};

#[derive(Clone, Debug, Default)]
pub(crate) struct GroundItems {
    types: Option<Arc<DropTypes>>,
    target: Option<(EntityRef, Position)>,
    arrived: Option<Instant>,
    refused: Arc<HashMap<EntityRef, (Position, Instant)>>,
}

#[derive(Debug)]
struct DropTypes {
    primary: HashSet<ItemKey>,
    all: HashSet<ItemKey>,
}

fn distance(a: Position, b: Position) -> u64 {
    u64::from(a.x.abs_diff(b.x)) + u64::from(a.y.abs_diff(b.y)) + u64::from(a.z.abs_diff(b.z))
}

impl GroundItems {
    fn types(&mut self, host: &dyn Host, blocks: &str) -> &DropTypes {
        self.types.get_or_insert_with(|| {
            let mut blocks = blocks.split('\0');
            let primary = drop_items(host, blocks.next().unwrap_or_default());
            let mut all = primary.clone();
            for block in blocks {
                all.extend(drop_items(host, block));
            }
            Arc::new(DropTypes { primary, all })
        })
    }

    pub(crate) fn primary(&mut self, host: &dyn Host, blocks: &str) -> &HashSet<ItemKey> {
        &self.types(host, blocks).primary
    }

    pub(crate) fn pursuing(&self) -> bool {
        self.target.is_some()
    }

    pub(crate) fn cancel(&mut self) {
        self.target = None;
        self.arrived = None;
    }

    pub(crate) fn refuse(&mut self, goal: Goal) -> bool {
        if let Some((entity, pos)) = self.target
            && Goal::from(pos) == goal
        {
            Arc::make_mut(&mut self.refused).insert(entity, (pos, Instant::now()));
            self.cancel();
            return true;
        }
        false
    }

    pub(crate) fn nearest(
        &mut self,
        side: &HostSide<'_>,
        level: LevelRef,
        player: PlayerRef,
        current: Position,
        blocks: &str,
        ore: Option<Position>,
    ) -> Option<Position> {
        let (host, view): (&dyn Host, i32) = match side {
            HostSide::Client(host) => (&**host, host.graphics_options().render_distance),
            HostSide::Server(host) => (&**host, host.server_view_distance().unwrap_or(2)),
        };
        let now = Instant::now();
        if self
            .refused
            .values()
            .any(|(_, t)| now.duration_since(*t) >= Duration::from_secs(5))
        {
            Arc::make_mut(&mut self.refused)
                .retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(5));
        }
        self.types(host, blocks);
        let types = &self.types.as_ref()?.all;
        // Resolve names only when a client actually sees a dropped item. A fresh
        // scan uses the current language and resource pack.
        let mut names = None;
        let (bottom, height) = level.height(host)?;
        let [cx, cz] = [current.x, current.z].map(|n| f64::from(n.div_euclid(16)));
        let view = f64::from(view.max(0));
        let min = [(cx - view) * 16.0, f64::from(bottom), (cz - view) * 16.0];
        let max = [
            (cx + view + 1.0) * 16.0,
            f64::from(bottom) + f64::from(height),
            (cz + view + 1.0) * 16.0,
        ];
        let limit = ore.map_or(u64::MAX, |pos| distance(current, pos));
        let mut best = None;
        let _ = level.visit_entities_in(host, min, max, &mut |entity| {
            let matches = if matches!(side, HostSide::Server(_)) {
                host.item_entity(entity).is_some_and(|item| {
                    item.pickup_delay(host) != Some(32767)
                        && item.target(host).is_none_or(|owner| owner == player.uuid())
                        && item.with_stack(host, |s| types.contains(&s.item()) && s.count() > 0)
                            == Some(true)
                })
            } else {
                entity
                    .kind(host)
                    .and_then(|key| key.id(host))
                    .is_some_and(|id| id.as_str() == "minecraft:item")
                    && entity.name(host).is_some_and(|name| {
                        let names = names.get_or_insert_with(|| {
                            types
                                .iter()
                                .filter_map(|item| {
                                    let text = host.hover_name(&ItemStack::of(*item)).ok()?;
                                    Some(host.text_string(&text))
                                })
                                .collect::<HashSet<_>>()
                        });
                        names.contains(&name)
                    })
            };
            if matches && let Some(at) = entity.position(host) {
                let pos = block_position(at);
                let rank = (distance(current, pos), entity.id());
                if rank.0 <= limit
                    && self
                        .refused
                        .get(&entity)
                        .is_none_or(|(blocked, _)| *blocked != pos)
                    && best.is_none_or(|(old, _, _)| rank < old)
                {
                    best = Some((rank, entity, pos));
                }
            }
            ControlFlow::Continue(())
        });
        let next = best.map(|(_, entity, pos)| (entity, pos));
        if next != self.target {
            self.arrived = None;
        }
        self.target = next;
        let (_, pos) = next?;
        if current == pos {
            if self.arrived.get_or_insert(now).elapsed() >= Duration::from_secs(2) {
                self.refuse(pos.into());
                return None;
            }
        } else {
            self.arrived = None;
        }
        Some(pos)
    }
}
