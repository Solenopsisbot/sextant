//! Clean-room Sunrise navigation and automation core.
//!
//! The native Sunrise adapter registers the in-game command and tick hooks. The planner and control contracts
//! stay engine-independent so they can be tested without booting a game.

pub mod blueprint;
pub mod commands;
pub mod config;
pub mod control;
pub mod navigation;
pub mod observation;
pub mod planner;
pub mod server;
pub mod settings;

pub use blueprint::{Blueprint, BlueprintBlock, BuildAction};
pub use commands::{CLIENT_USAGES, CommandSpec, command_catalog};
pub use config::SextantConfig;
pub use control::{AgentState, ControlHub, ControlRequest, ControlResponse, RequestKind};
pub use navigation::{Goal, NavigationEngine, NavigationState, NavigationStep};
pub use planner::{Grid, PlanError, Planner, Position, Route, Tile};
pub use settings::{NavigationSettings, SettingError, SettingValue};

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use mod_api::{
    ClientChatEvent, ClientHost, ClientTickPreEvent, Command, CommandArgumentValue, CommandEvent,
    Flow, Hooks, HostSide, LevelRef, MenuClick, MouseButton, MoveCause,
    RegisterClientCommandsEvent, RegisterCommandsEvent, ServerHost, ServerTickEvent, SwapWith,
    Text,
};
use serde::Deserialize;

static CONTROL_HUB: OnceLock<Arc<ControlHub>> = OnceLock::new();
static CONTROL_SERVER: OnceLock<Option<server::ControlServer>> = OnceLock::new();
static ACTIVE_GOAL: OnceLock<Mutex<Option<Position>>> = OnceLock::new();
static ACTIVE_PATHING: OnceLock<Mutex<bool>> = OnceLock::new();
static ACTIVE_PAUSED: OnceLock<Mutex<bool>> = OnceLock::new();
static NAVIGATION_SETTINGS: OnceLock<Mutex<NavigationSettings>> = OnceLock::new();
static CLIENT_NAVIGATION: OnceLock<Mutex<NavigationEngine>> = OnceLock::new();
type ServerNavigations = HashMap<u128, NavigationEngine>;
static SERVER_NAVIGATIONS: OnceLock<Mutex<ServerNavigations>> = OnceLock::new();
static ACTIVE_TASK: OnceLock<Mutex<Option<ActiveTask>>> = OnceLock::new();
static SERVER_PLAYER_STATES: OnceLock<Mutex<HashMap<u128, ServerPlayerState>>> = OnceLock::new();
static CLIENT_PLAYER_STATE: OnceLock<Mutex<ServerPlayerState>> = OnceLock::new();
static CLIENT_SPRINT_STATE: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
type WaypointScopes = HashMap<Option<u128>, HashMap<String, Position>>;
type SelectionScopes = HashMap<Option<u128>, Selection>;
type BlacklistScopes = HashMap<Option<u128>, HashSet<String>>;
type ExploreFilterScopes = HashMap<Option<u128>, ExploreFilter>;

static WAYPOINTS: OnceLock<Mutex<WaypointScopes>> = OnceLock::new();
static SELECTIONS: OnceLock<Mutex<SelectionScopes>> = OnceLock::new();
static BLACKLISTS: OnceLock<Mutex<BlacklistScopes>> = OnceLock::new();
static EXPLORE_FILTERS: OnceLock<Mutex<ExploreFilterScopes>> = OnceLock::new();

#[derive(Clone, Debug)]
enum ActiveTask {
    Find {
        block: String,
        target: Option<Position>,
        last_scan: Option<Instant>,
    },
    Mine {
        block: String,
        target: Option<Position>,
        last_scan: Option<Instant>,
        remaining: Option<u32>,
    },
    ClearArea {
        radius: i32,
        target: Option<Position>,
        last_scan: Option<Instant>,
    },
    ClearSelection {
        min: Position,
        max: Position,
        target: Option<Position>,
        last_scan: Option<Instant>,
    },
    Farm {
        crop: String,
        target_crop: Option<String>,
        target: Option<Position>,
        last_scan: Option<Instant>,
        remaining: Option<u32>,
        range: i32,
    },
    Axis {
        step: [i32; 3],
    },
    Explore {
        origin: Option<Position>,
        target: Option<Position>,
        step: u32,
    },
    Follow {
        player: u128,
    },
    FollowPlayers {
        target: Option<u128>,
        allowed: Option<Vec<u128>>,
    },
    FollowEntities {
        selectors: Vec<String>,
        target: Option<mod_api::EntityRef>,
    },
    Tunnel {
        height: u32,
        width: u32,
        length: Option<u32>,
        origin: Option<Position>,
        direction: Option<[i32; 3]>,
        index: u32,
        target: Option<Position>,
    },
    Build {
        placements: Vec<BuildPlacement>,
        index: usize,
    },
    Surface {
        target: Option<Position>,
    },
    ThisWay {
        distance: i32,
        target: Option<Position>,
    },
}

#[derive(Clone, Debug)]
struct BuildPlacement {
    position: Position,
    block: String,
}

#[derive(Clone, Copy, Debug, Default)]
struct Selection {
    pos1: Option<Position>,
    pos2: Option<Position>,
}

#[derive(Clone, Debug, Default)]
struct ExploreFilter {
    chunks: HashSet<[i32; 2]>,
    invert: bool,
}

#[derive(Deserialize)]
struct ExploreFilterPoint {
    x: i32,
    z: i32,
}

#[derive(Default)]
struct ServerPlayerState {
    goal: Option<Position>,
    pathing: bool,
    task: Option<ActiveTask>,
    paused: bool,
}

pub fn control_hub() -> Arc<ControlHub> {
    CONTROL_HUB
        .get_or_init(|| Arc::new(ControlHub::default()))
        .clone()
}

fn active_goal() -> &'static Mutex<Option<Position>> {
    ACTIVE_GOAL.get_or_init(|| Mutex::new(None))
}

fn active_pathing() -> &'static Mutex<bool> {
    ACTIVE_PATHING.get_or_init(|| Mutex::new(false))
}

fn active_paused() -> &'static Mutex<bool> {
    ACTIVE_PAUSED.get_or_init(|| Mutex::new(false))
}

/// Returns the live Baritone-compatible navigation settings used by future planner and action slices.
pub fn navigation_settings() -> NavigationSettings {
    NAVIGATION_SETTINGS
        .get_or_init(|| Mutex::new(load_navigation_settings()))
        .lock()
        .expect("Sextant settings poisoned")
        .clone()
}

/// Replaces the live navigation settings and refreshes every client and server planner.
pub fn replace_navigation_settings(settings: NavigationSettings) {
    if settings.validate().is_err() {
        return;
    }
    *NAVIGATION_SETTINGS
        .get_or_init(|| Mutex::new(load_navigation_settings()))
        .lock()
        .expect("Sextant settings poisoned") = settings.clone();
    persist_navigation_settings(&settings);
    refresh_navigation_settings();
}

fn load_navigation_settings() -> NavigationSettings {
    let defaults = SextantConfig::from_env().navigation;
    let Some(path) = settings_path() else {
        return defaults;
    };
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|settings: &NavigationSettings| settings.validate().is_ok())
        .unwrap_or(defaults)
}

fn settings_path() -> Option<PathBuf> {
    std::env::var_os("SEXTANT_SETTINGS_FILE").map(PathBuf::from)
}

fn persist_navigation_settings(settings: &NavigationSettings) {
    let Some(path) = settings_path() else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec_pretty(settings) else {
        return;
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("json.tmp");
    if std::fs::write(&temporary, bytes).is_ok() {
        let _ = std::fs::rename(temporary, path);
    }
}

fn client_navigation() -> &'static Mutex<NavigationEngine> {
    CLIENT_NAVIGATION.get_or_init(|| Mutex::new(NavigationEngine::new(&navigation_settings())))
}

fn server_navigations() -> &'static Mutex<ServerNavigations> {
    SERVER_NAVIGATIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_server_navigation<R>(
    player: u128,
    operation: impl FnOnce(&mut NavigationEngine) -> R,
) -> R {
    let mut navigations = server_navigations()
        .lock()
        .expect("Sextant server navigation state poisoned");
    let navigation = navigations
        .entry(player)
        .or_insert_with(|| NavigationEngine::new(&navigation_settings()));
    operation(navigation)
}

fn stop_server_navigation(player: u128) {
    with_server_navigation(player, NavigationEngine::stop);
}

fn server_navigation_state(player: u128) -> NavigationState {
    with_server_navigation(player, |navigation| navigation.state())
}

fn active_task() -> &'static Mutex<Option<ActiveTask>> {
    ACTIVE_TASK.get_or_init(|| Mutex::new(None))
}

fn server_player_states() -> &'static Mutex<HashMap<u128, ServerPlayerState>> {
    SERVER_PLAYER_STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn client_player_state() -> &'static Mutex<ServerPlayerState> {
    CLIENT_PLAYER_STATE.get_or_init(|| Mutex::new(ServerPlayerState::default()))
}

fn waypoints() -> &'static Mutex<WaypointScopes> {
    WAYPOINTS.get_or_init(|| Mutex::new(load_waypoints()))
}

fn selections() -> &'static Mutex<SelectionScopes> {
    SELECTIONS.get_or_init(|| Mutex::new(SelectionScopes::new()))
}

fn blacklists() -> &'static Mutex<BlacklistScopes> {
    BLACKLISTS.get_or_init(|| Mutex::new(BlacklistScopes::new()))
}

fn explore_filters() -> &'static Mutex<ExploreFilterScopes> {
    EXPLORE_FILTERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Takes the next queued request, allowing the planner and transport adapters to share work.
pub fn take_pending_request() -> Option<ControlRequest> {
    control_hub().take()
}

fn ensure_control_server() {
    CONTROL_SERVER.get_or_init(|| {
        let config = SextantConfig::from_env();
        if config.api_enabled {
            server::ControlServer::start(config, control_hub()).ok()
        } else {
            None
        }
    });
}

#[derive(Default)]
struct SextantMod;

#[mod_api::sunrise_mod]
impl Hooks for SextantMod {
    fn client_tick_pre(&self, _host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
        ensure_control_server();
    }

    fn server_tick(&self, _host: &mut dyn ServerHost, _event: &mut ServerTickEvent<'_>) {
        ensure_control_server();
    }

    fn player_tick_pre(&self, host: HostSide<'_>, event: &mut mod_api::PlayerTickPreEvent) {
        match host {
            HostSide::Client(client) => tick_client_player(client, event),
            HostSide::Server(server) => tick_server_player(server, event),
        }
    }

    fn register_client_commands(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut RegisterClientCommandsEvent<'_>,
    ) {
        event
            .commands
            .extend(CLIENT_USAGES.iter().map(|usage| Command::new(usage)));
    }

    fn command(&self, host: &mut dyn ClientHost, event: &mut CommandEvent<'_>) -> Flow {
        if let Some(request) = parse_client_command(event.command) {
            if let RequestKind::Command { name, args } = &request.kind {
                if name == "craft" {
                    if navigation_settings().allow_inventory {
                        apply_client_craft(host, args);
                    }
                    return Flow::Cancel;
                }
                if name == "help" && args.len() <= 1 {
                    apply_client_help(host, args);
                    return Flow::Cancel;
                }
                if name == "version" && args.is_empty() {
                    apply_client_version(host);
                    return Flow::Cancel;
                }
                if name == "get" && args.len() == 1 {
                    apply_client_setting_get(host, &args[0]);
                    return Flow::Cancel;
                }
                if name == "modified" && args.is_empty() {
                    apply_client_modified(host);
                    return Flow::Cancel;
                }
                if name == "set" && args.as_slice() == ["list"] {
                    apply_client_settings_list(host);
                    return Flow::Cancel;
                }
                if (name == "set" && args.as_slice() == ["modified"])
                    || (matches!(name.as_str(), "setting" | "settings") && args.is_empty())
                {
                    if name == "set" {
                        apply_client_modified(host);
                    } else {
                        apply_client_settings_list(host);
                    }
                    return Flow::Cancel;
                }
                if name == "reload" && args.is_empty() {
                    apply_client_reload(host);
                    return Flow::Cancel;
                }
                if name == "look" && args.len() == 2 {
                    forward_client_look(host, args);
                    return Flow::Cancel;
                }
                if name == "follow" && !args.is_empty() {
                    forward_client_follow(host, args);
                    return Flow::Cancel;
                }
                if name == "mount" || (name == "portal" && args.len() == 4) {
                    forward_client_server_command(host, name, args);
                    return Flow::Cancel;
                }
                if name == "click" && !args.is_empty() {
                    if navigation_settings().allow_inventory {
                        if let Some(player) = host.local_player() {
                            apply_client_click(host, player, args);
                        }
                    }
                    return Flow::Cancel;
                }
                if name == "click" && args.is_empty() {
                    apply_client_crosshair_click(host);
                    return Flow::Cancel;
                }
                if matches!(name.as_str(), "leftclick" | "rightclick") && args.is_empty() {
                    apply_client_crosshair_action(host, name == "rightclick");
                    return Flow::Cancel;
                }
                if name == "item" && args.len() == 1 {
                    if navigation_settings().allow_inventory {
                        if let Some(player) = host.local_player() {
                            apply_client_item(host, player, args);
                        }
                    }
                    return Flow::Cancel;
                }
            }
            let hub = control_hub();
            hub.submit_with_id(request.request_id, request.kind);
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn client_chat(&self, host: &mut dyn ClientHost, event: &mut ClientChatEvent<'_>) -> Flow {
        let Some(request) = parse_chat_request(event.message) else {
            return Flow::Continue;
        };
        if let RequestKind::Command { name, args } = &request.kind {
            if name == "craft" {
                if navigation_settings().allow_inventory {
                    apply_client_craft(host, args);
                }
                return Flow::Cancel;
            }
            if name == "help" && args.len() <= 1 {
                apply_client_help(host, args);
                return Flow::Cancel;
            }
            if name == "version" && args.is_empty() {
                apply_client_version(host);
                return Flow::Cancel;
            }
            if name == "get" && args.len() == 1 {
                apply_client_setting_get(host, &args[0]);
                return Flow::Cancel;
            }
            if name == "modified" && args.is_empty() {
                apply_client_modified(host);
                return Flow::Cancel;
            }
            if name == "set" && args.as_slice() == ["list"] {
                apply_client_settings_list(host);
                return Flow::Cancel;
            }
            if (name == "set" && args.as_slice() == ["modified"])
                || (matches!(name.as_str(), "setting" | "settings") && args.is_empty())
            {
                if name == "set" {
                    apply_client_modified(host);
                } else {
                    apply_client_settings_list(host);
                }
                return Flow::Cancel;
            }
            if name == "reload" && args.is_empty() {
                apply_client_reload(host);
                return Flow::Cancel;
            }
            if name == "look" && args.len() == 2 {
                forward_client_look(host, args);
                return Flow::Cancel;
            }
            if name == "follow" && !args.is_empty() {
                forward_client_follow(host, args);
                return Flow::Cancel;
            }
            if name == "mount" || (name == "portal" && args.len() == 4) {
                forward_client_server_command(host, name, args);
                return Flow::Cancel;
            }
            if name == "click" && !args.is_empty() {
                if navigation_settings().allow_inventory {
                    if let Some(player) = host.local_player() {
                        apply_client_click(host, player, args);
                    }
                }
                return Flow::Cancel;
            }
            if name == "click" && args.is_empty() {
                apply_client_crosshair_click(host);
                return Flow::Cancel;
            }
            if matches!(name.as_str(), "leftclick" | "rightclick") && args.is_empty() {
                apply_client_crosshair_action(host, name == "rightclick");
                return Flow::Cancel;
            }
            if name == "item" && args.len() == 1 {
                if navigation_settings().allow_inventory {
                    if let Some(player) = host.local_player() {
                        apply_client_item(host, player, args);
                    }
                }
                return Flow::Cancel;
            }
        }
        control_hub().submit_with_id(request.request_id, request.kind);
        Flow::Cancel
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        event.commands.push(
            Command::new("sextant stop").executes(|_host, _source, invocation| {
                let Some(player) = invocation.player() else {
                    return Err(player_required());
                };
                enqueue_server_request(player.uuid(), RequestKind::Stop);
                Ok(0)
            }),
        );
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
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Go {
                            target: Position {
                                x: target[0].floor() as i32,
                                y: target[1].floor() as i32,
                                z: target[2].floor() as i32,
                            },
                        },
                    );
                    Ok(0)
                },
            ),
        );
        event
            .commands
            .push(Command::new("sextant goto <block:word>").executes(
                |_host, _source, invocation| {
                    let Some(CommandArgumentValue::String(block)) = invocation.argument("block")
                    else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: "find".to_owned(),
                            args: vec![block.clone()],
                        },
                    );
                    Ok(0)
                },
            ));
        event
            .commands
            .push(Command::new("sextant goto <x:number> <z:number>").executes(
                |_host, _source, invocation| {
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    let Some(CommandArgumentValue::Number(x)) = invocation.argument("x") else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    let Some(CommandArgumentValue::Number(z)) = invocation.argument("z") else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: "goto".to_owned(),
                            args: vec![x.to_string(), z.to_string()],
                        },
                    );
                    Ok(0)
                },
            ));
        event
            .commands
            .push(Command::new("sextant goto <y:number>").executes(
                |_host, _source, invocation| {
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    let Some(CommandArgumentValue::Number(y)) = invocation.argument("y") else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: "goto".to_owned(),
                            args: vec![y.to_string()],
                        },
                    );
                    Ok(0)
                },
            ));
        event.commands.push(
            Command::new("sextant portal <dimension:word> <x:number> <y:number> <z:number>")
                .executes(|_host, _source, invocation| {
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    let Some(CommandArgumentValue::String(dimension)) =
                        invocation.argument("dimension")
                    else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    let Some(CommandArgumentValue::Number(x)) = invocation.argument("x") else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    let Some(CommandArgumentValue::Number(y)) = invocation.argument("y") else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    let Some(CommandArgumentValue::Number(z)) = invocation.argument("z") else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: "portal".to_owned(),
                            args: vec![
                                dimension.clone(),
                                x.to_string(),
                                y.to_string(),
                                z.to_string(),
                            ],
                        },
                    );
                    Ok(0)
                }),
        );
        for (usage, name, argument) in [
            ("sextant goal clear", "goal", "clear"),
            ("sextant goal reset", "goal", "reset"),
            ("sextant goal get", "goal", "get"),
            ("sextant set reset", "set", "reset"),
        ] {
            let argument = argument.to_owned();
            let name = name.to_owned();
            event.commands.push(
                Command::new(usage).executes(move |_host, _source, invocation| {
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: name.clone(),
                            args: vec![argument.clone()],
                        },
                    );
                    Ok(0)
                }),
            );
        }
        for usage in [
            "sextant build <blueprint:text>",
            "sextant build <x:number> <y:number> <z:number> <blueprint:text>",
        ] {
            event
                .commands
                .push(Command::new(usage).executes(|_host, _source, invocation| {
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    let Some(CommandArgumentValue::String(blueprint)) =
                        invocation.argument("blueprint")
                    else {
                        return Err(Box::new(Text::translate(
                            "sextant.command.invalid",
                            Vec::new(),
                        )));
                    };
                    let mut args = vec![blueprint.clone()];
                    for name in ["x", "y", "z"] {
                        if let Some(CommandArgumentValue::Number(value)) = invocation.argument(name)
                        {
                            args.push(value.to_string());
                        }
                    }
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: "build".to_owned(),
                            args,
                        },
                    );
                    Ok(0)
                }));
        }
        for usage in CLIENT_USAGES.iter().copied().filter(|usage| {
            !usage.starts_with("sextant goto")
                && !usage.starts_with("sextant build")
                && *usage != "sextant stop"
                && *usage != "sextant goal clear"
                && *usage != "sextant goal reset"
                && *usage != "sextant goal get"
                && *usage != "sextant set reset"
        }) {
            let action = usage
                .split_whitespace()
                .nth(1)
                .unwrap_or("unknown")
                .to_owned();
            event.commands.push(
                Command::new(usage).executes(move |_host, _source, invocation| {
                    let Some(player) = invocation.player() else {
                        return Err(player_required());
                    };
                    let values = invocation
                        .arguments
                        .iter()
                        .filter_map(|argument| command_argument_text(&argument.value))
                        .collect();
                    let args = command_path_arguments(&invocation.literals, values);
                    enqueue_server_request(
                        player.uuid(),
                        RequestKind::Command {
                            name: action.clone(),
                            args,
                        },
                    );
                    Ok(0)
                }),
            );
        }
    }
}

