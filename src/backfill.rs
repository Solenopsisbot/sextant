//! Restore excavated cells after the player has passed through them.
use crate::{NavigationSettings, Position, block_id_at, bridge, building, observation};
use mod_api::{BlockState, Host, LevelRef, PlayerRef};
use std::ops::ControlFlow;

#[derive(Default)]
pub(crate) struct Backfill {
    level: Option<LevelRef>,
    holes: Vec<Hole>,
}

struct Hole {
    position: Position,
    entered: bool,
    attempts: u8,
}

impl Backfill {
    pub(crate) fn record(&mut self, level: LevelRef, position: Position) {
        if self.level != Some(level) {
            self.holes.clear();
            self.level = Some(level);
        }
        if !self.holes.iter().any(|h| h.position == position) {
            self.holes.push(Hole {
                position,
                entered: false,
                attempts: 0,
            });
        }
    }

    pub(crate) fn next(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        player: PlayerRef,
        settings: &NavigationSettings,
        route: &[Position],
        client: bool,
    ) -> Option<(Position, BlockState)> {
        if self.level != Some(level) || !settings.backfill || !settings.allow_place {
            self.holes.clear();
        }
        if self.holes.is_empty() {
            return None;
        }
        let eye = player.entity().eye_position(host)?;
        let [min, max] = player.entity().bounding_box(host)?;
        let tunnel_direction = match &*crate::active_task().borrow() {
            Some(crate::ActiveTask::Tunnel { direction, .. }) => *direction,
            _ => None,
        };
        let mut ready = None;
        self.holes.retain_mut(|hole| {
            let p = hole.position;
            let cell = [p.x, p.y, p.z].map(f64::from);
            if (0..3).any(|i| (cell[i] + 0.5 - eye[i]).abs() > 6.0) {
                return false;
            }
            if !block_id_at(host, level, p).is_some_and(observation::is_air_id) {
                return !hole.entered;
            }
            if (0..3).all(|i| max[i] > cell[i] && min[i] < cell[i] + 1.0) {
                hole.entered = true;
            } else if hole.entered
                && ready.is_none()
                // A wide tunnel revisits the same slice for each row.
                && tunnel_direction.is_none_or(|[dx, _, dz]| {
                    (eye[0] - cell[0] - 0.5) * f64::from(dx)
                        + (eye[2] - cell[2] - 0.5) * f64::from(dz) > 0.8
                })
                && !route.iter().any(|at| {
                    at.x == p.x && at.z == p.z && (at.y == p.y || at.y.checked_add(1) == Some(p.y))
                })
            {
                if hole.attempts >= 20 {
                    return false;
                }
                hole.attempts += 1;
                ready = Some(p);
            }
            true
        });
        let target = ready?;
        let state = bridge::supply_state(host, player, settings)?;
        if !client {
            let lower = [target.x, target.y, target.z].map(f64::from);
            let empty =
                level.visit_entities_in(host, lower, lower.map(|n| n + 1.0), &mut |entity| {
                    if entity.kind(host).and_then(|k| k.id(host)).is_some_and(|k| {
                        matches!(k.as_str(), "minecraft:item" | "minecraft:experience_orb")
                    }) {
                        ControlFlow::Continue(())
                    } else {
                        ControlFlow::Break(())
                    }
                });
            if !matches!(empty, Ok(ControlFlow::Continue(())))
                || player.may_build(host) != Some(true)
                || !building::can_reach_support(host, level, eye, target, state, settings)
            {
                return None;
            }
        }
        Some((target, state))
    }
}
