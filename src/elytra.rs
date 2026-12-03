//! Client flight uses the gliding player's ordinary rotation and item-use input.
mod takeoff;

use std::sync::LazyLock;

use mod_api::{
    ClientHost, ComponentId, EquipmentSlot, Host, ItemResource, LevelRef, PlayerRef, Tag,
};

use crate::{ActiveTask, Coordinates, Goal, Position, active_task, block_position};

const ROCKET: &str = "minecraft:firework_rocket";
static GLIDER: LazyLock<ComponentId> =
    LazyLock::new(|| ComponentId::new("minecraft:glider").unwrap());
static MAX_DAMAGE: LazyLock<ComponentId> =
    LazyLock::new(|| ComponentId::new("minecraft:max_damage").unwrap());

#[derive(Clone, Debug)]
pub(crate) struct Flight {
    level: LevelRef,
    destination: [i32; 2],
    airborne: bool,
    landing: Option<Position>,
    rocket_wait: u8,
    takeoff: takeoff::Takeoff,
}

fn equipped(host: &dyn Host, player: PlayerRef) -> bool {
    host.living(player.entity()).and_then(|living| living.with_equipment(host, EquipmentSlot::Chest, |view| {
        let Some(stack) = view.project() else { return false };
        let item = ItemResource::of(&stack);
        item.value(host, &GLIDER).is_some() && (!item.damageable(host) ||
            matches!(item.value(host, &MAX_DAMAGE), Some(Tag::Int(max)) if max > 0 && stack.damage().saturating_add(1) < max as u32))
    })) == Some(true)
}

fn gliding(host: &dyn Host, player: PlayerRef) -> bool {
    host.living(player.entity())
        .and_then(|living| living.is_gliding(host))
        == Some(true)
}

fn supply(host: &dyn Host, player: PlayerRef, backpack: bool) -> (u32, Option<u8>) {
    let selected = player.selected_slot(host);
    player
        .with_inventory(host, |inventory| {
            let mut count = 0u32;
            let mut slot = None;
            for (index, stack) in inventory
                .iter()
                .take_while(|(i, _)| *i < if backpack { 36 } else { 9 })
            {
                if stack.item().id(host) == Some(ROCKET) {
                    count = count.saturating_add(stack.count());
                    if slot.is_none() || Some(index as usize) == selected {
                        slot = Some(index as u8);
                    }
                }
            }
            (count, slot)
        })
        .unwrap_or_default()
}

fn fire(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    supply: Option<u8>,
    settings: &crate::NavigationSettings,
) -> bool {
    let Some(slot) =
        supply.and_then(|s| crate::inventory::client_hotbar_slot(client, player, s, settings))
    else {
        return false;
    };
    if player.selected_slot(client) != Some(slot.into()) && client.select_hotbar_slot(slot).is_err()
    {
        return false;
    }
    client
        .vanilla_key_mapping("key.use")
        .is_ok_and(|key| key.click(client).is_ok())
}

pub(crate) fn command(client: &mut dyn ClientHost, player: PlayerRef, args: &[String]) {
    let reply = match args {
        [a] if a == "supported" => "sextant.elytra.supported",
        [a] if a == "launch" => {
            if equipped(client, player) && player.entity().on_ground(client) == Some(false) {
                client.start_local_player_gliding();
            }
            return;
        }
        [a] if a == "boost" => {
            if gliding(client, player) {
                let settings = crate::navigation_settings();
                let (_, slot) = supply(client, player, settings.allow_inventory);
                fire(client, player, slot, &settings);
            }
            return;
        }
        [] => arm(client, player),
        [a] if a == "reset"
            && matches!(active_task().borrow().as_ref(), Some(ActiveTask::Elytra(_))) =>
        {
            arm(client, player)
        }
        _ => return,
    };
    let _ = client.chat_line(crate::localized_text(reply, Vec::new()));
}

fn arm(client: &dyn ClientHost, player: PlayerRef) -> &'static str {
    let Some(level) = player.level(client) else {
        return "sextant.elytra.dimension";
    };
    if level.dimension().id(client) != Some("minecraft:the_nether") {
        return "sextant.elytra.dimension";
    }
    let Some(goal @ Goal::Toward(coords)) = crate::ACTIVE_GOAL.get() else {
        return "sextant.elytra.goal";
    };
    let (x, z) = match coords {
        Coordinates::Position(Position { x, z, .. })
        | Coordinates::Column { x, z }
        | Coordinates::PreferredColumn { x, z, .. } => (x, z),
        _ => return "sextant.elytra.goal",
    };
    if !equipped(client, player) {
        return "sextant.elytra.equip";
    }
    crate::begin_task_for_scope(
        ActiveTask::Elytra(Flight {
            level,
            destination: [x, z],
            airborne: false,
            landing: None,
            rocket_wait: 0,
            takeoff: takeoff::Takeoff::default(),
        }),
        None,
    );
    crate::ACTIVE_GOAL.set(Some(goal));
    "sextant.elytra.waiting"
}