fn tick_client_player(client: &mut dyn ClientHost, event: &mut mod_api::PlayerTickPreEvent) {
    load_client_player_state();
    tick_client_player_inner(client, event);
    save_client_player_state();
}

fn load_client_player_state() {
    let state = client_player_state()
        .lock()
        .expect("Sextant client player state poisoned");
    *active_goal().lock().expect("Sextant goal state poisoned") = state.goal;
    *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned") = state.pathing;
    *active_task().lock().expect("Sextant task state poisoned") = state.task.clone();
    *active_paused()
        .lock()
        .expect("Sextant pause state poisoned") = state.paused;
}

fn save_client_player_state() {
    let mut state = client_player_state()
        .lock()
        .expect("Sextant client player state poisoned");
    state.goal = *active_goal().lock().expect("Sextant goal state poisoned");
    state.pathing = *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned");
    state.task = active_task()
        .lock()
        .expect("Sextant task state poisoned")
        .clone();
    state.paused = *active_paused()
        .lock()
        .expect("Sextant pause state poisoned");
}

fn tick_client_player_inner(client: &mut dyn ClientHost, event: &mut mod_api::PlayerTickPreEvent) {
    if let Some(request) = take_pending_client_request() {
        match request.kind {
            RequestKind::Stop => {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                *active_pathing()
                    .lock()
                    .expect("Sextant pathing state poisoned") = false;
                *active_task().lock().expect("Sextant task state poisoned") = None;
                *active_paused()
                    .lock()
                    .expect("Sextant pause state poisoned") = false;
                client_navigation()
                    .lock()
                    .expect("Sextant navigation state poisoned")
                    .stop();
            }
            RequestKind::Go { target } => {
                *active_goal().lock().expect("Sextant goal state poisoned") = Some(target);
                *active_pathing()
                    .lock()
                    .expect("Sextant pathing state poisoned") = true;
                *active_task().lock().expect("Sextant task state poisoned") = None;
                client_navigation()
                    .lock()
                    .expect("Sextant navigation state poisoned")
                    .set_goal(Goal::Position(target));
            }
            RequestKind::Status => apply_client_status(client, event.player),
            RequestKind::Command { name, args } if name == "come" && args.is_empty() => {
                apply_client_come(client);
            }
            RequestKind::Command { name, args } if name == "look" && args.len() == 2 => {
                forward_client_look(client, &args);
            }
            RequestKind::Command { name, args } if name == "follow" && !args.is_empty() => {
                forward_client_follow(client, &args);
            }
            RequestKind::Command { name, args }
                if name == "mount" || (name == "portal" && args.len() == 4) =>
            {
                forward_client_server_command(client, &name, &args);
            }
            RequestKind::Command { name, args } if name == "render" && args.is_empty() => {
                forward_client_server_command(client, &name, &args);
            }
            RequestKind::Command { name, args } if name == "inventory" && args.is_empty() => {
                if navigation_settings().allow_inventory {
                    click_client_key(client, "key.inventory");
                }
            }
            RequestKind::Command { name, args } if name == "click" && args.is_empty() => {
                apply_client_crosshair_click(client);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "leftclick" | "rightclick") && args.is_empty() =>
            {
                apply_client_crosshair_action(client, name == "rightclick");
            }
            RequestKind::Command { name, args } if name == "goal" && args.is_empty() => {
                if let Some(position) = event.player.entity().position(client) {
                    set_goal_only(block_position(position));
                }
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "goto" | "go") && args.len() == 3 =>
            {
                let current = event.player.entity().position(client).map(block_position);
                if let Some(target) = parse_relative_position(&args, current) {
                    begin_goal(target);
                }
            }
            RequestKind::Command { name, args }
                if name == "goal" && (args.len() == 1 || args.len() == 2) =>
            {
                let current = event.player.entity().position(client).map(block_position);
                if let Some(target) = parse_goal_position(&args, current) {
                    set_goal_only(target);
                }
            }
            RequestKind::Command { name, args } if name == "eta" && args.is_empty() => {
                let _ = client.chat_line(route_progress_text(None));
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "proc" | "process") && args.is_empty() =>
            {
                let _ = client.chat_line(process_text(None));
            }
            RequestKind::Command { name, args } if name == "paused" && args.is_empty() => {
                let _ = client.chat_line(paused_text());
            }
            RequestKind::Command { name, args } if name == "elytra" => {
                apply_client_elytra(client, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "goal" && args == ["get"] => {
                apply_client_status(client, event.player);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && (args.len() == 1 || args.len() == 2)
                    && args[0] == "list" =>
            {
                apply_client_waypoint_list(client, None, args.get(1).map(String::as_str));
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && (args.len() == 2 || args.len() == 3)
                    && args[0] == "info" =>
            {
                apply_client_waypoint_info(client, None, &args[1..]);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && args.len() == 2
                    && args[0] == "clear" =>
            {
                clear_waypoints(None, &args[1]);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "sel" | "selection" | "s") && args == ["get"] =>
            {
                apply_client_selection_get(client, None);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && (args.len() == 1 || args.len() == 2 || args.len() == 3)
                    && args[0] == "save" =>
            {
                if let Some(position) = event.player.entity().position(client) {
                    let name = if args.len() == 1 {
                        Some("home".to_owned())
                    } else {
                        waypoint_key(&args[1..])
                    };
                    if let Some(name) = name {
                        save_waypoint(None, &name, block_position(position));
                    }
                }
            }
            RequestKind::Command { name, args } if name == "sethome" && args.len() <= 1 => {
                if let Some(position) = event.player.entity().position(client) {
                    save_waypoint(
                        None,
                        args.first().map_or("home", String::as_str),
                        block_position(position),
                    );
                }
            }
            RequestKind::Command { name, args } if name == "home" && args.len() <= 1 => {
                apply_waypoint_command("go", args.first().map_or("home", String::as_str), None);
            }
            RequestKind::Command { name, args } => apply_command(&name, &args, None),
        }
    }
    release_client_actions(client);
    let Some(current) = event.player.entity().position(client) else {
        return;
    };
    if *active_paused()
        .lock()
        .expect("Sextant pause state poisoned")
    {
        set_client_sprint(client, false);
        update_agent_state(current, [0.0; 3], None);
        return;
    }
    if !*active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned")
    {
        set_client_sprint(client, false);
        update_agent_state(current, [0.0; 3], None);
        return;
    }
    let level = event.player.level(client);
    let rotation = event.player.entity().rotation(client);
    resolve_find_task(client, level, current, rotation, false, None);
    let Some(target) = *active_goal().lock().expect("Sextant goal state poisoned") else {
        set_client_sprint(client, false);
        update_agent_state(current, [0.0; 3], None);
        return;
    };
    let (delta, jump) = client_step(client, level, current, target);
    set_client_key(client, "key.jump", jump);
    set_client_sprint(client, should_sprint(&navigation_settings(), delta));
    let moved = client
        .move_local_player_by(delta)
        .ok()
        .flatten()
        .unwrap_or([0.0; 3]);
    if at_goal(current, target) {
        if let Some((position, wanted)) = active_client_break_target() {
            if !client_action_allowed(&navigation_settings(), false) {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                finish_block_task();
            } else if level.is_some_and(|level| {
                client_target_is_gone(client, level, position, wanted.as_deref())
            }) {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                finish_block_task();
            } else {
                let _ = client_block_action(client, event.player, position, false, None);
            }
        } else if let Some(placement) = active_build_target() {
            if !client_action_allowed(&navigation_settings(), true) {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                advance_build_task();
            } else {
                let placed = level
                    .and_then(|level| {
                        let expected = mod_api::prelude::BlockStatesHost::block_state_id(
                            client,
                            &placement.block,
                        )?;
                        Some(
                            level.block_state(
                                client,
                                [
                                    placement.position.x,
                                    placement.position.y,
                                    placement.position.z,
                                ],
                            ) == Some(expected),
                        )
                    })
                    .unwrap_or(false);
                if placed {
                    *active_goal().lock().expect("Sextant goal state poisoned") = None;
                    advance_build_task();
                } else {
                    let _ = client_block_action(
                        client,
                        event.player,
                        placement.position,
                        true,
                        Some(&placement.block),
                    );
                }
            }
        } else {
            *active_goal().lock().expect("Sextant goal state poisoned") = None;
            finish_navigation_task();
        }
    }
    update_agent_state(current, moved, None);
}

fn active_client_break_target() -> Option<(Position, Option<String>)> {
    match &*active_task().lock().expect("Sextant task state poisoned") {
        Some(ActiveTask::Mine {
            block,
            target: Some(target),
            ..
        }) => Some((*target, Some(block.clone()))),
        Some(ActiveTask::Farm {
            crop,
            target_crop,
            target: Some(target),
            ..
        }) => {
            let crop = target_crop.as_deref().unwrap_or(crop);
            observation::crop_spec(crop).map(|(block, _, _)| (*target, Some(block.to_owned())))
        }
        Some(ActiveTask::ClearArea {
            target: Some(target),
            ..
        }) => Some((*target, None)),
        Some(ActiveTask::ClearSelection {
            target: Some(target),
            ..
        }) => Some((*target, None)),
        Some(ActiveTask::Tunnel {
            target: Some(target),
            ..
        }) => Some((*target, None)),
        _ => None,
    }
}

fn client_target_is_gone(
    client: &dyn ClientHost,
    level: LevelRef,
    position: Position,
    wanted: Option<&str>,
) -> bool {
    let Some(block) = level.block(client, [position.x, position.y, position.z]) else {
        return false;
    };
    let Some(actual) = block.id(client) else {
        return false;
    };
    match wanted {
        Some(wanted) => !wanted.split('\0').any(|wanted| {
            actual.strip_prefix("minecraft:").unwrap_or(actual)
                == wanted.strip_prefix("minecraft:").unwrap_or(wanted)
        }),
        None => matches!(
            actual,
            "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
        ),
    }
}

fn client_action_allowed(settings: &NavigationSettings, placing: bool) -> bool {
    if placing {
        settings.allow_place
    } else {
        settings.allow_break
    }
}

fn release_client_actions(client: &mut dyn ClientHost) {
    set_client_key(client, "key.attack", false);
    set_client_key(client, "key.use", false);
    set_client_key(client, "key.jump", false);
}

fn set_client_key(client: &mut dyn ClientHost, name: &str, down: bool) {
    if let Ok(mapping) = client.vanilla_key_mapping(name) {
        let _ = mapping.set_down(client, down);
    }
}

fn set_client_sprint(client: &mut dyn ClientHost, active: bool) {
    let Ok(mapping) = client.vanilla_key_mapping("key.sprint") else {
        return;
    };
    let state = CLIENT_SPRINT_STATE.get_or_init(|| Mutex::new(None));
    let mut state = state.lock().expect("Sextant sprint state poisoned");
    if active {
        if state.is_none() {
            *state = mapping.is_down(client).ok();
        }
        let _ = mapping.set_down(client, true);
    } else if let Some(previous) = state.take() {
        let _ = mapping.set_down(client, previous);
    }
}

fn client_block_action(
    client: &mut dyn ClientHost,
    player: mod_api::PlayerRef,
    target: Position,
    use_item: bool,
    item: Option<&str>,
) -> bool {
    if let Some(item) = item {
        let item = item
            .split_once('[')
            .map_or(item, |(name, _)| name)
            .strip_prefix("minecraft:")
            .unwrap_or(item);
        select_client_item(client, player, item);
    }
    let Some(current) = player.entity().position(client) else {
        return false;
    };
    let dx = f64::from(target.x) + 0.5 - current[0];
    let dy = f64::from(target.y) + 0.5 - (current[1] + 1.62);
    let dz = f64::from(target.z) + 0.5 - current[2];
    let horizontal = dx.hypot(dz);
    if !horizontal.is_finite() || !dx.is_finite() || !dy.is_finite() || !dz.is_finite() {
        return false;
    }
    let yaw = (-dx).atan2(dz).to_degrees() as f32;
    let pitch = (-dy).atan2(horizontal).to_degrees() as f32;
    if client.set_local_rotation(yaw, pitch).is_err() {
        return false;
    }
    set_client_key(
        client,
        if use_item { "key.use" } else { "key.attack" },
        true,
    );
    true
}

fn select_client_item(client: &mut dyn ClientHost, player: mod_api::PlayerRef, wanted: &str) {
    let slot = player.with_inventory(client, |inventory: mod_api::InventoryView<'_>| {
        inventory.iter().find_map(|(slot, stack)| {
            if slot >= 9 {
                return None;
            }
            let id = stack.item().id(client)?;
            let id = id.strip_prefix("minecraft:").unwrap_or(id);
            (id == wanted).then_some(slot as u8)
        })
    });
    if let Some(Some(slot)) = slot {
        let _ = client.select_hotbar_slot(slot);
    }
}

fn apply_client_item(client: &mut dyn ClientHost, player: mod_api::PlayerRef, args: &[String]) {
    if !navigation_settings().allow_inventory {
        return;
    }
    if let Some(item) = args.first() {
        select_client_item(client, player, item);
    }
}

fn tick_server_player(server: &mut dyn ServerHost, event: &mut mod_api::PlayerTickPreEvent) {
    let player_id = event.player.uuid();
    load_server_player_state(player_id);
    sync_server_navigation(player_id);
    tick_server_player_inner(server, event);
    save_server_player_state(player_id);
}

fn load_server_player_state(player_id: u128) {
    let state = server_player_states()
        .lock()
        .expect("Sextant server player states poisoned")
        .remove(&player_id)
        .unwrap_or_default();
    *active_goal().lock().expect("Sextant goal state poisoned") = state.goal;
    *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned") = state.pathing;
    *active_task().lock().expect("Sextant task state poisoned") = state.task;
    *active_paused()
        .lock()
        .expect("Sextant pause state poisoned") = state.paused;
}

fn sync_server_navigation(player_id: u128) {
    let pathing = *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned");
    let goal = (*active_goal().lock().expect("Sextant goal state poisoned")).map(Goal::Position);
    with_server_navigation(player_id, |navigation| {
        if !pathing {
            navigation.stop();
        } else if navigation.goal() != goal {
            if let Some(goal) = goal {
                navigation.set_goal(goal);
            } else {
                navigation.stop();
            }
        }
    });
}

fn save_server_player_state(player_id: u128) {
    let state = ServerPlayerState {
        goal: *active_goal().lock().expect("Sextant goal state poisoned"),
        pathing: *active_pathing()
            .lock()
            .expect("Sextant pathing state poisoned"),
        task: active_task()
            .lock()
            .expect("Sextant task state poisoned")
            .clone(),
        paused: *active_paused()
            .lock()
            .expect("Sextant pause state poisoned"),
    };
    let mut states = server_player_states()
        .lock()
        .expect("Sextant server player states poisoned");
    if state.goal.is_none() && !state.pathing && state.task.is_none() && !state.paused {
        states.remove(&player_id);
        server_navigations()
            .lock()
            .expect("Sextant server navigation state poisoned")
            .remove(&player_id);
    } else {
        states.insert(player_id, state);
    }
}

fn tick_server_player_inner(server: &mut dyn ServerHost, event: &mut mod_api::PlayerTickPreEvent) {
    let player_id = event.player.uuid();
    if let Some(request) = take_pending_request_for(player_id) {
        match request.kind {
            RequestKind::Stop => {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                *active_pathing()
                    .lock()
                    .expect("Sextant pathing state poisoned") = false;
                *active_task().lock().expect("Sextant task state poisoned") = None;
                *active_paused()
                    .lock()
                    .expect("Sextant pause state poisoned") = false;
                stop_server_navigation(player_id);
            }
            RequestKind::Go { target } => {
                *active_goal().lock().expect("Sextant goal state poisoned") = Some(target);
                *active_pathing()
                    .lock()
                    .expect("Sextant pathing state poisoned") = true;
                *active_task().lock().expect("Sextant task state poisoned") = None;
                with_server_navigation(player_id, |navigation| {
                    navigation.set_goal(Goal::Position(target));
                });
            }
            RequestKind::Status => apply_server_status(server, event.player),
            RequestKind::Command { name, args } if name == "eta" && args.is_empty() => {
                let _ = event
                    .player
                    .tell(server, route_progress_text(Some(player_id)));
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "proc" | "process") && args.is_empty() =>
            {
                let _ = event.player.tell(server, process_text(Some(player_id)));
            }
            RequestKind::Command { name, args } if name == "paused" && args.is_empty() => {
                let _ = event.player.tell(server, paused_text());
            }
            RequestKind::Command { name, args } if name == "mount" => {
                apply_server_mount(server, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "portal" && args.len() == 4 => {
                apply_server_portal(server, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "look" && args.len() == 2 => {
                apply_server_look(server, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "goal" && args.is_empty() => {
                if let Some(position) = event.player.entity().position(server) {
                    set_goal_only_for_scope(block_position(position), Some(player_id));
                }
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "goto" | "go") && args.len() == 3 =>
            {
                let current = event.player.entity().position(server).map(block_position);
                if let Some(target) = parse_relative_position(&args, current) {
                    begin_goal_for_scope(target, Some(player_id));
                }
            }
            RequestKind::Command { name, args }
                if name == "goal" && (args.len() == 1 || args.len() == 2) =>
            {
                let current = event.player.entity().position(server).map(block_position);
                if let Some(target) = parse_goal_position(&args, current) {
                    set_goal_only_for_scope(target, Some(player_id));
                }
            }
            RequestKind::Command { name, args } if name == "help" && args.len() <= 1 => {
                apply_server_help(server, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "version" && args.is_empty() => {
                apply_server_version(server, event.player);
            }
            RequestKind::Command { name, args } if name == "get" && args.len() == 1 => {
                apply_server_setting_get(server, event.player, &args[0]);
            }
            RequestKind::Command { name, args } if name == "modified" && args.is_empty() => {
                apply_server_modified(server, event.player);
            }
            RequestKind::Command { name, args } if name == "set" && args == ["list"] => {
                apply_server_settings_list(server, event.player);
            }
            RequestKind::Command { name, args } if name == "set" && args == ["modified"] => {
                apply_server_modified(server, event.player);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "setting" | "settings") && args.is_empty() =>
            {
                apply_server_settings_list(server, event.player);
            }
            RequestKind::Command { name, args } if name == "reload" && args.is_empty() => {
                apply_server_reload(server, event.player);
            }
            RequestKind::Command { name, args } if name == "render" && args.is_empty() => {
                apply_server_render(server, event.player);
            }
            RequestKind::Command { name, args } if name == "follow" => {
                apply_server_follow(server, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "goal" && args == ["get"] => {
                apply_server_status(server, event.player);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && (args.len() == 1 || args.len() == 2)
                    && args[0] == "list" =>
            {
                apply_server_waypoint_list(
                    server,
                    event.player,
                    Some(player_id),
                    args.get(1).map(String::as_str),
                );
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && (args.len() == 2 || args.len() == 3)
                    && args[0] == "info" =>
            {
                apply_server_waypoint_info(server, event.player, Some(player_id), &args[1..]);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && args.len() == 2
                    && args[0] == "clear" =>
            {
                clear_waypoints(Some(player_id), &args[1]);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "sel" | "selection" | "s") && args == ["get"] =>
            {
                apply_server_selection_get(server, event.player, Some(player_id));
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "waypoint" | "waypoints" | "wp")
                    && (args.len() == 1 || args.len() == 2 || args.len() == 3)
                    && args[0] == "save" =>
            {
                if let Some(position) = event.player.entity().position(server) {
                    let name = if args.len() == 1 {
                        Some("home".to_owned())
                    } else {
                        waypoint_key(&args[1..])
                    };
                    if let Some(name) = name {
                        save_waypoint(Some(player_id), &name, block_position(position));
                    }
                }
            }
            RequestKind::Command { name, args } if name == "sethome" && args.len() <= 1 => {
                if let Some(position) = event.player.entity().position(server) {
                    save_waypoint(
                        Some(player_id),
                        args.first().map_or("home", String::as_str),
                        block_position(position),
                    );
                }
            }
            RequestKind::Command { name, args } if name == "home" && args.len() <= 1 => {
                apply_waypoint_command(
                    "go",
                    args.first().map_or("home", String::as_str),
                    Some(player_id),
                );
            }
            RequestKind::Command { name, args } => {
                apply_command(&name, &args, Some(player_id));
            }
        }
    }
    let entity = event.player.entity();
    let Some(current) = entity.position(server) else {
        return;
    };
    if *active_paused()
        .lock()
        .expect("Sextant pause state poisoned")
    {
        let _ = entity.set_sprinting(server, false);
        set_server_jumping(server, entity, false);
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    }
    if !*active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned")
    {
        let _ = entity.set_sprinting(server, false);
        set_server_jumping(server, entity, false);
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    }
    let level = event.player.level(server);
    let rotation = event.player.entity().rotation(server);
    resolve_find_task(server, level, current, rotation, true, Some(player_id));
    let Some(target) = *active_goal().lock().expect("Sextant goal state poisoned") else {
        set_server_jumping(server, entity, false);
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    };
    let (delta, jump) = server_step(server, level, current, target, player_id);
    set_server_jumping(server, entity, jump);
    let _ = entity.set_sprinting(server, should_sprint(&navigation_settings(), delta));
    let moved = entity
        .move_by(server, delta, MoveCause::SelfMovement)
        .unwrap_or([0.0; 3]);
    if at_goal(current, target) {
        let mine = active_mine_target();
        let farm = active_farm_target();
        let build = active_build_target();
        let complete = if let Some(block) = mine {
            if !navigation_settings().allow_break {
                true
            } else {
                event
                    .player
                    .destroy_block(server, [block.x, block.y, block.z], farm.is_some())
            }
        } else if let (Some(placement), Some(level)) = (build.as_ref(), level) {
            if !navigation_settings().allow_place {
                true
            } else {
                place_build_block(server, level, event.player, placement)
            }
        } else {
            true
        };
        if complete {
            let _ = entity.set_sprinting(server, false);
            set_server_jumping(server, entity, false);
            if let (Some((position, crop)), Some(level)) = (farm.as_ref(), level) {
                replant_crop(server, level, event.player, *position, crop);
            }
            *active_goal().lock().expect("Sextant goal state poisoned") = None;
            if mine.is_some() {
                finish_block_task();
            } else if build.is_some() {
                advance_build_task();
            } else {
                finish_navigation_task();
            }
        }
    }
    update_agent_state(current, moved, Some(event.player.uuid()));
}

const LOCAL_PLAN_RADIUS: i32 = 8;
const FIND_RADIUS: i32 = 16;

fn resolve_find_task(
    host: &dyn mod_api::Host,
    level: Option<LevelRef>,
    current: [f64; 3],
    rotation: Option<[f32; 2]>,
    server_side: bool,
    scope: Option<u128>,
) {
    if active_goal()
        .lock()
        .expect("Sextant goal state poisoned")
        .is_some()
    {
        let follow_target = active_task()
            .lock()
            .expect("Sextant task state poisoned")
            .as_ref()
            .and_then(|task| follow_target_position(host, task));
        if let Some(target) = follow_target {
            if !within_follow_max_distance(
                current,
                target,
                navigation_settings().follow_target_max_distance,
            ) {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                stop_navigation_for_scope(scope);
            } else if within_follow_radius(current, target, navigation_settings().follow_radius) {
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                stop_navigation_for_scope(scope);
            } else {
                let target = Position {
                    x: target[0].floor() as i32,
                    y: target[1].floor() as i32,
                    z: target[2].floor() as i32,
                };
                let goal_changed = active_goal()
                    .lock()
                    .expect("Sextant goal state poisoned")
                    .is_none_or(|goal| goal != target);
                if goal_changed {
                    *active_goal().lock().expect("Sextant goal state poisoned") = Some(target);
                    if server_side {
                        if let Some(player) = scope {
                            with_server_navigation(player, |navigation| {
                                navigation.set_goal(Goal::Position(target));
                            });
                        }
                    } else {
                        client_navigation()
                            .lock()
                            .expect("Sextant navigation state poisoned")
                            .set_goal(Goal::Position(target));
                    }
                }
            }
        }
        return;
    }
    let Some(level) = level else {
        return;
    };
    let current_block = Position {
        x: current[0].floor() as i32,
        y: current[1].floor() as i32,
        z: current[2].floor() as i32,
    };
    let mut task_state = active_task().lock().expect("Sextant task state poisoned");
    let Some(task) = task_state.as_mut() else {
        return;
    };
    let legit_mine = matches!(task, ActiveTask::Mine { .. }) && navigation_settings().legit_mine;
    let mut hold_follow = false;
    let mut stop_follow = false;
    let goal = match task {
        ActiveTask::Find {
            block,
            target,
            last_scan,
        }
        | ActiveTask::Mine {
            block,
            target,
            last_scan,
            ..
        } => {
            if last_scan.is_some_and(|last| last.elapsed() < Duration::from_millis(250)) {
                return;
            }
            *last_scan = Some(Instant::now());
            if target.is_none() {
                let blacklist = blacklists()
                    .lock()
                    .expect("Sextant blacklist state poisoned")
                    .get(&scope)
                    .cloned()
                    .unwrap_or_default();
                *target = observation::find_block(
                    host,
                    level,
                    current_block,
                    FIND_RADIUS,
                    block,
                    &blacklist,
                    legit_mine,
                );
            }
            let Some(found) = *target else {
                return;
            };
            Position {
                x: found.x,
                y: found.y + 1,
                z: found.z,
            }
        }
        ActiveTask::Farm {
            crop,
            target_crop,
            target,
            last_scan,
            range,
            ..
        } => {
            if last_scan.is_some_and(|last| last.elapsed() < Duration::from_millis(250)) {
                return;
            }
            *last_scan = Some(Instant::now());
            if target.is_none() {
                *target = observation::find_mature_crop(host, level, current_block, *range, crop);
                if crop == "*" {
                    if let Some(found) = *target {
                        if let Some(block) = level
                            .block(host, [found.x, found.y, found.z])
                            .and_then(|block| block.id(host))
                            .and_then(observation::crop_name_for_block)
                        {
                            *target_crop = Some(block.to_owned());
                        }
                    }
                }
            }
            let Some(found) = *target else {
                return;
            };
            Position {
                x: found.x,
                y: found.y + 1,
                z: found.z,
            }
        }
        ActiveTask::ClearArea {
            radius,
            target,
            last_scan,
        } => {
            if last_scan.is_some_and(|last| last.elapsed() < Duration::from_millis(250)) {
                return;
            }
            *last_scan = Some(Instant::now());
            if target.is_none() {
                *target = observation::find_non_air(host, level, current_block, *radius);
            }
            let Some(found) = *target else {
                return;
            };
            Position {
                x: found.x,
                y: found.y + 1,
                z: found.z,
            }
        }
        ActiveTask::ClearSelection {
            min,
            max,
            target,
            last_scan,
        } => {
            if last_scan.is_some_and(|last| last.elapsed() < Duration::from_millis(250)) {
                return;
            }
            *last_scan = Some(Instant::now());
            if target.is_none() {
                *target = observation::find_non_air_box(host, level, *min, *max);
            }
            let Some(found) = *target else {
                return;
            };
            Position {
                x: found.x,
                y: found.y + 1,
                z: found.z,
            }
        }
        ActiveTask::Axis { step } => Position {
            x: current_block.x.saturating_add(step[0]),
            y: current_block.y.saturating_add(step[1]),
            z: current_block.z.saturating_add(step[2]),
        },
        ActiveTask::Explore {
            origin,
            target,
            step,
        } => {
            if origin.is_none() {
                *origin = Some(current_block);
            }
            if target.is_none() {
                let Some(origin) = *origin else {
                    return;
                };
                *target = Some(next_explore_target(host, level, origin, *step, scope));
            }
            let Some(target) = *target else {
                return;
            };
            target
        }
        ActiveTask::Follow { player } => {
            let Some(target) = host
                .player(*player)
                .and_then(|target| target.entity().position(host))
            else {
                return;
            };
            let target = follow_offset_position(target);
            if !within_follow_max_distance(
                current,
                target,
                navigation_settings().follow_target_max_distance,
            ) {
                stop_follow = true;
            } else if within_follow_radius(current, target, navigation_settings().follow_radius) {
                hold_follow = true;
            }
            Position {
                x: target[0].floor() as i32,
                y: target[1].floor() as i32,
                z: target[2].floor() as i32,
            }
        }
        ActiveTask::FollowPlayers { target, allowed } => {
            if target.is_none() {
                let mut nearest: Option<(f64, u128)> = None;
                let _ = level.visit_online_players(host, &mut |candidate| {
                    if scope == Some(candidate.uuid()) {
                        return ControlFlow::Continue(());
                    }
                    let Some(position) = candidate.entity().position(host) else {
                        return ControlFlow::Continue(());
                    };
                    let distance = (position[0] - current[0]).powi(2)
                        + (position[1] - current[1]).powi(2)
                        + (position[2] - current[2]).powi(2);
                    if !within_follow_max_distance(
                        current,
                        position,
                        navigation_settings().follow_target_max_distance,
                    ) {
                        return ControlFlow::Continue(());
                    }
                    let uuid = candidate.uuid();
                    if allowed
                        .as_ref()
                        .is_some_and(|allowed| !allowed.contains(&uuid))
                    {
                        return ControlFlow::Continue(());
                    }
                    let should_replace = nearest.is_none_or(|(best, best_uuid)| {
                        distance < best || (distance == best && uuid < best_uuid)
                    });
                    if should_replace {
                        nearest = Some((distance, uuid));
                    }
                    ControlFlow::Continue(())
                });
                *target = nearest.map(|(_, uuid)| uuid);
            }
            let Some(target_position) = target
                .and_then(|target| host.player(target))
                .and_then(|target| target.entity().position(host))
            else {
                *target = None;
                return;
            };
            let offset_target = follow_offset_position(target_position);
            if !within_follow_max_distance(
                current,
                offset_target,
                navigation_settings().follow_target_max_distance,
            ) {
                *target = None;
                return;
            }
            if within_follow_radius(current, offset_target, navigation_settings().follow_radius) {
                hold_follow = true;
            }
            Position {
                x: offset_target[0].floor() as i32,
                y: offset_target[1].floor() as i32,
                z: offset_target[2].floor() as i32,
            }
        }
        ActiveTask::FollowEntities { selectors, target } => {
            if target.is_none() {
                let mut nearest: Option<(f64, u32, mod_api::EntityRef)> = None;
                let _ = level.visit_all_entities(host, &mut |candidate| {
                    let Some(position) = candidate.position(host) else {
                        return ControlFlow::Continue(());
                    };
                    let distance = (position[0] - current[0]).powi(2)
                        + (position[1] - current[1]).powi(2)
                        + (position[2] - current[2]).powi(2);
                    if !within_follow_max_distance(
                        current,
                        position,
                        navigation_settings().follow_target_max_distance,
                    ) {
                        return ControlFlow::Continue(());
                    }
                    if distance <= 1.0 {
                        return ControlFlow::Continue(());
                    }
                    if !selectors.is_empty() {
                        let Some(kind) = candidate.kind(host) else {
                            return ControlFlow::Continue(());
                        };
                        let Some(type_name) = kind.id(host) else {
                            return ControlFlow::Continue(());
                        };
                        let type_name = type_name.as_str();
                        let type_name = type_name.strip_prefix("minecraft:").unwrap_or(type_name);
                        if !selectors.iter().any(|selector| {
                            let selector = selector.strip_prefix("minecraft:").unwrap_or(selector);
                            type_name.eq_ignore_ascii_case(selector)
                        }) {
                            return ControlFlow::Continue(());
                        }
                    }
                    let id = candidate.id();
                    let should_replace = nearest.is_none_or(|(best, best_id, _)| {
                        distance < best || (distance == best && id < best_id)
                    });
                    if should_replace {
                        nearest = Some((distance, id, candidate));
                    }
                    ControlFlow::Continue(())
                });
                *target = nearest.map(|(_, _, entity)| entity);
            }
            let Some(target_position) = target.and_then(|target| target.position(host)) else {
                *target = None;
                return;
            };
            let offset_target = follow_offset_position(target_position);
            if !within_follow_max_distance(
                current,
                offset_target,
                navigation_settings().follow_target_max_distance,
            ) {
                *target = None;
                return;
            }
            if within_follow_radius(current, offset_target, navigation_settings().follow_radius) {
                hold_follow = true;
            }
            Position {
                x: offset_target[0].floor() as i32,
                y: offset_target[1].floor() as i32,
                z: offset_target[2].floor() as i32,
            }
        }
        ActiveTask::Tunnel {
            height,
            width,
            length,
            origin,
            direction,
            index,
            target,
        } => {
            if origin.is_none() {
                *origin = Some(current_block);
                *direction = Some(tunnel_direction(rotation));
            }
            let Some(origin) = *origin else {
                return;
            };
            let Some(direction) = *direction else {
                return;
            };
            let height = (*height).max(1);
            let width = (*width).max(1);
            let stride = height.saturating_mul(width).max(1);
            let depth = *index / stride;
            if length.is_some_and(|length| depth >= length) {
                return;
            }
            let column = *index % stride;
            let lateral = column % width;
            let vertical = column / width;
            let perpendicular = [-direction[2], 0, direction[0]];
            if target.is_none() {
                *target = Some(Position {
                    x: origin
                        .x
                        .saturating_add(direction[0].saturating_mul(depth as i32 + 1))
                        .saturating_add(perpendicular[0].saturating_mul(lateral as i32)),
                    y: origin.y.saturating_add(vertical as i32),
                    z: origin
                        .z
                        .saturating_add(direction[2].saturating_mul(depth as i32 + 1))
                        .saturating_add(perpendicular[2].saturating_mul(lateral as i32)),
                });
            }
            current_block
        }
        ActiveTask::Build { placements, index } => {
            let Some(placement) = placements.get(*index) else {
                return;
            };
            Position {
                x: placement.position.x,
                y: placement.position.y.saturating_add(1),
                z: placement.position.z,
            }
        }
        ActiveTask::Surface { target } => {
            if target.is_none() {
                *target = observation::surface_position(host, level, current_block);
            }
            let Some(target) = *target else {
                return;
            };
            target
        }
        ActiveTask::ThisWay { distance, target } => {
            if target.is_none() {
                let direction = tunnel_direction(rotation);
                *target = Some(Position {
                    x: current_block
                        .x
                        .saturating_add(direction[0].saturating_mul(*distance)),
                    y: current_block.y,
                    z: current_block
                        .z
                        .saturating_add(direction[2].saturating_mul(*distance)),
                });
            }
            let Some(target) = *target else {
                return;
            };
            target
        }
    };
    if stop_follow {
        drop(task_state);
        *active_task().lock().expect("Sextant task state poisoned") = None;
        *active_pathing()
            .lock()
            .expect("Sextant pathing state poisoned") = false;
        stop_navigation_for_scope(scope);
        return;
    }
    if hold_follow {
        return;
    }
    *active_goal().lock().expect("Sextant goal state poisoned") = Some(goal);
    if server_side {
        if let Some(player) = scope {
            with_server_navigation(player, |navigation| {
                navigation.set_goal(Goal::Position(goal));
            });
        }
    } else {
        client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .set_goal(Goal::Position(goal));
    }
}

fn finish_block_task() {
    let mut task = active_task().lock().expect("Sextant task state poisoned");
    match task.as_mut() {
        Some(ActiveTask::Mine {
            target,
            last_scan,
            remaining,
            ..
        }) => {
            if let Some(remaining) = remaining {
                if *remaining <= 1 {
                    *task = None;
                    return;
                }
                *remaining -= 1;
            }
            *target = None;
            *last_scan = None;
        }
        Some(ActiveTask::Farm {
            target,
            target_crop,
            last_scan,
            remaining,
            ..
        }) => {
            if let Some(remaining) = remaining {
                if *remaining <= 1 {
                    *task = None;
                    return;
                }
                *remaining -= 1;
            }
            *target = None;
            *target_crop = None;
            *last_scan = None;
        }
        Some(ActiveTask::ClearArea {
            target, last_scan, ..
        }) => {
            *target = None;
            *last_scan = None;
        }
        Some(ActiveTask::ClearSelection {
            target, last_scan, ..
        }) => {
            *target = None;
            *last_scan = None;
        }
        Some(ActiveTask::Find { .. }) => *task = None,
        Some(ActiveTask::Tunnel {
            height,
            width,
            length,
            index,
            target,
            ..
        }) => {
            *target = None;
            *index = index.saturating_add(1);
            let total = (*height)
                .max(1)
                .saturating_mul((*width).max(1))
                .saturating_mul(length.unwrap_or(u32::MAX));
            if length.is_some_and(|_| *index >= total) {
                *task = None;
            }
        }
        _ => {}
    }
}

fn finish_navigation_task() {
    let mut task = active_task().lock().expect("Sextant task state poisoned");
    match task.as_mut() {
        Some(
            ActiveTask::Find { .. }
            | ActiveTask::Surface { .. }
            | ActiveTask::Build { .. }
            | ActiveTask::ThisWay { .. },
        ) => {
            *task = None;
        }
        Some(ActiveTask::Tunnel { target, .. }) => *target = None,
        Some(ActiveTask::Explore { target, step, .. }) => {
            *target = None;
            *step = step.saturating_add(1);
        }
        Some(ActiveTask::FollowPlayers { target, .. }) => *target = None,
        Some(ActiveTask::FollowEntities { target, .. }) => *target = None,
        _ => {}
    }
}

fn active_mine_target() -> Option<Position> {
    match *active_task().lock().expect("Sextant task state poisoned") {
        Some(ActiveTask::Mine {
            target: Some(target),
            ..
        }) => Some(target),
        Some(ActiveTask::Tunnel {
            target: Some(target),
            ..
        }) => Some(target),
        Some(ActiveTask::Farm {
            target: Some(target),
            ..
        }) => Some(target),
        Some(ActiveTask::ClearArea {
            target: Some(target),
            ..
        }) => Some(target),
        Some(ActiveTask::ClearSelection {
            target: Some(target),
            ..
        }) => Some(target),
        _ => None,
    }
}

fn active_farm_target() -> Option<(Position, String)> {
    match &*active_task().lock().expect("Sextant task state poisoned") {
        Some(ActiveTask::Farm {
            crop,
            target_crop,
            target: Some(target),
            ..
        }) => Some((*target, target_crop.as_deref().unwrap_or(crop).to_owned())),
        _ => None,
    }
}

fn replant_crop(
    server: &mut dyn ServerHost,
    level: LevelRef,
    player: mod_api::PlayerRef,
    position: Position,
    crop: &str,
) {
    let Some((block, _maximum_age, seed)) = observation::crop_spec(crop) else {
        return;
    };
    let Some((slot, stack)) = find_seed_slot(server, player, seed) else {
        return;
    };
    let state_name = format!("minecraft:{block}[age=0]");
    let Some(state) = mod_api::prelude::BlockStatesHost::block_state_id(server, &state_name) else {
        return;
    };
    let Ok(true) = level.set_block(
        server,
        [position.x, position.y, position.z],
        state,
        mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS,
    ) else {
        return;
    };
    let replacement = if stack.count() > 1 {
        let mut stack = stack;
        if stack.set_count(stack.count() - 1).is_err() {
            return;
        }
        Some(stack)
    } else {
        None
    };
    let _ = player.set_inventory_slot(server, slot, replacement);
}

fn find_seed_slot(
    server: &mut dyn ServerHost,
    player: mod_api::PlayerRef,
    seed: &str,
) -> Option<(u32, mod_api::ItemStack)> {
    player.with_inventory(server, |inventory| {
        inventory.iter().find_map(|(slot, stack)| {
            let id = stack.item().id(server)?;
            let id = id.strip_prefix("minecraft:").unwrap_or(id);
            (id == seed).then(|| Some((slot, stack.project()?)))?
        })
    })?
}

fn active_build_target() -> Option<BuildPlacement> {
    match &*active_task().lock().expect("Sextant task state poisoned") {
        Some(ActiveTask::Build { placements, index }) => placements.get(*index).cloned(),
        _ => None,
    }
}

fn place_build_block(
    server: &mut dyn ServerHost,
    level: LevelRef,
    player: mod_api::PlayerRef,
    placement: &BuildPlacement,
) -> bool {
    let Some(state) = mod_api::prelude::BlockStatesHost::block_state_id(server, &placement.block)
    else {
        return true;
    };
    if level
        .block_state(
            server,
            [
                placement.position.x,
                placement.position.y,
                placement.position.z,
            ],
        )
        .is_some_and(|existing| existing == state)
    {
        return true;
    }
    let block_name = placement
        .block
        .split_once('[')
        .map_or(placement.block.as_str(), |(name, _)| name);
    let block_name = block_name.strip_prefix("minecraft:").unwrap_or(block_name);
    let material = if player.is_creative(server).unwrap_or(false) {
        None
    } else {
        let Some(material) = find_seed_slot(server, player, block_name) else {
            *active_goal().lock().expect("Sextant goal state poisoned") = None;
            *active_task().lock().expect("Sextant task state poisoned") = None;
            return true;
        };
        Some(material)
    };
    let original_stack = material.as_ref().map(|(_, stack)| stack.clone());
    if let Some((slot, stack)) = material.as_ref() {
        let replacement = if stack.count() > 1 {
            let mut stack = stack.clone();
            if stack.set_count(stack.count() - 1).is_err() {
                return true;
            }
            Some(stack)
        } else {
            None
        };
        if player
            .set_inventory_slot(server, *slot, replacement)
            .is_err()
        {
            return false;
        }
    }
    if level
        .set_block(
            server,
            [
                placement.position.x,
                placement.position.y,
                placement.position.z,
            ],
            state,
            mod_api::BlockUpdateFlags::NEIGHBORS | mod_api::BlockUpdateFlags::CLIENTS,
        )
        .is_err()
    {
        if let Some((slot, _)) = material {
            if let Some(original_stack) = original_stack {
                let _ = player.set_inventory_slot(server, slot, Some(original_stack));
            }
        }
        return false;
    }
    true
}

fn advance_build_task() {
    let mut task = active_task().lock().expect("Sextant task state poisoned");
    let Some(ActiveTask::Build { placements, index }) = task.as_mut() else {
        return;
    };
    *index = index.saturating_add(1);
    if *index >= placements.len() {
        *task = None;
    }
}

fn follow_target_position(host: &dyn mod_api::Host, task: &ActiveTask) -> Option<[f64; 3]> {
    let target = match task {
        ActiveTask::Follow { player } => host
            .player(*player)
            .and_then(|player| player.entity().position(host)),
        ActiveTask::FollowPlayers { target, .. } => target
            .and_then(|target| host.player(target))
            .and_then(|player| player.entity().position(host)),
        ActiveTask::FollowEntities { target, .. } => {
            target.as_ref().and_then(|target| target.position(host))
        }
        _ => None,
    }?;
    Some(follow_offset_position(target))
}

fn follow_offset_position(target: [f64; 3]) -> [f64; 3] {
    let settings = navigation_settings();
    offset_position(
        target,
        settings.follow_offset_distance,
        settings.follow_offset_direction,
    )
}

fn offset_position(target: [f64; 3], distance: f64, direction: f32) -> [f64; 3] {
    let angle = f64::from(direction).to_radians();
    [
        target[0] + angle.sin() * distance,
        target[1],
        target[2] + angle.cos() * distance,
    ]
}

fn at_goal(current: [f64; 3], target: Position) -> bool {
    navigation::direct_step(current, target) == [0.0; 3]
}

fn within_follow_radius(current: [f64; 3], target: [f64; 3], radius: u32) -> bool {
    let dx = current[0] - target[0];
    let dz = current[2] - target[2];
    dx.is_finite() && dz.is_finite() && dx.mul_add(dx, dz * dz) <= f64::from(radius).powi(2)
}

fn within_follow_max_distance(current: [f64; 3], target: [f64; 3], max_distance: u32) -> bool {
    max_distance == 0
        || (current[0] - target[0]).powi(2)
            + (current[1] - target[1]).powi(2)
            + (current[2] - target[2]).powi(2)
            <= f64::from(max_distance).powi(2)
}

fn client_step(
    host: &dyn ClientHost,
    level: Option<LevelRef>,
    current: [f64; 3],
    target: Position,
) -> ([f64; 3], bool) {
    let mut engine = client_navigation()
        .lock()
        .expect("Sextant navigation state poisoned");
    if matches!(engine.state(), NavigationState::Idle) {
        engine.set_goal(Goal::Position(target));
    }
    planned_step(host, level, current, target, &mut engine)
}

fn server_step(
    host: &dyn ServerHost,
    level: Option<LevelRef>,
    current: [f64; 3],
    target: Position,
    player: u128,
) -> ([f64; 3], bool) {
    with_server_navigation(player, |engine| {
        if matches!(engine.state(), NavigationState::Idle) {
            engine.set_goal(Goal::Position(target));
        }
        planned_step(host, level, current, target, engine)
    })
}

fn planned_step(
    host: &dyn mod_api::Host,
    level: Option<LevelRef>,
    current: [f64; 3],
    target: Position,
    engine: &mut NavigationEngine,
) -> ([f64; 3], bool) {
    let current_block = Position {
        x: current[0].floor() as i32,
        y: current[1].floor() as i32,
        z: current[2].floor() as i32,
    };
    let near_target = (target.x - current_block.x).abs() <= LOCAL_PLAN_RADIUS
        && (target.y - current_block.y).abs() <= LOCAL_PLAN_RADIUS
        && (target.z - current_block.z).abs() <= LOCAL_PLAN_RADIUS;
    let Some(level) = level.filter(|_| near_target) else {
        return (navigation::direct_step(current, target), false);
    };
    let grid = observation::observe_walk_grid(
        host,
        level,
        current_block,
        LOCAL_PLAN_RADIUS,
        LOCAL_PLAN_RADIUS,
        &navigation_settings(),
    );
    match engine.tick(&grid, current_block).1 {
        NavigationStep::MoveTo(next) => (
            navigation::direct_step(current, next),
            jump_required(current_block, next, &navigation_settings()),
        ),
        NavigationStep::Arrived | NavigationStep::Hold => ([0.0; 3], false),
    }
}

fn jump_required(current: Position, next: Position, settings: &NavigationSettings) -> bool {
    if !settings.allow_jump {
        return false;
    }
    let horizontal_distance = current.x.abs_diff(next.x) + current.z.abs_diff(next.z);
    let diagonal = current.x != next.x && current.z != next.z;
    (!settings.assume_step && next.y > current.y)
        || (settings.allow_parkour && next.y == current.y && horizontal_distance == 2)
        || (settings.sprint_jumping
            && next.y == current.y
            && (horizontal_distance == 1 || (diagonal && horizontal_distance == 2))
            && (!diagonal || settings.sprint_jumping_diagonals))
}

fn set_server_jumping(server: &mut dyn ServerHost, entity: mod_api::EntityRef, jumping: bool) {
    if let Some(living) = server.living(entity) {
        let _ = living.set_is_jumping(server, jumping);
    }
}

fn update_agent_state(current: [f64; 3], moved: [f64; 3], player: Option<u128>) {
    let position = Some(Position {
        x: (current[0] + moved[0]).floor() as i32,
        y: (current[1] + moved[1]).floor() as i32,
        z: (current[2] + moved[2]).floor() as i32,
    });
    let remaining = match player {
        Some(player) => navigation_remaining_state(server_navigation_state(player)),
        None => navigation_remaining(client_navigation()),
    };
    if active_goal()
        .lock()
        .expect("Sextant goal state poisoned")
        .is_none()
        && active_task()
            .lock()
            .expect("Sextant task state poisoned")
            .is_none()
    {
        *active_pathing()
            .lock()
            .expect("Sextant pathing state poisoned") = false;
    }
    let state = AgentState {
        position,
        active: moved != [0.0; 3],
        goal: *active_goal().lock().expect("Sextant goal state poisoned"),
        pathing: *active_pathing()
            .lock()
            .expect("Sextant pathing state poisoned"),
        remaining,
        task: active_task_name(),
        paused: *active_paused()
            .lock()
            .expect("Sextant pause state poisoned"),
    };
    match player {
        Some(player) => control_hub().update_state_for_player(player, state),
        None => control_hub().update_state(state),
    }
}

fn navigation_remaining(engine: &Mutex<NavigationEngine>) -> Option<usize> {
    let state = engine
        .lock()
        .expect("Sextant navigation state poisoned")
        .state();
    navigation_remaining_state(state)
}

fn navigation_remaining_state(state: NavigationState) -> Option<usize> {
    match state {
        NavigationState::Walking { remaining, .. } => (remaining > 0).then_some(remaining),
        NavigationState::Idle | NavigationState::Complete { .. } | NavigationState::Failed(_) => {
            None
        }
    }
}

fn route_progress_text(player: Option<u128>) -> Text {
    let remaining = match player {
        Some(player) => navigation_remaining_state(server_navigation_state(player)),
        None => navigation_remaining(client_navigation()),
    };
    match remaining {
        Some(remaining) => {
            Text::translate("sextant.eta", vec![Text::literal(&remaining.to_string())])
        }
        None => Text::translate("sextant.eta.none", Vec::new()),
    }
}

fn process_text(player: Option<u128>) -> Text {
    let remaining = match player {
        Some(player) => navigation_remaining_state(server_navigation_state(player)),
        None => navigation_remaining(client_navigation()),
    }
    .map_or_else(|| "none".to_owned(), |remaining| remaining.to_string());
    let task = active_task_name().unwrap_or_else(|| "idle".to_owned());
    Text::translate(
        "sextant.process",
        vec![Text::literal(&task), Text::literal(&remaining)],
    )
}

fn paused_text() -> Text {
    let paused = *active_paused()
        .lock()
        .expect("Sextant pause state poisoned");
    Text::translate(
        "sextant.paused",
        vec![Text::literal(if paused { "true" } else { "false" })],
    )
}

fn active_task_name() -> Option<String> {
    let task = active_task().lock().expect("Sextant task state poisoned");
    Some(
        match task.as_ref()? {
            ActiveTask::Find { .. } => "find",
            ActiveTask::Mine { .. } => "mine",
            ActiveTask::ClearArea { .. } => "cleararea",
            ActiveTask::ClearSelection { .. } => "cleararea",
            ActiveTask::Farm { .. } => "farm",
            ActiveTask::Axis { .. } => "axis",
            ActiveTask::Explore { .. } => "explore",
            ActiveTask::Follow { .. } => "follow",
            ActiveTask::FollowPlayers { .. } => "follow",
            ActiveTask::FollowEntities { .. } => "follow",
            ActiveTask::Tunnel { .. } => "tunnel",
            ActiveTask::Build { .. } => "build",
            ActiveTask::Surface { .. } => "surface",
            ActiveTask::ThisWay { .. } => "thisway",
        }
        .to_owned(),
    )
}

fn apply_client_elytra(client: &mut dyn ClientHost, player: mod_api::PlayerRef, args: &[String]) {
    if args.first().is_some_and(|action| action == "launch") {
        let _ = client.start_local_player_gliding();
    } else if args.first().is_some_and(|action| action == "boost") {
        let entity = player.entity();
        let Some(look) = entity.view_vector(client) else {
            return;
        };
        let velocity = entity.velocity(client).unwrap_or([0.0; 3]);
        let _ = client.set_local_player_velocity([
            velocity[0] + look[0] * 1.2,
            velocity[1] + look[1] * 1.2,
            velocity[2] + look[2] * 1.2,
        ]);
    }
}

fn apply_client_help(client: &mut dyn ClientHost, args: &[String]) {
    if let Some(name) = args.first() {
        if let Some(command) = commands::find_command(name) {
            let _ = client.chat_line(Text::translate(
                "sextant.help.command",
                vec![Text::literal(command.name), Text::literal(command.usage)],
            ));
        }
        return;
    }
    for command in commands::command_catalog() {
        let _ = client.chat_line(Text::translate(
            "sextant.help.command",
            vec![Text::literal(command.name), Text::literal(command.usage)],
        ));
    }
}

fn apply_client_status(client: &mut dyn ClientHost, player: mod_api::PlayerRef) {
    let position = player.entity().position(client);
    let _ = client.chat_line(status_text(position));
}

fn apply_client_come(client: &mut dyn ClientHost) {
    let Some(camera) = client.camera() else {
        return;
    };
    begin_goal(block_position(camera.position));
}

fn forward_client_look(client: &mut dyn ClientHost, args: &[String]) {
    if args.len() != 2 || args[0].parse::<f32>().is_err() || args[1].parse::<f32>().is_err() {
        return;
    }
    let _ = client.send_chat(&format!("/sextant look {} {}", args[0], args[1]));
}

fn forward_client_follow(client: &mut dyn ClientHost, args: &[String]) {
    if args.is_empty() {
        return;
    }
    let _ = client.send_chat(&format!("/sextant follow {}", args.join(" ")));
}

fn forward_client_server_command(client: &mut dyn ClientHost, name: &str, args: &[String]) {
    let command = if args.is_empty() {
        format!("/sextant {name}")
    } else {
        format!("/sextant {name} {}", args.join(" "))
    };
    let _ = client.send_chat(&command);
}

fn apply_client_crosshair_click(client: &mut dyn ClientHost) {
    let Some(target) = client.crosshair_target() else {
        return;
    };
    let target = match target {
        mod_api::CrosshairTarget::Block { pos, .. } => Position {
            x: pos.x,
            y: pos.y.saturating_add(1),
            z: pos.z,
        },
        mod_api::CrosshairTarget::Entity { entity, .. } => {
            let Some(position) = entity.position(client) else {
                return;
            };
            block_position(position)
        }
        _ => return,
    };
    begin_goal(target);
}

fn apply_client_crosshair_action(client: &mut dyn ClientHost, use_item: bool) {
    let Some(player) = client.local_player() else {
        return;
    };
    let Some(target) = client.crosshair_target() else {
        return;
    };
    match target {
        mod_api::CrosshairTarget::Block { pos, .. } => {
            let _ = client_block_action(
                client,
                player,
                Position {
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                },
                use_item,
                None,
            );
        }
        mod_api::CrosshairTarget::Entity { .. } => {
            set_client_key(
                client,
                if use_item { "key.use" } else { "key.attack" },
                true,
            );
        }
        _ => set_client_key(
            client,
            if use_item { "key.use" } else { "key.attack" },
            true,
        ),
    }
}

fn click_client_key(client: &mut dyn ClientHost, name: &str) {
    if let Ok(mapping) = client.vanilla_key_mapping(name) {
        let _ = mapping.click(client);
    }
}

fn apply_client_version(client: &mut dyn ClientHost) {
    let _ = client.chat_line(Text::translate("sextant.version", Vec::new()));
}

fn apply_client_setting_get(client: &mut dyn ClientHost, name: &str) {
    if let Some(value) = setting_value_text(name) {
        let _ = client.chat_line(value);
    }
}

fn apply_client_modified(client: &mut dyn ClientHost) {
    let settings = navigation_settings();
    let names = settings.modified_names();
    if names.is_empty() {
        let _ = client.chat_line(Text::translate("sextant.settings.none", Vec::new()));
        return;
    }
    for name in names {
        if let Some(value) = setting_value_text(name) {
            let _ = client.chat_line(value);
        }
    }
}

fn apply_client_settings_list(client: &mut dyn ClientHost) {
    let settings = navigation_settings();
    for name in NavigationSettings::names() {
        if let Some(value) = settings.get(name) {
            let value = match value {
                SettingValue::Bool(value) => value.to_string(),
                SettingValue::Number(value) => value.to_string(),
            };
            let _ = client.chat_line(Text::translate(
                "sextant.setting.value",
                vec![Text::literal(*name), Text::literal(&value)],
            ));
        }
    }
}

fn apply_client_waypoint_list(client: &mut dyn ClientHost, scope: Option<u128>, tag: Option<&str>) {
    let names = waypoint_names(scope, tag);
    if names.is_empty() {
        let _ = client.chat_line(Text::translate("sextant.waypoints.none", Vec::new()));
    } else {
        let _ = client.chat_line(Text::translate(
            "sextant.waypoints.list",
            vec![Text::literal(&names.join(", "))],
        ));
    }
}

fn apply_client_waypoint_info(client: &mut dyn ClientHost, scope: Option<u128>, names: &[String]) {
    let Some(name) = waypoint_key(names) else {
        return;
    };
    let Some(position) = waypoint_position(scope, &name) else {
        let _ = client.chat_line(Text::translate("sextant.waypoints.none", Vec::new()));
        return;
    };
    let _ = client.chat_line(Text::translate(
        "sextant.waypoint.info",
        vec![
            Text::literal(&name),
            Text::literal(&format!("{} {} {}", position.x, position.y, position.z)),
        ],
    ));
}

fn apply_client_selection_get(client: &mut dyn ClientHost, scope: Option<u128>) {
    let Some((min, max)) = selection_bounds(scope) else {
        let _ = client.chat_line(Text::translate("sextant.selection.none", Vec::new()));
        return;
    };
    let _ = client.chat_line(Text::translate(
        "sextant.selection.bounds",
        vec![
            Text::literal(&format!("{} {} {}", min.x, min.y, min.z)),
            Text::literal(&format!("{} {} {}", max.x, max.y, max.z)),
        ],
    ));
}

fn apply_client_reload(client: &mut dyn ClientHost) {
    reload_navigation_settings();
    let _ = client.chat_line(Text::translate("sextant.settings.reloaded", Vec::new()));
}

fn apply_server_help(server: &mut dyn ServerHost, player: mod_api::PlayerRef, args: &[String]) {
    if let Some(name) = args.first() {
        if let Some(command) = commands::find_command(name) {
            let _ = player.tell(
                server,
                Text::translate(
                    "sextant.help.command",
                    vec![Text::literal(command.name), Text::literal(command.usage)],
                ),
            );
        }
        return;
    }
    for command in commands::command_catalog() {
        let _ = player.tell(
            server,
            Text::translate(
                "sextant.help.command",
                vec![Text::literal(command.name), Text::literal(command.usage)],
            ),
        );
    }
}

fn apply_server_status(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    let position = player.entity().position(server);
    let _ = player.tell(server, status_text(position));
}

fn apply_server_version(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    let _ = player.tell(server, Text::translate("sextant.version", Vec::new()));
}

fn apply_server_setting_get(server: &mut dyn ServerHost, player: mod_api::PlayerRef, name: &str) {
    if let Some(value) = setting_value_text(name) {
        let _ = player.tell(server, value);
    }
}

fn apply_server_modified(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    let settings = navigation_settings();
    let names = settings.modified_names();
    if names.is_empty() {
        let _ = player.tell(server, Text::translate("sextant.settings.none", Vec::new()));
        return;
    }
    for name in names {
        if let Some(value) = setting_value_text(name) {
            let _ = player.tell(server, value);
        }
    }
}

fn apply_server_settings_list(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    let settings = navigation_settings();
    for name in NavigationSettings::names() {
        if let Some(value) = settings.get(name) {
            let value = match value {
                SettingValue::Bool(value) => value.to_string(),
                SettingValue::Number(value) => value.to_string(),
            };
            let _ = player.tell(
                server,
                Text::translate(
                    "sextant.setting.value",
                    vec![Text::literal(*name), Text::literal(&value)],
                ),
            );
        }
    }
}

fn apply_server_waypoint_list(
    server: &mut dyn ServerHost,
    player: mod_api::PlayerRef,
    scope: Option<u128>,
    tag: Option<&str>,
) {
    let names = waypoint_names(scope, tag);
    if names.is_empty() {
        let _ = player.tell(
            server,
            Text::translate("sextant.waypoints.none", Vec::new()),
        );
    } else {
        let _ = player.tell(
            server,
            Text::translate(
                "sextant.waypoints.list",
                vec![Text::literal(&names.join(", "))],
            ),
        );
    }
}

fn apply_server_waypoint_info(
    server: &mut dyn ServerHost,
    player: mod_api::PlayerRef,
    scope: Option<u128>,
    names: &[String],
) {
    let Some(name) = waypoint_key(names) else {
        return;
    };
    let Some(position) = waypoint_position(scope, &name) else {
        let _ = player.tell(
            server,
            Text::translate("sextant.waypoints.none", Vec::new()),
        );
        return;
    };
    let _ = player.tell(
        server,
        Text::translate(
            "sextant.waypoint.info",
            vec![
                Text::literal(&name),
                Text::literal(&format!("{} {} {}", position.x, position.y, position.z)),
            ],
        ),
    );
}

fn apply_server_selection_get(
    server: &mut dyn ServerHost,
    player: mod_api::PlayerRef,
    scope: Option<u128>,
) {
    let Some((min, max)) = selection_bounds(scope) else {
        let _ = player.tell(
            server,
            Text::translate("sextant.selection.none", Vec::new()),
        );
        return;
    };
    let _ = player.tell(
        server,
        Text::translate(
            "sextant.selection.bounds",
            vec![
                Text::literal(&format!("{} {} {}", min.x, min.y, min.z)),
                Text::literal(&format!("{} {} {}", max.x, max.y, max.z)),
            ],
        ),
    );
}

fn apply_server_reload(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    reload_navigation_settings();
    let _ = player.tell(
        server,
        Text::translate("sextant.settings.reloaded", Vec::new()),
    );
}

fn apply_server_render(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    let Some(position) = player.entity().position(server) else {
        return;
    };
    let Some(level) = player.level(server) else {
        return;
    };
    let center = [
        position[0].floor() as i32 >> 4,
        position[2].floor() as i32 >> 4,
    ];
    let mut resent = 0_u32;
    for chunk_x in center[0].saturating_sub(2)..=center[0].saturating_add(2) {
        for chunk_z in center[1].saturating_sub(2)..=center[1].saturating_add(2) {
            let Some(chunk) = level.chunk_ref(server, [chunk_x, chunk_z]) else {
                continue;
            };
            if chunk.resend(server).is_ok() {
                resent = resent.saturating_add(1);
            }
        }
    }
    let _ = player.tell(
        server,
        Text::translate("sextant.rendered", vec![Text::literal(&resent.to_string())]),
    );
}

fn apply_server_follow(server: &mut dyn ServerHost, player: mod_api::PlayerRef, args: &[String]) {
    if args == ["players"] {
        begin_task_for_scope(
            ActiveTask::FollowPlayers {
                target: None,
                allowed: None,
            },
            Some(player.uuid()),
        );
        return;
    }
    if args == ["entities"] {
        begin_task_for_scope(
            ActiveTask::FollowEntities {
                selectors: Vec::new(),
                target: None,
            },
            Some(player.uuid()),
        );
        return;
    }
    if args.len() >= 2 && args[0] == "entity" {
        let selectors = args[1..]
            .iter()
            .filter(|selector| !selector.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        if !selectors.is_empty() {
            begin_task_for_scope(
                ActiveTask::FollowEntities {
                    selectors,
                    target: None,
                },
                Some(player.uuid()),
            );
            return;
        }
    }
    let Some(level) = player.level(server) else {
        return;
    };
    let (multiple, targets) = if args.first().is_some_and(|kind| kind == "player") {
        (true, &args[1..])
    } else if args.len() == 1 {
        (false, args)
    } else {
        return;
    };
    let mut wanted = targets
        .iter()
        .filter_map(|target| target.parse::<u128>().ok())
        .collect::<Vec<_>>();
    let names = targets
        .iter()
        .filter(|target| target.parse::<u128>().is_err())
        .collect::<Vec<_>>();
    let _ = level.visit_online_players(server, &mut |candidate| {
        if names.iter().any(|target| {
            candidate
                .name(server)
                .is_some_and(|name| name.eq_ignore_ascii_case(target))
        }) {
            wanted.push(candidate.uuid());
        }
        ControlFlow::Continue(())
    });
    wanted.sort_unstable();
    wanted.dedup();
    if multiple {
        if !wanted.is_empty() {
            begin_task_for_scope(
                ActiveTask::FollowPlayers {
                    target: None,
                    allowed: Some(wanted),
                },
                Some(player.uuid()),
            );
        }
    } else if let Some(uuid) = wanted.first().copied() {
        begin_task_for_scope(ActiveTask::Follow { player: uuid }, Some(player.uuid()));
    }
}

fn apply_server_look(server: &mut dyn ServerHost, player: mod_api::PlayerRef, args: &[String]) {
    let (Ok(yaw), Ok(pitch)) = (args[0].parse::<f32>(), args[1].parse::<f32>()) else {
        return;
    };
    if !yaw.is_finite() || !pitch.is_finite() {
        return;
    }
    let _ = player
        .entity()
        .set_rotation(server, yaw, pitch.clamp(-90.0, 90.0));
}

fn setting_value_text(name: &str) -> Option<Text> {
    let value = navigation_settings().get(name)?;
    let value = match value {
        SettingValue::Bool(value) => value.to_string(),
        SettingValue::Number(value) => value.to_string(),
    };
    Some(Text::translate(
        "sextant.setting.value",
        vec![Text::literal(name), Text::literal(&value)],
    ))
}

fn status_text(position: Option<[f64; 3]>) -> Text {
    let position = position.map_or_else(
        || "unknown".to_owned(),
        |position| {
            format!(
                "{} {} {}",
                position[0].floor() as i32,
                position[1].floor() as i32,
                position[2].floor() as i32
            )
        },
    );
    let goal = active_goal()
        .lock()
        .expect("Sextant goal state poisoned")
        .map_or_else(
            || "none".to_owned(),
            |goal| format!("{} {} {}", goal.x, goal.y, goal.z),
        );
    let task = active_task_name().unwrap_or_else(|| "none".to_owned());
    Text::translate(
        "sextant.status",
        vec![
            Text::literal(&position),
            Text::literal(&goal),
            Text::literal(&task),
        ],
    )
}

fn apply_client_craft(client: &mut dyn ClientHost, args: &[String]) {
    if !navigation_settings().allow_inventory {
        return;
    }
    let Some(item) = args.first() else {
        return;
    };
    let item = if item.contains(':') {
        item.clone()
    } else {
        format!("minecraft:{item}")
    };
    let all = args
        .get(1)
        .is_some_and(|value| matches!(value.as_str(), "all" | "max" | "true"));
    client.transfer_recipe_id(&item, all);
}

fn apply_client_click(client: &mut dyn ClientHost, player: mod_api::PlayerRef, args: &[String]) {
    if !navigation_settings().allow_inventory {
        return;
    }
    let Some(menu) = player.container_menu(client) else {
        return;
    };
    let slot = if args[0].eq_ignore_ascii_case("outside") {
        None
    } else {
        args[0].parse::<usize>().ok()
    };
    let mode = args.get(1).map_or("left", String::as_str);
    let click = match mode.to_ascii_lowercase().as_str() {
        "left" | "pickup" => Some(MenuClick::Pickup {
            slot,
            button: MouseButton::Left,
        }),
        "right" => Some(MenuClick::Pickup {
            slot,
            button: MouseButton::Right,
        }),
        "quick" | "shift" => slot.map(|slot| MenuClick::QuickMove { slot }),
        "throw" => slot.map(|slot| MenuClick::Throw {
            slot,
            whole_stack: args
                .get(2)
                .is_some_and(|value| matches!(value.as_str(), "all" | "true")),
        }),
        "clone" => slot.map(|slot| MenuClick::Clone { slot }),
        "swap" => args
            .get(2)
            .and_then(|value| value.parse::<u8>().ok())
            .filter(|slot| *slot < 9)
            .and_then(|hotbar| {
                slot.map(|slot| MenuClick::Swap {
                    slot,
                    with: SwapWith::Hotbar(hotbar),
                })
            }),
        _ => None,
    };
    let Some(click) = click else {
        return;
    };
    let _ = menu.click(client, &[click]);
}

fn apply_server_mount(server: &mut dyn ServerHost, player: mod_api::PlayerRef, args: &[String]) {
    let entity = player.entity();
    if args.is_empty() {
        let _ = entity.stop_riding(server);
        return;
    }
    let Some(id) = args[0].parse::<u32>().ok() else {
        return;
    };
    let Some(vehicle) = server.entity(id) else {
        return;
    };
    let _ = entity.start_riding(server, vehicle, false);
}

fn apply_server_portal(server: &mut dyn ServerHost, player: mod_api::PlayerRef, args: &[String]) {
    let Some(dimension) = args.first() else {
        return;
    };
    let Some(x) = args.get(1).and_then(|value| value.parse::<f64>().ok()) else {
        return;
    };
    let Some(y) = args.get(2).and_then(|value| value.parse::<f64>().ok()) else {
        return;
    };
    let Some(z) = args.get(3).and_then(|value| value.parse::<f64>().ok()) else {
        return;
    };
    let _ = player
        .entity()
        .teleport_to_level(server, dimension, [x, y, z], None);
}

fn apply_command(name: &str, args: &[String], scope: Option<u128>) {
    match name {
        "forcecancel" | "fc" | "cancel" | "c" if args.is_empty() => {
            *active_goal().lock().expect("Sextant goal state poisoned") = None;
            *active_pathing()
                .lock()
                .expect("Sextant pathing state poisoned") = false;
            *active_task().lock().expect("Sextant task state poisoned") = None;
            *active_paused()
                .lock()
                .expect("Sextant pause state poisoned") = false;
            stop_navigation_for_scope(scope);
        }
        "goal" if args.len() == 1 && matches!(args[0].as_str(), "clear" | "reset") => {
            *active_goal().lock().expect("Sextant goal state poisoned") = None;
            *active_pathing()
                .lock()
                .expect("Sextant pathing state poisoned") = false;
            *active_task().lock().expect("Sextant task state poisoned") = None;
            stop_navigation_for_scope(scope);
        }
        "find" if args.len() == 1 => {
            begin_task_for_scope(
                ActiveTask::Find {
                    block: args[0].clone(),
                    target: None,
                    last_scan: None,
                },
                scope,
            );
        }
        "goto" | "go" if args.len() == 1 => {
            if let Some(target) = waypoint_position(scope, &args[0]) {
                begin_goal_for_scope(target, scope);
            } else if let Some(base) = remembered_position(scope) {
                if let Some(y) = parse_coordinate_or_absolute(&args[0], Some(base.y)) {
                    begin_goal_for_scope(
                        Position {
                            x: base.x,
                            y,
                            z: base.z,
                        },
                        scope,
                    );
                } else {
                    begin_task_for_scope(
                        ActiveTask::Find {
                            block: args[0].clone(),
                            target: None,
                            last_scan: None,
                        },
                        scope,
                    );
                }
            } else {
                begin_task_for_scope(
                    ActiveTask::Find {
                        block: args[0].clone(),
                        target: None,
                        last_scan: None,
                    },
                    scope,
                );
            }
        }
        "goto" | "go" if args.len() == 2 => {
            let Some(base) = remembered_position(scope) else {
                return;
            };
            let (Some(x), Some(z)) = (
                parse_coordinate(&args[0], base.x),
                parse_coordinate(&args[1], base.z),
            ) else {
                return;
            };
            let y = base.y;
            begin_goal_for_scope(Position { x, y, z }, scope);
        }
        "mine" if !args.is_empty() => {
            let Some((block, remaining)) = mine_arguments(args) else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::Mine {
                    block,
                    target: None,
                    last_scan: None,
                    remaining,
                },
                scope,
            );
        }
        "destroy" if !args.is_empty() => {
            let Some((block, remaining)) = mine_arguments(args) else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::Mine {
                    block,
                    target: None,
                    last_scan: None,
                    remaining,
                },
                scope,
            );
        }
        "sel" if (1..=4).contains(&args.len()) => apply_selection_command(args, scope),
        "cleararea" if args.len() == 1 && args[0] == "selection" => {
            let Some((min, max)) = selection_bounds(scope) else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::ClearSelection {
                    min,
                    max,
                    target: None,
                    last_scan: None,
                },
                scope,
            );
        }
        "blacklist" if args.is_empty() => {
            let block = active_task()
                .lock()
                .expect("Sextant task state poisoned")
                .as_ref()
                .and_then(|task| match task {
                    ActiveTask::Find { block, .. } | ActiveTask::Mine { block, .. } => {
                        Some(block.clone())
                    }
                    _ => None,
                });
            if let Some(block) = block {
                apply_blacklist_command(&[block], scope);
                *active_goal().lock().expect("Sextant goal state poisoned") = None;
                stop_navigation_for_scope(scope);
            }
        }
        "blacklist" if (1..=2).contains(&args.len()) => {
            apply_blacklist_command(args, scope);
        }
        "cleararea" if args.len() == 1 => {
            let Some(radius) = args[0]
                .parse::<i32>()
                .ok()
                .filter(|radius| (1..=64).contains(radius))
            else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::ClearArea {
                    radius,
                    target: None,
                    last_scan: None,
                },
                scope,
            );
        }
        "build" | "litematica" | "schematica" if args.len() == 1 || args.len() == 4 => {
            let blueprint = args[0]
                .strip_prefix('@')
                .map_or_else(|| Blueprint::parse(&args[0]), Blueprint::load);
            let Ok(blueprint) = blueprint else {
                return;
            };
            let origin = if args.len() == 4 {
                let Some(origin) = parse_relative_position(&args[1..], remembered_position(scope))
                else {
                    return;
                };
                origin
            } else {
                remembered_position(scope).unwrap_or(Position { x: 0, y: 0, z: 0 })
            };
            let placements = blueprint
                .actions(origin)
                .into_iter()
                .map(|action| BuildPlacement {
                    position: action.position,
                    block: action.block.to_owned(),
                })
                .collect::<Vec<_>>();
            if !placements.is_empty() {
                begin_task_for_scope(
                    ActiveTask::Build {
                        placements,
                        index: 0,
                    },
                    scope,
                );
            }
        }
        "farm" if args.len() >= 2 && args.first().is_some_and(|value| value == "range") => {
            let Some((crop, range)) = farm_range_arguments(&args[1..]) else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::Farm {
                    crop,
                    target_crop: None,
                    target: None,
                    last_scan: None,
                    remaining: None,
                    range,
                },
                scope,
            );
        }
        "farm" if args.len() <= 2 => {
            let Some((crop, remaining)) = farm_arguments(args) else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::Farm {
                    crop,
                    target_crop: None,
                    target: None,
                    last_scan: None,
                    remaining,
                    range: FIND_RADIUS,
                },
                scope,
            );
        }
        "portal" if args.len() == 3 => {
            let Some(target) = parse_position(args) else {
                return;
            };
            begin_goal_for_scope(target, scope);
        }
        "go" if args.len() == 3 => {
            let Some(target) = parse_position(args) else {
                return;
            };
            begin_goal_for_scope(target, scope);
        }
        "goal" if args.len() == 1 => {
            let Some(base) = remembered_position(scope) else {
                return;
            };
            let Some(y) = parse_coordinate_or_absolute(&args[0], Some(base.y)) else {
                return;
            };
            set_goal_only_for_scope(
                Position {
                    x: base.x,
                    y,
                    z: base.z,
                },
                scope,
            );
        }
        "goal" if args.len() == 3 => {
            let Some(target) = parse_relative_position(args, remembered_position(scope)) else {
                return;
            };
            set_goal_only_for_scope(target, scope);
        }
        "goal" if args.len() == 2 => {
            let Some(base) = remembered_position(scope) else {
                return;
            };
            let (Some(x), Some(z)) = (
                parse_coordinate(&args[0], base.x),
                parse_coordinate(&args[1], base.z),
            ) else {
                return;
            };
            let y = base.y;
            set_goal_only_for_scope(Position { x, y, z }, scope);
        }
        "path" if args.is_empty() => start_path(scope),
        "invert" if args.is_empty() => invert_goal(scope),
        "thisway" | "forward" if args.len() == 1 => {
            let Some(distance) = args[0].parse::<i32>().ok() else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::ThisWay {
                    distance: distance.max(0),
                    target: None,
                },
                scope,
            );
        }
        "axis" if args.is_empty() => {
            let Some(current) = remembered_position(scope) else {
                return;
            };
            begin_goal_for_scope(
                nearest_axis_goal(current, navigation_settings().axis_height),
                scope,
            );
        }
        "axis" | "highway" if args.len() == 1 => {
            let Some(step) = axis_step(&args[0]) else {
                return;
            };
            begin_task_for_scope(ActiveTask::Axis { step }, scope);
        }
        "explore" if args.is_empty() => begin_task_for_scope(
            ActiveTask::Explore {
                origin: None,
                target: None,
                step: 0,
            },
            scope,
        ),
        "explore" if args.len() == 2 => {
            let (Ok(x), Ok(z)) = (args[0].parse::<i32>(), args[1].parse::<i32>()) else {
                return;
            };
            let y = remembered_position(scope).map_or(0, |position| position.y);
            begin_task_for_scope(
                ActiveTask::Explore {
                    origin: Some(Position { x, y, z }),
                    target: None,
                    step: 0,
                },
                scope,
            );
        }
        "explorefilter" if args.len() == 1 || args.len() == 2 => {
            apply_explore_filter(args, scope);
        }
        "follow" if args.len() == 1 => {
            let Some(player) = args[0].parse().ok() else {
                return;
            };
            begin_task_for_scope(ActiveTask::Follow { player }, scope);
        }
        "tunnel" if args.is_empty() => begin_task_for_scope(
            ActiveTask::Tunnel {
                height: 2,
                width: 1,
                length: None,
                origin: None,
                direction: None,
                index: 0,
                target: None,
            },
            scope,
        ),
        "tunnel" if args.len() == 3 => {
            let (Ok(height), Ok(width), Ok(length)) = (
                args[0].parse::<u32>(),
                args[1].parse::<u32>(),
                args[2].parse::<u32>(),
            ) else {
                return;
            };
            if height == 0 || width == 0 || length == 0 {
                return;
            }
            begin_task_for_scope(
                ActiveTask::Tunnel {
                    height,
                    width,
                    length: Some(length),
                    origin: None,
                    direction: None,
                    index: 0,
                    target: None,
                },
                scope,
            );
        }
        "surface" | "top" if args.is_empty() => {
            begin_task_for_scope(ActiveTask::Surface { target: None }, scope)
        }
        "waypoint" | "waypoints" | "wp" if args.len() == 2 || args.len() == 3 => {
            apply_waypoint_command_args(&args[0], &args[1..], scope)
        }
        "pause" | "p" | "paws" if args.is_empty() => {
            *active_paused()
                .lock()
                .expect("Sextant pause state poisoned") = true;
        }
        "resume" | "r" | "unpause" | "unpaws" if args.is_empty() => {
            *active_paused()
                .lock()
                .expect("Sextant pause state poisoned") = false;
        }
        "set" if args.len() == 1 && args[0] == "reset" => reset_all_settings(),
        "default" if args.is_empty() => reset_all_settings(),
        "set" if args.len() == 1 && matches!(args[0].as_str(), "list" | "modified" | "save") => {
            if args[0] == "save" {
                persist_navigation_settings(&navigation_settings());
            }
        }
        "setting" | "settings" if args.is_empty() => {}
        "reset" if args.is_empty() => reset_all_settings(),
        "set" if args.len() == 2 && args[0] == "reset" => reset_setting(&args[1]),
        "set" if args.len() == 2 && args[0] == "toggle" => toggle_setting(&args[1]),
        "reload" if args.is_empty() => reload_navigation_settings(),
        "repack" if args.is_empty() => {
            replan_navigation_for_scope(scope);
        }
        "gc" if args.is_empty() => {
            replan_navigation_for_scope(scope);
        }
        "reloadall" if args.is_empty() => {
            reload_navigation_settings();
            replan_navigation_for_scope(scope);
        }
        "saveall" if args.is_empty() => {
            persist_navigation_settings(&navigation_settings());
            let snapshot = waypoints()
                .lock()
                .expect("Sextant waypoint state poisoned")
                .clone();
            persist_waypoints(&snapshot);
        }
        "set" if args.len() == 2 => {
            let Some(value) = parse_setting_value(&args[1]) else {
                return;
            };
            let updated = NAVIGATION_SETTINGS
                .get_or_init(|| Mutex::new(load_navigation_settings()))
                .lock()
                .expect("Sextant settings poisoned")
                .set(&args[0], value)
                .is_ok();
            if updated {
                let settings = navigation_settings();
                persist_navigation_settings(&settings);
                refresh_navigation_settings();
            }
        }
        "modified" | "mod" | "baritone" | "modifiedsettings" if args.is_empty() => {}
        "sel" | "selection" | "s" if (1..=4).contains(&args.len()) => {
            apply_selection_command(args, scope)
        }
        name if args.is_empty() => toggle_setting(name),
        _ => {}
    }
}

fn reset_all_settings() {
    let settings = NavigationSettings::default();
    *NAVIGATION_SETTINGS
        .get_or_init(|| Mutex::new(settings.clone()))
        .lock()
        .expect("Sextant settings poisoned") = settings.clone();
    persist_navigation_settings(&settings);
    refresh_navigation_settings();
}

fn reload_navigation_settings() {
    let settings = load_navigation_settings();
    let initial_settings = settings.clone();
    *NAVIGATION_SETTINGS
        .get_or_init(|| Mutex::new(initial_settings))
        .lock()
        .expect("Sextant settings poisoned") = settings;
    refresh_navigation_settings();
}

fn reset_setting(name: &str) {
    let defaults = NavigationSettings::default();
    let Some(value) = defaults.get(name) else {
        return;
    };
    let updated = NAVIGATION_SETTINGS
        .get_or_init(|| Mutex::new(load_navigation_settings()))
        .lock()
        .expect("Sextant settings poisoned")
        .set(name, value)
        .is_ok();
    if updated {
        let settings = navigation_settings();
        persist_navigation_settings(&settings);
        refresh_navigation_settings();
    }
}

fn toggle_setting(name: &str) {
    let updated = NAVIGATION_SETTINGS
        .get_or_init(|| Mutex::new(load_navigation_settings()))
        .lock()
        .expect("Sextant settings poisoned")
        .toggle(name)
        .is_ok();
    if updated {
        let settings = navigation_settings();
        persist_navigation_settings(&settings);
        refresh_navigation_settings();
    }
}

fn apply_waypoint_command(action: &str, name: &str, scope: Option<u128>) {
    apply_waypoint_command_args(action, &[name.to_owned()], scope);
}

fn apply_waypoint_command_args(action: &str, names: &[String], scope: Option<u128>) {
    if action == "clear" {
        if let Some(tag) = names.first() {
            clear_waypoints(scope, tag);
        }
        return;
    }
    let Some(name) = waypoint_key(names) else {
        return;
    };
    match action {
        "save" => {
            let Some(position) = remembered_position(scope) else {
                return;
            };
            save_waypoint(scope, &name, position);
        }
        "delete" => {
            let snapshot = delete_waypoint(scope, &name);
            persist_waypoints(&snapshot);
        }
        "go" | "goal" => {
            let target = waypoints()
                .lock()
                .expect("Sextant waypoint state poisoned")
                .get(&scope)
                .and_then(|waypoints| waypoints.get(&name))
                .copied();
            let Some(target) = target else {
                return;
            };
            begin_goal_for_scope(target, scope);
        }
        _ => {}
    }
}

fn waypoint_key(names: &[String]) -> Option<String> {
    match names {
        [name] if !name.is_empty() => Some(name.clone()),
        [tag, name] if !tag.is_empty() && !name.is_empty() => Some(format!("{tag}/{name}")),
        _ => None,
    }
}

fn waypoint_names(scope: Option<u128>, tag: Option<&str>) -> Vec<String> {
    waypoints()
        .lock()
        .expect("Sextant waypoint state poisoned")
        .get(&scope)
        .map(|waypoints| {
            let mut names = waypoints
                .keys()
                .filter(|name| tag.is_none_or(|tag| waypoint_matches_tag(name, tag)))
                .cloned()
                .collect::<Vec<_>>();
            names.sort_unstable();
            names
        })
        .unwrap_or_default()
}

fn waypoint_position(scope: Option<u128>, name: &str) -> Option<Position> {
    waypoints()
        .lock()
        .expect("Sextant waypoint state poisoned")
        .get(&scope)
        .and_then(|waypoints| waypoints.get(name).copied())
}

fn waypoint_matches_tag(name: &str, tag: &str) -> bool {
    name.strip_prefix(tag)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn clear_waypoints(scope: Option<u128>, tag: &str) {
    let snapshot = {
        let mut waypoints = waypoints().lock().expect("Sextant waypoint state poisoned");
        if let Some(scoped) = waypoints.get_mut(&scope) {
            scoped.retain(|name, _| !waypoint_matches_tag(name, tag));
            if scoped.is_empty() {
                waypoints.remove(&scope);
            }
        }
        waypoints.clone()
    };
    persist_waypoints(&snapshot);
}

fn apply_selection_command(args: &[String], scope: Option<u128>) {
    let Some(action) = args.first().map(String::as_str) else {
        return;
    };
    if matches!(action, "clear" | "reset") && args.len() == 1 {
        selections()
            .lock()
            .expect("Sextant selection state poisoned")
            .remove(&scope);
        return;
    }
    if action == "get" && args.len() == 1 {
        return;
    }
    if matches!(action, "expand" | "contract" | "shift") && (args.len() == 3 || args.len() == 4) {
        let (direction, blocks) = if args.len() == 3 {
            (&args[1], &args[2])
        } else {
            (&args[2], &args[3])
        };
        if let (Some(direction), Some(blocks)) = (
            selection_direction(direction),
            blocks.parse::<i32>().ok().filter(|blocks| *blocks > 0),
        ) {
            transform_selection(scope, action, direction, blocks);
        }
        return;
    }
    if matches!(action, "set" | "walls" | "shell") && args.len() == 2 {
        begin_selection_build(scope, action, &args[1]);
        return;
    }
    if matches!(action, "sphere" | "hsphere" | "cylinder" | "hcylinder")
        && (args.len() == 2 || args.len() == 3)
    {
        begin_selection_shape(
            scope,
            action,
            &args[1],
            args.get(2).map_or("y", String::as_str),
        );
        return;
    }
    if !matches!(action, "pos1" | "pos2") || !(args.len() == 1 || args.len() == 4) {
        return;
    }
    let position = if args.len() == 4 {
        parse_position(&args[1..])
    } else {
        remembered_position(scope)
    };
    let Some(position) = position else {
        return;
    };
    let mut selections = selections()
        .lock()
        .expect("Sextant selection state poisoned");
    let selection = selections.entry(scope).or_default();
    if action == "pos1" {
        selection.pos1 = Some(position);
    } else {
        selection.pos2 = Some(position);
    }
}

const MAX_SELECTION_BUILD_BLOCKS: i64 = 100_000;

fn begin_selection_build(scope: Option<u128>, mode: &str, block: &str) {
    let Some((min, max)) = selection_bounds(scope) else {
        return;
    };
    let Some(placements) = selection_build_placements(min, max, mode, block) else {
        return;
    };
    begin_task_for_scope(
        ActiveTask::Build {
            placements,
            index: 0,
        },
        scope,
    );
}

fn begin_selection_shape(scope: Option<u128>, mode: &str, block: &str, axis: &str) {
    let Some((min, max)) = selection_bounds(scope) else {
        return;
    };
    let Some(placements) = selection_shape_placements(min, max, mode, block, axis) else {
        return;
    };
    begin_task_for_scope(
        ActiveTask::Build {
            placements,
            index: 0,
        },
        scope,
    );
}

fn selection_build_placements(
    min: Position,
    max: Position,
    mode: &str,
    block: &str,
) -> Option<Vec<BuildPlacement>> {
    let width = i64::from(max.x) - i64::from(min.x) + 1;
    let height = i64::from(max.y) - i64::from(min.y) + 1;
    let depth = i64::from(max.z) - i64::from(min.z) + 1;
    let Some(volume) = width
        .checked_mul(height)
        .and_then(|value| value.checked_mul(depth))
    else {
        return None;
    };
    if !(1..=MAX_SELECTION_BUILD_BLOCKS).contains(&volume) {
        return None;
    }
    let mut placements = Vec::with_capacity(volume as usize);
    for y in min.y..=max.y {
        for z in min.z..=max.z {
            for x in min.x..=max.x {
                let boundary = x == min.x
                    || x == max.x
                    || z == min.z
                    || z == max.z
                    || y == min.y
                    || y == max.y;
                let include = match mode {
                    "set" => true,
                    "walls" => x == min.x || x == max.x || z == min.z || z == max.z,
                    "shell" => boundary,
                    _ => false,
                };
                if include {
                    placements.push(BuildPlacement {
                        position: Position { x, y, z },
                        block: block.to_owned(),
                    });
                }
            }
        }
    }
    (!placements.is_empty()).then_some(placements)
}

fn selection_shape_placements(
    min: Position,
    max: Position,
    mode: &str,
    block: &str,
    axis: &str,
) -> Option<Vec<BuildPlacement>> {
    let width = i64::from(max.x) - i64::from(min.x) + 1;
    let height = i64::from(max.y) - i64::from(min.y) + 1;
    let depth = i64::from(max.z) - i64::from(min.z) + 1;
    let Some(volume) = width
        .checked_mul(height)
        .and_then(|value| value.checked_mul(depth))
    else {
        return None;
    };
    if !(1..=MAX_SELECTION_BUILD_BLOCKS).contains(&volume) {
        return None;
    }
    let hollow = matches!(mode, "hsphere" | "hcylinder");
    let shape = match mode {
        "sphere" | "hsphere" => Shape::Sphere,
        "cylinder" | "hcylinder" => match axis.to_ascii_lowercase().as_str() {
            "x" => Shape::Cylinder(Axis::X),
            "z" => Shape::Cylinder(Axis::Z),
            "y" => Shape::Cylinder(Axis::Y),
            _ => return None,
        },
        _ => return None,
    };
    let center = [
        (f64::from(min.x) + f64::from(max.x)) / 2.0,
        (f64::from(min.y) + f64::from(max.y)) / 2.0,
        (f64::from(min.z) + f64::from(max.z)) / 2.0,
    ];
    let radii = [
        ((max.x - min.x + 1) as f64) / 2.0,
        ((max.y - min.y + 1) as f64) / 2.0,
        ((max.z - min.z + 1) as f64) / 2.0,
    ];
    let mut placements = Vec::new();
    for y in min.y..=max.y {
        for z in min.z..=max.z {
            for x in min.x..=max.x {
                let point = [f64::from(x), f64::from(y), f64::from(z)];
                let distance = match shape {
                    Shape::Sphere => {
                        ((point[0] - center[0]) / radii[0]).powi(2)
                            + ((point[1] - center[1]) / radii[1]).powi(2)
                            + ((point[2] - center[2]) / radii[2]).powi(2)
                    }
                    Shape::Cylinder(Axis::X) => {
                        ((point[1] - center[1]) / radii[1]).powi(2)
                            + ((point[2] - center[2]) / radii[2]).powi(2)
                    }
                    Shape::Cylinder(Axis::Y) => {
                        ((point[0] - center[0]) / radii[0]).powi(2)
                            + ((point[2] - center[2]) / radii[2]).powi(2)
                    }
                    Shape::Cylinder(Axis::Z) => {
                        ((point[0] - center[0]) / radii[0]).powi(2)
                            + ((point[1] - center[1]) / radii[1]).powi(2)
                    }
                };
                if distance > 1.0 {
                    continue;
                }
                if hollow && distance < 0.55 {
                    continue;
                }
                placements.push(BuildPlacement {
                    position: Position { x, y, z },
                    block: block.to_owned(),
                });
            }
        }
    }
    (!placements.is_empty()).then_some(placements)
}

#[derive(Clone, Copy)]
enum Shape {
    Sphere,
    Cylinder(Axis),
}

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
    Z,
}

fn selection_bounds(scope: Option<u128>) -> Option<(Position, Position)> {
    let selection = selections()
        .lock()
        .expect("Sextant selection state poisoned")
        .get(&scope)
        .copied()?;
    let pos1 = selection.pos1?;
    let pos2 = selection.pos2?;
    Some((
        Position {
            x: pos1.x.min(pos2.x),
            y: pos1.y.min(pos2.y),
            z: pos1.z.min(pos2.z),
        },
        Position {
            x: pos1.x.max(pos2.x),
            y: pos1.y.max(pos2.y),
            z: pos1.z.max(pos2.z),
        },
    ))
}

fn selection_direction(direction: &str) -> Option<[i32; 3]> {
    match direction.to_ascii_lowercase().as_str() {
        "east" | "+x" | "x" => Some([1, 0, 0]),
        "west" | "-x" => Some([-1, 0, 0]),
        "up" | "+y" | "y" => Some([0, 1, 0]),
        "down" | "-y" => Some([0, -1, 0]),
        "south" | "+z" | "z" => Some([0, 0, 1]),
        "north" | "-z" => Some([0, 0, -1]),
        _ => None,
    }
}

fn transform_selection(scope: Option<u128>, operation: &str, direction: [i32; 3], blocks: i32) {
    let Some((min, max)) = selection_bounds(scope) else {
        return;
    };
    let amount = [
        direction[0].saturating_mul(blocks),
        direction[1].saturating_mul(blocks),
        direction[2].saturating_mul(blocks),
    ];
    let (mut min, mut max) = (min, max);
    match operation {
        "expand" => {
            if amount[0] > 0 {
                max.x = max.x.saturating_add(amount[0]);
            } else if amount[0] < 0 {
                min.x = min.x.saturating_add(amount[0]);
            }
            if amount[1] > 0 {
                max.y = max.y.saturating_add(amount[1]);
            } else if amount[1] < 0 {
                min.y = min.y.saturating_add(amount[1]);
            }
            if amount[2] > 0 {
                max.z = max.z.saturating_add(amount[2]);
            } else if amount[2] < 0 {
                min.z = min.z.saturating_add(amount[2]);
            }
        }
        "contract" => {
            if amount[0] > 0 {
                max.x = max.x.saturating_sub(amount[0]);
            } else if amount[0] < 0 {
                min.x = min.x.saturating_sub(amount[0]);
            }
            if amount[1] > 0 {
                max.y = max.y.saturating_sub(amount[1]);
            } else if amount[1] < 0 {
                min.y = min.y.saturating_sub(amount[1]);
            }
            if amount[2] > 0 {
                max.z = max.z.saturating_sub(amount[2]);
            } else if amount[2] < 0 {
                min.z = min.z.saturating_sub(amount[2]);
            }
        }
        "shift" => {
            min.x = min.x.saturating_add(amount[0]);
            min.y = min.y.saturating_add(amount[1]);
            min.z = min.z.saturating_add(amount[2]);
            max.x = max.x.saturating_add(amount[0]);
            max.y = max.y.saturating_add(amount[1]);
            max.z = max.z.saturating_add(amount[2]);
        }
        _ => return,
    }
    if min.x > max.x || min.y > max.y || min.z > max.z {
        return;
    }
    selections()
        .lock()
        .expect("Sextant selection state poisoned")
        .insert(
            scope,
            Selection {
                pos1: Some(min),
                pos2: Some(max),
            },
        );
}

fn apply_blacklist_command(args: &[String], scope: Option<u128>) {
    let (action, block) = match args {
        [action] if action == "clear" => {
            blacklists()
                .lock()
                .expect("Sextant blacklist state poisoned")
                .remove(&scope);
            return;
        }
        [block] => ("add", block.as_str()),
        [action, block] if matches!(action.as_str(), "add" | "remove") => {
            (action.as_str(), block.as_str())
        }
        _ => return,
    };
    let block = block.strip_prefix("minecraft:").unwrap_or(block).to_owned();
    if block.is_empty() {
        return;
    }
    let mut blacklists = blacklists()
        .lock()
        .expect("Sextant blacklist state poisoned");
    if action == "add" {
        blacklists.entry(scope).or_default().insert(block);
    } else {
        let empty = blacklists.get_mut(&scope).is_some_and(|entries| {
            entries.remove(&block);
            entries.is_empty()
        });
        if empty {
            blacklists.remove(&scope);
        }
    }
}

fn apply_explore_filter(args: &[String], scope: Option<u128>) {
    let Some(path) = args.first() else {
        return;
    };
    let invert = args
        .get(1)
        .is_some_and(|value| value.eq_ignore_ascii_case("invert"));
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let Ok(points) = serde_json::from_slice::<Vec<ExploreFilterPoint>>(&bytes) else {
        return;
    };
    let chunks = points.into_iter().map(|point| [point.x, point.z]).collect();
    explore_filters()
        .lock()
        .expect("Sextant exploration filter state poisoned")
        .insert(scope, ExploreFilter { chunks, invert });
}

fn save_waypoint(scope: Option<u128>, name: &str, position: Position) {
    let snapshot = {
        let mut waypoints = waypoints().lock().expect("Sextant waypoint state poisoned");
        waypoints
            .entry(scope)
            .or_default()
            .insert(name.to_owned(), position);
        waypoints.clone()
    };
    persist_waypoints(&snapshot);
}

fn delete_waypoint(scope: Option<u128>, name: &str) -> WaypointScopes {
    let mut waypoints = waypoints().lock().expect("Sextant waypoint state poisoned");
    if let Some(scoped) = waypoints.get_mut(&scope) {
        scoped.remove(name);
        if scoped.is_empty() {
            waypoints.remove(&scope);
        }
    }
    waypoints.clone()
}

fn block_position(position: [f64; 3]) -> Position {
    Position {
        x: position[0].floor() as i32,
        y: position[1].floor() as i32,
        z: position[2].floor() as i32,
    }
}

fn waypoint_path() -> Option<PathBuf> {
    std::env::var_os("SEXTANT_WAYPOINTS_FILE").map(PathBuf::from)
}

fn load_waypoints() -> WaypointScopes {
    let Some(path) = waypoint_path() else {
        return WaypointScopes::new();
    };
    let Some(bytes) = std::fs::read(path).ok() else {
        return WaypointScopes::new();
    };
    let Ok(entries) = serde_json::from_slice::<HashMap<String, Position>>(&bytes) else {
        return WaypointScopes::new();
    };
    let mut scopes = WaypointScopes::new();
    for (key, position) in entries {
        let (scope, name) = key
            .strip_prefix("player/")
            .and_then(|value| {
                let (player, name) = value.split_once('/')?;
                Some((player.parse::<u128>().ok()?, name.to_owned()))
            })
            .map_or((None, key), |(player, name)| (Some(player), name));
        scopes.entry(scope).or_default().insert(name, position);
    }
    scopes
}

fn persist_waypoints(waypoints: &WaypointScopes) {
    let Some(path) = waypoint_path() else {
        return;
    };
    let mut entries = HashMap::new();
    for (scope, scoped) in waypoints {
        for (name, position) in scoped {
            let key = match scope {
                Some(player) => format!("player/{player}/{name}"),
                None => name.clone(),
            };
            entries.insert(key, *position);
        }
    }
    let Ok(bytes) = serde_json::to_vec_pretty(&entries) else {
        return;
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("json.tmp");
    if std::fs::write(&temporary, bytes).is_ok() {
        let _ = std::fs::rename(temporary, path);
    }
}

fn remembered_position(scope: Option<u128>) -> Option<Position> {
    let state = match scope {
        Some(player) => control_hub().state_for_player("waypoint", Some(player)),
        None => control_hub().state("waypoint"),
    };
    match state {
        ControlResponse::State { position, .. } => position,
        _ => None,
    }
}

fn stop_navigation_for_scope(scope: Option<u128>) {
    match scope {
        Some(player) => stop_server_navigation(player),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .stop(),
    }
}

fn replan_navigation_for_scope(scope: Option<u128>) {
    match scope {
        Some(player) => with_server_navigation(player, NavigationEngine::replan),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .replan(),
    }
}

fn refresh_navigation_settings() {
    let settings = navigation_settings();
    client_navigation()
        .lock()
        .expect("Sextant navigation state poisoned")
        .update_settings(&settings);
    server_navigations()
        .lock()
        .expect("Sextant server navigation state poisoned")
        .values_mut()
        .for_each(|navigation| navigation.update_settings(&settings));
}

fn begin_task_for_scope(task: ActiveTask, scope: Option<u128>) {
    *active_goal().lock().expect("Sextant goal state poisoned") = None;
    *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned") = true;
    *active_task().lock().expect("Sextant task state poisoned") = Some(task);
    stop_navigation_for_scope(scope);
}

fn begin_goal(target: Position) {
    begin_goal_for_scope(target, None);
}

fn begin_goal_for_scope(target: Position, scope: Option<u128>) {
    *active_goal().lock().expect("Sextant goal state poisoned") = Some(target);
    *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned") = true;
    *active_task().lock().expect("Sextant task state poisoned") = None;
    match scope {
        Some(player) => with_server_navigation(player, |navigation| {
            navigation.set_goal(Goal::Position(target));
        }),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .set_goal(Goal::Position(target)),
    }
}

fn set_goal_only(target: Position) {
    set_goal_only_for_scope(target, None);
}

fn set_goal_only_for_scope(target: Position, scope: Option<u128>) {
    *active_goal().lock().expect("Sextant goal state poisoned") = Some(target);
    *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned") = false;
    *active_task().lock().expect("Sextant task state poisoned") = None;
    stop_navigation_for_scope(scope);
}

fn start_path(scope: Option<u128>) {
    *active_pathing()
        .lock()
        .expect("Sextant pathing state poisoned") = true;
    let Some(goal) = *active_goal().lock().expect("Sextant goal state poisoned") else {
        return;
    };
    match scope {
        Some(player) => with_server_navigation(player, |navigation| {
            navigation.set_goal(Goal::Position(goal));
        }),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .set_goal(Goal::Position(goal)),
    }
}

fn invert_goal(scope: Option<u128>) {
    let Some(current) = remembered_position(scope) else {
        return;
    };
    let Some(goal) = *active_goal().lock().expect("Sextant goal state poisoned") else {
        return;
    };
    let x_direction = (current.x - goal.x).signum();
    let z_direction = (current.z - goal.z).signum();
    let (x_direction, z_direction) = if x_direction == 0 && z_direction == 0 {
        (1, 0)
    } else {
        (x_direction, z_direction)
    };
    begin_goal_for_scope(
        Position {
            x: current.x.saturating_add(x_direction.saturating_mul(64)),
            y: current.y,
            z: current.z.saturating_add(z_direction.saturating_mul(64)),
        },
        scope,
    );
}

fn parse_position(args: &[String]) -> Option<Position> {
    Some(Position {
        x: args.first()?.parse().ok()?,
        y: args.get(1)?.parse().ok()?,
        z: args.get(2)?.parse().ok()?,
    })
}

fn parse_coordinate(value: &str, base: i32) -> Option<i32> {
    let offset = value.strip_prefix('~')?;
    if offset.is_empty() {
        Some(base)
    } else {
        offset
            .parse::<i32>()
            .ok()
            .and_then(|offset| base.checked_add(offset))
    }
}

fn parse_coordinate_or_absolute(value: &str, base: Option<i32>) -> Option<i32> {
    value
        .parse()
        .ok()
        .or_else(|| base.and_then(|base| parse_coordinate(value, base)))
}

fn parse_relative_position(args: &[String], base: Option<Position>) -> Option<Position> {
    if args.len() != 3 {
        return None;
    }
    let x = parse_coordinate_or_absolute(&args[0], base.map(|base| base.x))?;
    let y = parse_coordinate_or_absolute(&args[1], base.map(|base| base.y))?;
    let z = parse_coordinate_or_absolute(&args[2], base.map(|base| base.z))?;
    Some(Position { x, y, z })
}

fn parse_goal_position(args: &[String], base: Option<Position>) -> Option<Position> {
    let base = base?;
    match args.len() {
        1 => Some(Position {
            x: base.x,
            y: parse_coordinate_or_absolute(&args[0], Some(base.y))?,
            z: base.z,
        }),
        2 => Some(Position {
            x: parse_coordinate_or_absolute(&args[0], Some(base.x))?,
            y: base.y,
            z: parse_coordinate_or_absolute(&args[1], Some(base.z))?,
        }),
        3 => parse_relative_position(args, Some(base)),
        _ => None,
    }
}

fn axis_step(direction: &str) -> Option<[i32; 3]> {
    match direction.to_ascii_lowercase().as_str() {
        "north" | "-z" => Some([0, 0, -32]),
        "south" | "+z" => Some([0, 0, 32]),
        "east" | "+x" => Some([32, 0, 0]),
        "west" | "-x" => Some([-32, 0, 0]),
        "up" | "+y" => Some([0, 32, 0]),
        "down" | "-y" => Some([0, -32, 0]),
        _ => None,
    }
}

fn nearest_axis_goal(current: Position, axis_height: i32) -> Position {
    let x = i64::from(current.x);
    let z = i64::from(current.z);
    let candidates = [
        (0, z),
        (x, 0),
        ((x + z) / 2, (x + z) / 2),
        ((x - z) / 2, -(x - z) / 2),
    ];
    let (x, z) = candidates
        .into_iter()
        .min_by_key(|(candidate_x, candidate_z)| {
            (x - candidate_x).unsigned_abs() + (z - candidate_z).unsigned_abs()
        })
        .expect("axis candidate list is non-empty");
    Position {
        x: x as i32,
        y: axis_height,
        z: z as i32,
    }
}

fn next_explore_target(
    host: &dyn mod_api::Host,
    level: LevelRef,
    origin: Position,
    step: u32,
    scope: Option<u128>,
) -> Position {
    let loaded = level.loaded_chunks(host).unwrap_or_default();
    let origin_chunk = [origin.x.div_euclid(16), origin.z.div_euclid(16)];
    let filter = explore_filters()
        .lock()
        .expect("Sextant exploration filter state poisoned")
        .get(&scope)
        .cloned();
    let candidate = |chunk: [i32; 2]| explore_filter_allows(filter.as_ref(), chunk);
    for ring in 0..=8_i32 {
        for x in origin_chunk[0] - ring..=origin_chunk[0] + ring {
            for z in [origin_chunk[1] - ring, origin_chunk[1] + ring] {
                if ring == 0 && z != origin_chunk[1] {
                    continue;
                }
                if candidate([x, z]) && !loaded.iter().any(|chunk| chunk.pos() == [x, z]) {
                    return Position {
                        x: x.saturating_mul(16).saturating_add(8),
                        y: origin.y,
                        z: z.saturating_mul(16).saturating_add(8),
                    };
                }
            }
        }
        for z in origin_chunk[1] - ring + 1..=origin_chunk[1] + ring - 1 {
            for x in [origin_chunk[0] - ring, origin_chunk[0] + ring] {
                if candidate([x, z]) && !loaded.iter().any(|chunk| chunk.pos() == [x, z]) {
                    return Position {
                        x: x.saturating_mul(16).saturating_add(8),
                        y: origin.y,
                        z: z.saturating_mul(16).saturating_add(8),
                    };
                }
            }
        }
    }
    for distance in 1..=64_i32 {
        let chunk = [
            origin_chunk[0].saturating_add(distance),
            origin_chunk[1].saturating_add(distance),
        ];
        if candidate(chunk) {
            return Position {
                x: chunk[0].saturating_mul(16).saturating_add(8),
                y: origin.y,
                z: chunk[1].saturating_mul(16).saturating_add(8),
            };
        }
    }
    let distance = (step.saturating_add(1) as i32).saturating_mul(32);
    Position {
        x: origin.x.saturating_add(distance),
        y: origin.y,
        z: origin.z.saturating_add(distance),
    }
}

fn explore_filter_allows(filter: Option<&ExploreFilter>, chunk: [i32; 2]) -> bool {
    filter.is_none_or(|filter| filter.invert == filter.chunks.contains(&chunk))
}

fn tunnel_direction(rotation: Option<[f32; 2]>) -> [i32; 3] {
    let yaw = rotation.map_or(0.0, |rotation| f64::from(rotation[0]));
    let radians = yaw.to_radians();
    let x = (-radians.sin()).round() as i32;
    let z = radians.cos().round() as i32;
    [x, 0, z]
}

fn parse_setting_value(value: &str) -> Option<SettingValue> {
    match value {
        "true" => Some(SettingValue::Bool(true)),
        "false" => Some(SettingValue::Bool(false)),
        value => value.parse().ok().map(SettingValue::Number),
    }
}

fn mine_arguments(args: &[String]) -> Option<(String, Option<u32>)> {
    let first_count = args.first().and_then(|value| value.parse::<u32>().ok());
    let last_count = args.last().and_then(|value| value.parse::<u32>().ok());
    let (blocks, count) = match (first_count, last_count) {
        (Some(count), _) if count > 0 && args.len() > 1 => (&args[1..], Some(count)),
        (Some(_), _) => return None,
        (_, Some(count)) if count > 0 && args.len() > 1 => (&args[..args.len() - 1], Some(count)),
        (_, Some(_)) => return None,
        (None, None) => (args, None),
    };
    (!blocks.is_empty()).then(|| (blocks.join("\0"), count))
}

fn farm_arguments(args: &[String]) -> Option<(String, Option<u32>)> {
    match args {
        [] => Some(("*".to_owned(), None)),
        [crop] => crop
            .parse::<u32>()
            .ok()
            .filter(|count| *count > 0)
            .map_or_else(
                || Some((crop.clone(), None)),
                |count| Some(("*".to_owned(), Some(count))),
            ),
        [crop, count] => {
            if let Some(count) = count.parse::<u32>().ok().filter(|count| *count > 0) {
                return Some((crop.clone(), Some(count)));
            }
            if let Some(count) = crop.parse::<u32>().ok().filter(|count| *count > 0) {
                return Some(("*".to_owned(), Some(count)));
            }
            None
        }
        _ => None,
    }
}

fn farm_range_arguments(args: &[String]) -> Option<(String, i32)> {
    let range = args.first()?.parse::<i32>().ok()?;
    if !(1..=128).contains(&range) {
        return None;
    }
    let crop = args.get(1).cloned().unwrap_or_else(|| "*".to_owned());
    (args.len() <= 2).then_some((crop, range))
}

fn should_sprint(settings: &NavigationSettings, delta: [f64; 3]) -> bool {
    settings.allow_sprint && (settings.sprint_ascends || delta[1] <= 0.0) && delta != [0.0; 3]
}

fn enqueue_server_request(player: u128, kind: RequestKind) {
    control_hub().submit_for_player("server-command", Some(player), kind);
}

fn player_required() -> Box<Text> {
    Box::new(Text::translate("permissions.requires.player", Vec::new()))
}

pub fn take_pending_request_for(player: u128) -> Option<ControlRequest> {
    control_hub().take_for_player(player)
}

pub fn take_pending_client_request() -> Option<ControlRequest> {
    control_hub().take_client()
}

fn command_argument_text(value: &CommandArgumentValue) -> Option<String> {
    match value {
        CommandArgumentValue::String(value) => Some(value.clone()),
        CommandArgumentValue::Integer(value) => Some(value.to_string()),
        CommandArgumentValue::Long(value) => Some(value.to_string()),
        CommandArgumentValue::Number(value) => Some(value.to_string()),
        CommandArgumentValue::Boolean(value) => Some(value.to_string()),
        _ => None,
    }
}

fn command_path_arguments(literals: &[String], values: Vec<String>) -> Vec<String> {
    literals.iter().skip(2).cloned().chain(values).collect()
}

fn parse_client_command(command: &str) -> Option<ControlRequest> {
    let mut words = command.trim_start_matches('/').split_whitespace();
    let root = words.next()?;
    if root != "sextant" {
        return None;
    }
    let action = words.next()?;
    let action = commands::find_command(action).map_or(action, |command| command.name);
    let args: Vec<String> = words.map(str::to_owned).collect();
    if matches!(action, "goto" | "go") && !matches!(args.len(), 1 | 2 | 3) {
        return None;
    }
    if action == "goal"
        && !(args.is_empty()
            || args.len() == 1
            || args.len() == 2
            || args.len() == 3
            || (args.len() == 1 && matches!(args[0].as_str(), "clear" | "reset" | "get")))
    {
        return None;
    }
    let kind = match action {
        "goto" | "go"
            if args.len() == 1 && args[0].parse::<i32>().is_err() && !args[0].starts_with('~') =>
        {
            RequestKind::Command {
                name: "find".to_owned(),
                args,
            }
        }
        "goto" | "go" if args.len() == 3 => {
            if let (Some(x), Some(y), Some(z)) = (
                args.first()?.parse().ok(),
                args.get(1)?.parse().ok(),
                args.get(2)?.parse().ok(),
            ) {
                RequestKind::Go {
                    target: Position { x, y, z },
                }
            } else {
                RequestKind::Command {
                    name: "goto".to_owned(),
                    args,
                }
            }
        }
        "goal" if args.len() == 3 => RequestKind::Command {
            name: "goal".to_owned(),
            args,
        },
        "stop" if args.is_empty() => RequestKind::Stop,
        "path" if args.is_empty() => RequestKind::Command {
            name: "path".to_owned(),
            args,
        },
        action => RequestKind::Command {
            name: action.to_owned(),
            args,
        },
    };
    Some(ControlRequest {
        request_id: "client-command".to_owned(),
        player: None,
        kind,
    })
}

fn parse_baritone_chat(message: &str) -> Option<ControlRequest> {
    let message = message.strip_prefix('#')?.trim();
    if message.is_empty() {
        return None;
    }
    parse_client_command(&format!("sextant {message}"))
}

fn parse_chat_request(message: &str) -> Option<ControlRequest> {
    if message.trim_start().starts_with('#') {
        if !navigation_settings().prefix_control {
            return None;
        }
        return parse_baritone_chat(message);
    }
    if !navigation_settings().chat_control {
        return None;
    }
    let message = message.trim();
    let action = message.split_whitespace().next()?;
    if commands::find_command(action).is_none() && navigation_settings().get(action).is_none() {
        return None;
    }
    parse_client_command(&format!("sextant {message}"))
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
        assert_eq!(
            parse_client_command("/sextant goto 10 -4").unwrap().kind,
            RequestKind::Command {
                name: "goto".to_owned(),
                args: vec!["10".to_owned(), "-4".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("/sextant goal 1 2 3").unwrap().kind,
            RequestKind::Command {
                name: "goal".to_owned(),
                args: vec!["1".to_owned(), "2".to_owned(), "3".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#goto diamond_ore").unwrap().kind,
            RequestKind::Command {
                name: "find".to_owned(),
                args: vec!["diamond_ore".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("/sextant goal clear").unwrap().kind,
            RequestKind::Command {
                name: "goal".to_owned(),
                args: vec!["clear".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("/sextant goal get").unwrap().kind,
            RequestKind::Command {
                name: "goal".to_owned(),
                args: vec!["get".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("/sextant sethome cabin").unwrap().kind,
            RequestKind::Command {
                name: "sethome".to_owned(),
                args: vec!["cabin".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#version").unwrap().kind,
            RequestKind::Command {
                name: "version".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_client_command("/sextant thisway 100").unwrap().kind,
            RequestKind::Command {
                name: "thisway".to_owned(),
                args: vec!["100".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#path").unwrap().kind,
            RequestKind::Command {
                name: "path".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#p").unwrap().kind,
            RequestKind::Command {
                name: "pause".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#wp list").unwrap().kind,
            RequestKind::Command {
                name: "waypoint".to_owned(),
                args: vec!["list".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#paused").unwrap().kind,
            RequestKind::Command {
                name: "paused".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#eta").unwrap().kind,
            RequestKind::Command {
                name: "eta".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#proc").unwrap().kind,
            RequestKind::Command {
                name: "proc".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#process").unwrap().kind,
            RequestKind::Command {
                name: "proc".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#repack").unwrap().kind,
            RequestKind::Command {
                name: "repack".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#come").unwrap().kind,
            RequestKind::Command {
                name: "come".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#inventory").unwrap().kind,
            RequestKind::Command {
                name: "inventory".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#goal").unwrap().kind,
            RequestKind::Command {
                name: "goal".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#build @house.schem 10 64 -3")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "build".to_owned(),
                args: vec![
                    "@house.schem".to_owned(),
                    "10".to_owned(),
                    "64".to_owned(),
                    "-3".to_owned(),
                ],
            }
        );
        assert_eq!(
            parse_baritone_chat("#follow player Alex").unwrap().kind,
            RequestKind::Command {
                name: "follow".to_owned(),
                args: vec!["player".to_owned(), "Alex".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#follow player Alex Sam").unwrap().kind,
            RequestKind::Command {
                name: "follow".to_owned(),
                args: vec!["player".to_owned(), "Alex".to_owned(), "Sam".to_owned(),],
            }
        );
        assert_eq!(
            parse_baritone_chat("#follow players").unwrap().kind,
            RequestKind::Command {
                name: "follow".to_owned(),
                args: vec!["players".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#follow entity pig").unwrap().kind,
            RequestKind::Command {
                name: "follow".to_owned(),
                args: vec!["entity".to_owned(), "pig".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#follow entity pig cow").unwrap().kind,
            RequestKind::Command {
                name: "follow".to_owned(),
                args: vec!["entity".to_owned(), "pig".to_owned(), "cow".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#wp list").unwrap().kind,
            RequestKind::Command {
                name: "waypoint".to_owned(),
                args: vec!["list".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#wp goal home").unwrap().kind,
            RequestKind::Command {
                name: "waypoint".to_owned(),
                args: vec!["goal".to_owned(), "home".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#wp save user base").unwrap().kind,
            RequestKind::Command {
                name: "waypoint".to_owned(),
                args: vec!["save".to_owned(), "user".to_owned(), "base".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#wp list user").unwrap().kind,
            RequestKind::Command {
                name: "waypoint".to_owned(),
                args: vec!["list".to_owned(), "user".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#wp save").unwrap().kind,
            RequestKind::Command {
                name: "waypoint".to_owned(),
                args: vec!["save".to_owned()],
            }
        );
        assert_eq!(
            waypoint_key(&["user".to_owned(), "base".to_owned()]),
            Some("user/base".to_owned())
        );
        assert_eq!(
            parse_baritone_chat("#set list").unwrap().kind,
            RequestKind::Command {
                name: "set".to_owned(),
                args: vec!["list".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#set toggle allowBreak").unwrap().kind,
            RequestKind::Command {
                name: "set".to_owned(),
                args: vec!["toggle".to_owned(), "allowBreak".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#settings").unwrap().kind,
            RequestKind::Command {
                name: "set".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#explore 120 -40").unwrap().kind,
            RequestKind::Command {
                name: "explore".to_owned(),
                args: vec!["120".to_owned(), "-40".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#look 90 -15").unwrap().kind,
            RequestKind::Command {
                name: "look".to_owned(),
                args: vec!["90".to_owned(), "-15".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#tunnel 3 2 10").unwrap().kind,
            RequestKind::Command {
                name: "tunnel".to_owned(),
                args: vec!["3".to_owned(), "2".to_owned(), "10".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#allowBreak").unwrap().kind,
            RequestKind::Command {
                name: "allowBreak".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#allowbreak").unwrap().kind,
            RequestKind::Command {
                name: "allowbreak".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#reset").unwrap().kind,
            RequestKind::Command {
                name: "reset".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#default").unwrap().kind,
            RequestKind::Command {
                name: "reset".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#modified").unwrap().kind,
            RequestKind::Command {
                name: "modified".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#invert").unwrap().kind,
            RequestKind::Command {
                name: "invert".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#click").unwrap().kind,
            RequestKind::Command {
                name: "click".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#destroy diamond_ore 2").unwrap().kind,
            RequestKind::Command {
                name: "destroy".to_owned(),
                args: vec!["diamond_ore".to_owned(), "2".to_owned()],
            }
        );
    }

    #[test]
    fn ignores_commands_owned_by_other_mods() {
        assert!(parse_client_command("/help").is_none());
        assert!(parse_client_command("/sextant goto 1 2 3 4").is_none());
    }

    #[test]
    fn queues_compatibility_commands_with_their_arguments() {
        assert_eq!(
            parse_client_command("sextant mine diamond_ore")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "mine".to_owned(),
                args: vec!["diamond_ore".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#mine diamond_ore iron_ore 3")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "mine".to_owned(),
                args: vec![
                    "diamond_ore".to_owned(),
                    "iron_ore".to_owned(),
                    "3".to_owned(),
                ],
            }
        );
        assert_eq!(
            parse_client_command("sextant farm wheat 3").unwrap().kind,
            RequestKind::Command {
                name: "farm".to_owned(),
                args: vec!["wheat".to_owned(), "3".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("sextant cleararea 5").unwrap().kind,
            RequestKind::Command {
                name: "cleararea".to_owned(),
                args: vec!["5".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("sextant reload").unwrap().kind,
            RequestKind::Command {
                name: "reload".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_client_command("sextant click 5 quick").unwrap().kind,
            RequestKind::Command {
                name: "click".to_owned(),
                args: vec!["5".to_owned(), "quick".to_owned()],
            }
        );
        for command in ["sextant leftclick", "sextant rightclick", "#rightclick"] {
            let request = if command.starts_with('#') {
                parse_baritone_chat(command)
            } else {
                parse_client_command(command)
            }
            .unwrap();
            assert!(matches!(
                request.kind,
                RequestKind::Command { ref name, ref args }
                    if (name == "leftclick" || name == "rightclick") && args.is_empty()
            ));
        }
        assert_eq!(
            parse_baritone_chat("#schematica @house.schem")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "litematica".to_owned(),
                args: vec!["@house.schem".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("sextant item minecraft:diamond_pickaxe")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "item".to_owned(),
                args: vec!["minecraft:diamond_pickaxe".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("sextant sel pos1 1 2 3").unwrap().kind,
            RequestKind::Command {
                name: "sel".to_owned(),
                args: vec![
                    "pos1".to_owned(),
                    "1".to_owned(),
                    "2".to_owned(),
                    "3".to_owned(),
                ],
            }
        );
        assert_eq!(
            parse_baritone_chat("#mount 42").unwrap().kind,
            RequestKind::Command {
                name: "mount".to_owned(),
                args: vec!["42".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#portal minecraft:the_nether 10 64 -4")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "portal".to_owned(),
                args: vec![
                    "minecraft:the_nether".to_owned(),
                    "10".to_owned(),
                    "64".to_owned(),
                    "-4".to_owned(),
                ],
            }
        );
        assert_eq!(
            parse_client_command("sextant cleararea selection")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "cleararea".to_owned(),
                args: vec!["selection".to_owned()],
            }
        );
        assert_eq!(
            parse_client_command("sextant blacklist add minecraft:bedrock")
                .unwrap()
                .kind,
            RequestKind::Command {
                name: "blacklist".to_owned(),
                args: vec!["add".to_owned(), "minecraft:bedrock".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#blacklist").unwrap().kind,
            RequestKind::Command {
                name: "blacklist".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            parse_baritone_chat("#gc").unwrap().kind,
            RequestKind::Command {
                name: "gc".to_owned(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn queues_follow_targets_as_uuid_arguments() {
        assert_eq!(
            parse_client_command("sextant follow 42").unwrap().kind,
            RequestKind::Command {
                name: "follow".to_owned(),
                args: vec!["42".to_owned()],
            }
        );
    }

    #[test]
    fn parses_setting_values_without_accepting_ambiguous_text() {
        assert_eq!(parse_setting_value("true"), Some(SettingValue::Bool(true)));
        assert_eq!(
            parse_setting_value("false"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(parse_setting_value("32"), Some(SettingValue::Number(32.0)));
        assert_eq!(parse_setting_value("yes"), None);
    }

    #[test]
    fn accepts_baritone_count_first_and_trailing_mine_forms() {
        assert_eq!(
            mine_arguments(&["64".to_owned(), "diamond_ore".to_owned()]),
            Some(("diamond_ore".to_owned(), Some(64)))
        );
        assert_eq!(
            mine_arguments(&["diamond_ore".to_owned(), "64".to_owned()]),
            Some(("diamond_ore".to_owned(), Some(64)))
        );
        assert_eq!(
            mine_arguments(&["diamond_ore".to_owned(), "iron_ore".to_owned()]),
            Some(("diamond_ore\0iron_ore".to_owned(), None))
        );
        assert_eq!(
            mine_arguments(&["0".to_owned(), "diamond_ore".to_owned()]),
            None
        );
    }

    #[test]
    fn farm_discovers_supported_crops_when_crop_is_omitted() {
        assert_eq!(farm_arguments(&[]), Some(("*".to_owned(), None)));
        assert_eq!(
            farm_arguments(&["3".to_owned()]),
            Some(("*".to_owned(), Some(3)))
        );
        assert_eq!(
            farm_arguments(&["wheat".to_owned(), "3".to_owned()]),
            Some(("wheat".to_owned(), Some(3)))
        );
        assert_eq!(
            farm_arguments(&["3".to_owned(), "wheat".to_owned()]),
            Some(("*".to_owned(), Some(3)))
        );
    }

    #[test]
    fn selection_build_modes_generate_bounded_deterministic_placements() {
        let min = Position { x: 0, y: 0, z: 0 };
        let max = Position { x: 2, y: 1, z: 2 };
        let filled = selection_build_placements(min, max, "set", "minecraft:stone").unwrap();
        assert_eq!(filled.len(), 18);
        assert_eq!(filled.first().unwrap().position, min);
        assert_eq!(
            filled.last().unwrap().position,
            Position { x: 2, y: 1, z: 2 }
        );
        let walls = selection_build_placements(min, max, "walls", "minecraft:stone").unwrap();
        assert_eq!(walls.len(), 16);
        let shell = selection_build_placements(min, max, "shell", "minecraft:stone").unwrap();
        assert_eq!(shell.len(), 18);
        assert!(
            selection_build_placements(
                min,
                Position {
                    x: 100,
                    y: 100,
                    z: 100
                },
                "set",
                "minecraft:stone"
            )
            .is_none()
        );
    }

    #[test]
    fn exploration_filters_skip_or_retain_listed_chunks() {
        let filter = ExploreFilter {
            chunks: HashSet::from([[2, -1]]),
            invert: false,
        };
        assert!(!explore_filter_allows(Some(&filter), [2, -1]));
        assert!(explore_filter_allows(Some(&filter), [3, -1]));
        let inverted = ExploreFilter {
            invert: true,
            ..filter
        };
        assert!(explore_filter_allows(Some(&inverted), [2, -1]));
        assert!(!explore_filter_allows(Some(&inverted), [3, -1]));
    }

    #[test]
    fn selection_shapes_are_deterministic_and_axis_aware() {
        let min = Position { x: 0, y: 0, z: 0 };
        let max = Position { x: 2, y: 2, z: 2 };
        assert_eq!(
            selection_shape_placements(min, max, "sphere", "minecraft:stone", "y")
                .unwrap()
                .len(),
            19
        );
        assert_eq!(
            selection_shape_placements(min, max, "hsphere", "minecraft:stone", "y")
                .unwrap()
                .len(),
            12
        );
        assert_eq!(
            selection_shape_placements(min, max, "cylinder", "minecraft:stone", "y")
                .unwrap()
                .len(),
            27
        );
        assert_eq!(
            selection_shape_placements(min, max, "hcylinder", "minecraft:stone", "y")
                .unwrap()
                .len(),
            12
        );
        assert!(selection_shape_placements(min, max, "cylinder", "minecraft:stone", "q").is_none());
    }

    #[test]
    fn selection_transforms_resize_and_move_bounds() {
        let scope = Some(91);
        selections().lock().unwrap().insert(
            scope,
            Selection {
                pos1: Some(Position { x: 1, y: 2, z: 3 }),
                pos2: Some(Position { x: 4, y: 5, z: 6 }),
            },
        );
        transform_selection(scope, "expand", [1, 0, 0], 2);
        assert_eq!(
            selection_bounds(scope),
            Some((Position { x: 1, y: 2, z: 3 }, Position { x: 6, y: 5, z: 6 },))
        );
        transform_selection(scope, "contract", [0, 1, 0], 1);
        assert_eq!(
            selection_bounds(scope),
            Some((Position { x: 1, y: 2, z: 3 }, Position { x: 6, y: 4, z: 6 },))
        );
        transform_selection(scope, "shift", [0, 0, -1], 2);
        assert_eq!(
            selection_bounds(scope),
            Some((Position { x: 1, y: 2, z: 1 }, Position { x: 6, y: 4, z: 4 },))
        );
        selections().lock().unwrap().remove(&scope);
    }

    #[test]
    fn follow_radius_uses_horizontal_distance_and_includes_boundary() {
        let target = [10.0, 90.0, -4.0];
        assert!(within_follow_radius([13.0, -200.0, -4.0], target, 3));
        assert!(!within_follow_radius([14.0, 90.0, -4.0], target, 3));
        assert!(within_follow_radius([12.0, 12.0, -2.0], target, 3));
    }

    #[test]
    fn follow_offset_uses_degrees_and_preserves_height() {
        let offset = offset_position([10.0, 90.0, -4.0], 4.0, 90.0);
        assert!((offset[0] - 14.0).abs() < 1e-9);
        assert_eq!(offset[1], 90.0);
        assert!((offset[2] + 4.0).abs() < 1e-9);
    }

    #[test]
    fn follow_target_max_distance_zero_disables_the_limit() {
        let current = [0.0, 64.0, 0.0];
        let target = [100.0, 64.0, 0.0];
        assert!(within_follow_max_distance(current, target, 0));
        assert!(within_follow_max_distance(current, target, 100));
        assert!(!within_follow_max_distance(current, target, 99));
    }

    #[test]
    fn sprint_control_follows_navigation_setting_and_motion() {
        let settings = NavigationSettings::default();
        assert!(should_sprint(&settings, [0.1, 0.0, 0.0]));
        assert!(!should_sprint(&settings, [0.0; 3]));
        let mut disabled = settings.clone();
        disabled.allow_sprint = false;
        assert!(!should_sprint(&disabled, [0.1, 0.0, 0.0]));
        let mut no_ascend_sprint = settings;
        no_ascend_sprint.sprint_ascends = false;
        assert!(!should_sprint(&no_ascend_sprint, [0.1, 0.2, 0.0]));
        assert!(should_sprint(&no_ascend_sprint, [0.1, 0.0, 0.0]));
    }

    #[test]
    fn client_actions_follow_break_and_place_settings() {
        let mut settings = NavigationSettings::default();
        assert!(client_action_allowed(&settings, false));
        assert!(client_action_allowed(&settings, true));
        settings.allow_break = false;
        settings.allow_place = false;
        assert!(!client_action_allowed(&settings, false));
        assert!(!client_action_allowed(&settings, true));
    }

    #[test]
    fn assume_step_suppresses_jumps_for_single_block_ascents() {
        let current = Position { x: 0, y: 0, z: 0 };
        let ascend = Position { x: 1, y: 1, z: 0 };
        let parkour = Position { x: 2, y: 0, z: 0 };
        let settings = NavigationSettings::default();
        assert!(jump_required(current, ascend, &settings));
        let mut stepped = settings;
        stepped.assume_step = true;
        assert!(!jump_required(current, ascend, &stepped));
        stepped.allow_parkour = true;
        assert!(jump_required(current, parkour, &stepped));
    }

    #[test]
    fn sprint_jumping_adds_flat_jump_input_with_diagonal_control() {
        let current = Position { x: 0, y: 0, z: 0 };
        let straight = Position { x: 1, y: 0, z: 0 };
        let diagonal = Position { x: 1, y: 0, z: 1 };
        let mut settings = NavigationSettings::default();
        assert!(!jump_required(current, straight, &settings));
        settings.sprint_jumping = true;
        assert!(jump_required(current, straight, &settings));
        assert!(jump_required(current, diagonal, &settings));
        settings.sprint_jumping_diagonals = false;
        assert!(!jump_required(current, diagonal, &settings));
    }

    #[test]
    fn accepts_named_and_signed_axis_directions() {
        assert_eq!(axis_step("north"), Some([0, 0, -32]));
        assert_eq!(axis_step("+x"), Some([32, 0, 0]));
        assert_eq!(axis_step("DOWN"), Some([0, -32, 0]));
        assert_eq!(axis_step("diagonal"), None);
    }

    #[test]
    fn farm_range_limits_mature_crop_scans() {
        assert_eq!(
            farm_range_arguments(&["32".to_owned()]),
            Some(("*".to_owned(), 32))
        );
        assert_eq!(
            farm_range_arguments(&["24".to_owned(), "wheat".to_owned()]),
            Some(("wheat".to_owned(), 24))
        );
        assert_eq!(farm_range_arguments(&["0".to_owned()]), None);
        assert_eq!(farm_range_arguments(&["129".to_owned()]), None);
    }

    #[test]
    fn bare_axis_selects_the_nearest_cardinal_or_diagonal_axis() {
        assert_eq!(
            nearest_axis_goal(
                Position {
                    x: 20,
                    y: 64,
                    z: 10
                },
                120
            ),
            Position {
                x: 20,
                y: 120,
                z: 0
            }
        );
        assert_eq!(
            nearest_axis_goal(
                Position {
                    x: 9,
                    y: 64,
                    z: -10
                },
                90
            ),
            Position { x: 9, y: 90, z: -9 }
        );
        assert_eq!(
            nearest_axis_goal(
                Position {
                    x: 12,
                    y: 64,
                    z: 12
                },
                120
            ),
            Position {
                x: 12,
                y: 120,
                z: 12
            }
        );
    }

    #[test]
    fn maps_player_yaw_to_tunnel_direction() {
        assert_eq!(tunnel_direction(Some([0.0, 0.0])), [0, 0, 1]);
        assert_eq!(tunnel_direction(Some([90.0, 0.0])), [-1, 0, 0]);
        assert_eq!(tunnel_direction(None), [0, 0, 1]);
    }

    #[test]
    fn parses_portal_coordinates_as_a_position_goal() {
        let args = vec!["10".to_owned(), "64".to_owned(), "-4".to_owned()];
        assert_eq!(
            parse_position(&args),
            Some(Position {
                x: 10,
                y: 64,
                z: -4
            })
        );
    }

    #[test]
    fn preserves_scalar_server_command_arguments() {
        assert_eq!(
            command_argument_text(&CommandArgumentValue::String("diamond_ore".to_owned())),
            Some("diamond_ore".to_owned())
        );
        assert_eq!(
            command_argument_text(&CommandArgumentValue::Integer(4)),
            Some("4".to_owned())
        );
        assert_eq!(
            command_argument_text(&CommandArgumentValue::Vec3([1.0, 2.0, 3.0])),
            None
        );
        assert_eq!(
            command_path_arguments(
                &[
                    "sextant".to_owned(),
                    "waypoint".to_owned(),
                    "list".to_owned()
                ],
                vec!["user".to_owned()],
            ),
            vec!["list".to_owned(), "user".to_owned()]
        );
    }

    #[test]
    fn parses_baritone_hash_commands() {
        assert_eq!(
            parse_baritone_chat("#goto 10 64 -4").unwrap().kind,
            RequestKind::Go {
                target: Position {
                    x: 10,
                    y: 64,
                    z: -4,
                },
            }
        );
        assert_eq!(
            parse_baritone_chat("#goto ~10 ~ ~-5").unwrap().kind,
            RequestKind::Command {
                name: "goto".to_owned(),
                args: vec!["~10".to_owned(), "~".to_owned(), "~-5".to_owned()],
            }
        );
        assert_eq!(
            parse_baritone_chat("#goto 120").unwrap().kind,
            RequestKind::Command {
                name: "goto".to_owned(),
                args: vec!["120".to_owned()],
            }
        );
        assert_eq!(
            parse_relative_position(
                &["~10".to_owned(), "~".to_owned(), "~-5".to_owned()],
                Some(Position { x: 4, y: 70, z: 9 }),
            ),
            Some(Position { x: 14, y: 70, z: 4 })
        );
        assert_eq!(
            parse_goal_position(
                &["~5".to_owned(), "~-2".to_owned()],
                Some(Position { x: 4, y: 70, z: 9 }),
            ),
            Some(Position { x: 9, y: 70, z: 7 })
        );
        assert!(parse_baritone_chat("hello world").is_none());
        assert!(parse_chat_request("goto 1 2 3").is_none());
    }

    #[test]
    fn keeps_server_tasks_isolated_by_player() {
        let first = 0xA11CE_u128;
        let second = 0xB0B_u128;
        *active_goal().lock().unwrap() = Some(Position { x: 1, y: 2, z: 3 });
        *active_task().lock().unwrap() = Some(ActiveTask::Axis { step: [1, 0, 0] });
        *active_paused().lock().unwrap() = false;
        save_server_player_state(first);

        *active_goal().lock().unwrap() = Some(Position { x: 7, y: 8, z: 9 });
        *active_task().lock().unwrap() = Some(ActiveTask::Surface { target: None });
        *active_paused().lock().unwrap() = true;
        save_server_player_state(second);

        load_server_player_state(first);
        assert_eq!(
            *active_goal().lock().unwrap(),
            Some(Position { x: 1, y: 2, z: 3 })
        );
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Axis { step: [1, 0, 0] })
        ));
        assert!(!*active_paused().lock().unwrap());

        load_server_player_state(second);
        assert_eq!(
            *active_goal().lock().unwrap(),
            Some(Position { x: 7, y: 8, z: 9 })
        );
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Surface { target: None })
        ));
        assert!(*active_paused().lock().unwrap());
    }

    #[test]
    fn server_navigation_routes_are_isolated_by_player() {
        server_navigations().lock().unwrap().clear();
        let first_goal = Goal::Position(Position { x: 1, y: 64, z: 2 });
        let second_goal = Goal::Position(Position { x: 8, y: 70, z: -4 });
        with_server_navigation(11, |navigation| navigation.set_goal(first_goal));
        with_server_navigation(22, |navigation| navigation.set_goal(second_goal));
        assert_eq!(
            with_server_navigation(11, |navigation| navigation.goal()),
            Some(first_goal)
        );
        assert_eq!(
            with_server_navigation(22, |navigation| navigation.goal()),
            Some(second_goal)
        );
        with_server_navigation(11, NavigationEngine::stop);
        assert_eq!(
            with_server_navigation(22, |navigation| navigation.goal()),
            Some(second_goal)
        );
        server_navigations().lock().unwrap().clear();
    }

    #[test]
    fn waypoint_scopes_are_isolated_by_player() {
        waypoints().lock().unwrap().clear();
        save_waypoint(Some(1), "home", Position { x: 1, y: 2, z: 3 });
        save_waypoint(Some(2), "home", Position { x: 4, y: 5, z: 6 });
        save_waypoint(None, "home", Position { x: 7, y: 8, z: 9 });

        let store = waypoints().lock().unwrap();
        assert_eq!(
            store
                .get(&Some(1))
                .and_then(|waypoints| waypoints.get("home")),
            Some(&Position { x: 1, y: 2, z: 3 })
        );
        assert_eq!(
            store
                .get(&Some(2))
                .and_then(|waypoints| waypoints.get("home")),
            Some(&Position { x: 4, y: 5, z: 6 })
        );
        assert_eq!(
            store.get(&None).and_then(|waypoints| waypoints.get("home")),
            Some(&Position { x: 7, y: 8, z: 9 })
        );
        drop(store);
        waypoints().lock().unwrap().clear();
    }

    #[test]
    fn remembered_positions_follow_the_request_scope() {
        control_hub().update_state(AgentState {
            position: Some(Position { x: 1, y: 2, z: 3 }),
            ..AgentState::default()
        });
        control_hub().update_state_for_player(
            7,
            AgentState {
                position: Some(Position { x: 8, y: 9, z: 10 }),
                ..AgentState::default()
            },
        );
        assert_eq!(
            remembered_position(None),
            Some(Position { x: 1, y: 2, z: 3 })
        );
        assert_eq!(
            remembered_position(Some(7)),
            Some(Position { x: 8, y: 9, z: 10 })
        );
    }

    #[test]
    fn repeating_block_tasks_advance_to_a_new_target() {
        *active_task().lock().unwrap() = Some(ActiveTask::Mine {
            block: "minecraft:stone".to_owned(),
            target: Some(Position { x: 1, y: 2, z: 3 }),
            last_scan: Some(Instant::now()),
            remaining: None,
        });
        finish_block_task();
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Mine {
                target: None,
                last_scan: None,
                ..
            })
        ));

        *active_task().lock().unwrap() = Some(ActiveTask::Mine {
            block: "minecraft:stone".to_owned(),
            target: Some(Position { x: 1, y: 2, z: 3 }),
            last_scan: Some(Instant::now()),
            remaining: Some(2),
        });
        finish_block_task();
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Mine {
                target: None,
                remaining: Some(1),
                ..
            })
        ));
        finish_block_task();
        assert!(active_task().lock().unwrap().is_none());

        *active_task().lock().unwrap() = Some(ActiveTask::Farm {
            crop: "wheat".to_owned(),
            target_crop: None,
            target: Some(Position { x: 1, y: 2, z: 3 }),
            last_scan: Some(Instant::now()),
            remaining: Some(2),
            range: FIND_RADIUS,
        });
        finish_block_task();
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Farm {
                target: None,
                remaining: Some(1),
                ..
            })
        ));
        finish_block_task();
        assert!(active_task().lock().unwrap().is_none());

        *active_task().lock().unwrap() = Some(ActiveTask::ClearArea {
            radius: 4,
            target: Some(Position { x: 1, y: 2, z: 3 }),
            last_scan: Some(Instant::now()),
        });
        finish_block_task();
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::ClearArea {
                target: None,
                last_scan: None,
                ..
            })
        ));

        *active_task().lock().unwrap() = Some(ActiveTask::Tunnel {
            height: 2,
            width: 1,
            length: None,
            origin: None,
            direction: None,
            index: 0,
            target: Some(Position { x: 4, y: 5, z: 6 }),
        });
        finish_navigation_task();
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Tunnel { target: None, .. })
        ));
        *active_task().lock().unwrap() = None;
    }

    #[test]
    fn goal_waits_for_path_until_path_command_is_received() {
        client_navigation().lock().unwrap().stop();
        server_navigations().lock().unwrap().clear();
        *active_task().lock().unwrap() = None;
        *active_paused().lock().unwrap() = false;
        apply_command(
            "goal",
            &["10".to_owned(), "64".to_owned(), "-4".to_owned()],
            None,
        );
        assert_eq!(
            *active_goal().lock().unwrap(),
            Some(Position {
                x: 10,
                y: 64,
                z: -4
            })
        );
        assert!(!*active_pathing().lock().unwrap());
        apply_command("path", &[], None);
        assert!(*active_pathing().lock().unwrap());
        client_navigation().lock().unwrap().stop();
        server_navigations().lock().unwrap().clear();
        *active_goal().lock().unwrap() = None;
        *active_pathing().lock().unwrap() = false;
    }

    #[test]
    fn single_argument_goto_resolves_height_waypoints_and_blocks() {
        let scope = Some(0x51CE_u128);
        control_hub().update_state_for_player(
            scope.unwrap(),
            AgentState {
                position: Some(Position { x: 4, y: 70, z: 9 }),
                ..AgentState::default()
            },
        );
        apply_command("goto", &["120".to_owned()], scope);
        assert_eq!(
            *active_goal().lock().unwrap(),
            Some(Position { x: 4, y: 120, z: 9 })
        );
        assert!(active_task().lock().unwrap().is_none());

        save_waypoint(
            scope,
            "home",
            Position {
                x: 20,
                y: 65,
                z: -3,
            },
        );
        apply_command("goto", &["home".to_owned()], scope);
        assert_eq!(
            *active_goal().lock().unwrap(),
            Some(Position {
                x: 20,
                y: 65,
                z: -3
            })
        );

        apply_command("goto", &["diamond_ore".to_owned()], scope);
        assert!(matches!(
            *active_task().lock().unwrap(),
            Some(ActiveTask::Find { ref block, .. }) if block == "diamond_ore"
        ));

        waypoints().lock().unwrap().remove(&scope);
        *active_goal().lock().unwrap() = None;
        *active_task().lock().unwrap() = None;
        *active_pathing().lock().unwrap() = false;
    }

    #[test]
    fn waypoint_tag_matching_requires_a_tag_separator() {
        assert!(waypoint_matches_tag("user/base", "user"));
        assert!(!waypoint_matches_tag("user2/base", "user"));
        assert!(!waypoint_matches_tag("home", "user"));
    }
}
