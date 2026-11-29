//! Clean-room Sunrise navigation and automation core.
//!
//! The native Sunrise adapter registers the in-game command and tick hooks. The planner and control contracts
//! stay engine-independent so they can be tested without booting a game.

pub mod commands;
pub mod config;
pub mod control;
pub mod planner;

pub use commands::{CommandSpec, command_catalog};
pub use config::SextantConfig;
pub use control::{ControlRequest, ControlResponse, RequestKind};
pub use planner::{Grid, PlanError, Planner, Position, Route, Tile};

use std::sync::{Mutex, OnceLock};

use mod_api::{
    ClientHost, ClientTickPreEvent, Command, CommandArgumentValue, CommandEvent, Flow, Hooks,
    RegisterClientCommandsEvent, RegisterCommandsEvent, ServerHost, Text,
};

static PENDING_REQUEST: OnceLock<Mutex<Option<ControlRequest>>> = OnceLock::new();

fn pending_request() -> &'static Mutex<Option<ControlRequest>> {
    PENDING_REQUEST.get_or_init(|| Mutex::new(None))
}

/// Takes the most recent in-game request, allowing the planner and future transport adapters to share work.
pub fn take_pending_request() -> Option<ControlRequest> {
    pending_request()
        .lock()
        .expect("Sextant request state poisoned")
        .take()
}

#[derive(Default)]
struct SextantMod;

#[mod_api::sunrise_mod]
impl Hooks for SextantMod {
    fn client_tick_pre(&self, _host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {}

    fn register_client_commands(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut RegisterClientCommandsEvent<'_>,
    ) {
        event.commands.extend([
            Command::new("sextant goto <x:number> <y:number> <z:number>"),
            Command::new("sextant go <x:number> <y:number> <z:number>"),
            Command::new("sextant stop"),
            Command::new("sextant path"),
            Command::new("sextant help"),
        ]);
    }

    fn command(&self, _host: &mut dyn ClientHost, event: &mut CommandEvent<'_>) -> Flow {
        if let Some(request) = parse_client_command(event.command) {
            *pending_request()
                .lock()
                .expect("Sextant request state poisoned") = Some(request);
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        event.commands.push(Command::new("sextant stop").executes(
            |_host, _source, _invocation| {
                enqueue_server_request(RequestKind::Stop);
                Ok(0)
            },
        ));
        event.commands.push(
            Command::new("sextant goto <target:vec3_uncentered>").executes(
                |_host, _source, invocation| {
                    let Some(CommandArgumentValue::Vec3(target)) = invocation.argument("target")
                    else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    enqueue_server_request(RequestKind::Go {
                        target: Position {
                            x: target[0].floor() as i32,
                            y: target[1].floor() as i32,
                            z: target[2].floor() as i32,
                        },
                    });
                    Ok(0)
                },
            ),
        );
    }
}

fn enqueue_server_request(kind: RequestKind) {
    *pending_request()
        .lock()
        .expect("Sextant request state poisoned") = Some(ControlRequest {
        request_id: "server-command".to_owned(),
        kind,
    });
}

fn parse_client_command(command: &str) -> Option<ControlRequest> {
    let mut words = command.trim_start_matches('/').split_whitespace();
    let root = words.next()?;
    if root != "sextant" {
        return None;
    }
    let action = words.next()?;
    let kind = match action {
        "goto" | "go" => RequestKind::Go {
            target: Position {
                x: words.next()?.parse().ok()?,
                y: words.next()?.parse().ok()?,
                z: words.next()?.parse().ok()?,
            },
        },
        "stop" => RequestKind::Stop,
        "path" => RequestKind::Status,
        "help" => RequestKind::Command {
            name: "help".to_owned(),
            args: Vec::new(),
        },
        _ => return None,
    };
    if words.next().is_some() {
        return None;
    }
    Some(ControlRequest {
        request_id: "client-command".to_owned(),
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_client_navigation_commands() {
        let request = parse_client_command("/sextant goto 10 64 -4").unwrap();
        assert_eq!(
            request.kind,
            RequestKind::Go {
                target: Position {
                    x: 10,
                    y: 64,
                    z: -4
                }
            }
        );
    }

    #[test]
    fn ignores_commands_owned_by_other_mods() {
        assert!(parse_client_command("/help").is_none());
        assert!(parse_client_command("/sextant goto 1 2").is_none());
    }
}