// Sweep the gliding hitbox over a short segment at a time. Unknown chunks,
// solid shapes, and liquid in the flight corridor end a candidate heading.
fn clearance(
    host: &dyn Host,
    level: LevelRef,
    pos: [f64; 3],
    yaw: f64,
    pitch: f64,
    landing: Option<Position>,
) -> usize {
    let dir = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let mut a = pos;
    for i in 0..8 {
        let mut step = 2.0;
        let mut touchdown = false;
        if let Some(target) = landing
            && dir[1] < 0.0
        {
            let distance = (f64::from(target.y) - a[1]) / dir[1];
            if (0.0..=step).contains(&distance) {
                let contact = block_position(std::array::from_fn(|k| {
                    a[k] + dir[k] * distance + if k == 1 { 0.01 } else { 0.0 }
                }));
                if landing_below(host, level, contact) == Some(contact) {
                    step = distance;
                    touchdown = true;
                }
            }
        }
        let b = std::array::from_fn(|k| a[k] + dir[k] * step);
        let cell = b.map(|n| n.floor() as i32);
        if !level.is_loaded(host, cell)
            || level.fluid_state(host, cell).is_some_and(|s| s.amount != 0)
            || level.has_collisions(
                host,
                [
                    a[0].min(b[0]) - 0.31,
                    a[1].min(b[1]) + 0.01,
                    a[2].min(b[2]) - 0.31,
                    a[0].max(b[0]) + 0.31,
                    a[1].max(b[1]) + 0.61,
                    a[2].max(b[2]) + 0.31,
                ],
            ) != Some(false)
        {
            return i;
        }
        if touchdown {
            return 8;
        }
        a = b;
    }
    8
}

fn heading(yaw: f64, pitch: f64, mut clear: impl FnMut(f64, f64) -> usize) -> (f64, f64, usize) {
    let mut best = (yaw, pitch, 0);
    for turn in [0., 25., -25., 55., -55., 90., -90., 135., -135., 180.] {
        for angle in [pitch, -15., 12., -30.] {
            let direction = yaw + turn;
            let length = clear(direction.to_radians(), angle.to_radians());
            if length == 8 {
                return (direction, angle, length);
            }
            if length > best.2 {
                best = (direction, angle, length);
            }
        }
    }
    best
}

fn landing_below(host: &dyn Host, level: LevelRef, pos: Position) -> Option<Position> {
    for depth in 0..64 {
        let floor = pos.offset(0, -depth - 1, 0)?;
        let at = [floor.x, floor.y, floor.z];
        let id = level.block(host, at)?.id(host)?;
        if crate::observation::is_air_id(id) {
            continue;
        }
        if matches!(
            id,
            "minecraft:magma_block"
                | "minecraft:campfire"
                | "minecraft:soul_campfire"
                | "minecraft:cactus"
        ) || level.block_floor_height(host, at) != Some(1.0)
        {
            return None;
        }
        let feet = floor.offset(0, 1, 0)?;
        return [feet, feet.offset(0, 1, 0)?]
            .iter()
            .all(|p| crate::block_id_at(host, level, *p).is_some_and(crate::observation::is_air_id))
            .then_some(feet);
    }
    None
}

pub(crate) enum FlightTick {
    Control,
    Walk(Position),
    Inactive,
}

pub(crate) fn tick(
    client: &mut dyn ClientHost,
    player: PlayerRef,
    level: Option<LevelRef>,
    pos: [f64; 3],
) -> FlightTick {
    let tasks = active_task();
    let mut task = tasks.borrow_mut();
    let Some(ActiveTask::Elytra(f)) = task.as_mut() else {
        return FlightTick::Inactive;
    };
    if level != Some(f.level)
        || client
            .living(player.entity())
            .and_then(|living| living.alive(client))
            == Some(false)
    {
        *task = None;
        crate::ACTIVE_PATHING.set(false);
        crate::ACTIVE_GOAL.set(None);
        return FlightTick::Control;
    }
    if !gliding(client, player) {
        if f.airborne && player.entity().on_ground(client) == Some(true) {
            *task = None; // The walking planner takes the original goal from here.
            return FlightTick::Inactive;
        }
        return if f.airborne {
            FlightTick::Control
        } else {
            f.approach(client, player, pos)
        };
    }
    if !f.airborne {
        crate::stop_navigation_for_scope(None);
        f.takeoff = takeoff::Takeoff::default();
    }
    f.airborne = true;
    let settings = crate::navigation_settings();
    let (count, slot) = supply(client, player, settings.allow_inventory);
    let destination = f.destination.map(|n| f64::from(n) + 0.5);
    let range = (destination[0] - pos[0]).hypot(destination[1] - pos[2]);
    if f.landing
        .is_some_and(|p| landing_below(client, f.level, p) != Some(p))
    {
        f.landing = None;
    }
    if f.landing.is_none() && (range < 24. || count < settings.elytra_min_fireworks) {
        let mut p = block_position(pos);
        if range < 24. {
            [p.x, p.z] = f.destination;
        }
        f.landing = landing_below(client, f.level, p)
            .or_else(|| landing_below(client, f.level, block_position(pos)));
    }
    let (x, z, pitch) = if let Some(p) = f.landing {
        let x = f64::from(p.x) + 0.5;
        let z = f64::from(p.z) + 0.5;
        let horizontal = (x - pos[0]).hypot(z - pos[2]);
        (
            x,
            z,
            (pos[1] - f64::from(p.y))
                .atan2(horizontal.max(2.))
                .to_degrees()
                .clamp(4., 32.),
        )
    } else {
        (destination[0], destination[1], 0.)
    };
    let yaw = (-(x - pos[0])).atan2(z - pos[2]).to_degrees();
    let (yaw, pitch, open) = heading(yaw, pitch, |y, p| {
        clearance(client, f.level, pos, y, p, f.landing)
    });
    if client.set_local_rotation(yaw as f32, pitch as f32).is_err() {
        return FlightTick::Control;
    }
    f.rocket_wait = f.rocket_wait.saturating_sub(1);
    if f.landing.is_none()
        && open == 8
        && f.rocket_wait == 0
        && player
            .entity()
            .velocity(client)
            .is_some_and(|v| v[0].hypot(v[2]) < settings.elytra_firework_speed)
        && fire(client, player, slot, &settings)
    {
        f.rocket_wait = 30;
    }
    FlightTick::Control
}
