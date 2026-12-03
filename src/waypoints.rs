//! Waypoints follow the open world, dimension, and submitting player.
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mod_api::{ClientHost, Host, LevelRef, PlayerRef, ServerHost, Text};
use sha1::{Digest, Sha1};

use crate::{ActiveTask, BlockSearch, Position};

type Entries = BTreeMap<String, Position>;
type SessionEntries = HashMap<Option<u128>, (LevelRef, Entries)>;
static SESSIONS: LazyLock<Mutex<SessionEntries>> = LazyLock::new(Mutex::default);

enum Storage {
    File(PathBuf),
    Session(LevelRef),
}

pub(super) struct Collection {
    storage: Storage,
    // Explicit shared files retain the original player/<uuid>/<name> key format.
    shared: bool,
    player: Option<u128>,
}

fn digest(key: &str) -> String {
    format!("{:x}", Sha1::digest(key.as_bytes()))
}

impl Collection {
    pub(super) fn client(host: &dyn ClientHost, player: PlayerRef) -> Option<Self> {
        Self::client_in_dimension(host, player, None)
    }

    fn client_in_dimension(
        host: &dyn ClientHost,
        player: PlayerRef,
        dimension: Option<&str>,
    ) -> Option<Self> {
        let level = player.level(host)?;
        Self::open(host, level, dimension, None, || {
            let session = host.client_session().client_server()?;
            if session.integrated_local {
                let folder = Path::new(session.save_folder?);
                if folder.file_name().map(Path::new) != Some(folder) {
                    return None;
                }
                Some(
                    host.instance_dir()
                        .join("saves")
                        .join(folder)
                        .join("sunrise-mod-data/sextant/waypoints"),
                )
            } else {
                let address = session.address?;
                // The SDK redacts friend invite addresses. They cannot identify a particular save.
                if address.is_empty() || address.starts_with("Friend's world") {
                    return None;
                }
                Some(
                    host.instance_dir()
                        .join("sunrise-mod-data/sextant/waypoints/servers")
                        .join(digest(address))
                        .join(player.uuid().to_string()),
                )
            }
        })
    }

    pub(super) fn server(host: &dyn ServerHost, player: PlayerRef) -> Option<Self> {
        Self::open(host, player.level(host)?, None, Some(player.uuid()), || {
            Some(host.world_dir()?.join("sunrise-mod-data/sextant/waypoints"))
        })
    }

