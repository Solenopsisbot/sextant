//! Find a reachable lip with room to jump, then open the wings beyond its edge.
use mod_api::{ClientHost, Host, LevelRef, PlayerRef};

use super::{Flight, FlightTick, equipped};
use crate::{
    NavigationSettings, Planner, Position, Tile, block_position, observation::WalkTerrain,
};

#[derive(Clone, Copy, Debug)]
struct Ledge {
    feet: Position,
    direction: [i32; 2],
}

impl Ledge {
    fn open(self, host: &dyn Host, level: LevelRef, settings: &NavigationSettings) -> bool {
        let [dx, dz] = self.direction;
        // The standing body rises a little over one block during a normal jump.
        // Beyond the lip it needs open space to fall before deploying the wings.
        (0..=2).all(|distance| {
            let bottom = if distance == 0 { 0 } else { -3 };
            (bottom..=3).all(|dy| {
                self.feet
                    .offset(distance * dx, dy, distance * dz)
                    .and_then(|p| crate::block_id_at(host, level, p))
                    .is_some_and(|id| {
                        crate::observation::is_air_id(id) && !settings.blocks_to_avoid.contains(id)
                    })
            })
        })
    }

    fn steer(self, client: &mut dyn ClientHost, pos: [f64; 3], outward: f64) -> f64 {
        let [dx, dz] = self.direction.map(f64::from);
        let x = f64::from(self.feet.x) + 0.5 + outward * dx - pos[0];
        let z = f64::from(self.feet.z) + 0.5 + outward * dz - pos[2];
        let distance = x.hypot(z);
        if distance > 0.04 {
            let scale = (0.3 / distance).min(1.);
            let _ = client.move_local_player_by([x * scale, 0., z * scale]);
        }
        distance
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Takeoff {
    ledge: Option<Ledge>,
    jumping: bool,
    scan_delay: u8,
    last_block: Option<Position>,
    stalled: u8,
}

impl Flight {
    fn choose_ledge(
        &mut self,
        host: &dyn Host,
        player: PlayerRef,
        start: Position,
        settings: &NavigationSettings,
    ) {
        let terrain = WalkTerrain::new(host, self.level, settings, Some(player));
        let mut grid = terrain.grid(start, crate::LOCAL_PLAN_RADIUS + 2, 6);
        grid.sprint_available =
            player.has_enough_food(host) == Some(true) || player.may_fly(host) == Some(true);
        let mut directions = [[1, 0], [-1, 0], [0, 1], [0, -1]];
        let dx = i64::from(self.destination[0]) - i64::from(start.x);
        let dz = i64::from(self.destination[1]) - i64::from(start.z);
        directions.sort_by_key(|&[x, z]| -(i64::from(x) * dx + i64::from(z) * dz));
        let mut ledge = None;
        let route = Planner::from_settings(settings).nearest_route(&grid, start, |feet| {
            if grid.tile(feet) != Tile::Open {
                return false;
            }
            ledge = directions.iter().find_map(|&direction| {
                let [x, z] = direction;
                let outside = feet.offset(x, 0, z)?;
                if grid.tile(outside) != Tile::Air {
                    return None;
                }
                let candidate = Ledge { feet, direction };
                candidate
                    .open(host, self.level, settings)
                    .then_some(candidate)
            });
            ledge.is_some()
        });
        if let Ok(route) = route {
            crate::client_navigation()
                .lock()
                .expect("Sextant navigation state poisoned")
                .follow_route(route);
            self.takeoff.ledge = ledge;
        }
        self.takeoff.scan_delay = 30;
    }

    pub(super) fn approach(
        &mut self,
        client: &mut dyn ClientHost,
        player: PlayerRef,
        pos: [f64; 3],
    ) -> FlightTick {
        let settings = crate::navigation_settings();
        if !settings.elytra_auto_jump || !settings.allow_jump || !equipped(client, player) {
            if self.takeoff.ledge.is_some() {
                crate::stop_navigation_for_scope(None);
            }
            self.takeoff = Takeoff::default();
            return FlightTick::Control;
        }
        let current = block_position(pos);
        let grounded = player.entity().on_ground(client) == Some(true);
        if self.takeoff.last_block == Some(current) {
            self.takeoff.stalled = self.takeoff.stalled.saturating_add(1);
        } else {
            self.takeoff.last_block = Some(current);
            self.takeoff.stalled = 0;
        }
        if self.takeoff.stalled >= 40 && self.takeoff.ledge.is_some() {
            self.takeoff = Takeoff::default();
            crate::stop_navigation_for_scope(None);
        }
        if self.takeoff.ledge.is_none() {
            if self.takeoff.scan_delay > 0 {
                self.takeoff.scan_delay -= 1;
            } else if grounded {
                self.choose_ledge(client, player, current, &settings);
            }
        }
        let Some(ledge) = self.takeoff.ledge else {
            return FlightTick::Control;
        };
        if self.takeoff.jumping && !grounded {
            let [dx, dz] = ledge.direction;
            let progress = (pos[0] - f64::from(ledge.feet.x) - 0.5) * f64::from(dx)
                + (pos[2] - f64::from(ledge.feet.z) - 0.5) * f64::from(dz);
            if progress.abs() > 3.0 || current.y.abs_diff(ledge.feet.y) > 4 {
                self.takeoff = Takeoff::default();
                return FlightTick::Control;
            }
            if progress < 1.25 {
                ledge.steer(client, pos, 1.3);
            } else if player.entity().velocity(client).is_some_and(|v| v[1] <= 0.) {
                client.start_local_player_gliding();
            }
            return FlightTick::Control;
        }
        if current != ledge.feet {
            self.takeoff.jumping = false;
            return FlightTick::Walk(ledge.feet);
        }
        if grounded {
            if !ledge.open(client, self.level, &settings)
                || WalkTerrain::new(client, self.level, &settings, Some(player)).tile(current)
                    != Tile::Open
            {
                self.takeoff = Takeoff::default();
                crate::stop_navigation_for_scope(None);
            } else if ledge.steer(client, pos, 0.22) <= 0.04 {
                let [dx, dz] = ledge.direction.map(f64::from);
                if client
                    .set_local_rotation((-dx).atan2(dz).to_degrees() as f32, 0.)
                    .is_ok()
                {
                    crate::CLIENT_NAVIGATION_JUMP.set(true);
                    self.takeoff.jumping = true;
                }
            }
        }
        FlightTick::Control
    }
}
