use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::planner::{Goal, Position};
use crate::settings::NavigationSettings;

/// Transport-neutral commands shared by the HTTP and WebSocket adapters.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RequestKind {
    Status,
    Stop,
    Go { target: Goal },
    Command { name: String, args: Vec<String> },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ControlRequest {
    pub request_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_player"
    )]
    pub player: Option<u128>,
    #[serde(flatten)]
    pub kind: RequestKind,
}

fn deserialize_player<'de, D>(deserializer: D) -> Result<Option<u128>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None => Ok(None),
        Some(serde_json::Value::Number(value)) => value
            .to_string()
            .parse::<u128>()
            .map(Some)
            .map_err(|_| serde::de::Error::custom("invalid player id")),
        Some(serde_json::Value::String(value)) => parse_player_id(&value)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("invalid player id")),
        Some(_) => Err(serde::de::Error::custom("invalid player id")),
    }
}

pub fn parse_player_id(value: &str) -> Option<u128> {
    let value = value.trim();
    value.parse::<u128>().ok().or_else(|| {
        let compact = value
            .strip_prefix('{')
            .and_then(|value| value.strip_suffix('}'))
            .unwrap_or(value)
            .replace('-', "");
        (compact.len() == 32)
            .then(|| u128::from_str_radix(&compact, 16).ok())
            .flatten()
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Landmark {
    pub block: String,
    pub position: Position,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FindReport {
    Matches {
        dimension: Option<String>,
        page: usize,
        pages: usize,
        total: usize,
        locations: Vec<Landmark>,
    },
    InvalidArguments,
    Disabled,
    WorldUnavailable,
    InvalidPage {
        pages: usize,
    },
}

type FindHistory = VecDeque<(String, FindReport)>;
const FIND_HISTORY_LIMIT: usize = 32;

#[derive(Debug, Default)]
pub struct ControlHub {
    queue: Mutex<VecDeque<ControlRequest>>,
    next_id: AtomicU64,
    find_history: Mutex<HashMap<Option<u128>, FindHistory>>,
    states: Mutex<HashMap<Option<u128>, AgentState>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentState {
    pub position: Option<Position>,
    pub active: bool,
    pub goal: Option<Goal>,
    pub pathing: bool,
    pub remaining: Option<usize>,
    pub eta: Option<crate::RouteEta>,
    pub task: Option<String>,
    pub paused: bool,
}

impl ControlHub {
    pub fn submit(&self, kind: RequestKind) -> ControlResponse {
        let request_id = format!("api-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        self.submit_with_id(request_id, kind)
    }

    pub fn submit_with_id(
        &self,
        request_id: impl Into<String>,
        kind: RequestKind,
    ) -> ControlResponse {
        self.submit_for_player(request_id, None, kind)
    }

    pub fn submit_for_player(
        &self,
        request_id: impl Into<String>,
        player: Option<u128>,
        kind: RequestKind,
    ) -> ControlResponse {
        let request_id = request_id.into();
        self.queue
            .lock()
            .expect("Sextant control queue poisoned")
            .push_back(ControlRequest {
                request_id: request_id.clone(),
                player,
                kind,
            });
        ControlResponse::Accepted { request_id }
    }

    pub fn take(&self) -> Option<ControlRequest> {
        self.queue
            .lock()
            .expect("Sextant control queue poisoned")
            .pop_front()
    }

    pub fn take_for_player(&self, player: u128) -> Option<ControlRequest> {
        let mut queue = self.queue.lock().expect("Sextant control queue poisoned");
        let index = queue
            .iter()
            .position(|request| request.player == Some(player))?;
        queue.remove(index)
    }

    pub fn take_client(&self) -> Option<ControlRequest> {
        let mut queue = self.queue.lock().expect("Sextant control queue poisoned");
        let index = queue.iter().position(|request| request.player.is_none())?;
        queue.remove(index)
    }

    pub(crate) fn record_find(&self, scope: Option<u128>, id: String, report: FindReport) {
        let mut history = self.find_history.lock().unwrap();
        let results = history.entry(scope).or_default();
        results.retain(|(key, _)| *key != id);
        if results.len() == FIND_HISTORY_LIMIT {
            results.pop_front();
        }
        results.push_back((id, report));
    }

    pub(crate) fn forget_find_results(&self, scope: Option<u128>) {
        self.find_history.lock().unwrap().remove(&scope);
    }

    pub(crate) fn find_result(
        &self,
        scope: Option<u128>,
        request_id: String,
        command_id: &str,
    ) -> ControlResponse {
        let history = self.find_history.lock().unwrap();
        match history
            .get(&scope)
            .and_then(|results| results.iter().find(|(key, _)| key == command_id))
        {
            Some((id, report)) => ControlResponse::FindResult {
                request_id,
                command_id: id.clone(),
                report: report.clone(),
            },
            None => ControlResponse::Rejected {
                request_id,
                code: "find_result_unavailable".into(),
            },
        }
    }

    pub fn update_state(&self, state: AgentState) {
        self.states
            .lock()
            .expect("Sextant state poisoned")
            .insert(None, state);
    }

    pub fn update_state_for_player(&self, player: u128, state: AgentState) {
        self.states
            .lock()
            .expect("Sextant state poisoned")
            .insert(Some(player), state);
    }

    pub fn state(&self, request_id: impl Into<String>) -> ControlResponse {
        self.state_for_player(request_id, None)
    }

    pub fn state_for_player(
        &self,
        request_id: impl Into<String>,
        player: Option<u128>,
    ) -> ControlResponse {
        let state = self
            .states
            .lock()
            .expect("Sextant state poisoned")
            .get(&player)
            .cloned()
            .unwrap_or_default();
        ControlResponse::State {
            request_id: request_id.into(),
            player,
            position: state.position,
            active: state.active,
            goal: state.goal,
            pathing: state.pathing,
            remaining: state.remaining,
            eta: state.eta,
            task: state.task,
            paused: state.paused,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ControlResponse {
    FindResult {
        request_id: String,
        command_id: String,
        #[serde(flatten)]
        report: FindReport,
    },
    Accepted {
        request_id: String,
    },
    State {
        request_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        player: Option<u128>,
        position: Option<Position>,
        active: bool,
        goal: Option<Goal>,
        pathing: bool,
        remaining: Option<usize>,
        eta: Option<crate::RouteEta>,
        task: Option<String>,
        paused: bool,
    },
    Settings {
        request_id: String,
        settings: Box<NavigationSettings>,
    },
    Rejected {
        request_id: String,
        code: String,
    },
}

pub fn authorize(configured_key: Option<&str>, presented_key: Option<&str>) -> bool {
    match (configured_key, presented_key) {
        (None, _) => true,
        (Some(expected), Some(actual)) => {
            constant_time_equal(expected.as_bytes(), actual.as_bytes())
        }
        (Some(_), None) => false,
    }
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= u8::from(
            left.get(index).copied().unwrap_or_default()
                != right.get(index).copied().unwrap_or_default(),
        ) as usize;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverted_goal_keeps_its_original_axes_over_the_wire() {
        for origin in [
            serde_json::json!({"axis_height":120}),
            serde_json::json!({"x":9,"z":3}),
            serde_json::json!({"y":64}),
            serde_json::json!({"x":9,"y":64,"z":3}),
        ] {
            let goal: Goal = serde_json::from_value(origin.clone()).unwrap();
            let request = serde_json::json!({"type":"go", "target":{"away_from":origin}});
            let decoded: RequestKind = serde_json::from_value(request.clone()).unwrap();
            assert_eq!(
                decoded,
                RequestKind::Go {
                    target: goal.inverted()
                }
            );
            assert_eq!(serde_json::to_value(decoded).unwrap(), request);
        }
    }

    #[test]
    fn go_preserves_the_constrained_axes_over_json() {
        for coords in [
            serde_json::json!({"axis_height":80}),
            serde_json::json!({"x":5,"z":-7}),
            serde_json::json!({"y":71}),
            serde_json::json!({"x":5,"y":71,"z":-7}),
        ] {
            let request = serde_json::json!({"type":"go", "target": coords});
            let decoded: RequestKind = serde_json::from_value(request.clone()).unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap(), request);
        }
        for invalid in [
            serde_json::json!({"x":5}),
            serde_json::json!({"x":5,"y":71}),
        ] {
            assert!(
                serde_json::from_value::<RequestKind>(
                    serde_json::json!({"type":"go","target":invalid})
                )
                .is_err()
            );
        }
    }

    #[test]
    fn requests_round_trip_as_json() {
        let request = ControlRequest {
            request_id: "r-1".to_owned(),
            player: None,
            kind: RequestKind::Go {
                target: Position {
                    x: 10,
                    y: 64,
                    z: -4,
                }
                .into(),
            },
        };
        let encoded = serde_json::to_string(&request).unwrap();
        let decoded: ControlRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn player_ids_accept_decimal_and_uuid_wire_forms() {
        let decimal: ControlRequest =
            serde_json::from_str(r#"{"request_id":"decimal","player":42,"type":"status"}"#)
                .unwrap();
        assert_eq!(decimal.player, Some(42));

        let uuid: ControlRequest = serde_json::from_str(
            r#"{"request_id":"uuid","player":"00000000-0000-0000-0000-00000000002a","type":"status"}"#,
        )
        .unwrap();
        assert_eq!(uuid.player, Some(42));
        assert_eq!(
            parse_player_id("{00000000-0000-0000-0000-00000000002a}"),
            Some(42)
        );
        assert_eq!(parse_player_id("not-a-player"), None);
    }

    #[test]
    fn configured_keys_are_required_and_compared_without_short_circuiting() {
        assert!(authorize(None, None));
        assert!(!authorize(Some("secret"), None));
        assert!(authorize(Some("secret"), Some("secret")));
        assert!(!authorize(Some("secret"), Some("secreT")));
        assert!(!authorize(Some("secret"), Some("secret-longer")));
    }

    #[test]
    fn hub_queues_requests_and_reports_state() {
        let hub = ControlHub::default();
        assert_eq!(
            hub.submit(RequestKind::Stop),
            ControlResponse::Accepted {
                request_id: "api-0".to_owned()
            }
        );
        assert_eq!(hub.take().unwrap().kind, RequestKind::Stop);
        hub.update_state(AgentState {
            position: Some(Position { x: 1, y: 2, z: 3 }),
            active: true,
            goal: None,
            pathing: false,
            remaining: None,
            eta: None,
            task: None,
            paused: false,
        });
        assert_eq!(
            hub.state("state-1"),
            ControlResponse::State {
                request_id: "state-1".to_owned(),
                player: None,
                position: Some(Position { x: 1, y: 2, z: 3 }),
                active: true,
                goal: None,
                pathing: false,
                remaining: None,
                eta: None,
                task: None,
                paused: false,
            }
        );
    }

    #[test]
    fn state_snapshots_are_isolated_by_player() {
        let hub = ControlHub::default();
        hub.update_state_for_player(
            11,
            AgentState {
                position: Some(Position { x: 1, y: 2, z: 3 }),
                active: true,
                goal: None,
                pathing: false,
                remaining: None,
                eta: None,
                task: None,
                paused: false,
            },
        );
        hub.update_state_for_player(
            22,
            AgentState {
                position: Some(Position { x: 7, y: 8, z: 9 }),
                active: false,
                goal: Some(Position { x: 8, y: 9, z: 10 }.into()),
                pathing: true,
                remaining: Some(4),
                eta: Some(crate::RouteEta {
                    segment_ticks: 16,
                    goal_ticks: Some(94),
                }),
                task: Some("follow".to_owned()),
                paused: true,
            },
        );
        assert_eq!(
            hub.state_for_player("p1", Some(11)),
            ControlResponse::State {
                request_id: "p1".to_owned(),
                player: Some(11),
                position: Some(Position { x: 1, y: 2, z: 3 }),
                active: true,
                goal: None,
                pathing: false,
                remaining: None,
                eta: None,
                task: None,
                paused: false,
            }
        );
        assert_eq!(
            hub.state_for_player("p2", Some(22)),
            ControlResponse::State {
                request_id: "p2".to_owned(),
                player: Some(22),
                position: Some(Position { x: 7, y: 8, z: 9 }),
                active: false,
                goal: Some(Position { x: 8, y: 9, z: 10 }.into()),
                pathing: true,
                remaining: Some(4),
                eta: Some(crate::RouteEta {
                    segment_ticks: 16,
                    goal_ticks: Some(94)
                }),
                task: Some("follow".to_owned()),
                paused: true,
            }
        );
    }

    #[test]
    fn targeted_requests_wait_for_their_player() {
        let hub = ControlHub::default();
        hub.submit_for_player("p1", Some(11), RequestKind::Stop);
        hub.submit_for_player("any", None, RequestKind::Status);
        assert!(hub.take_for_player(22).is_none());
        assert_eq!(hub.take_client().unwrap().request_id, "any");
        assert!(hub.take_for_player(22).is_none());
        assert_eq!(hub.take_for_player(11).unwrap().request_id, "p1");
    }
}
