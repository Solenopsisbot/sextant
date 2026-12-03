use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha1::{Digest, Sha1};

use crate::config::SextantConfig;
use crate::control::{
    ControlHub, ControlRequest, ControlResponse, RequestKind, authorize, parse_player_id,
};

const WEBSOCKET_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

#[derive(Debug)]
pub enum ServerError {
    Disabled,
    InvalidConfig(crate::config::ConfigError),
    Bind(io::Error),
}

pub struct ControlServer {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl ControlServer {
    pub fn start(config: SextantConfig, hub: Arc<ControlHub>) -> Result<Self, ServerError> {
        config.validate().map_err(ServerError::InvalidConfig)?;
        if !config.api_enabled {
            return Err(ServerError::Disabled);
        }
        let listener = TcpListener::bind((config.api_host.as_str(), config.api_port))
            .map_err(ServerError::Bind)?;
        listener.set_nonblocking(true).map_err(ServerError::Bind)?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("sextant-api".to_owned())
            .spawn(move || serve(listener, config, hub, thread_stop))
            .map_err(ServerError::Bind)?;
        Ok(Self {
            stop,
            join: Some(join),
        })
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn serve(
    listener: TcpListener,
    config: SextantConfig,
    hub: Arc<ControlHub>,
    stop: Arc<AtomicBool>,
) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let client_config = config.clone();
                let client_hub = Arc::clone(&hub);
                let client_stop = Arc::clone(&stop);
                let _ = thread::Builder::new()
                    .name("sextant-api-client".to_owned())
                    .spawn(move || {
                        handle_connection(stream, client_config, client_hub, client_stop)
                    });
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    config: SextantConfig,
    hub: Arc<ControlHub>,
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(request) = read_request(&mut stream) else {
        return;
    };
    if !authorize(
        config.api_key.as_deref(),
        request
            .headers
            .get("authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
            .or_else(|| request.headers.get("x-sextant-key").map(String::as_str)),
    ) {
        let _ = write_json(&mut stream, 401, r#"{"error":"unauthorized"}"#);
        return;
    }
    if request.path == "/ws"
        && config.websocket_enabled
        && request
            .headers
            .get("upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        let _ = websocket(stream, request, hub, stop);
        return;
    }
    if !config.http_enabled {
        let _ = write_json(&mut stream, 404, r#"{"error":"http_disabled"}"#);
        return;
    }
    let (status, body) = route_http(&request, &hub);
    let _ = write_json(&mut stream, status, &body);
}

fn route_http(request: &HttpRequest, hub: &ControlHub) -> (u16, String) {
    let (path, query) = request
        .path
        .split_once('?')
        .map_or((request.path.as_str(), ""), |(path, query)| (path, query));
    match (request.method.as_str(), path) {
        ("GET", "/health") => (200, r#"{"ok":true}"#.to_owned()),
        ("GET", "/state") => {
            let player = query_player(query);
            json_response(&hub.state_for_player("http-state", player))
        }
        ("GET", "/settings") => json_response(&ControlResponse::Settings {
            request_id: "http-settings".to_owned(),
            settings: Box::new(crate::navigation_settings()),
        }),
        ("POST", "/settings") => {
            match serde_json::from_slice::<crate::NavigationSettings>(&request.body) {
                Ok(settings) => {
                    if settings.validate().is_err() {
                        return (400, r#"{"error":"invalid_settings"}"#.to_owned());
                    }
                    if let Err(err) = crate::replace_navigation_settings(settings.clone()) {
                        crate::settings_file::report(&err);
                        return (500, r#"{"error":"settings_save_failed"}"#.to_owned());
                    }
                    json_response(&ControlResponse::Settings {
                        request_id: "http-settings".to_owned(),
                        settings: Box::new(settings),
                    })
                }
                Err(_) => (400, r#"{"error":"invalid_settings"}"#.to_owned()),
            }
        }
        ("GET", "/commands") => match serde_json::to_string(crate::commands::command_catalog()) {
            Ok(body) => (200, body),
            Err(_) => (500, r#"{"error":"serialization"}"#.to_owned()),
        },
        ("POST", "/command") => match serde_json::from_slice::<ControlRequest>(&request.body) {
            Ok(request) => json_response(&handle_control_request(hub, request)),
            Err(_) => (400, r#"{"error":"invalid_request"}"#.to_owned()),
        },
        _ => (404, r#"{"error":"not_found"}"#.to_owned()),
    }
}

fn handle_control_request(hub: &ControlHub, request: ControlRequest) -> ControlResponse {
    let player = request.player;
    let request_id = request.request_id;
    match request.kind {
        RequestKind::Status => hub.state_for_player(request_id, player),
        RequestKind::Command { name, args } if name == "find_result" => match args.as_slice() {
            [command_id] => hub.find_result(player, request_id, command_id),
            _ => ControlResponse::Rejected {
                request_id,
                code: "invalid_request".into(),
            },
        },
        RequestKind::Command { ref name, ref args } if name == "get" && args.len() == 1 => {
            ControlResponse::Settings {
                request_id,
                settings: Box::new(crate::navigation_settings()),
            }
        }
        kind => hub.submit_for_player(request_id, player, kind),
    }
}

fn query_player(query: &str) -> Option<u128> {
    query.split('&').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name == "player").then(|| parse_player_id(value)).flatten()
    })
}

fn json_response(response: &ControlResponse) -> (u16, String) {
    match serde_json::to_string(response) {
        Ok(body) => (200, body),
        Err(_) => (500, r#"{"error":"serialization"}"#.to_owned()),
    }
}

fn write_json(stream: &mut TcpStream, status: u16, body: &str) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Internal Server Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> io::Result<HttpRequest> {
    let mut bytes = Vec::new();
    let header_end = loop {
        let mut chunk = [0_u8; 1024];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "request ended before headers",
            ));
        }
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        if bytes.len() > 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request headers too large",
            ));
        }
    };
    let header_text = std::str::from_utf8(&bytes[..header_end - 4])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "request headers are not utf8"))?;
    let mut lines = header_text.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split_whitespace();
    let method = request_line.next().unwrap_or_default().to_owned();
    let path = request_line.next().unwrap_or_default().to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = bytes[header_end..].to_vec();
    while body.len() < length {
        let mut chunk = [0_u8; 1024];
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "request body ended early",
            ));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn websocket(
    mut stream: TcpStream,
    request: HttpRequest,
    hub: Arc<ControlHub>,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    stream.set_read_timeout(None)?;
    let key = request
        .headers
        .get("sec-websocket-key")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing websocket key"))?;
    let mut digest = Sha1::new();
    digest.update(key.as_bytes());
    digest.update(WEBSOCKET_GUID.as_bytes());
    let accept = STANDARD.encode(digest.finalize());
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    )?;
    stream.flush()?;
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let Some((opcode, payload)) = read_frame(&mut stream)? else {
            return Ok(());
        };
        match opcode {
            0x1 => {
                let response = match serde_json::from_slice::<ControlRequest>(&payload) {
                    Ok(request) => handle_control_request(&hub, request),
                    Err(_) => ControlResponse::Rejected {
                        request_id: "websocket".to_owned(),
                        code: "invalid_request".to_owned(),
                    },
                };
                let body = serde_json::to_vec(&response).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "response serialization")
                })?;
                write_frame(&mut stream, 0x1, &body)?;
            }
            0x8 => {
                write_frame(&mut stream, 0x8, &[])?;
                return Ok(());
            }
            0x9 => write_frame(&mut stream, 0xA, &payload)?,
            _ => {}
        }
    }
}

