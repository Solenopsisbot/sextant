use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::planner::Position;
use crate::settings::NavigationSettings;

/// Transport-neutral commands shared by the HTTP and WebSocket adapters.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RequestKind {
    Status,
    Stop,
    Go { target: Position },
    Command { name: String, args: Vec<String> },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ControlRequest {
    pub request_id: String,
    #[serde(flatten)]
    pub kind: RequestKind,
}

#[derive(Debug, Default)]
pub struct ControlHub {
    queue: Mutex<VecDeque<ControlRequest>>,
    next_id: AtomicU64,
    state: Mutex<AgentState>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentState {
    pub position: Option<Position>,
    pub active: bool,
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
        let request_id = request_id.into();
        self.queue
            .lock()
            .expect("Sextant control queue poisoned")
            .push_back(ControlRequest {
                request_id: request_id.clone(),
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

    pub fn update_state(&self, state: AgentState) {
        *self.state.lock().expect("Sextant state poisoned") = state;
    }

    pub fn state(&self, request_id: impl Into<String>) -> ControlResponse {
        let state = self.state.lock().expect("Sextant state poisoned").clone();
        ControlResponse::State {
            request_id: request_id.into(),
            position: state.position,
            active: state.active,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ControlResponse {
    Accepted {
        request_id: String,
    },
    State {
        request_id: String,
        position: Option<Position>,
        active: bool,
    },
    Settings {
        request_id: String,
        settings: NavigationSettings,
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
    fn requests_round_trip_as_json() {
        let request = ControlRequest {
            request_id: "r-1".to_owned(),
            kind: RequestKind::Go {
                target: Position {
                    x: 10,
                    y: 64,
                    z: -4,
                },
            },
        };
        let encoded = serde_json::to_string(&request).unwrap();
        let decoded: ControlRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, request);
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
        });
        assert_eq!(
            hub.state("state-1"),
            ControlResponse::State {
                request_id: "state-1".to_owned(),
                position: Some(Position { x: 1, y: 2, z: 3 }),
                active: true,
            }
        );
    }
}
