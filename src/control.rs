use serde::{Deserialize, Serialize};

use crate::planner::Position;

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
}