    fn open(
        host: &dyn Host,
        level: LevelRef,
        dimension: Option<&str>,
        player: Option<u128>,
        root: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<Self> {
        if let Some(path) = std::env::var_os("SEXTANT_WAYPOINTS_FILE") {
            return Some(Self {
                storage: Storage::File(path.into()),
                shared: true,
                player,
            });
        }
        let current = level.dimension().id(host);
        let storage = match (dimension.or(current), root()) {
            (Some(dimension), Some(root)) => {
                let filename = player.map_or_else(
                    || "client.json".into(),
                    |uuid| format!("player-{uuid}.json"),
                );
                Storage::File(root.join(digest(dimension)).join(filename))
            }
            _ if dimension.is_none() || dimension == current => Storage::Session(level),
            _ => return None,
        };
        Some(Self {
            storage,
            shared: false,
            player,
        })
    }

    fn key(&self, name: &str) -> String {
        match (self.shared, self.player) {
            (true, Some(id)) => format!("player/{id}/{name}"),
            _ => name.to_owned(),
        }
    }

    fn name<'a>(&self, key: &'a str) -> Option<&'a str> {
        if !self.shared {
            return Some(key);
        }
        let prefix = key
            .strip_prefix("player/")
            .and_then(|s| s.split_once('/'))
            .and_then(|(id, name)| Some((id.parse::<u128>().ok()?, name)));
        match (self.player, prefix) {
            (None, None) => Some(key),
            (Some(player), Some((id, name))) if player == id => Some(name),
            _ => None,
        }
    }

    fn read<T>(&self, f: impl FnOnce(&Entries) -> T) -> io::Result<T> {
        match &self.storage {
            Storage::File(path) => Ok(f(&read_file(path)?)),
            Storage::Session(level) => {
                let sessions = SESSIONS.lock().unwrap();
                let entries = sessions.get(&self.player).filter(|(key, _)| key == level);
                Ok(f(entries
                    .map(|(_, entries)| entries)
                    .unwrap_or(&Entries::new())))
            }
        }
    }

    fn edit(&self, f: impl FnOnce(&mut Entries) -> bool) -> io::Result<()> {
        match &self.storage {
            Storage::Session(level) => {
                let mut sessions = SESSIONS.lock().unwrap();
                let session = sessions
                    .entry(self.player)
                    .or_insert_with(|| (*level, Entries::new()));
                if session.0 != *level {
                    *session = (*level, Entries::new());
                }
                f(&mut session.1);
                Ok(())
            }
            Storage::File(path) => {
                if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent)?;
                }
                // An override may be shared by game processes. Lock the stable sidecar
                // across the entire read-modify-rename, not the inode being replaced.
                let lock = File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(path.with_added_extension("sextant.lock"))?;
                lock.lock()?;
                let mut entries = read_file(path)?;
                if !f(&mut entries) {
                    return Ok(());
                }
                let temporary = path.with_added_extension("sextant.tmp");
                let mut output = File::create(&temporary)?;
                serde_json::to_writer_pretty(&mut output, &entries)?;
                output.flush()?;
                output.sync_all()?;
                drop(output);
                fs::rename(temporary, path)
            }
        }
    }

    fn record_death(&self, position: Position) -> io::Result<()> {
        let mut stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.edit(|entries| {
            loop {
                let key = self.key(&format!("death/{stamp}"));
                if let std::collections::btree_map::Entry::Vacant(slot) = entries.entry(key) {
                    slot.insert(position);
                    break true;
                }
                stamp += 1;
            }
        })
    }

    fn matches(&self, name: &str) -> io::Result<Vec<(String, Position)>> {
        let key = self.key(name);
        if self.name(&key) != Some(name) {
            return Ok(Vec::new());
        }
        self.read(|entries| {
            if let Some(&pos) = entries.get(&key) {
                return vec![(name.to_owned(), pos)];
            }
            entries
                .iter()
                .filter_map(|(key, &position)| {
                    let full = self.name(key)?;
                    let (tag, short) = full.split_once('/')?;
                    (tag == name || short == name).then(|| (full.to_owned(), position))
                })
                .collect()
        })
    }

    pub(super) fn command(
        &self,
        name: &str,
        args: &[String],
        current: Option<Position>,
    ) -> io::Result<Option<Text>> {
        let (action, names) = match name {
            "home" => ("go", args),
            "sethome" => ("save", args),
            "go" | "goto" => ("goto", args),
            _ => match args.split_first() {
                Some((action, names)) => (action.as_str(), names),
                None => return Ok(None),
            },
        };
        if name == "farm" {
            let radius = super::farm_radius(action);
            let [selector] = names else { return Ok(None) };
            if let Some(radius) = radius {
                let matches = self.matches(selector)?;
                if let [(_, position)] = matches.as_slice() {
                    super::start_farm(
                        "*".into(),
                        None,
                        Some(super::farm::Field::new(*position, radius)),
                        self.player,
                    );
                } else if matches.is_empty() {
                    return Ok(Some(none()));
                } else {
                    let names = matches
                        .into_iter()
                        .map(|(key, _)| key)
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Ok(Some(waypoint_text(
                        "sextant.waypoints.list",
                        vec![Text::literal(&names)],
                    )));
                }
            }
            return Ok(None);
        }
        if action == "list" && names.len() <= 1 {
            let list = self.read(|entries| {
                entries
                    .keys()
                    .filter_map(|k| self.name(k))
                    .filter(|n| {
                        names
                            .first()
                            .is_none_or(|tag| super::waypoint_matches_tag(n, tag))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })?;
            return Ok(Some(if list.is_empty() {
                none()
            } else {
                waypoint_text("sextant.waypoints.list", vec![Text::literal(&list)])
            }));
        }
        if action == "clear" {
            if let [tag] = names {
                self.edit(|entries| {
                    let before = entries.len();
                    entries.retain(|k, _| {
                        !self
                            .name(k)
                            .is_some_and(|n| super::waypoint_matches_tag(n, tag))
                    });
                    entries.len() != before
                })?;
            }
            return Ok(None);
        }
        let name = if names.is_empty() && (action == "save" || name == "home") {
            "home".into()
        } else if let Some(key) = super::waypoint_key(names) {
            key
        } else {
            return Ok(None);
        };
        let key = self.key(&name);
        if self.name(&key) != Some(&name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reserved shared waypoint key",
            ));
        }
        match action {
            "save" => {
                if let Some(position) = current {
                    self.edit(|entries| entries.insert(key, position) != Some(position))?;
                }
            }
            "delete" => self.edit(|entries| entries.remove(&key).is_some())?,
            "go" | "goal" | "goto" | "info" => {
                let matches = self.matches(&name)?;
                if matches.len() > 1 {
                    let mut choices = Text::literal("");
                    for (key, pos) in matches {
                        if !choices.children.is_empty() {
                            choices.children.push(Text::literal(", "));
                        }
                        let mut choice =
                            Text::literal(&format!("{key} ({} {} {})", pos.x, pos.y, pos.z));
                        let prefix = if self.player.is_some() {
                            "/sextant waypoint"
                        } else {
                            "#wp"
                        };
                        let verb = if action == "goto" { "go" } else { action };
                        let selector = key.replacen('/', " ", 1);
                        choice.style.click = Some(mod_api::text::TextClick::SuggestCommand(
                            format!("{prefix} {verb} {selector}"),
                        ));
                        choices.children.push(choice);
                    }
                    return Ok(Some(waypoint_text("sextant.waypoints.list", vec![choices])));
                }
                let target = matches.first().map(|(_, position)| *position);
                if action == "info" {
                    return Ok(Some(target.map_or_else(none, |pos| {
                        waypoint_text(
                            "sextant.waypoint.info",
                            vec![
                                Text::literal(&name),
                                Text::literal(&format!("{} {} {}", pos.x, pos.y, pos.z)),
                            ],
                        )
                    })));
                }
                if let Some(target) = target {
                    if action == "goal" {
                        super::set_goal_only_for_scope(target, self.player);
                    } else {
                        super::begin_goal_for_scope(target, self.player);
                    }
                } else if action == "goto" {
                    super::begin_task_for_scope(
                        ActiveTask::Find(BlockSearch::new(name)),
                        self.player,
                    );
                }
            }
            _ => {}
        }
        Ok(None)
    }
}

