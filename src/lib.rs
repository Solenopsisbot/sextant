//! Clean-room Sunrise navigation and automation core.
//!
//! The native Sunrise adapter registers the in-game command and tick hooks. The planner and control contracts
//! stay engine-independent so they can be tested without booting a game.

mod backfill;
pub mod blueprint;
mod bridge;
mod build_queue;
mod building;
mod elytra;
use build_queue::BuildQueue;
mod clipboard;
use building::{CellAction, Edit, Supply};
pub mod commands;
pub mod config;
pub mod control;
mod exploration;
mod farm;
mod follow;
mod inventory;
mod landmark_store;
mod landmarks;
use observation::{BlockSearch, OreSight, SearchMode};
use planner::jump_required;
mod goal_display;
mod ground_items;
mod mine_quantity;
mod mining;
pub mod navigation;
pub mod observation;
mod overlay;
mod path_display;
mod placement_aim;
pub mod planner;
mod replacement;
mod route_actions;
mod selections;
pub mod server;
pub mod settings;
mod settings_file;
pub mod transform;
mod waypoints;
mod world_data;

pub use blueprint::{Blueprint, BlueprintBlock, BuildAction};
pub use commands::{CLIENT_USAGES, CommandSpec, command_catalog};
pub use config::SextantConfig;
pub use control::{AgentState, ControlHub, ControlRequest, ControlResponse, RequestKind};
pub use navigation::{Goal, NavigationEngine, NavigationState, NavigationStep, RouteEta};
pub use planner::{Coordinates, Grid, PlanError, Planner, Position, Route, Tile};
pub use settings::{NavigationSettings, SettingError, SettingValue};

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use mod_api::{
    ClientChatEvent, ClientHost, ClientTickPreEvent, Command, CommandArgumentValue, CommandEvent,
    Flow, Hooks, HostSide, LevelRef, MenuClick, MouseButton, MoveCause,
    RegisterClientCommandsEvent, RegisterCommandsEvent, ServerHost, ServerTickEvent, SwapWith,
    Text,
};
use serde::Deserialize;

// A stock client on a modded server has no Sextant language pack. Keep the
// key for clients that translate it, and carry the bundled English fallback.
fn localized_text(key: &str, arguments: Vec<Text>) -> Text {
    static ENGLISH: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../assets/sextant/lang/en_us.json"))
            .expect("Sextant English translations")
    });
    Text::new(mod_api::text::TextContent::Translatable {
        key: key.to_owned(),
        fallback: ENGLISH.get(key).cloned(),
        arguments,
    })
}

// The integrated server and client may run player hooks concurrently. Each tick
// works on its thread's copy until it publishes the submitting player's state.
thread_local! {
    static BACKFILL: RefCell<backfill::Backfill> = RefCell::default();
    static CLIENT_DIG_TARGET: Cell<Option<Position>> = const { Cell::new(None) };
    static CLIENT_NAVIGATION_JUMP: Cell<bool> = const { Cell::new(false) };
    static ACTIVE_GOAL: Cell<Option<Goal>> = const { Cell::new(None) };
    static ACTIVE_PATHING: Cell<bool> = const { Cell::new(false) };
    static ACTIVE_PAUSED: Cell<bool> = const { Cell::new(false) };
    static ACTIVE_TASK: Rc<RefCell<Option<ActiveTask>>> = Rc::default();
}

static CONTROL_HUB: OnceLock<Arc<ControlHub>> = OnceLock::new();
static CONTROL_SERVER: OnceLock<Option<server::ControlServer>> = OnceLock::new();
static NAVIGATION_SETTINGS: OnceLock<Mutex<NavigationSettings>> = OnceLock::new();
static CLIENT_NAVIGATION: OnceLock<Mutex<NavigationEngine>> = OnceLock::new();
type ServerNavigations = HashMap<u128, NavigationEngine>;
static SERVER_NAVIGATIONS: OnceLock<Mutex<ServerNavigations>> = OnceLock::new();
static SERVER_PLAYER_STATES: OnceLock<Mutex<HashMap<u128, ServerPlayerState>>> = OnceLock::new();
static CLIENT_PLAYER_STATE: OnceLock<Mutex<ServerPlayerState>> = OnceLock::new();
static CLIENT_SPRINT_STATE: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
type BlacklistScopes = HashMap<Option<u128>, HashSet<String>>;
type ExploreFilterScopes = HashMap<Option<u128>, Arc<exploration::Filter>>;

static BLACKLISTS: OnceLock<Mutex<BlacklistScopes>> = OnceLock::new();
static EXPLORE_FILTERS: OnceLock<Mutex<ExploreFilterScopes>> = OnceLock::new();

#[derive(Clone, Debug)]
enum ActiveTask {
    Elytra(elytra::Flight),
    Find(BlockSearch),
    Mine {
        search: BlockSearch,
        quantity: Option<mine_quantity::ItemGoal>,
        last_mined: Option<mine_quantity::PickupWindow>,
    },
    ClearArea {
        radius: i32,
        target: Option<Position>,
        last_scan: Option<Instant>,
    },
    ClearSelection {
        scan: selections::Scan,
        target: Option<Position>,
        last_scan: Option<Instant>,
    },
    Farm {
        crop: String,
        target_crop: Option<String>,
        target: Option<Position>,
        last_scan: Option<Instant>,
        remaining: Option<u32>,
        field: Option<farm::Field>,
        planting: Option<farm::Planting>,
    },
    Axis {
        step: [i32; 3],
    },
    Explore(exploration::Explorer),
    Follow(follow::Selector),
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
        queue: BuildQueue,
        jump: Option<(LevelRef, Position)>,
        replacement: Option<replacement::Replacement>,
    },
    Surface {
        target: Option<Position>,
    },
}

