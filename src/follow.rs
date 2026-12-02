use std::ops::ControlFlow;

use mod_api::{EntityRef, Host, HostSide, LevelRef, PlayerRef};

use crate::control::parse_player_id;

thread_local! {
    static LISTENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TICKED_PLAYERS: std::cell::RefCell<Vec<EntityRef>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn listen(active: bool) {
    if LISTENING.replace(active) && !active {
        TICKED_PLAYERS.with_borrow_mut(Vec::clear);
    }
}

pub(crate) fn listening() -> bool {
    LISTENING.get()
}

pub(crate) fn observe(client: &dyn mod_api::ClientHost, ids: &[u32], kinds: &[&str]) {
    if listening() {
        TICKED_PLAYERS.with_borrow_mut(|handles| {
            for (&id, &kind) in ids.iter().zip(kinds) {
                if kind == "minecraft:player" {
                    if let Some(entity) = client.entity(id) {
                        handles.push(entity);
                    }
                }
            }
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Selector {
    Entities(Vec<String>),
    Players { names: Vec<String>, ids: Vec<u128> },
}

impl Selector {
    pub(crate) fn parse(args: &[String]) -> Option<Self> {
        let (first, rest) = args.split_first()?;
        match first.as_str() {
            "entities" if rest.is_empty() => Some(Self::Entities(Vec::new())),
            "entity" if !rest.is_empty() => Some(Self::Entities(
                rest.iter()
                    .map(|id| {
                        id.strip_prefix("minecraft:")
                            .unwrap_or(id)
                            .to_ascii_lowercase()
                    })
                    .collect(),
            )),
            "players" if rest.is_empty() => Some(Self::Players {
                names: Vec::new(),
                ids: Vec::new(),
            }),
            "player" if !rest.is_empty() => Some(Self::players(rest)),
            "players" | "entities" | "entity" | "player" => None,
            _ if rest.is_empty() => Some(Self::players(args)),
            _ => None,
        }
    }

    fn players(args: &[String]) -> Self {
        let mut names = Vec::new();
        let mut ids = Vec::new();
        for arg in args {
            if let Some(id) = parse_player_id(arg) {
                ids.push(id);
            } else {
                names.push(arg.clone());
            }
        }
        Self::Players { names, ids }
    }

    pub(crate) fn nearest(
        &self,
        side: &HostSide<'_>,
        level: LevelRef,
        actor: PlayerRef,
        current: [f64; 3],
        max_distance: u32,
    ) -> Option<[f64; 3]> {
        let host: &dyn Host = match side {
            HostSide::Client(client) => &**client,
            HostSide::Server(server) => &**server,
        };
        let mut best = None;
        let mut consider = |entity: EntityRef| {
            if entity == actor.entity() {
                return;
            }
            if let Some(pos) = entity.position(host) {
                choose_nearest(&mut best, current, pos, entity.id(), max_distance);
            }
        };
        match (self, side) {
            (Self::Players { names, ids }, HostSide::Server(_)) => {
                let _ = level.visit_online_players(host, &mut |player| {
                    if (names.is_empty() && ids.is_empty())
                        || ids.contains(&player.uuid())
                        || player
                            .name(host)
                            .is_some_and(|name| names.iter().any(|n| n.eq_ignore_ascii_case(&name)))
                    {
                        consider(player.entity());
                    }
                    ControlFlow::Continue(())
                });
            }
            (Self::Players { names, ids }, HostSide::Client(client)) => {
                let profiles = if ids.is_empty() {
                    None
                } else {
                    client.client_session().client_tab_list()
                };
                TICKED_PLAYERS.with_borrow_mut(|players| {
                    for entity in players.drain(..) {
                        if (names.is_empty() && ids.is_empty())
                            || entity.name(host).is_some_and(|name| {
                                names.iter().any(|n| n.eq_ignore_ascii_case(&name))
                                    || profiles.as_ref().is_some_and(|tab| {
                                        tab.entries
                                            .iter()
                                            .any(|p| p.name == name && ids.contains(&p.uuid))
                                    })
                            })
                        {
                            consider(entity);
                        }
                    }
                });
            }
            (Self::Entities(types), side) => {
                let mut visit = |entity: EntityRef| {
                    if types.is_empty()
                        || entity
                            .kind(host)
                            .and_then(|k| k.id(host))
                            .is_some_and(|kind| {
                                let id = kind.as_str();
                                types
                                    .iter()
                                    .any(|ty| ty == id.strip_prefix("minecraft:").unwrap_or(id))
                            })
                    {
                        consider(entity);
                    }
                    ControlFlow::Continue(())
                };
                match side {
                    HostSide::Server(_) => {
                        let _ = level.visit_all_entities(host, &mut visit);
                    }
                    HostSide::Client(_) => {
                        // Sunrise visits occupied sections. Keep the SDK's expanded
                        // query bounds within signed block coordinates even for unlimited range.
                        let radius = if max_distance == 0 {
                            f64::from(u32::MAX)
                        } else {
                            f64::from(max_distance)
                        };
                        let min = current.map(|c| (c - radius).max(f64::from(i32::MIN) + 16.0));
                        let max = current.map(|c| (c + radius).min(f64::from(i32::MAX) - 16.0));
                        let _ = level.visit_entities_in(host, min, max, &mut visit);
                        TICKED_PLAYERS.with_borrow_mut(|players| {
                            if types.is_empty() || types.iter().any(|ty| ty == "player") {
                                players.drain(..).for_each(consider);
                            } else {
                                players.clear();
                            }
                        });
                    }
                }
            }
        }
        best.map(|(_, _, pos)| pos)
    }
}

fn choose_nearest(
    best: &mut Option<(f64, u32, [f64; 3])>,
    current: [f64; 3],
    pos: [f64; 3],
    id: u32,
    limit: u32,
) {
    let distance = (pos[0] - current[0]).powi(2)
        + (pos[1] - current[1]).powi(2)
        + (pos[2] - current[2]).powi(2);
    if distance.is_finite()
        && (limit == 0 || distance <= f64::from(limit).powi(2))
        && best.is_none_or(|(old, old_id, _)| (distance, id) < (old, old_id))
    {
        *best = Some((distance, id, pos));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_loaded_target_respects_range_and_breaks_ties_by_entity_id() {
        let origin = [0.0; 3];
        let mut nearest = None;
        choose_nearest(&mut nearest, origin, [100.0, 0.0, 0.0], 1, 99);
        assert!(nearest.is_none());
        choose_nearest(&mut nearest, origin, [100.0, 0.0, 0.0], 1, 0);
        assert_eq!(nearest.unwrap().1, 1);
        choose_nearest(&mut nearest, origin, [0.0, 3.0, 4.0], 7, 5);
        choose_nearest(&mut nearest, origin, [0.0, -3.0, 4.0], 3, 5);
        assert_eq!(nearest.unwrap(), (25.0, 3, [0.0, -3.0, 4.0]));
    }

    #[test]
    fn player_selectors_accept_profile_names_and_uuid_spellings_together() {
        let args = [
            "player",
            "Alex",
            "00000000-0000-0000-0000-0000000000aa",
            "42",
        ]
        .map(String::from);
        assert_eq!(
            Selector::parse(&args),
            Some(Selector::Players {
                names: vec!["Alex".to_owned()],
                ids: vec![170, 42]
            })
        );
        assert_eq!(Selector::parse(&["entity".into()]), None);
    }
}