fn read_frame(stream: &mut TcpStream) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0_u8; 2];
    match stream.read_exact(&mut header) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let opcode = header[0] & 0x0F;
    let masked = header[1] & 0x80 != 0;
    let mut length = u64::from(header[1] & 0x7F);
    if length == 126 {
        let mut bytes = [0_u8; 2];
        stream.read_exact(&mut bytes)?;
        length = u64::from(u16::from_be_bytes(bytes));
    } else if length == 127 {
        let mut bytes = [0_u8; 8];
        stream.read_exact(&mut bytes)?;
        length = u64::from_be_bytes(bytes);
    }
    if length > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "websocket frame too large",
        ));
    }
    let mut mask = [0_u8; 4];
    if masked {
        stream.read_exact(&mut mask)?;
    }
    let mut payload = vec![0_u8; length as usize];
    stream.read_exact(&mut payload)?;
    if masked {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
    }
    Ok(Some((opcode, payload)))
}

fn write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut header = vec![0x80 | (opcode & 0x0F)];
    match payload.len() {
        0..=125 => header.push(payload.len() as u8),
        126..=65535 => {
            header.push(126);
            header.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        _ => {
            header.push(127);
            header.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    stream.write_all(&header)?;
    stream.write_all(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_completed_find_by_request_and_player_on_either_transport() {
        use crate::control::{FindReport, Landmark};
        let hub = ControlHub::default();
        let report = FindReport::Matches {
            dimension: Some("minecraft:overworld".into()),
            page: 1,
            pages: 1,
            total: 1,
            locations: vec![Landmark {
                block: "minecraft:chest".into(),
                position: crate::Position { x: 7, y: 64, z: -2 },
            }],
        };
        hub.record_find(Some(9), "chests".into(), report);
        hub.record_find(None, "chests".into(), FindReport::Disabled);
        let query = |player| ControlRequest {
            request_id: "lookup".into(),
            player,
            kind: RequestKind::Command {
                name: "find_result".into(),
                args: vec!["chests".into()],
            },
        };
        let http = HttpRequest {
            method: "POST".into(),
            path: "/command".into(),
            headers: Default::default(),
            body: serde_json::to_vec(&query(Some(9))).unwrap(),
        };
        let (status, body) = route_http(&http, &hub);
        assert_eq!(status, 200);
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "request_id":"lookup","status":"find_result","command_id":"chests",
                "outcome":"matches","page":1,"pages":1,"total":1,"dimension":"minecraft:overworld",
                "locations":[{"block":"minecraft:chest","position":{"x":7,"y":64,"z":-2}}]
            })
        );
        hub.forget_find_results(Some(9));
        assert!(matches!(
            handle_control_request(&hub, query(Some(9))),
            ControlResponse::Rejected { .. }
        ));
        assert!(matches!(
            handle_control_request(&hub, query(None)),
            ControlResponse::FindResult {
                report: FindReport::Disabled,
                ..
            }
        ));
    }

    #[test]
    fn websocket_accept_key_matches_protocol_example() {
        let mut digest = Sha1::new();
        digest.update(b"dGhlIHNhbXBsZSBub25jZQ==");
        digest.update(WEBSOCKET_GUID.as_bytes());
        assert_eq!(
            STANDARD.encode(digest.finalize()),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn routes_health_without_game_state() {
        let hub = ControlHub::default();
        let request = HttpRequest {
            method: "GET".to_owned(),
            path: "/health".to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
        };
        assert_eq!(
            route_http(&request, &hub),
            (200, r#"{"ok":true}"#.to_owned())
        );
    }

    #[test]
    fn exposes_runtime_settings_for_control_clients() {
        let hub = ControlHub::default();
        let request = HttpRequest {
            method: "GET".to_owned(),
            path: "/settings".to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
        };
        let (status, body) = route_http(&request, &hub);
        assert_eq!(status, 200);
        assert!(body.contains("allowBreak"));
    }

    #[test]
    fn rejects_malformed_direct_settings_updates() {
        let hub = ControlHub::default();
        let request = HttpRequest {
            method: "POST".to_owned(),
            path: "/settings".to_owned(),
            headers: HashMap::new(),
            body: b"not-json".to_vec(),
        };
        assert_eq!(
            route_http(&request, &hub),
            (400, r#"{"error":"invalid_settings"}"#.to_owned())
        );
    }

    #[test]
    fn rejects_invalid_direct_settings_updates() {
        let hub = ControlHub::default();
        let mut settings = crate::NavigationSettings::default();
        settings.max_search_nodes = 0;
        let request = HttpRequest {
            method: "POST".to_owned(),
            path: "/settings".to_owned(),
            headers: HashMap::new(),
            body: serde_json::to_vec(&settings).unwrap(),
        };
        assert_eq!(
            route_http(&request, &hub),
            (400, r#"{"error":"invalid_settings"}"#.to_owned())
        );
    }

    #[test]
    fn exposes_command_catalog_for_control_clients() {
        let hub = ControlHub::default();
        let request = HttpRequest {
            method: "GET".to_owned(),
            path: "/commands".to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
        };
        let (status, body) = route_http(&request, &hub);
        assert_eq!(status, 200);
        assert!(body.contains("\"name\":\"goto\""));
        assert!(body.contains("\"name\":\"mine\""));
    }

    #[test]
    fn routes_commands_into_the_shared_hub() {
        let hub = ControlHub::default();
        let body = serde_json::to_vec(&ControlRequest {
            request_id: "http-1".to_owned(),
            player: Some(42),
            kind: RequestKind::Stop,
        })
        .unwrap();
        let request = HttpRequest {
            method: "POST".to_owned(),
            path: "/command".to_owned(),
            headers: HashMap::new(),
            body,
        };
        let (status, _) = route_http(&request, &hub);
        assert_eq!(status, 200);
        let queued = hub.take_for_player(42).unwrap();
        assert_eq!(queued.request_id, "http-1");
        assert_eq!(queued.player, Some(42));
    }

    #[test]
    fn routes_player_state_queries_to_the_requested_snapshot() {
        let hub = ControlHub::default();
        hub.update_state_for_player(
            42,
            crate::control::AgentState {
                position: Some(crate::planner::Position { x: 4, y: 5, z: 6 }),
                active: true,
                goal: None,
                pathing: true,
                remaining: Some(3),
                eta: Some(crate::RouteEta {
                    segment_ticks: 12,
                    goal_ticks: Some(65),
                }),
                task: None,
                paused: false,
            },
        );
        let request = HttpRequest {
            method: "GET".to_owned(),
            path: "/state?player=42".to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
        };
        let (status, body) = route_http(&request, &hub);
        assert_eq!(status, 200);
        assert!(body.contains("\"player\":42"));
        assert!(body.contains("\"x\":4"));
        assert!(body.contains("\"pathing\":true"));
        assert!(body.contains("\"remaining\":3"));
        let state: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            state["eta"],
            serde_json::json!({"segment_ticks":12,"goal_ticks":65})
        );
    }

    #[test]
    fn accepts_uuid_player_query_values() {
        assert_eq!(
            query_player("player=00000000-0000-0000-0000-00000000002a"),
            Some(42)
        );
    }
}