impl ActiveTask {
    fn block_search(&mut self) -> Option<&mut BlockSearch> {
        match self {
            Self::Mine { search, .. } | Self::Find(search) => Some(search),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct BuildPlacement {
    position: Position,
    block: Arc<str>,
}

#[derive(Deserialize)]
struct ExploreFilterPoint {
    x: i32,
    z: i32,
}

#[derive(Clone, Copy)]
struct DigProgress {
    target: Position,
    level: LevelRef,
    state: mod_api::BlockState,
    slot: u8,
    item: Option<mod_api::ItemKey>,
    progress: f32,
}

#[derive(Default)]
struct Excavation {
    progress: Option<DigProgress>,
    last_transfer: Option<i32>,
}

#[derive(Default)]
struct ServerPlayerState {
    backfill: backfill::Backfill,
    excavation: Excavation,
    goal: Option<Goal>,
    pathing: bool,
    task: Option<ActiveTask>,
    paused: bool,
}

pub fn control_hub() -> Arc<ControlHub> {
    CONTROL_HUB
        .get_or_init(|| Arc::new(ControlHub::default()))
        .clone()
}

/// Returns the live Baritone-compatible navigation settings used by future planner and action slices.
pub fn navigation_settings() -> NavigationSettings {
    live_settings().clone()
}

fn live_settings() -> std::sync::MutexGuard<'static, NavigationSettings> {
    NAVIGATION_SETTINGS
        .get_or_init(|| {
            Mutex::new(settings_file::load().unwrap_or_else(|err| {
                settings_file::report(&err);
                SextantConfig::from_env().navigation
            }))
        })
        .lock()
        .expect("Sextant settings poisoned")
}

/// Replaces the live navigation settings and refreshes every client and server planner.
pub fn replace_navigation_settings(settings: NavigationSettings) -> io::Result<()> {
    settings
        .validate()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid navigation settings"))?;
    update_live_settings(|current| {
        *current = settings;
        Ok(())
    })
}

fn update_live_settings(
    change: impl FnOnce(&mut NavigationSettings) -> Result<(), settings::SettingError>,
) -> io::Result<()> {
    let _edit = settings_file::EDITS
        .lock()
        .expect("Sextant settings writer poisoned");
    let mut previous = navigation_settings();
    let mut next = previous.clone();
    if change(&mut next).is_err() {
        return Ok(());
    }
    settings_file::save(&next)?;
    // A paused route cannot be replanned until resume. Keep it when only its appearance changes.
    previous.path_display = next.path_display;
    let replan = previous != next;
    *live_settings() = next;
    if replan {
        refresh_navigation_settings();
    }
    Ok(())
}

fn save_navigation_settings() {
    let _edit = settings_file::EDITS
        .lock()
        .expect("Sextant settings writer poisoned");
    if let Err(err) = settings_file::save(&navigation_settings()) {
        settings_file::report(&err);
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

fn active_task() -> Rc<RefCell<Option<ActiveTask>>> {
    ACTIVE_TASK.with(Rc::clone)
}

fn server_player_states() -> &'static Mutex<HashMap<u128, ServerPlayerState>> {
    SERVER_PLAYER_STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn client_player_state() -> &'static Mutex<ServerPlayerState> {
    CLIENT_PLAYER_STATE.get_or_init(|| Mutex::new(ServerPlayerState::default()))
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

fn ensure_control_server(host: &dyn mod_api::Host) {
    CONTROL_SERVER.get_or_init(|| {
        settings_file::bind(host);
        let config = SextantConfig::from_env();
        if config.api_enabled {
            server::ControlServer::start(config, control_hub()).ok()
        } else {
            None
        }
    });
}

mod hooks;
pub use hooks::hooks;

fn register_client_commands(event: &mut RegisterClientCommandsEvent<'_>) {
    event
        .commands
        .extend(CLIENT_USAGES.iter().map(|usage| Command::new(usage)));
}

fn register_server_commands(event: &mut RegisterCommandsEvent<'_>) {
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
                let Some(CommandArgumentValue::Vec3(target)) = invocation.argument("target") else {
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
                        }
                        .into(),
                    },
                );
                Ok(0)
            },
        ),
    );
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
        .push(
            Command::new("sextant goto <y:number>").executes(|_host, _source, invocation| {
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
            }),
        );
    event.commands.push(
        Command::new("sextant portal <dimension:word> <x:number> <y:number> <z:number>").executes(
            |_host, _source, invocation| {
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
            },
        ),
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
                    if let Some(CommandArgumentValue::Number(value)) = invocation.argument(name) {
                        args.push(value.to_string());
                    }
                }
                if args.len() == 1 && !blueprint.trim_start().starts_with('{') {
                    let parts: Vec<_> = blueprint.split_whitespace().map(str::to_owned).collect();
                    if parts.len() == 4 {
                        args = parts;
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
        (!usage.starts_with("sextant goto")
            || matches!(
                *usage,
                "sextant goto <block:word>" | "sextant goto <registry_name:id>"
            ))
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
                let mut values = Vec::new();
                for argument in &invocation.arguments {
                    if let CommandArgumentValue::Vec3(pos) = &argument.value {
                        values.extend(pos.map(|axis| axis.floor().to_string()));
                    } else if let Some(value) = command_argument_text(&argument.value) {
                        values.push(value);
                    }
                }
                let args = if action == "explorefilter" {
                    values
                        .first()
                        .map(|s| s.split_whitespace().map(str::to_owned).collect())
                        .unwrap_or_default()
                } else {
                    command_path_arguments(&invocation.literals, values)
                };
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

fn submit_client_input(host: &mut dyn ClientHost, request: Option<ControlRequest>) -> Flow {
    let Some(request) = request else {
        return Flow::Continue;
    };
    if let RequestKind::Command { name, args } = &request.kind {
        if apply_client_command(host, name, args) {
            return Flow::Cancel;
        }
    }
    control_hub().submit_with_id(request.request_id, request.kind);
    Flow::Cancel
}

// These actions can run from either a client input hook or the control queue.
// Navigation mutations run inside the player tick with its state loaded.
fn apply_client_command(host: &mut dyn ClientHost, name: &str, args: &[String]) -> bool {
    match name {
        "craft" => apply_client_craft(host, args),
        "click" if !args.is_empty() => {
            if let Some(player) = host.local_player() {
                apply_client_click(host, player, args);
            }
        }
        "item" if args.len() == 1 => {
            if let Some(player) = host.local_player() {
                apply_client_item(host, player, args);
            }
        }
        "help" if args.len() <= 1 => apply_client_help(host, args),
        "version" if args.is_empty() => apply_client_version(host),
        "get" if args.len() == 1 => apply_client_setting_get(host, &args[0]),
        "set" if args.len() == 1 && settings::canonical_name(&args[0]).is_some() => {
            apply_client_setting_get(host, &args[0])
        }
        "modified" if args.is_empty() => apply_client_modified(host),
        "set" if args == ["modified"] => apply_client_modified(host),
        "set" if args == ["list"] => apply_client_settings_list(host),
        "setting" | "settings" if args.is_empty() => apply_client_settings_list(host),
        "reload" if args.is_empty() => apply_client_reload(host),
        "look" if args.len() == 2 => {
            if let Some([yaw, pitch]) = parse_rotation(args) {
                let _ = host.set_local_rotation(yaw, pitch);
            }
        }
        "mount" => forward_client_server_command(host, name, args),
        "portal" if args.len() == 4 => forward_client_server_command(host, name, args),
        _ => return false,
    }
    true
}

fn tick_client_player(client: &mut dyn ClientHost, event: &mut mod_api::PlayerTickPreEvent) {
    // Remote players also fire this hook when they tick in the client level.
    if client.local_player() != Some(event.player) {
        return;
    }
    load_client_player_state();
    tick_client_player_inner(client, event);
    follow::listen(
        !ACTIVE_PAUSED.get() && matches!(*active_task().borrow(), Some(ActiveTask::Follow(_))),
    );
    save_client_player_state();
}

fn load_client_player_state() {
    let mut state = client_player_state()
        .lock()
        .expect("Sextant client player state poisoned");
    BACKFILL.replace(std::mem::take(&mut state.backfill));
    ACTIVE_GOAL.set(state.goal);
    ACTIVE_PATHING.set(state.pathing);
    active_task().replace(state.task.clone());
    ACTIVE_PAUSED.set(state.paused);
}

fn save_client_player_state() {
    let mut state = client_player_state()
        .lock()
        .expect("Sextant client player state poisoned");
    state.backfill = BACKFILL.take();
    state.goal = ACTIVE_GOAL.get();
    state.pathing = ACTIVE_PATHING.get();
    state.task = active_task().borrow().clone();
    state.paused = ACTIVE_PAUSED.get();
}

fn tick_client_player_inner(client: &mut dyn ClientHost, event: &mut mod_api::PlayerTickPreEvent) {
    bridge::tick_sneak(client);
    let previous_bridge = bridge::ATTEMPT.take();
    let previous_dig = CLIENT_DIG_TARGET.take();
    CLIENT_NAVIGATION_JUMP.set(false);
    release_client_actions(client);
    if let Some((level, pos)) = event
        .player
        .level(client)
        .zip(event.player.entity().position(client))
    {
        landmarks::tick(
            client,
            None,
            level,
            block_position(pos),
            client.graphics_options().render_distance,
            || world_data::client_root(client, event.player, "landmarks"),
        );
    }
    if let Some(request) = take_pending_client_request() {
        match request.kind {
            RequestKind::Stop => {
                ACTIVE_GOAL.set(None);
                ACTIVE_PATHING.set(false);
                active_task().replace(None);
                ACTIVE_PAUSED.set(false);
                client_navigation()
                    .lock()
                    .expect("Sextant navigation state poisoned")
                    .stop();
            }
            RequestKind::Go { target } => begin_goal_for_scope(target, None),
            RequestKind::Status => apply_client_status(client, event.player),
            RequestKind::Command { name, args } if name == "explorefilter" => {
                let message = apply_explore_filter(&args, None, &client.instance_dir());
                let _ = client.chat_line(message);
            }
            RequestKind::Command { name, args } if name == "invert" && args.is_empty() => {
                let _ = client.chat_line(invert_goal(None));
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "thisway" | "forward") && args.len() == 1 =>
            {
                store_directional_goal(client, event.player, &args[0], None);
            }
            RequestKind::Command { name, args } if name == "come" && args.is_empty() => {
                apply_client_come(client);
            }
            RequestKind::Command { name, args } if apply_client_command(client, &name, &args) => {}
            RequestKind::Command { name, args } if name == "render" && args.is_empty() => {
                forward_client_server_command(client, &name, &args);
            }
            RequestKind::Command { name, args } if name == "inventory" && args.is_empty() => {
                click_client_key(client, "key.inventory");
            }
            RequestKind::Command { name, args } if name == "click" && args.is_empty() => {
                apply_client_crosshair_click(client);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "leftclick" | "rightclick") && args.is_empty() =>
            {
                apply_client_crosshair_action(client, name == "rightclick");
            }
            RequestKind::Command { name, args } if name == "goal" && args == ["get"] => {
                apply_client_status(client, event.player);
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
                elytra::command(client, event.player, &args);
            }
            RequestKind::Command { name, args } if replacement::handles(&name, &args) => {
                if let Err(text) = replacement::start(client, None, &args) {
                    let _ = client.chat_line(text);
                }
            }
            RequestKind::Command { name, args }
                if args.is_empty()
                    && matches!(name.as_str(), "repack" | "saveall" | "reloadall") =>
            {
                apply_command(&name, &args, None, None);
                let text = landmarks::maintenance(
                    client,
                    event.player,
                    None,
                    &name,
                    client.graphics_options().render_distance,
                );
                let _ = client.chat_line(text);
            }
            RequestKind::Command { name, args } if name == "find" => {
                let report = landmarks::find(client, event.player, None, &args);
                for text in landmarks::messages(&report) {
                    let _ = client.chat_line(text);
                }
                control_hub().record_find(None, request.request_id, report);
            }
            RequestKind::Command { name, args } if clipboard::handles(&name, &args) => {
                let text = clipboard::command(client, event.player, None, &args);
                let _ = client.chat_line(text);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "sel" | "selection" | "s") && args == ["get"] =>
            {
                apply_client_selection_get(client, None);
            }
            RequestKind::Command { name, args }
                if waypoints::handles(
                    &name,
                    &args,
                    event.player.entity().position(client).map(block_position),
                ) =>
            {
                if let Some(collection) = waypoints::Collection::client(client, event.player)
                    && let Some(text) = waypoints::reply(collection.command(
                        &name,
                        &args,
                        event.player.entity().position(client).map(block_position),
                    ))
                {
                    let _ = client.chat_line(text);
                }
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "build" | "schematica" | "litematica") =>
            {
                let pos = event.player.entity().position(client).map(block_position);
                if let Err(text) = start_blueprint(&args, client, pos, None) {
                    let _ = client.chat_line(text);
                }
            }
            RequestKind::Command { name, args } => apply_command(
                &name,
                &args,
                None,
                event.player.entity().position(client).map(block_position),
            ),
        }
    }
    let Some(current) = event.player.entity().position(client) else {
        return;
    };
    let level = event.player.level(client);
    if ACTIVE_PAUSED.get() {
        set_client_sprint(client, false);
        update_agent_state(current, [0.0; 3], None);
        return;
    }
    if !ACTIVE_PATHING.get() {
        BACKFILL.take();
        set_client_sprint(client, false);
        update_agent_state(current, [0.0; 3], None);
        return;
    }
    let launch_ledge = match elytra::tick(client, event.player, level, current) {
        elytra::FlightTick::Control => {
            set_client_sprint(client, false);
            update_agent_state(current, [0.0; 3], None);
            return;
        }
        elytra::FlightTick::Walk(ledge) => Some(Goal::from(ledge)),
        elytra::FlightTick::Inactive => None,
    };
    let collecting = match tick_client_planting(client, event.player, level) {
        Some(farm::PlantStep::Wait) => {
            set_client_sprint(client, false);
            update_agent_state(current, [0.0; 3], None);
            return;
        }
        Some(farm::PlantStep::Collect) => true,
        _ => false,
    };
    if tick_build_jump(HostSide::Client(client), event.player, level, current) {
        update_agent_state(current, [0.0; 3], None);
        return;
    }
    let rotation = event.player.entity().rotation(client);
    resolve_find_task(
        HostSide::Client(client),
        event.player,
        level,
        current,
        rotation,
    );
    let Some(target) = launch_ledge.or(ACTIVE_GOAL.get()) else {
        set_client_sprint(client, false);
        update_agent_state(current, [0.0; 3], None);
        return;
    };
    let (delta, jump, arrived) = match client_step(client, level, current, target, event.player) {
        PlayerStep::Motion {
            delta,
            jump,
            arrived,
        } => (delta, jump, arrived),
        PlayerStep::Parkour { delta, launch, yaw } => {
            if launch {
                let pitch = rotation.map_or(0.0, |r| r[1]);
                let _ = client.set_local_rotation(yaw, pitch);
            }
            (delta, launch, false)
        }
        PlayerStep::Bridge { from, to } => {
            set_client_sprint(client, false);
            bridge::place(client, event.player, from, to, previous_bridge);
            update_agent_state(current, [0.0; 3], None);
            return;
        }
        PlayerStep::Backfill { position, state } => {
            if let Some(level) = level {
                building::place(
                    client,
                    event.player,
                    level,
                    position,
                    state,
                    &navigation_settings(),
                );
            }
            set_client_sprint(client, false);
            update_agent_state(current, [0.0; 3], None);
            return;
        }
        PlayerStep::Break(block) => {
            set_client_sprint(client, false);
            dig_client_block(client, event.player, block, previous_dig);
            if CLIENT_DIG_TARGET.get() == Some(block) {
                remember_excavation(level, block);
            }
            update_agent_state(current, [0.0; 3], None);
            return;
        }
    };
    CLIENT_NAVIGATION_JUMP.set(jump);
    set_client_sprint(client, should_sprint(&navigation_settings(), delta));
    // Entity.move updates the ground flag. Let vanilla consume the jump input
    // before applying horizontal steering on the following airborne ticks.
    let moved =
        if delta == [0.0; 3] || (jump && event.player.entity().on_ground(client) == Some(true)) {
            [0.0; 3]
        } else {
            client
                .move_local_player_by([delta[0], 0.0, delta[2]])
                .ok()
                .flatten()
                .unwrap_or([0.0; 3])
        };
    if arrived && !collecting && launch_ledge.is_none() {
        if let (Some(level), Some((pos, crop))) = (level, active_farm_target()) {
            if farm_target_ready(client, level, pos, crop) {
                dig_client_block(client, event.player, pos, previous_dig);
            } else if previous_dig == Some(pos)
                && block_id_at(client, level, pos).is_some_and(observation::is_air_id)
            {
                if farm::Column::from_id(crop).is_some() {
                    ACTIVE_GOAL.set(None);
                    finish_block_task();
                } else if let Some(ActiveTask::Farm { planting, .. }) =
                    active_task().borrow_mut().as_mut()
                {
                    *planting = Some(farm::Planting::new(level, pos, crop));
                }
            } else {
                skip_denied_target();
            }
        } else if let Some((position, wanted)) = active_client_break_target() {
            let tunnel = matches!(*active_task().borrow(), Some(ActiveTask::Tunnel { .. }));
            if level.is_some_and(|level| {
                client_target_is_gone(client, level, position, wanted.as_deref())
            }) {
                ACTIVE_GOAL.set(None);
                finish_block_task();
            } else if level
                .and_then(|level| block_id_at(client, level, position))
                .is_some_and(|id| !navigation_settings().can_break(id))
            {
                skip_denied_target();
            } else if wanted.is_some() || tunnel {
                if let Some(point) = level.and_then(|level| {
                    let eye = event.player.entity().eye_position(client)?;
                    observation::ore_aim_point(client, level, eye, position)
                }) {
                    dig_client_block_at(client, event.player, position, point, previous_dig);
                    if CLIENT_DIG_TARGET.get() == Some(position) && tunnel {
                        remember_excavation(level, position);
                    }
                }
            } else {
                dig_client_block(client, event.player, position, previous_dig);
            }
        } else if let Some((placement, replacement)) = active_build_target() {
            if let Some(level) = level {
                let pos = placement.position;
                let settings = navigation_settings();
                match building::cell_action(
                    client,
                    level,
                    &placement,
                    &settings,
                    Supply::Client(event.player),
                    replacement.as_ref(),
                ) {
                    action @ (CellAction::Skip | CellAction::Denied) => {
                        ACTIVE_GOAL.set(None);
                        advance_build_task(action == CellAction::Denied);
                    }
                    CellAction::Edit { from, .. } if from != block_position(current) => {
                        ACTIVE_GOAL.set(Some(from.into()))
                    }
                    CellAction::Edit {
                        edit: Edit::Break, ..
                    } => {
                        if let Some(point) = event
                            .player
                            .entity()
                            .eye_position(client)
                            .and_then(|eye| building::break_point(client, level, eye, pos))
                        {
                            dig_client_block_at(client, event.player, pos, point, previous_dig);
                            if CLIENT_DIG_TARGET.get() == Some(pos) {
                                remember_replacement_dig(pos);
                            }
                        }
                        ACTIVE_GOAL.set(None);
                    }
                    CellAction::Edit {
                        edit: Edit::Place(state),
                        ..
                    } => building::place(client, event.player, level, pos, state, &settings),
                    CellAction::Jump { from } => {
                        begin_build_jump(level, from, block_position(current))
                    }
                    CellAction::Wait | CellAction::Unloaded => ACTIVE_GOAL.set(None),
                }
            }
        } else {
            ACTIVE_GOAL.set(None);
            finish_navigation_task();
        }
    }
    update_agent_state(current, moved, None);
}

fn active_client_break_target() -> Option<(Position, Option<String>)> {
    match &*active_task().borrow() {
        Some(ActiveTask::Mine { search, .. }) => search
            .confirmed_target()
            .map(|target| (target, Some(search.block.clone()))),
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

fn block_id_at(host: &dyn mod_api::Host, level: LevelRef, pos: Position) -> Option<&str> {
    level.block(host, [pos.x, pos.y, pos.z])?.id(host)
}

fn dig_client_block(
    client: &mut dyn ClientHost,
    player: mod_api::PlayerRef,
    block: Position,
    previous: Option<Position>,
) {
    let center = [block.x, block.y, block.z].map(|v| f64::from(v) + 0.5);
    dig_client_block_at(client, player, block, center, previous);
}

fn dig_client_block_at(
    client: &mut dyn ClientHost,
    player: mod_api::PlayerRef,
    block: Position,
    point: [f64; 3],
    previous: Option<Position>,
) {
    let settings = navigation_settings();
    if aim_at_point(client, player, point)
        && matches!(client.crosshair_target(), Some(mod_api::CrosshairTarget::Block { pos, .. })
            if [pos.x, pos.y, pos.z] == [block.x, block.y, block.z])
        && let Some(level) = player.level(client)
        && block_id_at(client, level, block).is_some_and(|id| settings.can_break(id))
        && let Some(state) = level.block_state(client, [block.x, block.y, block.z])
        && let Some(slot) = mining::tool_slot(client, player, level, block, state, &settings)
        && let Some(slot) = inventory::client_hotbar_slot(client, player, slot, &settings)
        && (player.selected_slot(client) == Some(usize::from(slot))
            || client.select_hotbar_slot(slot).is_ok())
        && let Ok(attack) = client.vanilla_key_mapping("key.attack")
    {
        if previous != Some(block) {
            let _ = attack.click(client);
        }
        let _ = attack.set_down(client, true);
        CLIENT_DIG_TARGET.set(Some(block));
    }
}

fn remember_excavation(level: Option<LevelRef>, block: Position) {
    if let Some(level) = level
        && live_settings().backfill
    {
        BACKFILL.with_borrow_mut(|fill| fill.record(level, block));
    }
}

fn release_client_actions(client: &mut dyn ClientHost) {
    set_client_key(client, "key.attack", false);
    set_client_key(client, "key.use", false);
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

fn client_use_block(
    client: &mut dyn ClientHost,
    player: mod_api::PlayerRef,
    target: Position,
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
    if !aim_at_block(client, player, target) {
        return false;
    }
    set_client_key(client, "key.use", true);
    true
}

fn aim_at_block(client: &mut dyn ClientHost, player: mod_api::PlayerRef, target: Position) -> bool {
    aim_at_point(
        client,
        player,
        [target.x, target.y, target.z].map(|v| f64::from(v) + 0.5),
    )
}

fn aim_at_point(client: &mut dyn ClientHost, player: mod_api::PlayerRef, target: [f64; 3]) -> bool {
    let Some(current) = player.entity().eye_position(client) else {
        return false;
    };
    let dx = target[0] - current[0];
    let dy = target[1] - current[1];
    let dz = target[2] - current[2];
    let horizontal = dx.hypot(dz);
    if !horizontal.is_finite() || !dx.is_finite() || !dy.is_finite() || !dz.is_finite() {
        return false;
    }
    let yaw = (-dx).atan2(dz).to_degrees() as f32;
    let pitch = (-dy).atan2(horizontal).to_degrees() as f32;
    client.set_local_rotation(yaw, pitch).is_ok()
}

fn select_client_item(client: &mut dyn ClientHost, player: mod_api::PlayerRef, wanted: &str) {
    let wanted = wanted.strip_prefix("minecraft:").unwrap_or(wanted);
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
    if let Some(item) = args.first() {
        select_client_item(client, player, item);
    }
}

fn tick_server_player(server: &mut dyn ServerHost, event: &mut mod_api::PlayerTickPreEvent) {
    let player_id = event.player.uuid();
    let mut excavation = load_server_player_state(player_id);
    if excavation.last_transfer.is_some_and(|last| {
        event.player.entity().tick_count(server).is_none_or(|now| {
            inventory::transfer_ready(
                last,
                now,
                navigation_settings().ticks_between_inventory_moves,
            )
        })
    }) {
        excavation.last_transfer = None;
    }
    sync_server_navigation(player_id);
    tick_server_player_inner(server, event, &mut excavation);
    save_server_player_state(player_id, excavation);
}

fn load_server_player_state(player_id: u128) -> Excavation {
    let state = server_player_states()
        .lock()
        .expect("Sextant server player states poisoned")
        .remove(&player_id)
        .unwrap_or_default();
    BACKFILL.replace(state.backfill);
    ACTIVE_GOAL.set(state.goal);
    ACTIVE_PATHING.set(state.pathing);
    active_task().replace(state.task);
    ACTIVE_PAUSED.set(state.paused);
    state.excavation
}

fn sync_server_navigation(player_id: u128) {
    let pathing = ACTIVE_PATHING.get();
    let goal = ACTIVE_GOAL.get();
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

fn save_server_player_state(player_id: u128, excavation: Excavation) {
    let state = ServerPlayerState {
        backfill: BACKFILL.take(),
        excavation,
        goal: ACTIVE_GOAL.get(),
        pathing: ACTIVE_PATHING.get(),
        task: active_task().borrow().clone(),
        paused: ACTIVE_PAUSED.get(),
    };
    let mut states = server_player_states()
        .lock()
        .expect("Sextant server player states poisoned");
    if state.goal.is_none()
        && !state.pathing
        && state.task.is_none()
        && !state.paused
        && state.excavation.last_transfer.is_none()
    {
        states.remove(&player_id);
        server_navigations()
            .lock()
            .expect("Sextant server navigation state poisoned")
            .remove(&player_id);
    } else {
        states.insert(player_id, state);
    }
}

fn tick_server_player_inner(
    server: &mut dyn ServerHost,
    event: &mut mod_api::PlayerTickPreEvent,
    excavation: &mut Excavation,
) {
    let previous_dig = excavation.progress.take();
    let player_id = event.player.uuid();
    if let Some((level, pos)) = event
        .player
        .level(server)
        .zip(event.player.entity().position(server))
    {
        landmarks::tick(
            server,
            Some(player_id),
            level,
            block_position(pos),
            server.server_view_distance().unwrap_or(2),
            || world_data::server_root(server, "landmarks"),
        );
    }
    if let Some(request) = take_pending_request_for(player_id) {
        match request.kind {
            RequestKind::Stop => {
                ACTIVE_GOAL.set(None);
                ACTIVE_PATHING.set(false);
                active_task().replace(None);
                ACTIVE_PAUSED.set(false);
                stop_server_navigation(player_id);
            }
            RequestKind::Go { target } => begin_goal_for_scope(target, Some(player_id)),
            RequestKind::Status => apply_server_status(server, event.player),
            RequestKind::Command { name, args } if name == "explorefilter" => {
                let message = apply_explore_filter(&args, Some(player_id), &server.instance_dir());
                let _ = event.player.tell(server, message);
            }
            RequestKind::Command { name, args } if name == "invert" && args.is_empty() => {
                let _ = event.player.tell(server, invert_goal(Some(player_id)));
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "thisway" | "forward") && args.len() == 1 =>
            {
                store_directional_goal(server, event.player, &args[0], Some(player_id));
            }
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
            RequestKind::Command { name, .. } if name == "elytra" => {
                let _ = event
                    .player
                    .tell(server, localized_text("sextant.elytra.client", Vec::new()));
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
            RequestKind::Command { name, args } if name == "goal" && args == ["get"] => {
                apply_server_status(server, event.player);
            }
            RequestKind::Command { name, args } if name == "help" && args.len() <= 1 => {
                apply_server_help(server, event.player, &args);
            }
            RequestKind::Command { name, args } if name == "version" && args.is_empty() => {
                apply_server_version(server, event.player);
            }
            RequestKind::Command { name, args }
                if args.len() == 1
                    && (name == "get"
                        || (name == "set" && settings::canonical_name(&args[0]).is_some())) =>
            {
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
            RequestKind::Command { name, args } if replacement::handles(&name, &args) => {
                if let Err(text) = replacement::start(server, Some(player_id), &args) {
                    let _ = event.player.tell(server, text);
                }
            }
            RequestKind::Command { name, args }
                if args.is_empty()
                    && matches!(name.as_str(), "repack" | "saveall" | "reloadall") =>
            {
                apply_command(&name, &args, Some(player_id), None);
                let text = landmarks::maintenance(
                    server,
                    event.player,
                    Some(player_id),
                    &name,
                    server.server_view_distance().unwrap_or(2),
                );
                let _ = event.player.tell(server, text);
            }
            RequestKind::Command { name, args } if name == "find" => {
                let report = landmarks::find(server, event.player, Some(player_id), &args);
                for text in landmarks::messages(&report) {
                    let _ = event.player.tell(server, text);
                }
                control_hub().record_find(Some(player_id), request.request_id, report);
            }
            RequestKind::Command { name, args } if clipboard::handles(&name, &args) => {
                let text = clipboard::command(server, event.player, Some(player_id), &args);
                let _ = event.player.tell(server, text);
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "sel" | "selection" | "s") && args == ["get"] =>
            {
                apply_server_selection_get(server, event.player, Some(player_id));
            }
            RequestKind::Command { name, args }
                if waypoints::handles(
                    &name,
                    &args,
                    event.player.entity().position(server).map(block_position),
                ) =>
            {
                if let Some(collection) = waypoints::Collection::server(server, event.player)
                    && let Some(text) = waypoints::reply(collection.command(
                        &name,
                        &args,
                        event.player.entity().position(server).map(block_position),
                    ))
                {
                    let _ = event.player.tell(server, text);
                }
            }
            RequestKind::Command { name, args }
                if matches!(name.as_str(), "build" | "schematica" | "litematica") =>
            {
                let pos = event.player.entity().position(server).map(block_position);
                if let Err(text) = start_blueprint(&args, server, pos, Some(player_id)) {
                    let _ = event.player.tell(server, text);
                }
            }
            RequestKind::Command { name, args } => {
                apply_command(
                    &name,
                    &args,
                    Some(player_id),
                    event.player.entity().position(server).map(block_position),
                );
            }
        }
    }
    let entity = event.player.entity();
    let Some(current) = entity.position(server) else {
        return;
    };
    let level = event.player.level(server);
    if ACTIVE_PAUSED.get() {
        let _ = entity.set_sprinting(server, false);
        set_server_jumping(server, entity, false);
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    }
    if !ACTIVE_PATHING.get() {
        BACKFILL.take();
        let _ = entity.set_sprinting(server, false);
        set_server_jumping(server, entity, false);
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    }
    if tick_build_jump(HostSide::Server(server), event.player, level, current) {
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    }
    let rotation = event.player.entity().rotation(server);
    resolve_find_task(
        HostSide::Server(server),
        event.player,
        level,
        current,
        rotation,
    );
    let Some(target) = ACTIVE_GOAL.get() else {
        set_server_jumping(server, entity, false);
        update_agent_state(current, [0.0; 3], Some(player_id));
        return;
    };
    let (delta, jump, arrived) = match server_step(server, level, current, target, event.player) {
        PlayerStep::Motion {
            delta,
            jump,
            arrived,
        } => (delta, jump, arrived),
        PlayerStep::Parkour { delta, launch, .. } => (delta, launch, false),
        PlayerStep::Bridge { .. } => ([0.0; 3], false, false),
        PlayerStep::Backfill { position, state } => {
            if let Some(level) = level {
                place_build_block(server, level, event.player, position, state);
            }
            set_server_jumping(server, entity, false);
            let _ = entity.set_sprinting(server, false);
            update_agent_state(current, [0.0; 3], Some(player_id));
            return;
        }
        PlayerStep::Break(block) => {
            set_server_jumping(server, entity, false);
            let _ = entity.set_sprinting(server, false);
            if let Some(level) = level {
                match dig_server_block(
                    server,
                    event.player,
                    level,
                    block,
                    false,
                    previous_dig,
                    excavation,
                ) {
                    BreakResult::Broken => remember_excavation(Some(level), block),
                    BreakResult::Denied => {
                        with_server_navigation(player_id, |engine| engine.refuse_block(block))
                    }
                    BreakResult::Waiting => {}
                }
            }
            update_agent_state(current, [0.0; 3], Some(player_id));
            return;
        }
    };
    set_server_jumping(server, entity, jump);
    let _ = entity.set_sprinting(server, should_sprint(&navigation_settings(), delta));
    let moved = if jump && entity.on_ground(server) == Some(true) {
        launch_server_jump(server, entity, delta);
        [0.0; 3]
    } else if delta == [0.0; 3] {
        [0.0; 3]
    } else {
        entity
            .move_by(server, [delta[0], 0.0, delta[2]], MoveCause::SelfMovement)
            .unwrap_or([0.0; 3])
    };
    if arrived {
        let mine = active_mine_target();
        let farm = active_farm_target();
        let build = active_build_target();
        let stale_crop = farm.is_some_and(|(pos, crop)| {
            level.is_none_or(|level| !farm_target_ready(server, level, pos, crop))
        });
        let complete = if stale_crop {
            skip_denied_target();
            false
        } else if let Some(block) = mine {
            if let Some(level) = level {
                match dig_server_block(
                    server,
                    event.player,
                    level,
                    block,
                    farm.is_some(),
                    previous_dig,
                    excavation,
                ) {
                    BreakResult::Broken => {
                        if matches!(*active_task().borrow(), Some(ActiveTask::Tunnel { .. })) {
                            remember_excavation(Some(level), block);
                        }
                        true
                    }
                    BreakResult::Waiting => false,
                    BreakResult::Denied => {
                        skip_denied_target();
                        false
                    }
                }
            } else {
                false
            }
        } else if let (Some((placement, filter)), Some(level)) = (build.as_ref(), level) {
            match building::cell_action(
                server,
                level,
                placement,
                &navigation_settings(),
                Supply::Server(event.player),
                filter.as_ref(),
            ) {
                CellAction::Skip => true,
                CellAction::Denied => {
                    ACTIVE_GOAL.set(None);
                    advance_build_task(true);
                    false
                }
                CellAction::Edit { from, .. } if from != block_position(current) => {
                    ACTIVE_GOAL.set(Some(from.into()));
                    false
                }
                CellAction::Edit {
                    edit: Edit::Place(state),
                    ..
                } => place_build_block(server, level, event.player, placement.position, state),
                CellAction::Edit {
                    edit: Edit::Break, ..
                } => match dig_server_block(
                    server,
                    event.player,
                    level,
                    placement.position,
                    false,
                    previous_dig,
                    excavation,
                ) {
                    BreakResult::Denied => {
                        ACTIVE_GOAL.set(None);
                        advance_build_task(true);
                        false
                    }
                    BreakResult::Waiting => false,
                    BreakResult::Broken => {
                        remember_replacement_dig(placement.position);
                        ACTIVE_GOAL.set(None);
                        false
                    }
                },
                CellAction::Jump { from } => {
                    begin_build_jump(level, from, block_position(current));
                    false
                }
                CellAction::Wait | CellAction::Unloaded => {
                    ACTIVE_GOAL.set(None);
                    false
                }
            }
        } else {
            build.is_none()
        };
        if complete {
            let _ = entity.set_sprinting(server, false);
            set_server_jumping(server, entity, false);
            if let (Some((position, crop)), Some(level)) = (farm.as_ref(), level)
                && farm::Column::from_id(crop).is_none()
            {
                farm::replant_server(server, level, event.player, *position, crop);
            }
            ACTIVE_GOAL.set(None);
            if mine.is_some() {
                finish_block_task();
            } else if build.is_some() {
                advance_build_task(false);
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
    side: HostSide<'_>,
    actor: mod_api::PlayerRef,
    level: Option<LevelRef>,
    current: [f64; 3],
    rotation: Option<[f32; 2]>,
) {
    let (host, scope): (&dyn mod_api::Host, Option<u128>) = match &side {
        HostSide::Client(client) => (&**client, None),
        HostSide::Server(server) => (&**server, Some(actor.uuid())),
    };
    let task_slot = active_task();
    if let Some(ActiveTask::Follow(selector)) = task_slot.borrow().as_ref() {
        let settings = navigation_settings();
        let next = level
            .and_then(|level| {
                selector.nearest(
                    &side,
                    level,
                    actor,
                    current,
                    settings.follow_target_max_distance,
                )
            })
            .map(|pos| {
                offset_position(
                    pos,
                    settings.follow_offset_distance,
                    settings.follow_offset_direction,
                )
            })
            .filter(|pos| !within_follow_radius(current, *pos, settings.follow_radius))
            .map(block_position);
        if ACTIVE_GOAL.replace(next.map(Goal::from)).is_some() && next.is_none() {
            stop_navigation_for_scope(scope);
        }
        return;
    }
    let Some(level) = level else { return };
    {
        let mut task = task_slot.borrow_mut();
        if let Some(ActiveTask::Explore(job)) = task.as_mut() {
            let current = block_position(current);
            let radius = match &side {
                HostSide::Client(host) => host.graphics_options().render_distance,
                HostSide::Server(host) => host.server_view_distance().unwrap_or(2),
            };
            let filter = explore_filters().lock().unwrap().get(&scope).cloned();
            let settings = live_settings();
            let directive = landmarks::with_known_chunks(
                host,
                level,
                scope,
                current,
                radius,
                settings.chunk_caching,
                |seen| job.update(level, current, filter, &settings, seen),
            );
            drop(settings);
            let goal = match directive {
                exploration::Directive::Walk(goal) => Some(goal),
                exploration::Directive::Wait => None,
                exploration::Directive::Finished => {
                    let message = localized_text("sextant.explore.complete", vec![]);
                    match side {
                        HostSide::Client(host) => {
                            let _ = host.chat_line(message);
                        }
                        HostSide::Server(host) => {
                            let _ = actor.tell(host, message);
                        }
                    }
                    *task = None;
                    ACTIVE_PATHING.set(false);
                    None
                }
            };
            if ACTIVE_GOAL.replace(goal) != goal {
                stop_navigation_for_scope(scope);
            }
            return;
        }
    }
    if task_slot
        .borrow_mut()
        .as_mut()
        .and_then(ActiveTask::block_search)
        .is_some_and(|s| s.enter_level(level))
    {
        if let Some(ActiveTask::Mine { last_mined, .. }) = task_slot.borrow_mut().as_mut() {
            *last_mined = None;
        }
        ACTIVE_GOAL.set(None);
        stop_navigation_for_scope(scope);
    }
    {
        let mut task = task_slot.borrow_mut();
        if let Some(ActiveTask::Mine {
            search,
            quantity,
            last_mined,
        }) = task.as_mut()
        {
            if quantity.as_mut().is_some_and(|goal| {
                goal.reached(host, actor, search.ground.primary(host, &search.block))
            }) {
                *task = None;
                ACTIVE_GOAL.set(None);
                ACTIVE_PATHING.set(false);
                stop_navigation_for_scope(scope);
                return;
            }
            if live_settings().legit_mine {
                search
                    .strip
                    .get_or_insert_with(|| mining::StripMine::new(rotation.map_or(0.0, |r| r[0])));
            } else if search.strip.take().is_some() && search.target.is_none() {
                search.last_scan = None;
                ACTIVE_GOAL.set(None);
                stop_navigation_for_scope(scope);
            }
            if let Some(target) = search.target {
                let observed = block_id_at(host, level, target);
                let unconfirmed = search.unconfirmed_id.is_some();
                let mined = !unconfirmed
                    && observed
                        .is_some_and(|id| !observation::block_id_matches_any(id, &search.block));
                if mined {
                    // A mined floor can disappear before navigation reports arrival again.
                    search.forget_ore(target);
                    *last_mined = Some(mine_quantity::PickupWindow::new(target));
                }
                let (heights, distance, undiscovered, refresh_cache) = {
                    let settings = live_settings();
                    (
                        level
                            .height(host)
                            .map(|bounds| observation::mining_heights(bounds, &settings)),
                        observation::mining_air_distance(&settings),
                        settings.legit_mine
                            && !search.known_ore(target, settings.legit_mine_include_diagonals),
                        search.unconfirmed_id.as_deref().is_some_and(|id| {
                            observed.is_some()
                                || !settings.chunk_caching
                                || settings.legit_mine
                                || !settings.can_break(id)
                        }),
                    )
                };
                if mined
                    || undiscovered
                    || refresh_cache
                    || heights.is_none_or(|range| !range.contains(&target.y))
                    || distance.is_some_and(|d| {
                        !observation::near_known_air(
                            host,
                            level,
                            target,
                            block_position(current),
                            d,
                        )
                    })
                {
                    search.target = None;
                    search.unconfirmed_id = None;
                    search.last_scan = None;
                    ACTIVE_GOAL.set(None);
                    stop_navigation_for_scope(scope);
                }
            }
            if let Some(pickup) = last_mined {
                let settings = navigation_settings();
                if pickup.waiting(quantity.is_some(), settings.mine_drop_loiter_ms) {
                    let target = pickup.position;
                    let approach = quantity.is_some()
                        && block_position(current) != target
                        && observation::walk_tile(host, level, target, &settings) == Tile::Open;
                    ACTIVE_GOAL.set(approach.then(|| Goal::from(target)));
                    return;
                }
                ACTIVE_GOAL.set(None);
                *last_mined = None;
            }
        }
    }
    if let Some(ActiveTask::Find(search)) = task_slot.borrow_mut().as_mut()
        && let Some(pos) = search.target
        && block_id_at(host, level, pos)
            .is_some_and(|id| !observation::block_id_matches_any(id, &search.block))
    {
        search.target = None;
        search.last_scan = None;
        ACTIVE_GOAL.set(None);
        stop_navigation_for_scope(scope);
    }
    if let Some(goal) = ACTIVE_GOAL.get() {
        let task = task_slot.borrow();
        let loaded_destination = match task.as_ref() {
            Some(ActiveTask::Find(search)) => search
                .target
                .is_some_and(|p| goal == Goal::from(p) && block_id_at(host, level, p).is_some()),
            Some(ActiveTask::Build { queue, .. }) => {
                queue.current().is_some_and(|cell| {
                    let pos = cell.position;
                    // A build stance is always outside the cell. An exact goal here
                    // was used to approach an unloaded chunk. Recheck before the
                    // movement planner can excavate or enter the newly loaded cell.
                    goal == Goal::from(pos)
                        && level.block_state(host, [pos.x, pos.y, pos.z]).is_some()
                })
            }
            _ => false,
        };
        let surveying = match task.as_ref() {
            Some(ActiveTask::Find(search)) => search.target.is_none() && search.roaming.is_some(),
            Some(ActiveTask::Mine { search, .. }) => {
                search.target.is_none() && (search.strip.is_some() || search.roaming.is_some())
                    || search.ground.pursuing()
                    || live_settings().mine_scan_dropped_items
            }
            _ => false,
        };
        if loaded_destination {
            ACTIVE_GOAL.set(None);
            stop_navigation_for_scope(scope);
        } else if !surveying {
            return;
        }
    }
    let current_block = Position {
        x: current[0].floor() as i32,
        y: current[1].floor() as i32,
        z: current[2].floor() as i32,
    };
    let mut task_state = task_slot.borrow_mut();
    let Some(task) = task_state.as_mut() else {
        return;
    };
    if task.block_search().is_some_and(|search| {
        search
            .last_scan
            .is_some_and(|last| last.elapsed() < Duration::from_millis(250))
    }) {
        return;
    }
    let settings = navigation_settings();
    let mining = matches!(task, ActiveTask::Mine { .. });
    let goal = match task {
        ActiveTask::Elytra(_) => return,
        ActiveTask::Find(search) | ActiveTask::Mine { search, .. } => {
            search.last_scan = Some(Instant::now());
            let following_block = search.target.is_some() && ACTIVE_GOAL.get().is_some();
            let mut strip_y = None;
            let mut eligible = true;
            if search.target.is_none() {
                search.unconfirmed_id = None;
                let mut blacklist = blacklists()
                    .lock()
                    .expect("Sextant blacklist state poisoned")
                    .get(&scope)
                    .cloned()
                    .unwrap_or_default();
                let mode = if mining {
                    blacklist.extend(
                        search
                            .block
                            .split('\0')
                            .filter(|id| !settings.can_break(id))
                            .map(|id| observation::block_key(id).to_owned()),
                    );
                    let Some(bounds) = level.height(host) else {
                        return;
                    };
                    let heights = observation::mining_heights(bounds, &settings);
                    eligible = !heights.is_empty()
                        && search
                            .block
                            .split('\0')
                            .any(|id| !blacklist.contains(observation::block_key(id)));
                    if search.strip.is_some() && bounds.1 >= 2 && eligible {
                        strip_y = Some(
                            settings
                                .legit_mine_y_level
                                .clamp(bounds.0, bounds.0.saturating_add(bounds.1 - 2)),
                        );
                    }
                    SearchMode::Mine {
                        sight: settings.legit_mine.then(|| OreSight {
                            eye: actor.entity().eye_position(host),
                            diagonals: settings.legit_mine_include_diagonals,
                        }),
                        air_distance: observation::mining_air_distance(&settings),
                        heights,
                    }
                } else {
                    eligible = !blacklist.contains(observation::block_key(&search.block));
                    SearchMode::Find
                };
                search.target =
                    search.nearest(host, level, current_block, FIND_RADIUS, &blacklist, &mode);
                if search.target.is_none()
                    && eligible
                    && settings.chunk_caching
                    && (!mining || !settings.legit_mine)
                {
                    let wanted: Vec<_> = search
                        .block
                        .split('\0')
                        .map(observation::block_key)
                        .filter(|id| !blacklist.contains(*id))
                        .collect();
                    if let Some((pos, id)) =
                        landmarks::locations(host, scope, level, current_block, &wanted)
                            .into_iter()
                            .find(|(pos, _)| {
                                !search.excludes(*pos)
                                    && mode.accepts_cached(host, level, *pos, current_block)
                            })
                    {
                        search.target = Some(pos);
                        if mining && block_id_at(host, level, pos).is_none() {
                            search.unconfirmed_id = Some(id);
                        }
                    }
                }
            }
            if mining {
                let was_pursuing = search.ground.pursuing();
                let destination = if settings.mine_scan_dropped_items {
                    search.ground.nearest(
                        &side,
                        level,
                        actor,
                        current_block,
                        &search.block,
                        search.target,
                    )
                } else {
                    search.ground.cancel();
                    None
                };
                if let Some(pos) = destination {
                    search.target = None;
                    ACTIVE_GOAL.set(Some(pos.into()));
                    return;
                }
                if was_pursuing {
                    ACTIVE_GOAL.set(None);
                    stop_navigation_for_scope(scope);
                }
                if following_block {
                    return;
                }
                if search.target.is_none()
                    && let Some(strip) = &mut search.strip
                {
                    let goal = strip_y.map(|y| strip.goal(current_block, y));
                    if ACTIVE_GOAL.replace(goal) != goal {
                        stop_navigation_for_scope(scope);
                    }
                    return;
                }
            }
            let Some(found) = search.target else {
                let goal = if eligible && settings.explore_for_blocks {
                    let roam = search.roaming.get_or_insert_with(|| {
                        Arc::new(exploration::Explorer::for_blocks(current_block))
                    });
                    Arc::make_mut(roam).next_block_search(level, current_block, &settings)
                } else {
                    search.roaming = None;
                    // An explicit blacklist or an impossible mining band can be
                    // changed during the job. Leave those searches parked.
                    if eligible {
                        *task_state = None;
                        ACTIVE_PATHING.set(false);
                    }
                    None
                };
                if ACTIVE_GOAL.replace(goal) != goal {
                    stop_navigation_for_scope(scope);
                }
                return;
            };
            if search.unconfirmed_id.is_some()
                || (!mining && block_id_at(host, level, found).is_none())
            {
                found
            } else {
                observation::mining_stance(host, level, current_block, found, &settings)
            }
        }
        ActiveTask::Farm {
            crop,
            target_crop,
            target,
            last_scan,
            field,
            ..
        } => {
            if last_scan.is_some_and(|last| last.elapsed() < Duration::from_millis(250)) {
                return;
            }
            if target.is_none() {
                if let Some(field) = field {
                    if !field.contains(current_block) {
                        ACTIVE_GOAL.set(Some(field.center.into()));
                        return;
                    }
                    match field.scan(host, level, current_block, crop, &settings) {
                        farm::Scan::Found(position) => *target = Some(position),
                        farm::Scan::Pending => return,
                        farm::Scan::Exhausted => {
                            *last_scan = Some(Instant::now());
                            return;
                        }
                    }
                } else {
                    *last_scan = Some(Instant::now());
                    *target = observation::find_mature_crop_matching(
                        host,
                        level,
                        current_block,
                        FIND_RADIUS,
                        crop,
                        &settings,
                    );
                }
                if matches!(crop.as_str(), "*" | "all") {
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
            observation::mining_stance(host, level, current_block, found, &settings)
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
                *target =
                    observation::find_non_air_matching(host, level, current_block, *radius, |id| {
                        settings.can_break(id)
                    });
            }
            let Some(found) = *target else {
                return;
            };
            observation::mining_stance(host, level, current_block, found, &settings)
        }
        ActiveTask::ClearSelection {
            scan,
            target,
            last_scan,
        } => {
            if last_scan.is_some_and(|last| last.elapsed() < Duration::from_millis(250)) {
                return;
            }
            if target.is_none() {
                let (found, exhausted) = scan.next_matching(|p| {
                    level
                        .block(host, [p.x, p.y, p.z])
                        .and_then(|block| block.id(host))
                        .is_some_and(|id| {
                            !observation::is_air_id(id)
                                && id != "minecraft:bedrock"
                                && settings.can_break(id)
                        })
                });
                *target = found;
                if exhausted {
                    *last_scan = Some(Instant::now());
                }
            }
            let Some(found) = *target else {
                return;
            };
            observation::mining_stance(host, level, current_block, found, &settings)
        }
        ActiveTask::Axis { step } => Position {
            x: current_block.x.saturating_add(step[0]),
            y: current_block.y.saturating_add(step[1]),
            z: current_block.z.saturating_add(step[2]),
        },
        ActiveTask::Explore(_) => return,
        ActiveTask::Follow(_) => return,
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
            let Some((stance, cell)) = tunnel_cells(origin, direction, depth, lateral, vertical)
            else {
                *task_state = None;
                ACTIVE_GOAL.set(None);
                ACTIVE_PATHING.set(false);
                return;
            };
            *target = Some(cell);
            stance
        }
        ActiveTask::Build {
            queue, replacement, ..
        } => {
            // Skip a bounded run of satisfied cells so large air volumes cost
            // neither a tick per cell nor an unbounded full-volume scan.
            for _ in 0..64 {
                let Some(placement) = queue.current() else {
                    if let Some(offset) = queue.next_copy(&settings, level.height(host)) {
                        if let Some(filter) = replacement {
                            filter.move_to(offset, settings.build_repeat_sneaky);
                        }
                        return;
                    }
                    *task_state = None;
                    ACTIVE_PATHING.set(false);
                    return;
                };
                let supply = if scope.is_some() {
                    Supply::Server(actor)
                } else {
                    Supply::Client(actor)
                };
                let action = building::cell_action(
                    host,
                    level,
                    &placement,
                    &settings,
                    supply,
                    replacement.as_ref(),
                );
                match action {
                    CellAction::Skip => {
                        if let Some(filter) = replacement {
                            filter.finish(placement.position);
                        }
                        queue.advance(false, settings.skip_failed_layers);
                    }
                    CellAction::Denied if !queue.layered() => queue.advance(false, false),
                    CellAction::Wait | CellAction::Denied => {
                        if queue.layered() {
                            queue.advance(true, settings.skip_failed_layers);
                        }
                        return;
                    }
                    CellAction::Unloaded => {
                        ACTIVE_GOAL.set(Some(placement.position.into()));
                        return;
                    }
                    CellAction::Jump { from } | CellAction::Edit { from, .. } => {
                        queue.target_edit();
                        ACTIVE_GOAL.set(Some(from.into()));
                        return;
                    }
                }
            }
            return;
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
    };
    ACTIVE_GOAL.set(Some(goal.into()));
}

fn reject_search_target(try_another: bool) -> bool {
    let slot = active_task();
    let mut task = slot.borrow_mut();
    let Some(search) = task.as_mut().and_then(ActiveTask::block_search) else {
        return false;
    };
    if !search.reject() {
        return false;
    }
    ACTIVE_GOAL.set(None);
    if !try_another {
        *task = None;
        ACTIVE_PATHING.set(false);
    }
    true
}

// Discard a stale scan without crediting a denied block toward a requested count.
fn skip_denied_target() {
    ACTIVE_GOAL.set(None);
    let slot = active_task();
    let mut task = slot.borrow_mut();
    match task.as_mut() {
        Some(
            ActiveTask::Mine {
                search: BlockSearch {
                    target, last_scan, ..
                },
                ..
            }
            | ActiveTask::Farm {
                target, last_scan, ..
            }
            | ActiveTask::ClearArea {
                target, last_scan, ..
            }
            | ActiveTask::ClearSelection {
                target, last_scan, ..
            },
        ) => {
            *target = None;
            *last_scan = None;
        }
        Some(ActiveTask::Tunnel { .. }) => {
            drop(task);
            finish_block_task();
        }
        _ => {}
    }
}

fn finish_block_task() {
    let task_slot = active_task();
    let mut task = task_slot.borrow_mut();
    match task.as_mut() {
        Some(ActiveTask::Mine {
            search, last_mined, ..
        }) => {
            *last_mined = search.target.take().map(|target| {
                search.forget_ore(target);
                mine_quantity::PickupWindow::new(target)
            });
            search.last_scan = None;
        }
        Some(ActiveTask::Farm {
            target,
            target_crop,
            last_scan,
            remaining,
            planting,
            ..
        }) => {
            if let Some(remaining) = remaining {
                if *remaining <= 1 {
                    ACTIVE_PATHING.set(false);
                    *task = None;
                    return;
                }
                *remaining -= 1;
            }
            *planting = None;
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
        Some(ActiveTask::Find(_)) => *task = None,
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
    let task_slot = active_task();
    let mut task = task_slot.borrow_mut();
    match task.as_mut() {
        Some(ActiveTask::Find(search)) if search.target.is_some() => *task = None,
        Some(ActiveTask::Surface { .. } | ActiveTask::Build { .. }) => {
            *task = None;
        }
        Some(ActiveTask::Tunnel { target, .. }) => *target = None,
        _ => {}
    }
}

fn active_mine_target() -> Option<Position> {
    match *active_task().borrow() {
        Some(ActiveTask::Mine { ref search, .. }) => search.confirmed_target(),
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

fn farm_target_ready(
    host: &dyn mod_api::Host,
    level: LevelRef,
    position: Position,
    crop: &str,
) -> bool {
    let slot = active_task();
    let task = slot.borrow();
    let Some(ActiveTask::Farm { field, .. }) = task.as_ref() else {
        return false;
    };
    observation::harvestable_crop(
        host,
        level,
        position,
        crop,
        &navigation_settings(),
        field.as_ref(),
    )
}

fn active_farm_target() -> Option<(Position, &'static str)> {
    match &*active_task().borrow() {
        Some(ActiveTask::Farm {
            crop,
            target_crop,
            target: Some(target),
            ..
        }) => Some((
            *target,
            observation::farm_crop_name(target_crop.as_deref().unwrap_or(crop))?,
        )),
        _ => None,
    }
}

fn tick_client_planting(
    client: &mut dyn ClientHost,
    player: mod_api::PlayerRef,
    level: Option<LevelRef>,
) -> Option<farm::PlantStep> {
    let task_slot = active_task();
    let mut task = task_slot.borrow_mut();
    let Some(ActiveTask::Farm {
        planting: Some(plot),
        ..
    }) = task.as_mut()
    else {
        return None;
    };
    let step = plot.tick(client, player, level);
    if matches!(step, farm::PlantStep::Collect) {
        ACTIVE_GOAL.set(Some(plot.position.into()));
    } else if matches!(step, farm::PlantStep::Done) {
        drop(task);
        ACTIVE_GOAL.set(None);
        finish_block_task();
    }
    Some(step)
}

fn begin_build_jump(level: LevelRef, from: Position, current: Position) {
    ACTIVE_GOAL.set(Some(from.into()));
    if from == current
        && let Some(ActiveTask::Build { jump, .. }) = active_task().borrow_mut().as_mut()
    {
        *jump = Some((level, from));
    }
}

// A jumping player temporarily leaves the route's landing block. Hold that
// stance until vanilla movement makes the actual face reachable or the attempt ends.
fn tick_build_jump(
    side: HostSide<'_>,
    player: mod_api::PlayerRef,
    level: Option<LevelRef>,
    feet: [f64; 3],
) -> bool {
    let slot = active_task();
    let task = slot.borrow();
    let Some(ActiveTask::Build {
        jump: Some((jump_level, from)),
        queue,
        replacement,
    }) = task.as_ref()
    else {
        return false;
    };
    let (jump_level, from) = (*jump_level, *from);
    let Some(cell) = queue.current() else {
        drop(task);
        clear_build_jump();
        return false;
    };
    let settings = navigation_settings();
    let (host, supply): (&dyn mod_api::Host, _) = match &side {
        HostSide::Client(client) => (&**client, Supply::Client(player)),
        HostSide::Server(server) => (&**server, Supply::Server(player)),
    };
    let pos = block_position(feet);
    let grounded = player.entity().on_ground(host) == Some(true);
    let at_takeoff = level == Some(jump_level)
        && pos.x == from.x
        && pos.z == from.z
        && (if grounded {
            pos.y == from.y
        } else {
            feet[1] >= f64::from(from.y) - 0.01 && feet[1] <= f64::from(from.y) + 2.0
        });
    let action = (at_takeoff && settings.allow_jump).then(|| {
        building::jump_action(
            host,
            jump_level,
            &cell,
            &settings,
            supply,
            replacement.as_ref(),
            from,
        )
    });
    drop(task);
    match action {
        Some(CellAction::Jump { .. }) => {
            match side {
                HostSide::Client(_) => CLIENT_NAVIGATION_JUMP.set(true),
                HostSide::Server(server) => {
                    set_server_jumping(server, player.entity(), true);
                    launch_server_jump(server, player.entity(), [0.0; 3]);
                }
            }
            true
        }
        Some(CellAction::Edit {
            edit: Edit::Place(state),
            ..
        }) => {
            match side {
                HostSide::Client(client) => {
                    building::place(client, player, jump_level, cell.position, state, &settings)
                }
                HostSide::Server(server) => {
                    set_server_jumping(server, player.entity(), false);
                    if place_build_block(server, jump_level, player, cell.position, state) {
                        clear_build_jump();
                        advance_build_task(false);
                    }
                }
            }
            true
        }
        Some(CellAction::Wait) if !grounded => true,
        _ => {
            clear_build_jump();
            false
        }
    }
}

fn clear_build_jump() {
    if let Some(ActiveTask::Build { jump, .. }) = active_task().borrow_mut().as_mut() {
        *jump = None;
    }
    ACTIVE_GOAL.set(None);
}

fn active_build_target() -> Option<(BuildPlacement, Option<replacement::Replacement>)> {
    let slot = active_task();
    let task = slot.borrow();
    let ActiveTask::Build {
        queue, replacement, ..
    } = task.as_ref()?
    else {
        return None;
    };
    Some((queue.current()?, replacement.clone()))
}

fn remember_replacement_dig(position: Position) {
    if let Some(ActiveTask::Build {
        replacement: Some(filter),
        ..
    }) = active_task().borrow_mut().as_mut()
    {
        filter.remember_dig(position);
    }
}

fn place_build_block(
    server: &mut dyn ServerHost,
    level: LevelRef,
    player: mod_api::PlayerRef,
    position: Position,
    state: mod_api::BlockState,
) -> bool {
    let material = if player.is_creative(server).unwrap_or(false) {
        None
    } else {
        let Some(slot) = building::material_slot(server, player, state, u32::MAX) else {
            return false;
        };
        let Some(stack) = player
            .with_inventory(server, |inv| inv.get(slot)?.project())
            .flatten()
        else {
            return false;
        };
        Some((slot, stack))
    };
    let original_stack = material.as_ref().map(|(_, stack)| stack.clone());
    if let Some((slot, stack)) = material.as_ref() {
        let replacement = if stack.count() > 1 {
            let mut stack = stack.clone();
            if stack.set_count(stack.count() - 1).is_err() {
                return false;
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
            [position.x, position.y, position.z],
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

fn advance_build_task(denied: bool) {
    let task_slot = active_task();
    let mut task = task_slot.borrow_mut();
    let Some(ActiveTask::Build {
        queue, replacement, ..
    }) = task.as_mut()
    else {
        return;
    };
    if !denied && let (Some(filter), Some(cell)) = (replacement, queue.current()) {
        filter.finish(cell.position);
    }
    queue.advance(
        denied && queue.layered(),
        live_settings().skip_failed_layers,
    );
    // The next tick either starts a translated copy or reports completion.
}

fn offset_position(target: [f64; 3], distance: f64, direction: f32) -> [f64; 3] {
    let angle = f64::from(direction).to_radians();
    [
        target[0] + angle.sin() * distance,
        target[1],
        target[2] + angle.cos() * distance,
    ]
}

fn within_follow_radius(current: [f64; 3], target: [f64; 3], radius: u32) -> bool {
    let dx = current[0] - target[0];
    let dz = current[2] - target[2];
    dx.is_finite() && dz.is_finite() && dx.mul_add(dx, dz * dz) <= f64::from(radius).powi(2)
}

enum BreakResult {
    Waiting,
    Broken,
    Denied,
}

fn dig_server_block(
    server: &mut dyn ServerHost,
    player: mod_api::PlayerRef,
    level: LevelRef,
    target: Position,
    collect_drops: bool,
    previous: Option<DigProgress>,
    excavation: &mut Excavation,
) -> BreakResult {
    let pos = [target.x, target.y, target.z];
    let Some(state) = level.block_state(server, pos) else {
        return BreakResult::Waiting;
    };
    let settings = navigation_settings();
    if !block_id_at(server, level, target).is_some_and(|id| settings.can_break(id)) {
        return BreakResult::Denied;
    }
    let Some(slot) = mining::tool_slot(server, player, level, target, state, &settings) else {
        return BreakResult::Waiting;
    };
    let Some(slot) = inventory::server_hotbar_slot(
        server,
        player,
        slot,
        &settings,
        &mut excavation.last_transfer,
    ) else {
        return BreakResult::Waiting;
    };
    if player.selected_slot(server) != Some(usize::from(slot))
        && !player.set_selected_slot(server, usize::from(slot))
    {
        return BreakResult::Waiting;
    }
    let item = player
        .with_inventory(server, |inv| {
            inv.get(u32::from(slot)).map(|stack| stack.item())
        })
        .flatten();
    let rate = if player.is_creative(server) == Some(true) {
        1.0
    } else {
        let Some(rate) = player.destroy_progress(server, level, pos, state) else {
            return BreakResult::Waiting;
        };
        rate
    };
    // A zero-hardness crop gives positive infinity (speed / hardness) and breaks in one tick.
    if rate.is_nan() || rate <= 0.0 {
        return BreakResult::Denied;
    }
    let progress = rate
        + previous
            .filter(|dig| {
                dig.target == target
                    && dig.level == level
                    && dig.state == state
                    && dig.slot == slot
                    && dig.item == item
            })
            .map_or(0.0, |dig| dig.progress);
    if progress < 1.0 {
        excavation.progress = Some(DigProgress {
            target,
            level,
            state,
            slot,
            item,
            progress,
        });
        BreakResult::Waiting
    } else if player.destroy_block(server, pos, collect_drops) {
        BreakResult::Broken
    } else {
        BreakResult::Denied
    }
}

enum PlayerStep {
    Backfill {
        position: Position,
        state: mod_api::BlockState,
    },
    Motion {
        delta: [f64; 3],
        jump: bool,
        arrived: bool,
    },
    Parkour {
        delta: [f64; 3],
        launch: bool,
        yaw: f32,
    },
    Break(Position),
    Bridge {
        from: Position,
        to: Position,
    },
}

fn parkour_step(
    current: [f64; 3],
    from: Position,
    to: Position,
    grounded: bool,
    can_sprint: bool,
) -> PlayerStep {
    let dx = f64::from((to.x - from.x).signum());
    let dz = f64::from((to.z - from.z).signum());
    // A horizontal correction to the edge can briefly clear on_ground.
    // Wait there until the jump actually lifts the player.
    let at_takeoff = block_position(current) == from && current[1] <= f64::from(from.y) + 0.01;
    let (x, z) = if at_takeoff {
        (
            f64::from(from.x) + 0.5 + 0.45 * dx,
            f64::from(from.z) + 0.5 + 0.45 * dz,
        )
    } else {
        (f64::from(to.x) + 0.5, f64::from(to.z) + 0.5)
    };
    let (ox, oz) = (x - current[0], z - current[2]);
    let distance = ox.hypot(oz);
    let aligned = at_takeoff && distance < 0.055;
    let launch = aligned && grounded;
    let speed = if at_takeoff {
        0.20
    } else if can_sprint {
        0.36
    } else {
        0.27
    };
    let scale = (speed / distance).min(1.0);
    let delta = if launch {
        [dx * speed, 0.0, dz * speed]
    } else if aligned {
        [0.0; 3]
    } else {
        [ox * scale, 0.0, oz * scale]
    };
    PlayerStep::Parkour {
        delta,
        launch,
        yaw: (-dx).atan2(dz).to_degrees() as f32,
    }
}

fn client_step(
    host: &dyn ClientHost,
    level: Option<LevelRef>,
    current: [f64; 3],
    target: Goal,
    player: mod_api::PlayerRef,
) -> PlayerStep {
    let mut engine = client_navigation()
        .lock()
        .expect("Sextant navigation state poisoned");
    planned_step(host, level, current, target, player, &mut engine, true)
}

fn server_step(
    host: &dyn ServerHost,
    level: Option<LevelRef>,
    current: [f64; 3],
    target: Goal,
    player: mod_api::PlayerRef,
) -> PlayerStep {
    with_server_navigation(player.uuid(), |engine| {
        planned_step(host, level, current, target, player, engine, false)
    })
}

fn planned_step(
    host: &dyn mod_api::Host,
    level: Option<LevelRef>,
    current: [f64; 3],
    target: Goal,
    player: mod_api::PlayerRef,
    engine: &mut NavigationEngine,
    client_placement: bool,
) -> PlayerStep {
    let current_block = Position {
        x: current[0].floor() as i32,
        y: current[1].floor() as i32,
        z: current[2].floor() as i32,
    };
    if engine.goal() != Some(target) {
        engine.set_goal(target);
    }
    let Some(level) = level else {
        return PlayerStep::Motion {
            delta: [0.0; 3],
            jump: false,
            arrived: false,
        };
    };
    let grounded = player.entity().on_ground(host) == Some(true);
    let standing_on_soil = grounded
        && current[1] - f64::from(current_block.y) >= 0.875
        && observation::soil_height(host, level, current_block)
            .is_some_and(|height| (f64::from(current_block.y) + height - current[1]).abs() < 0.001);
    let current_block = if standing_on_soil {
        current_block.offset(0, 1, 0).unwrap_or(current_block)
    } else if grounded {
        bridge::supported_origin(host, level, current, current_block)
    } else {
        current_block
    };
    let radius = LOCAL_PLAN_RADIUS as u32;
    let window_radius = target
        .needs_segments(current_block, radius)
        .then_some(radius);
    let settings = navigation_settings();
    let can_sprint = settings.allow_sprint
        && settings.allow_parkour
        && (player.has_enough_food(host) == Some(true) || player.may_fly(host) == Some(true));
    let mut terrain = observation::WalkTerrain::new(host, level, &settings, Some(player));
    terrain.farming = matches!(*active_task().borrow(), Some(ActiveTask::Farm { .. }));
    terrain.bridges = client_placement && settings.allow_place;
    let mut unreachable = false;
    let (_, step) = engine.advance(
        current_block,
        grounded,
        |planner, goal, line| {
            let mut grid = terrain.grid(current_block, LOCAL_PLAN_RADIUS, LOCAL_PLAN_RADIUS);
            grid.sprint_available = can_sprint;
            if terrain.bridges {
                grid.placement_budget = bridge::budget(host, player, &settings);
            }
            let mut result = planner.search(&grid, current_block, goal, window_radius, line);
            if client_placement && let Ok(route) = &mut result {
                route.actions = route_actions::forecast(
                    route,
                    settings.allow_water || settings.allow_lava,
                    |p| {
                        observation::walk_contents(
                            host,
                            level,
                            p,
                            settings.allow_water,
                            settings.allow_lava,
                        )
                    },
                );
            }
            unreachable = grounded
                && grid.is_open(current_block)
                && matches!(
                    result,
                    Err(PlanError::Unreachable | PlanError::BlockedEndpoint)
                );
            result
        },
        |next| terrain.tile_at(next, next == current_block),
        |from| terrain.shaft(from),
    );
    if unreachable
        && let Some(ActiveTask::Build { queue, .. }) = active_task().borrow_mut().as_mut()
        && queue.layered()
    {
        queue.advance(true, settings.skip_failed_layers);
        ACTIVE_GOAL.set(None);
        engine.stop();
    }
    if unreachable && let Some(ActiveTask::Explore(job)) = active_task().borrow_mut().as_mut() {
        job.refuse_target();
        ACTIVE_GOAL.set(None);
        engine.stop();
    }
    if unreachable
        && let Some(ActiveTask::Mine { search, .. }) = active_task().borrow_mut().as_mut()
        && search.target.is_none()
        && (search.ground.refuse(target)
            || search
                .strip
                .as_mut()
                .is_some_and(|strip| strip.turn_from(target)))
    {
        ACTIVE_GOAL.set(None);
        engine.stop();
    }
    if unreachable
        && matches!(
            target,
            Goal::Toward(Coordinates::Column { .. } | Coordinates::PreferredColumn { .. })
        )
        && let Some(search) = active_task()
            .borrow_mut()
            .as_mut()
            .and_then(ActiveTask::block_search)
        && let Some(roam) = &mut search.roaming
    {
        Arc::make_mut(roam).refuse_target();
        ACTIVE_GOAL.set(None);
        engine.stop();
    }
    if unreachable && let Goal::Toward(Coordinates::Position(failed)) = target {
        let alternate = active_task()
            .borrow_mut()
            .as_mut()
            .and_then(ActiveTask::block_search)
            .and_then(|search| {
                search.alternate_stance(host, level, current_block, failed, &settings)
            });
        if let Some(stance) = alternate {
            ACTIVE_GOAL.set(Some(stance.into()));
            engine.stop();
        } else if reject_search_target(settings.blacklist_closest_on_failure) {
            engine.stop();
        }
    }
    if let Some((position, state)) = BACKFILL.with_borrow_mut(|fill| {
        fill.next(
            host,
            level,
            player,
            &settings,
            engine.remaining_path(),
            client_placement,
        )
    }) {
        return PlayerStep::Backfill { position, state };
    }
    match step {
        NavigationStep::Bridge { from, to } => PlayerStep::Bridge { from, to },
        NavigationStep::Break(block) => PlayerStep::Break(block),
        NavigationStep::DigDown(from) => {
            let delta = navigation::direct_step(current, from);
            if (current[0] - f64::from(from.x) - 0.5).abs() <= 0.18
                && (current[2] - f64::from(from.z) - 0.5).abs() <= 0.18
            {
                PlayerStep::Break(from.offset(0, -1, 0).expect("observed support"))
            } else {
                PlayerStep::Motion {
                    delta,
                    jump: false,
                    arrived: false,
                }
            }
        }
        NavigationStep::Parkour { from, to } => {
            if grounded
                && current_block == from
                && planner::parkour_needs_sprint(from, to)
                && !can_sprint
            {
                engine.replan();
                return PlayerStep::Motion {
                    delta: [0.0; 3],
                    jump: false,
                    arrived: false,
                };
            }
            parkour_step(current, from, to, grounded, can_sprint)
        }
        // At a turn the hitbox can still stand on the takeoff block while its
        // center overhangs the void. Bring the center back over that support
        // before jumping so the airborne route stays in its planned columns.
        NavigationStep::MoveTo(next)
            if grounded
                && next.y > current_block.y
                && (current[0].floor() as i32 != current_block.x
                    || current[2].floor() as i32 != current_block.z) =>
        {
            PlayerStep::Motion {
                delta: navigation::direct_step(current, current_block),
                jump: false,
                arrived: false,
            }
        }
        NavigationStep::MoveTo(next) => PlayerStep::Motion {
            delta: navigation::direct_step(current, next),
            jump: jump_required(current_block, next, &settings),
            arrived: false,
        },
        NavigationStep::Arrived => {
            let mut relative = current;
            if standing_on_soil {
                relative[1] = f64::from(current_block.y);
            } else if terrain.tile_at(current_block, true) == Tile::LowStep {
                relative[1] -= level
                    .block_floor_height(host, [current_block.x, current_block.y, current_block.z])
                    .filter(|h| h.is_finite())
                    .unwrap_or(0.0);
            }
            if let Goal::Toward(Coordinates::Height { y }) = target {
                return PlayerStep::Motion {
                    delta: [0.0; 3],
                    jump: false,
                    arrived: (relative[1] - f64::from(y)).abs() <= 0.05,
                };
            }
            let delta = navigation::direct_step(relative, current_block);
            PlayerStep::Motion {
                delta,
                jump: false,
                arrived: delta == [0.0; 3],
            }
        }
        NavigationStep::Hold => PlayerStep::Motion {
            delta: [0.0; 3],
            jump: false,
            arrived: false,
        },
    }
}

fn launch_server_jump(server: &mut dyn ServerHost, entity: mod_api::EntityRef, delta: [f64; 3]) {
    if let Some(power) = server
        .living(entity)
        .and_then(|living| living.attribute_value(server, "minecraft:jump_strength"))
    {
        entity.set_velocity(server, [delta[0], power, delta[2]]);
    }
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
    let progress = route_progress(player);
    if ACTIVE_GOAL.get().is_none() && active_task().borrow().is_none() {
        ACTIVE_PATHING.set(false);
    }
    let state = AgentState {
        position,
        active: moved != [0.0; 3],
        goal: ACTIVE_GOAL.get(),
        pathing: ACTIVE_PATHING.get(),
        remaining: progress.map(|(steps, _)| steps),
        eta: progress.map(|(_, eta)| eta),
        task: active_task_name(),
        paused: ACTIVE_PAUSED.get(),
    };
    match player {
        Some(player) => control_hub().update_state_for_player(player, state),
        None => control_hub().update_state(state),
    }
}

fn route_progress(player: Option<u128>) -> Option<(usize, RouteEta)> {
    match player {
        Some(id) => with_server_navigation(id, |engine| engine.progress()),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .progress(),
    }
}

fn route_progress_text(player: Option<u128>) -> Text {
    let Some((_, eta)) = route_progress(player) else {
        return localized_text("sextant.eta.none", vec![]);
    };
    let seconds = |ticks: u64| Text::literal(ticks.div_ceil(20).to_string());
    let segment = seconds(eta.segment_ticks);
    match eta.goal_ticks {
        Some(goal) => localized_text("sextant.eta", vec![segment, seconds(goal)]),
        None => localized_text("sextant.eta.unbounded", vec![segment]),
    }
}

fn process_text(player: Option<u128>) -> Text {
    let remaining =
        route_progress(player).map_or_else(|| "none".to_owned(), |(steps, _)| steps.to_string());
    let task = active_task_name().unwrap_or_else(|| "idle".to_owned());
    Text::translate(
        "sextant.process",
        vec![Text::literal(&task), Text::literal(&remaining)],
    )
}

fn paused_text() -> Text {
    let paused = ACTIVE_PAUSED.get();
    localized_text(
        "sextant.paused",
        vec![Text::literal(if paused { "true" } else { "false" })],
    )
}

fn active_task_name() -> Option<String> {
    let task_slot = active_task();
    let task = task_slot.borrow();
    Some(
        match task.as_ref()? {
            ActiveTask::Elytra(_) => "elytra",
            ActiveTask::Find(_) => "find",
            ActiveTask::Mine { .. } => "mine",
            ActiveTask::ClearArea { .. } => "cleararea",
            ActiveTask::ClearSelection { .. } => "cleararea",
            ActiveTask::Farm { .. } => "farm",
            ActiveTask::Axis { .. } => "axis",
            ActiveTask::Explore(_) => "explore",
            ActiveTask::Follow(_) => "follow",
            ActiveTask::Tunnel { .. } => "tunnel",
            ActiveTask::Build { .. } => "build",
            ActiveTask::Surface { .. } => "surface",
        }
        .to_owned(),
    )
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

fn parse_rotation(args: &[String]) -> Option<[f32; 2]> {
    let [yaw, pitch] = args else { return None };
    let yaw = yaw.parse::<f32>().ok()?;
    let pitch = pitch.parse::<f32>().ok()?;
    (yaw.is_finite() && pitch.is_finite()).then(|| [yaw, pitch.clamp(-90.0, 90.0)])
}

fn store_directional_goal(
    host: &dyn mod_api::Host,
    player: mod_api::PlayerRef,
    distance: &str,
    scope: Option<u128>,
) {
    let entity = player.entity();
    let (Some(position), Some([yaw, _]), Ok(distance)) = (
        entity.position(host),
        entity.rotation(host),
        distance.parse::<f64>(),
    ) else {
        return;
    };
    if !distance.is_finite() {
        return;
    }
    let angle = f64::from(yaw).to_radians();
    set_goal_only_for_scope(
        Coordinates::Column {
            x: (position[0] - angle.sin() * distance).floor() as i32,
            z: (position[2] + angle.cos() * distance).floor() as i32,
        },
        scope,
    );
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
            let block = Position {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            };
            if use_item {
                let _ = client_use_block(client, player, block, None);
            } else {
                dig_client_block(client, player, block, None);
            }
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
            let value = value.to_string();
            let _ = client.chat_line(localized_text(
                "sextant.setting.value",
                vec![Text::literal(*name), Text::literal(&value)],
            ));
        }
    }
}

fn selection_report(scope: Option<u128>) -> Vec<Text> {
    let regions = selections::regions(scope);
    if regions.is_empty() {
        return vec![localized_text("sextant.selection.none", vec![])];
    }
    regions
        .iter()
        .map(|region| {
            let (min, max) = region.bounds();
            localized_text(
                "sextant.selection.bounds",
                vec![
                    Text::literal(format!("{} {} {}", min.x, min.y, min.z)),
                    Text::literal(format!("{} {} {}", max.x, max.y, max.z)),
                ],
            )
        })
        .collect()
}
fn apply_client_selection_get(client: &mut dyn ClientHost, scope: Option<u128>) {
    for text in selection_report(scope) {
        let _ = client.chat_line(text);
    }
}

fn apply_client_reload(client: &mut dyn ClientHost) {
    let _ = client.chat_line(reload_message());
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
            let value = value.to_string();
            let _ = player.tell(
                server,
                localized_text(
                    "sextant.setting.value",
                    vec![Text::literal(*name), Text::literal(&value)],
                ),
            );
        }
    }
}

fn apply_server_selection_get(
    server: &mut dyn ServerHost,
    player: mod_api::PlayerRef,
    scope: Option<u128>,
) {
    for text in selection_report(scope) {
        let _ = player.tell(server, text);
    }
}

fn apply_server_reload(server: &mut dyn ServerHost, player: mod_api::PlayerRef) {
    let _ = player.tell(server, reload_message());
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
        localized_text("sextant.rendered", vec![Text::literal(&resent.to_string())]),
    );
}

fn apply_server_look(server: &mut dyn ServerHost, player: mod_api::PlayerRef, args: &[String]) {
    if let Some([yaw, pitch]) = parse_rotation(args) {
        let _ = player.entity().set_rotation(server, yaw, pitch);
    }
}

fn setting_value_text(name: &str) -> Option<Text> {
    let value = navigation_settings().get(name)?;
    let value = value.to_string();
    Some(localized_text(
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
    let goal = ACTIVE_GOAL
        .get()
        .map_or_else(|| "none".to_owned(), |goal| goal.to_string());
    let task = active_task_name().unwrap_or_else(|| "none".to_owned());
    localized_text(
        "sextant.status",
        vec![
            Text::literal(&position),
            Text::literal(&goal),
            Text::literal(&task),
        ],
    )
}

fn apply_client_craft(client: &mut dyn ClientHost, args: &[String]) {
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
    let Some(menu) = player.container_menu(client) else {
        return;
    };
    let slot = if args[0].eq_ignore_ascii_case("outside") {
        None
    } else {
        let Ok(slot) = args[0].parse::<usize>() else {
            return;
        };
        Some(slot)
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

fn start_blueprint(
    args: &[String],
    host: &dyn mod_api::Host,
    current: Option<Position>,
    scope: Option<u128>,
) -> Result<(), Text> {
    let error = |reason: String| localized_text("sextant.build.error", vec![Text::literal(reason)]);
    let (source, coords) = args
        .split_first()
        .ok_or_else(|| error("missing schematic".into()))?;
    let origin = if coords.is_empty() {
        current
    } else {
        parse_relative_position(coords, current)
    }
    .ok_or_else(|| error("invalid build origin".into()))?;
    let settings = navigation_settings();
    let blueprint =
        Blueprint::from_argument(source, host, settings.schematic_fallback_extension.as_ref())
            .map_err(error)?;
    let regions = settings
        .build_only_selection
        .then(|| selections::regions(scope));
    let surface = settings.map_art_mode.then(|| blueprint.map_art_mask());
    queue_blueprint(
        &blueprint,
        host,
        origin,
        scope,
        &settings,
        |offset, world| {
            surface.as_ref().is_none_or(|includes| includes(offset))
                && regions
                    .as_ref()
                    .is_none_or(|regions| regions.iter().any(|r| r.contains(world)))
        },
    )
    .map_err(error)?;
    if regions.as_deref().is_some_and(<[_]>::is_empty) {
        return Err(localized_text("sextant.build.selection_required", vec![]));
    }
    Ok(())
}

fn queue_blueprint(
    blueprint: &Blueprint,
    host: &dyn mod_api::Host,
    origin: Position,
    scope: Option<u128>,
    settings: &NavigationSettings,
    include: impl Fn(Position, Position) -> bool,
) -> Result<(), String> {
    let transform = transform::Transform::from_settings(settings);
    let mut edge = None;
    let actions = blueprint.oriented_actions(
        origin,
        [
            settings.schematic_orientation_x,
            settings.schematic_orientation_y,
            settings.schematic_orientation_z,
        ],
        transform,
        |local, world| {
            if settings.build_in_layers {
                edge = Some(build_queue::extend_edge(
                    edge,
                    world.y,
                    settings.layer_order,
                ));
            }
            include(local, world)
        },
    )?;
    let mut palette = HashMap::new();
    let mut placements = Vec::with_capacity(actions.len());
    for action in actions {
        let block = match palette.entry(action.block) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(if transform.active() {
                    Arc::<str>::from(transform.block(host, action.block)?)
                } else {
                    Arc::from(action.block)
                })
            }
        };
        placements.push(BuildPlacement {
            position: action.position,
            block: block.clone(),
        });
    }
    // A successful build supersedes the preceding job even if its mask is empty.
    begin_task_for_scope(
        ActiveTask::Build {
            queue: BuildQueue::new(placements, edge, settings),
            jump: None,
            replacement: None,
        },
        scope,
    );
    Ok(())
}

fn apply_command(name: &str, args: &[String], scope: Option<u128>, current: Option<Position>) {
    match name {
        "stop" | "forcecancel" | "fc" | "cancel" | "c" if args.is_empty() => {
            ACTIVE_GOAL.set(None);
            ACTIVE_PATHING.set(false);
            active_task().replace(None);
            ACTIVE_PAUSED.set(false);
            stop_navigation_for_scope(scope);
        }
        "goal" if args.len() == 1 && matches!(args[0].as_str(), "clear" | "reset") => {
            ACTIVE_GOAL.set(None);
            ACTIVE_PATHING.set(false);
            active_task().replace(None);
            stop_navigation_for_scope(scope);
        }
        "goto" | "go" if !args.is_empty() => {
            if let Some(goal) = parse_coordinate_goal(args, current) {
                begin_goal_for_scope(goal, scope);
            }
        }
        "mine" | "destroy" if !args.is_empty() => {
            let Some((block, remaining)) = mine_arguments(args) else {
                return;
            };
            begin_task_for_scope(
                ActiveTask::Mine {
                    search: BlockSearch::new(block),
                    quantity: remaining.map(mine_quantity::ItemGoal::new),
                    last_mined: None,
                },
                scope,
            );
        }

        "cleararea" if args.len() == 1 && args[0] == "selection" => {
            let regions = selections::regions(scope);
            if regions.is_empty() {
                return;
            }
            begin_task_for_scope(
                ActiveTask::ClearSelection {
                    scan: selections::Scan::new(regions),
                    target: None,
                    last_scan: None,
                },
                scope,
            );
        }
        "blacklist" if args.is_empty() => {
            if reject_search_target(true) {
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
        "farm" => {
            if args
                .first()
                .is_some_and(|value| value == "range" || value.parse::<i32>().is_ok())
            {
                let params = if args[0] == "range" { &args[1..] } else { args };
                if let (Some((crop, radius)), Some(center)) =
                    (farm_range_arguments(params), current)
                {
                    start_farm(crop, None, Some(farm::Field::new(center, radius)), scope);
                }
            } else if let Some((crop, count)) = farm_arguments(args) {
                start_farm(crop, count, None, scope);
            }
        }
        "portal" if args.len() == 3 => {
            let Some(target) = parse_position(args) else {
                return;
            };
            begin_goal_for_scope(target, scope);
        }
        "goal" if args.is_empty() => {
            if let Some(pos) = current {
                set_goal_only_for_scope(pos, scope);
            }
        }
        "goal" => {
            if let Some(goal) = parse_coordinate_goal(args, current) {
                set_goal_only_for_scope(goal, scope);
            }
        }
        "path" if args.is_empty() => start_path(scope),
        "axis" | "highway" if args.is_empty() => {
            begin_goal_for_scope(
                Coordinates::Axis {
                    axis_height: navigation_settings().axis_height,
                },
                scope,
            );
        }
        "axis" | "highway" if args.len() == 1 => {
            let Some(step) = axis_step(&args[0]) else {
                return;
            };
            begin_task_for_scope(ActiveTask::Axis { step }, scope);
        }
        "explore" if args.is_empty() => {
            begin_task_for_scope(ActiveTask::Explore(exploration::Explorer::new(None)), scope)
        }
        "explore" if args.len() == 2 => {
            if let (Ok(x), Ok(z)) = (args[0].parse(), args[1].parse()) {
                begin_task_for_scope(
                    ActiveTask::Explore(exploration::Explorer::new(Some([x, z]))),
                    scope,
                );
            }
        }
        "follow" => {
            if let Some(selector) = follow::Selector::parse(args) {
                begin_task_for_scope(ActiveTask::Follow(selector), scope);
            }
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
        "pause" | "p" | "paws" if args.is_empty() => {
            ACTIVE_PAUSED.set(true);
        }
        "resume" | "r" | "unpause" | "unpaws" if args.is_empty() => {
            ACTIVE_PAUSED.set(false);
        }
        "set" if args.len() == 1 && args[0] == "reset" => reset_all_settings(),
        "default" if args.is_empty() => reset_all_settings(),
        "set" if args.len() == 1 && matches!(args[0].as_str(), "list" | "modified" | "save") => {
            if args[0] == "save" {
                save_navigation_settings();
            }
        }
        "setting" | "settings" if args.is_empty() => {}
        "reset" if args.is_empty() => reset_all_settings(),
        "set" if args.len() == 2 && args[0] == "reset" => reset_setting(&args[1]),
        "set" if args.len() == 2 && args[0] == "toggle" => toggle_setting(&args[1]),
        "reload" if args.is_empty() => {
            reload_navigation_settings();
        }
        "repack" if args.is_empty() => {
            replan_navigation_for_scope(scope);
        }
        "gc" if args.is_empty() => {
            replan_navigation_for_scope(scope);
        }
        "reloadall" if args.is_empty() => {
            if let Some(ActiveTask::Explore(job)) = active_task().borrow_mut().as_mut() {
                job.reset_targets();
            }
            reload_navigation_settings();
            replan_navigation_for_scope(scope);
        }
        "saveall" if args.is_empty() => {
            save_navigation_settings();
        }
        "set" if args.len() == 2 => {
            if let Some(value) = NavigationSettings::parse_value(&args[0], &args[1]) {
                assign_setting(&args[0], value);
            }
        }
        "modified" | "mod" | "baritone" | "modifiedsettings" if args.is_empty() => {}
        "sel" | "selection" | "s" if (1..=4).contains(&args.len()) => {
            apply_selection_command(args, scope, current)
        }
        name if args.is_empty() => toggle_setting(name),
        name if args.len() == 1 => {
            if args[0].eq_ignore_ascii_case("reset") {
                reset_setting(name);
            } else if let Some(value) = NavigationSettings::parse_value(name, &args[0]) {
                assign_setting(name, value);
            }
        }
        _ => {}
    }
}

fn reset_all_settings() {
    if let Err(err) = replace_navigation_settings(NavigationSettings::default()) {
        settings_file::report(&err);
    }
}

fn install_loaded_settings(settings: NavigationSettings) {
    // The instance can become known after an early hook read the defaults.
    if let Err(loaded) = NAVIGATION_SETTINGS.set(Mutex::new(settings)) {
        *live_settings() = loaded.into_inner().expect("fresh settings mutex");
        refresh_navigation_settings();
    }
}

fn reload_navigation_settings() -> bool {
    let _edit = settings_file::EDITS
        .lock()
        .expect("Sextant settings writer poisoned");
    match settings_file::load() {
        Ok(settings) => {
            install_loaded_settings(settings);
            true
        }
        Err(err) => {
            settings_file::report(&err);
            false
        }
    }
}

fn reload_message() -> Text {
    let key = if reload_navigation_settings() {
        "sextant.settings.reloaded"
    } else {
        "sextant.settings.load_failed"
    };
    localized_text(key, Vec::new())
}

fn reset_setting(name: &str) {
    let defaults = NavigationSettings::default();
    let Some(value) = defaults.get(name) else {
        return;
    };
    assign_setting(name, value);
}

fn assign_setting(name: &str, value: SettingValue) {
    if let Err(err) = update_live_settings(|settings| settings.set(name, value)) {
        settings_file::report(&err);
    }
}

fn toggle_setting(name: &str) {
    if let Err(err) = update_live_settings(|settings| settings.toggle(name)) {
        settings_file::report(&err);
    }
}

fn waypoint_key(names: &[String]) -> Option<String> {
    match names {
        [name] if !name.is_empty() => Some(name.clone()),
        [tag, name] if !tag.is_empty() && !name.is_empty() => Some(format!("{tag}/{name}")),
        _ => None,
    }
}

fn waypoint_matches_tag(name: &str, tag: &str) -> bool {
    name.strip_prefix(tag)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn apply_selection_command(args: &[String], scope: Option<u128>, current: Option<Position>) {
    let Some(action) = args.first().map(String::as_str) else {
        return;
    };
    let action = match action {
        "c" | "reset" => "clear",
        "u" => "undo",
        "p1" | "1" => "pos1",
        "p2" | "2" => "pos2",
        "f" | "fill" | "s" => "set",
        "w" => "walls",
        "shl" => "shell",
        "ca" => "cleararea",
        _ => action,
    };
    if args.len() == 1 {
        match action {
            "clear" => return selections::clear(scope),
            "undo" => return selections::undo(scope),
            "cleararea" => return begin_selection_build(scope, "set", "air", "y"),
            _ => {}
        }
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
            direction_vector(&direction.to_ascii_lowercase()),
            blocks.parse::<i32>().ok().filter(|blocks| *blocks > 0),
        ) {
            let target = if args.len() == 4 {
                args[1].as_str()
            } else {
                "all"
            };
            selections::transform(scope, action, target, direction, blocks);
        }
        return;
    }
    if matches!(action, "set" | "walls" | "shell") && args.len() == 2 {
        begin_selection_build(scope, action, &args[1], "y");
        return;
    }
    if matches!(action, "sphere" | "hsphere" | "cylinder" | "hcylinder")
        && (args.len() == 2 || args.len() == 3)
    {
        begin_selection_build(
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
        parse_relative_position(&args[1..], current)
    } else {
        current
    };
    let Some(position) = position else {
        return;
    };
    selections::corner(scope, action == "pos1", position);
}

const MAX_SELECTION_BUILD_BLOCKS: i64 = 100_000;

fn begin_selection_build(scope: Option<u128>, mode: &str, block: &str, axis: &str) {
    let regions = selections::regions(scope);
    let Some(cells) = selections::positions(&regions, mode, axis) else {
        return;
    };
    if cells.is_empty() {
        return;
    }
    start_selection_cells(scope, cells, block, None);
}

fn start_selection_cells(
    scope: Option<u128>,
    cells: Vec<Position>,
    block: &str,
    replacement: Option<replacement::Replacement>,
) {
    let settings = navigation_settings();
    let edge = if settings.layer_order {
        cells.last()
    } else {
        cells.first()
    }
    .map(|p| p.y);
    let block: Arc<str> = block.into();
    let placements = cells
        .into_iter()
        .map(|position| BuildPlacement {
            position,
            block: block.clone(),
        })
        .collect();
    begin_task_for_scope(
        ActiveTask::Build {
            queue: BuildQueue::new(placements, edge, &settings),
            jump: None,
            replacement,
        },
        scope,
    );
}

fn selection_volume(min: Position, max: Position) -> Option<usize> {
    let width = i64::from(max.x) - i64::from(min.x) + 1;
    let height = i64::from(max.y) - i64::from(min.y) + 1;
    let depth = i64::from(max.z) - i64::from(min.z) + 1;
    let volume = width.checked_mul(height)?.checked_mul(depth)?;
    (1..=MAX_SELECTION_BUILD_BLOCKS)
        .contains(&volume)
        .then_some(volume as usize)
}

fn direction_vector(direction: &str) -> Option<[i32; 3]> {
    match direction {
        "east" | "+x" | "x" => Some([1, 0, 0]),
        "west" | "-x" => Some([-1, 0, 0]),
        "up" | "+y" | "y" => Some([0, 1, 0]),
        "down" | "-y" => Some([0, -1, 0]),
        "south" | "+z" | "z" => Some([0, 0, 1]),
        "north" | "-z" => Some([0, 0, -1]),
        _ => None,
    }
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
        let inserted = blacklists.entry(scope).or_default().insert(block.clone());
        drop(blacklists);
        if inserted
            && let Some(search) = active_task()
                .borrow_mut()
                .as_mut()
                .and_then(ActiveTask::block_search)
            && search
                .block
                .split('\0')
                .any(|id| observation::block_key(id) == block)
        {
            search.target = None;
            search.last_scan = None;
            ACTIVE_GOAL.set(None);
            stop_navigation_for_scope(scope);
        }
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

fn apply_explore_filter(args: &[String], scope: Option<u128>, instance: &std::path::Path) -> Text {
    use std::io::Read;
    // Server commands run on behalf of a remote player. Only load regular files beneath the instance.
    const LIMIT: u64 = 16 * 1024 * 1024;
    let invalid = || localized_text("sextant.explore.filter_invalid", vec![]);
    let invert = match args {
        [_] => false,
        [_, flag] if flag.eq_ignore_ascii_case("invert") => true,
        _ => return invalid(),
    };
    let Ok(path) = instance.join(&args[0]).canonicalize() else {
        return invalid();
    };
    if scope.is_some()
        && !instance
            .canonicalize()
            .is_ok_and(|root| path.starts_with(root))
    {
        return invalid();
    }
    if !path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= LIMIT)
    {
        return invalid();
    }
    let Ok(file) = std::fs::File::open(path) else {
        return invalid();
    };
    let mut bytes = Vec::new();
    if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > LIMIT {
        return invalid();
    }
    let Ok(points) = serde_json::from_slice::<Vec<ExploreFilterPoint>>(&bytes) else {
        return invalid();
    };
    let chunks = points.into_iter().map(|point| [point.x, point.z]).collect();
    explore_filters()
        .lock()
        .unwrap()
        .insert(scope, Arc::new(exploration::Filter { chunks, invert }));
    localized_text("sextant.explore.filter_loaded", vec![])
}

fn block_position(position: [f64; 3]) -> Position {
    Position {
        x: position[0].floor() as i32,
        y: position[1].floor() as i32,
        z: position[2].floor() as i32,
    }
}

#[cfg(test)]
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
    BACKFILL.take();
    ACTIVE_GOAL.set(None);
    ACTIVE_PATHING.set(true);
    active_task().replace(Some(task));
    stop_navigation_for_scope(scope);
}

fn begin_goal(target: Position) {
    begin_goal_for_scope(target, None);
}

fn begin_goal_for_scope(target: impl Into<Goal>, scope: Option<u128>) {
    BACKFILL.take();
    let target = target.into();
    ACTIVE_GOAL.set(Some(target));
    ACTIVE_PATHING.set(true);
    active_task().replace(None);
    match scope {
        Some(player) => with_server_navigation(player, |navigation| {
            navigation.set_goal(target);
        }),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .set_goal(target),
    }
}

fn set_goal_only_for_scope(target: impl Into<Goal>, scope: Option<u128>) {
    BACKFILL.take();
    ACTIVE_GOAL.set(Some(target.into()));
    ACTIVE_PATHING.set(false);
    active_task().replace(None);
    stop_navigation_for_scope(scope);
}

fn start_path(scope: Option<u128>) {
    ACTIVE_PATHING.set(true);
    let Some(goal) = ACTIVE_GOAL.get() else {
        return;
    };
    match scope {
        Some(player) => with_server_navigation(player, |navigation| {
            navigation.set_goal(goal);
        }),
        None => client_navigation()
            .lock()
            .expect("Sextant navigation state poisoned")
            .set_goal(goal),
    }
}

fn invert_goal(scope: Option<u128>) -> Text {
    let Some(goal) = ACTIVE_GOAL.get() else {
        return localized_text("sextant.goal.none", Vec::new());
    };
    let goal = goal.inverted();
    begin_goal_for_scope(goal, scope);
    localized_text(
        "sextant.goal.changed",
        vec![Text::literal(&goal.to_string())],
    )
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

fn parse_coordinate_goal(args: &[String], base: Option<Position>) -> Option<Goal> {
    match args {
        [y] => Some(
            Coordinates::Height {
                y: parse_coordinate_or_absolute(y, base.map(|p| p.y))?,
            }
            .into(),
        ),
        [x, z] => Some(
            Coordinates::Column {
                x: parse_coordinate_or_absolute(x, base.map(|p| p.x))?,
                z: parse_coordinate_or_absolute(z, base.map(|p| p.z))?,
            }
            .into(),
        ),
        [_, _, _] => parse_relative_position(args, base).map(Goal::from),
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

// Work from the previous slice so the next wall is in reach.
fn tunnel_cells(
    origin: Position,
    direction: [i32; 3],
    depth: u32,
    lateral: u32,
    vertical: u32,
) -> Option<(Position, Position)> {
    let [dx, _, dz] = direction.map(i64::from);
    let along = i64::from(depth);
    let across = i64::from(lateral);
    let stance = Position {
        x: (i64::from(origin.x) + dx * along - dz * across)
            .try_into()
            .ok()?,
        y: origin.y,
        z: (i64::from(origin.z) + dz * along + dx * across)
            .try_into()
            .ok()?,
    };
    let target = Position {
        x: stance.x.checked_add(direction[0])?,
        y: (i64::from(origin.y) + i64::from(vertical))
            .try_into()
            .ok()?,
        z: stance.z.checked_add(direction[2])?,
    };
    Some((stance, target))
}

fn tunnel_direction(rotation: Option<[f32; 2]>) -> [i32; 3] {
    let yaw = rotation.map_or(0.0, |rotation| f64::from(rotation[0]));
    let radians = yaw.to_radians();
    let x = (-radians.sin()).round() as i32;
    let z = radians.cos().round() as i32;
    [x, 0, z]
}

fn mine_arguments(args: &[String]) -> Option<(String, Option<u32>)> {
    // Brigadier supplies the block list as one greedy argument. Chat and the
    // remote API can supply its words separately.
    let words: Vec<_> = args.iter().flat_map(|arg| arg.split_whitespace()).collect();
    let args = words.as_slice();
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
        [] => Some(("*".into(), None)),
        [crop]
            if matches!(crop.as_str(), "*" | "all")
                || observation::farm_crop_name(crop).is_some() =>
        {
            Some((crop.clone(), None))
        }
        [crop, count]
            if matches!(crop.as_str(), "*" | "all")
                || observation::farm_crop_name(crop).is_some() =>
        {
            Some((
                crop.clone(),
                Some(count.parse().ok().filter(|n: &u32| *n > 0)?),
            ))
        }
        _ => None,
    }
}

fn start_farm(
    crop: String,
    remaining: Option<u32>,
    field: Option<farm::Field>,
    scope: Option<u128>,
) {
    begin_task_for_scope(
        ActiveTask::Farm {
            crop,
            target_crop: None,
            target: None,
            last_scan: None,
            remaining,
            planting: None,
            field,
        },
        scope,
    );
}

fn farm_radius(value: &str) -> Option<i32> {
    value.parse().ok().filter(|r| (1..=128).contains(r))
}

fn farm_range_arguments(args: &[String]) -> Option<(String, i32)> {
    let range = farm_radius(args.first()?)?;
    let crop = args.get(1).cloned().unwrap_or_else(|| "*".to_owned());
    (args.len() <= 2
        && (crop == "*" || crop == "all" || observation::farm_crop_name(&crop).is_some()))
    .then_some((crop, range))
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
    let (root, body) = command
        .trim_start_matches('/')
        .trim_start()
        .split_once(char::is_whitespace)?;
    if root != "sextant" {
        return None;
    }
    parse_command_body(body)
}

fn parse_command_body(body: &str) -> Option<ControlRequest> {
    let body = body.trim_start();
    let (action, tail) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
    if action.is_empty() {
        return None;
    }
    let action = commands::find_command(action).map_or(action, |command| command.name);
    let tail = tail.trim_start();
    // The prefix is a string. Preserve the value (including spaces inside quotes)
    // until the setting parser sees it, as the server's greedy text argument does.
    let args: Vec<String> = if action.eq_ignore_ascii_case("prefix") && !tail.is_empty() {
        vec![tail.to_owned()]
    } else if action == "set"
        && let Some((setting, value)) = tail.split_once(char::is_whitespace)
        && setting.eq_ignore_ascii_case("prefix")
        && !value.trim_start().is_empty()
    {
        vec![setting.to_owned(), value.trim_start().to_owned()]
    } else {
        tail.split_whitespace().map(str::to_owned).collect()
    };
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
        "goto" | "go" if args.len() == 3 => {
            if let (Some(x), Some(y), Some(z)) = (
                args.first()?.parse().ok(),
                args.get(1)?.parse().ok(),
                args.get(2)?.parse().ok(),
            ) {
                RequestKind::Go {
                    target: Position { x, y, z }.into(),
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

enum ChatInput {
    Message,
    Command(ControlRequest),
    Invalid,
}

fn chat_input(message: &str, settings: &NavigationSettings) -> ChatInput {
    let prefix = &*settings.prefix;
    let prefixed = !prefix.is_empty() && message.starts_with(prefix);
    let body = if prefixed {
        if !settings.prefix_control {
            return ChatInput::Message;
        }
        &message[prefix.len()..]
    } else if settings.chat_control
        || settings.chat_control_anyway
        || (prefix.is_empty() && settings.prefix_control)
    {
        message
    } else {
        return ChatInput::Message;
    };
    let action = body.split_whitespace().next().unwrap_or("");
    if (commands::find_command(action).is_some() || settings::canonical_name(action).is_some())
        && let Some(request) = parse_command_body(body)
    {
        return ChatInput::Command(request);
    }
    if prefixed {
        ChatInput::Invalid
    } else {
        ChatInput::Message
    }
}

fn handle_client_chat(host: &mut dyn ClientHost, message: &str) -> Flow {
    let input = chat_input(message, &live_settings());
    match input {
        ChatInput::Message => Flow::Continue,
        ChatInput::Command(request) => submit_client_input(host, Some(request)),
        ChatInput::Invalid => {
            let _ = host.chat_line(Text::translate("sextant.command.invalid", Vec::new()));
            Flow::Cancel
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_baritone_chat(message: &str) -> Option<ControlRequest> {
        match chat_input(message, &NavigationSettings::default()) {
            ChatInput::Command(request) => Some(request),
            _ => None,
        }
    }

    #[test]
    fn chat_routes_only_the_configured_prefix_and_enabled_bare_commands() {
        let mut settings = NavigationSettings {
            prefix: "⇒ ".into(),
            chat_control: false,
            ..Default::default()
        };
        assert!(matches!(
            chat_input("⇒ goto 10 64 -4", &settings),
            ChatInput::Command(_)
        ));
        assert!(matches!(
            chat_input("⇒ goto", &settings),
            ChatInput::Invalid
        ));
        assert!(matches!(chat_input("#stop", &settings), ChatInput::Message));
        assert!(matches!(chat_input("stop", &settings), ChatInput::Message));
        settings.chat_control_anyway = true;
        assert!(matches!(
            chat_input("stop", &settings),
            ChatInput::Command(_)
        ));
        settings.prefix_control = false;
        assert!(matches!(
            chat_input("⇒ stop", &settings),
            ChatInput::Message
        ));
        settings.prefix = "".into();
        settings.chat_control_anyway = false;
        settings.prefix_control = true;
        assert!(matches!(
            chat_input("hello world", &settings),
            ChatInput::Message
        ));
        assert!(matches!(
            chat_input("stop", &settings),
            ChatInput::Command(_)
        ));
    }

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
                .into()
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
                name: "goto".to_owned(),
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
        assert_eq!(
            NavigationSettings::parse_value("allowBreak", "true"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            NavigationSettings::parse_value("allowBreak", "false"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(
            NavigationSettings::parse_value("maxFallHeight", "32"),
            Some(SettingValue::Number(32.0))
        );
        assert_eq!(NavigationSettings::parse_value("allowBreak", "yes"), None);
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
        assert_eq!(farm_arguments(&["3".to_owned()]), None);
        assert_eq!(
            farm_arguments(&["wheat".to_owned(), "3".to_owned()]),
            Some(("wheat".to_owned(), Some(3)))
        );
        assert_eq!(farm_arguments(&["3".to_owned(), "wheat".to_owned()]), None);
    }

    #[test]
    fn selection_build_modes_generate_bounded_deterministic_placements() {
        let min = Position { x: 0, y: 0, z: 0 };
        let max = Position { x: 2, y: 1, z: 2 };
        let filled =
            selections::positions(&[selections::Region::new(min, max)], "set", "y").unwrap();
        assert_eq!(filled.len(), 18);
        assert_eq!(*filled.first().unwrap(), min);
        assert_eq!(*filled.last().unwrap(), Position { x: 2, y: 1, z: 2 });
        let walls =
            selections::positions(&[selections::Region::new(min, max)], "walls", "y").unwrap();
        assert_eq!(walls.len(), 16);
        let shell =
            selections::positions(&[selections::Region::new(min, max)], "shell", "y").unwrap();
        assert_eq!(shell.len(), 18);
        assert!(
            selections::positions(
                &[selections::Region::new(
                    min,
                    Position {
                        x: 100,
                        y: 100,
                        z: 100
                    }
                )],
                "set",
                "y"
            )
            .is_none()
        );
    }

    #[test]
    fn selection_shapes_are_deterministic_and_axis_aware() {
        let min = Position { x: 0, y: 0, z: 0 };
        let max = Position { x: 2, y: 2, z: 2 };
        assert_eq!(
            selections::positions(&[selections::Region::new(min, max)], "sphere", "y")
                .unwrap()
                .len(),
            19
        );
        assert_eq!(
            selections::positions(&[selections::Region::new(min, max)], "hsphere", "y")
                .unwrap()
                .len(),
            12
        );
        assert_eq!(
            selections::positions(&[selections::Region::new(min, max)], "cylinder", "y")
                .unwrap()
                .len(),
            27
        );
        assert_eq!(
            selections::positions(&[selections::Region::new(min, max)], "hcylinder", "y")
                .unwrap()
                .len(),
            12
        );
        assert!(
            selections::positions(&[selections::Region::new(min, max)], "cylinder", "q").is_none()
        );
    }

    #[test]
    fn selection_transforms_resize_and_move_bounds() {
        let scope = Some(91);
        selections::corner(scope, true, Position { x: 1, y: 2, z: 3 });
        selections::corner(scope, false, Position { x: 4, y: 5, z: 6 });
        selections::transform(scope, "expand", "all", [1, 0, 0], 2);
        assert_eq!(
            selections::regions(scope).first().map(|r| r.bounds()),
            Some((Position { x: 1, y: 2, z: 3 }, Position { x: 6, y: 5, z: 6 },))
        );
        selections::transform(scope, "contract", "all", [0, 1, 0], 1);
        assert_eq!(
            selections::regions(scope).first().map(|r| r.bounds()),
            Some((Position { x: 1, y: 3, z: 3 }, Position { x: 6, y: 5, z: 6 },))
        );
        selections::transform(scope, "shift", "all", [0, 0, -1], 2);
        assert_eq!(
            selections::regions(scope).first().map(|r| r.bounds()),
            Some((Position { x: 1, y: 3, z: 1 }, Position { x: 6, y: 5, z: 4 },))
        );
        selections::clear(scope);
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
    fn denied_mining_target_is_rescanned_without_consuming_a_requested_block() {
        let mut search = BlockSearch::new("dirt");
        search.target = Some(Position { x: 1, y: 2, z: 3 });
        search.last_scan = Some(Instant::now());
        let task = ActiveTask::Mine {
            search,
            quantity: Some(mine_quantity::ItemGoal::new(1)),
            last_mined: None,
        };
        active_task().replace(Some(task));
        skip_denied_target();
        assert!(matches!(
            &*active_task().borrow(),
            Some(ActiveTask::Mine {
                quantity: Some(mine_quantity::ItemGoal { total: 1, .. }),
                search: BlockSearch {
                    target: None,
                    last_scan: None,
                    ..
                },
                ..
            })
        ));
        active_task().replace(None);
    }

    #[test]
    fn parkour_waits_at_the_aligned_edge_until_the_jump_lifts_off() {
        let from = Position { x: -3, y: 80, z: 5 };
        let to = Position { x: 1, ..from };
        let edge = [-2.05, 80.0, 5.5];
        let motion = |pos, grounded| match parkour_step(pos, from, to, grounded, true) {
            PlayerStep::Parkour { delta, launch, .. } => (delta, launch),
            _ => unreachable!(),
        };
        assert_eq!(motion(edge, false), ([0.0; 3], false));
        assert!(motion(edge, true).1);
        let (delta, launch) = motion([edge[0], 80.42, edge[2]], false);
        assert!(delta[0] > 0.0 && !launch);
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
        assert!(jump_required(
            current,
            Position { y: 1, ..parkour },
            &stepped
        ));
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
                }
                .into(),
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
            parse_coordinate_goal(
                &["~5".to_owned(), "~-2".to_owned()],
                Some(Position { x: 4, y: 70, z: 9 }),
            ),
            Some(Coordinates::Column { x: 9, z: 7 }.into())
        );
        assert!(parse_baritone_chat("hello world").is_none());
        assert!(parse_baritone_chat("goto 1 2 3").is_some());
    }

    #[test]
    fn server_tick_does_not_replace_in_flight_client_goal() {
        let target = Position { x: 2, y: 64, z: 0 };
        ACTIVE_GOAL.set(Some(target.into()));
        ACTIVE_PATHING.set(true);
        active_task().replace(Some(ActiveTask::Surface {
            target: Some(target),
        }));
        std::thread::spawn(|| {
            load_server_player_state(0x52CE);
            assert!(ACTIVE_GOAL.get().is_none());
            assert!(active_task().borrow().is_none());
        })
        .join()
        .unwrap();
        assert_eq!(ACTIVE_GOAL.get(), Some(target.into()));
        assert!(ACTIVE_PATHING.get());
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Surface { .. })
        ));
    }

    #[test]
    fn keeps_server_tasks_isolated_by_player() {
        let first = 0xA11CE_u128;
        let second = 0xB0B_u128;
        ACTIVE_GOAL.set(Some(Position { x: 1, y: 2, z: 3 }.into()));
        active_task().replace(Some(ActiveTask::Axis { step: [1, 0, 0] }));
        ACTIVE_PAUSED.set(false);
        save_server_player_state(first, Excavation::default());

        ACTIVE_GOAL.set(Some(Position { x: 7, y: 8, z: 9 }.into()));
        active_task().replace(Some(ActiveTask::Surface { target: None }));
        ACTIVE_PAUSED.set(true);
        save_server_player_state(second, Excavation::default());

        load_server_player_state(first);
        assert_eq!(
            ACTIVE_GOAL.get(),
            Some(Position { x: 1, y: 2, z: 3 }.into())
        );
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Axis { step: [1, 0, 0] })
        ));
        assert!(!ACTIVE_PAUSED.get());

        load_server_player_state(second);
        assert_eq!(
            ACTIVE_GOAL.get(),
            Some(Position { x: 7, y: 8, z: 9 }.into())
        );
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Surface { target: None })
        ));
        assert!(ACTIVE_PAUSED.get());
    }

    #[test]
    fn server_navigation_routes_are_isolated_by_player() {
        server_navigations().lock().unwrap().clear();
        let first_goal = Goal::from(Position { x: 1, y: 64, z: 2 });
        let second_goal = Goal::from(Position { x: 8, y: 70, z: -4 });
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
        let mut search = BlockSearch::new("minecraft:stone");
        search.target = Some(Position { x: 1, y: 2, z: 3 });
        search.last_scan = Some(Instant::now());
        active_task().replace(Some(ActiveTask::Mine {
            search,
            quantity: None,
            last_mined: None,
        }));
        finish_block_task();
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Mine {
                search: BlockSearch {
                    target: None,
                    last_scan: None,
                    ..
                },
                ..
            })
        ));

        let mut search = BlockSearch::new("minecraft:stone");
        search.target = Some(Position { x: 1, y: 2, z: 3 });
        search.last_scan = Some(Instant::now());
        active_task().replace(Some(ActiveTask::Mine {
            search,
            quantity: Some(mine_quantity::ItemGoal::new(2)),
            last_mined: None,
        }));
        finish_block_task();
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Mine {
                search: BlockSearch { target: None, .. },
                quantity: Some(mine_quantity::ItemGoal { total: 2, .. }),
                last_mined: Some(_),
                ..
            })
        ));

        active_task().replace(Some(ActiveTask::Farm {
            crop: "wheat".to_owned(),
            target_crop: None,
            target: Some(Position { x: 1, y: 2, z: 3 }),
            last_scan: Some(Instant::now()),
            remaining: Some(2),
            field: None,
            planting: None,
        }));
        finish_block_task();
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Farm {
                target: None,
                remaining: Some(1),
                ..
            })
        ));
        finish_block_task();
        assert!(active_task().borrow().is_none());

        active_task().replace(Some(ActiveTask::ClearArea {
            radius: 4,
            target: Some(Position { x: 1, y: 2, z: 3 }),
            last_scan: Some(Instant::now()),
        }));
        finish_block_task();
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::ClearArea {
                target: None,
                last_scan: None,
                ..
            })
        ));

        active_task().replace(Some(ActiveTask::Tunnel {
            height: 2,
            width: 1,
            length: None,
            origin: None,
            direction: None,
            index: 0,
            target: Some(Position { x: 4, y: 5, z: 6 }),
        }));
        finish_navigation_task();
        assert!(matches!(
            *active_task().borrow(),
            Some(ActiveTask::Tunnel { target: None, .. })
        ));
        active_task().replace(None);
    }

    #[test]
    fn goal_waits_for_path_until_path_command_is_received() {
        client_navigation().lock().unwrap().stop();
        server_navigations().lock().unwrap().clear();
        active_task().replace(None);
        ACTIVE_PAUSED.set(false);
        apply_command(
            "goal",
            &["10".to_owned(), "64".to_owned(), "-4".to_owned()],
            None,
            None,
        );
        assert_eq!(
            ACTIVE_GOAL.get(),
            Some(
                Position {
                    x: 10,
                    y: 64,
                    z: -4
                }
                .into()
            )
        );
        assert!(!ACTIVE_PATHING.get());
        apply_command("path", &[], None, None);
        assert!(ACTIVE_PATHING.get());
        client_navigation().lock().unwrap().stop();
        server_navigations().lock().unwrap().clear();
        ACTIVE_GOAL.set(None);
        ACTIVE_PATHING.set(false);
    }

    #[test]
    fn single_argument_goto_resolves_height() {
        let scope = Some(0x51CE_u128);
        control_hub().update_state_for_player(
            scope.unwrap(),
            AgentState {
                position: Some(Position { x: 4, y: 70, z: 9 }),
                ..AgentState::default()
            },
        );
        apply_command(
            "goto",
            &["120".to_owned()],
            scope,
            remembered_position(scope),
        );
        assert_eq!(
            ACTIVE_GOAL.get(),
            Some(Coordinates::Height { y: 120 }.into())
        );
        assert!(active_task().borrow().is_none());

        ACTIVE_GOAL.set(None);
        active_task().replace(None);
        ACTIVE_PATHING.set(false);
    }

    #[test]
    fn waypoint_tag_matching_requires_a_tag_separator() {
        assert!(waypoint_matches_tag("user/base", "user"));
        assert!(!waypoint_matches_tag("user2/base", "user"));
        assert!(!waypoint_matches_tag("home", "user"));
    }
}