thread_local! {
    // Rebuilding the death screen and then cloning the player are one death.
    static DEATH_SCREEN_HANDLED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn reset_client_death() -> bool {
    DEATH_SCREEN_HANDLED.take()
}

/// Capture the interaction before the bed handles sleep, sets spawn, or explodes.
pub(super) fn bed_click(side: mod_api::HostSide<'_>, click: &mod_api::BlockClick<'_>) {
    let (host, player): (&dyn Host, Option<PlayerRef>) = match &side {
        mod_api::HostSide::Client(client) => (&**client, client.local_player()),
        mod_api::HostSide::Server(server) => (&**server, server.player(click.player)),
    };
    let Some(player) = player.filter(|player| player.uuid() == click.player) else {
        return;
    };
    let Some(level) = player.level(host) else {
        return;
    };
    if !crate::observation::bed_at(host, level, click.pos)
        || !super::navigation_settings().do_bed_waypoints
    {
        return;
    }
    let [x, y, z] = click.pos;
    let mut position = Position { x, y, z };
    // Both halves of a vanilla bed identify the same bed. Retain the clicked
    // position for tagged blocks without vanilla's two-part state.
    if level.block_property(host, click.pos, "part").as_deref() == Some("foot") {
        let facing = level.block_property(host, click.pos, "facing");
        let step = match facing.as_deref() {
            Some("north") => (0, -1),
            Some("south") => (0, 1),
            Some("east") => (1, 0),
            Some("west") => (-1, 0),
            _ => (0, 0),
        };
        if let Some(head) = position.offset(step.0, 0, step.1)
            && level
                .block_property(host, [head.x, head.y, head.z], "part")
                .as_deref()
                == Some("head")
            && level.block_property(host, [head.x, head.y, head.z], "facing") == facing
            && level.block(host, [head.x, head.y, head.z]) == level.block(host, click.pos)
        {
            position = head;
        }
    }
    let collection = match side {
        mod_api::HostSide::Client(client) => Collection::client(client, player),
        mod_api::HostSide::Server(server) => Collection::server(server, player),
    };
    if let Some(collection) = collection {
        let key = collection.key(&format!("bed/{}_{}_{}", position.x, position.y, position.z));
        if let Err(error) =
            collection.edit(|entries| entries.insert(key, position) != Some(position))
        {
            eprintln!("Sextant waypoint save failed: {error}");
        }
    }
}

fn record(collection: Option<Collection>, position: Position) -> bool {
    let Some(collection) = collection else {
        return false;
    };
    if let Err(error) = collection.record_death(position) {
        eprintln!("Sextant waypoint save failed: {error}");
        return false;
    }
    true
}

pub(super) fn death_screen(host: &dyn ClientHost) {
    if DEATH_SCREEN_HANDLED.get() {
        return;
    }
    if !super::navigation_settings().do_death_waypoints {
        DEATH_SCREEN_HANDLED.set(true);
        return;
    }
    if let Some(player) = host.local_player()
        && let Some(position) = player.entity().position(host)
    {
        DEATH_SCREEN_HANDLED.set(record(
            Collection::client(host, player),
            super::block_position(position),
        ));
    }
}

pub(super) fn client_clone(host: &dyn ClientHost, died: bool) {
    if reset_client_death() || !died || !super::navigation_settings().do_death_waypoints {
        return;
    }
    // Immediate respawn can skip the screen. The recovery compass position comes
    // from the respawn packet and can belong to a different dimension.
    if let Some(player) = host.local_player()
        && let Some(location) = player.last_death_location(host)
    {
        let pos = location.pos();
        record(
            Collection::client_in_dimension(host, player, Some(&location.dimension().to_string())),
            Position {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            },
        );
    }
}

pub(super) fn server_death(host: &dyn ServerHost, uuid: u128) {
    if super::navigation_settings().do_death_waypoints
        && let Some(player) = host.player(uuid)
        && let Some(location) = player.last_death_location(host)
    {
        let pos = location.pos();
        record(
            Collection::server(host, player),
            Position {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            },
        );
    }
}

// A stock client on a modded server has no Sextant language pack. Keep the
// key for clients that translate it, and carry the bundled English fallback.
fn waypoint_text(key: &str, arguments: Vec<Text>) -> Text {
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

fn none() -> Text {
    waypoint_text("sextant.waypoints.none", Vec::new())
}

fn read_file(path: &Path) -> io::Result<Entries> {
    match File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(io::BufReader::new(file))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Entries::new()),
        Err(e) => Err(e),
    }
}

pub(super) fn handles(name: &str, args: &[String], current: Option<Position>) -> bool {
    match name {
        "waypoint" | "waypoints" | "wp" => true,
        "farm" => args.len() == 2 && super::farm_radius(&args[0]).is_some(),
        "home" | "sethome" => args.len() <= 1,
        "goto" | "go" => args.len() == 1 && super::parse_coordinate_goal(args, current).is_none(),
        _ => false,
    }
}

pub(super) fn reply(result: io::Result<Option<Text>>) -> Option<Text> {
    result.unwrap_or_else(|error| {
        Some(waypoint_text(
            "sextant.waypoints.error",
            vec![Text::literal(&error.to_string())],
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_shared_file_keeps_players_isolated_through_concurrent_edits() {
        let root = std::env::temp_dir().join(format!("sextant-waypoints-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("shared.json");
        fs::write(
            &path,
            br#"{"home":{"x":2,"y":3,"z":4},"player/88/home":{"x":5,"y":6,"z":7}}"#,
        )
        .unwrap();
        let file = |player| Collection {
            storage: Storage::File(path.clone()),
            shared: true,
            player,
        };
        let mut workers = Vec::new();
        for id in 0..8 {
            let collection = file(Some(id));
            workers.push(std::thread::spawn(move || {
                collection
                    .command(
                        "sethome",
                        &[],
                        Some(Position {
                            x: id as i32,
                            y: 20,
                            z: 1,
                        }),
                    )
                    .unwrap();
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }
        let original = Position { x: 2, y: 3, z: 4 };
        let entries = read_file(&path).unwrap();
        assert_eq!(entries.len(), 10);
        assert_eq!(entries["home"], original);
        assert_eq!(entries["player/88/home"], Position { x: 5, y: 6, z: 7 });
        for id in 0..8 {
            assert_eq!(
                entries[&format!("player/{id}/home")],
                Position { x: id, y: 20, z: 1 }
            );
        }
        file(None).command("goto", &["home".into()], None).unwrap();
        assert_eq!(crate::ACTIVE_GOAL.get(), Some(original.into()));
        file(None)
            .command("goto", &["diamond_ore".into()], None)
            .unwrap();
        assert!(
            matches!(crate::active_task().borrow().as_ref(), Some(ActiveTask::Find(search)) if search.block == "diamond_ore")
        );

        fs::write(&path, b"{corrupt").unwrap();
        assert!(file(None).command("sethome", &[], Some(original)).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{corrupt");
        fs::remove_dir_all(root).unwrap();
    }
}
