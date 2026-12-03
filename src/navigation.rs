use crate::planner::{
    Coordinates, Grid, HighwayLine, PlanError, Planner, Position, Route, Shaft, Tile,
    diagonal_clear, parkour_clear, parkour_span,
};
use crate::settings::NavigationSettings;

pub use crate::planner::{Goal, RouteEta};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavigationState {
    Idle,
    Walking { goal: Goal, remaining: usize },
    Complete { goal: Goal },
    Failed(PlanError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationStep {
    Hold,
    MoveTo(Position),
    Parkour { from: Position, to: Position },
    Break(Position),
    DigDown(Position),
    Bridge { from: Position, to: Position },
    Arrived,
}

/// Steers toward the center of the target block at a bounded speed.
pub fn direct_step(current: [f64; 3], target: Position) -> [f64; 3] {
    let target = [
        target.x as f64 + 0.5,
        target.y as f64,
        target.z as f64 + 0.5,
    ];
    let mut delta = [
        target[0] - current[0],
        target[1] - current[1],
        target[2] - current[2],
    ];
    let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    if length <= 0.05 {
        return [0.0; 3];
    }
    let scale = (0.3 / length).min(1.0);
    for component in &mut delta {
        *component *= scale;
    }
    delta
}

// A landing may remain open while the takeoff headroom or the drop column changes.
fn vertical_passage_clear(from: Position, to: Position, tile: impl Fn(Position) -> Tile) -> bool {
    let clear = |position| matches!(tile(position), Tile::Air | Tile::Bridgeable);
    if from.y < to.y && (from.x != to.x || from.z != to.z) {
        return from.offset(0, 1, 0).is_some_and(clear);
    }
    if to.y < from.y && (from.x == to.x || from.z == to.z) {
        return (to.y + 1..=from.y)
            .map(|y| Position { y, ..to })
            .all(|crossed| crossed == from || clear(crossed));
    }
    true
}

pub struct NavigationEngine {
    planner: Planner,
    goal: Option<Goal>,
    route: Option<Route>,
    cursor: usize,
    search_retry: Option<(Position, u8)>,
    highway_line: Option<HighwayLine>,
}

impl NavigationEngine {
    pub fn new(settings: &NavigationSettings) -> Self {
        Self {
            planner: Planner::from_settings(settings),
            goal: None,
            route: None,
            cursor: 0,
            search_retry: None,
            highway_line: None,
        }
    }

    pub fn set_goal(&mut self, goal: Goal) {
        self.planner.clear_refusals();
        self.goal = Some(goal);
        self.replan();
    }

    pub(crate) fn follow_route(&mut self, route: Route) {
        if let Some(&end) = route.positions.last() {
            self.set_goal(end.into());
            self.route = Some(route);
        }
    }

    /// Applies updated planner settings while preserving the current goal.
    pub fn update_settings(&mut self, settings: &NavigationSettings) {
        self.planner = Planner::from_settings(settings);
        self.replan();
    }

    pub fn stop(&mut self) {
        self.goal = None;
        self.replan();
    }

    pub(crate) fn remaining_path(&self) -> &[Position] {
        self.route
            .as_ref()
            .and_then(|r| r.positions.get(self.cursor..))
            .unwrap_or_default()
    }

    pub(crate) fn progress(&self) -> Option<(usize, RouteEta)> {
        let goal = self.goal?;
        let route = self.route.as_ref()?;
        let remaining = route.positions.len() - self.cursor - 1;
        (remaining > 0).then(|| (remaining, route.eta(self.cursor, goal)))
    }

    pub(crate) fn remaining_actions(&self) -> &[crate::route_actions::Marker] {
        let Some(route) = &self.route else { return &[] };
        let start = route.actions.partition_point(|m| m.movement < self.cursor);
        &route.actions[start..]
    }

    pub fn goal(&self) -> Option<Goal> {
        self.goal
    }

    pub fn replan(&mut self) {
        self.route = None;
        self.cursor = 0;
        self.highway_line = None;
        self.search_retry = None;
    }

    pub(crate) fn refuse_block(&mut self, target: Position) {
        self.planner.refuse(target);
        self.replan();
    }

    pub fn state(&self) -> NavigationState {
        match (self.goal, &self.route) {
            (None, _) => NavigationState::Idle,
            (Some(goal), None) => NavigationState::Walking { goal, remaining: 0 },
            (Some(goal), Some(route)) => NavigationState::Walking {
                goal,
                remaining: route.positions.len().saturating_sub(self.cursor + 1),
            },
        }
    }

    pub fn tick(&mut self, grid: &Grid, current: Position) -> (NavigationState, NavigationStep) {
        self.tick_window(grid, current, None)
    }

    pub(crate) fn tick_window(
        &mut self,
        grid: &Grid,
        current: Position,
        window_radius: Option<u32>,
    ) -> (NavigationState, NavigationStep) {
        self.advance(
            current,
            true,
            |planner, goal, line| planner.search(grid, current, goal, window_radius, line),
            |pos| grid.tile(pos),
            |pos| grid.shafts.get(&pos).copied(),
        )
    }

    // Building a world snapshot is the expensive part of planning. A cached
    // route only samples the landing and any side columns crossed by the step.
    pub(crate) fn advance(
        &mut self,
        current: Position,
        grounded: bool,
        plan: impl FnOnce(&Planner, Goal, &mut Option<HighwayLine>) -> Result<Route, PlanError>,
        tile: impl Fn(Position) -> Tile,
        shaft: impl Fn(Position) -> Option<Shaft>,
    ) -> (NavigationState, NavigationStep) {
        let Some(goal) = self.goal else {
            return (NavigationState::Idle, NavigationStep::Hold);
        };
        // Crossing the landing cell in midair does not finish the movement.
        if !grounded && let Some(route) = &self.route {
            let from = route.positions[self.cursor];
            if let Some(&to) = route.positions.get(self.cursor + 1)
                && current != from
                && parkour_span(from, to).is_some()
                && (from.x.min(to.x)..=from.x.max(to.x)).contains(&current.x)
                && (from.z.min(to.z)..=from.z.max(to.z)).contains(&current.z)
                && (from.y..=from.y.saturating_add(2)).contains(&current.y)
            {
                return (self.state(), NavigationStep::Parkour { from, to });
            }
            if let Some(descent) = route.shafts.get(&from)
                && current.x == from.x
                && current.z == from.z
                && (descent.landing.y..=from.y).contains(&current.y)
            {
                return (self.state(), NavigationStep::Hold);
            }
            if let Some(&to) = route.positions.get(self.cursor + 1)
                && from.offset(0, 1, 0) == Some(to)
                && route.bridges.contains(&to)
                && current.x == from.x
                && current.z == from.z
                && current.y >= from.y
            {
                let step = if tile(to) == Tile::Bridgeable && tile(from) == Tile::Open {
                    NavigationStep::Bridge { from, to }
                } else {
                    NavigationStep::Hold
                };
                return (self.state(), step);
            }
        }
        if goal.contains(current)
            && (matches!(goal, Goal::Toward(Coordinates::Position(_)))
                || matches!(tile(current), Tile::Open | Tile::LowStep))
        {
            self.goal = None;
            self.route = None;
            return (NavigationState::Complete { goal }, NavigationStep::Arrived);
        }

        if self.route.is_none() {
            if let Some((blocked_at, ticks)) = self.search_retry.as_mut()
                && *blocked_at == current
                && *ticks > 0
            {
                *ticks -= 1;
                return (self.state(), NavigationStep::Hold);
            }
            self.search_retry = None;
            match plan(&self.planner, goal, &mut self.highway_line) {
                Ok(route) => {
                    self.cursor = 0;
                    self.route = Some(route);
                }
                Err(_)
                    if matches!(
                        goal,
                        Goal::Away { .. } | Goal::Toward(Coordinates::Axis { .. })
                    ) || self.planner.has_refusals() =>
                {
                    // Retry after one second of player ticks at a dead end. Moving
                    // or explicitly replanning makes newly reachable terrain usable immediately.
                    self.search_retry = Some((current, 19));
                    return (self.state(), NavigationStep::Hold);
                }
                Err(error) => {
                    self.goal = None;
                    return (NavigationState::Failed(error), NavigationStep::Hold);
                }
            }
        }

        let route = self.route.as_ref().expect("route was just created");
        if let Some(index) = route
            .positions
            .iter()
            .position(|&position| position == current)
        {
            self.cursor = index;
        } else {
            let takeoff = route.positions[self.cursor];
            let in_flight = route
                .positions
                .get(self.cursor + 1)
                .is_some_and(|&landing| {
                    // A jump (including sprint jumping on level terrain) can put the
                    // player's feet above the route until the next landing.
                    (takeoff.x.min(landing.x)..=takeoff.x.max(landing.x)).contains(&current.x)
                        && (takeoff.z.min(landing.z)..=takeoff.z.max(landing.z))
                            .contains(&current.z)
                        && (takeoff.y.min(landing.y)..=takeoff.y.saturating_add(1))
                            .contains(&current.y)
                });
            if !in_flight {
                self.replan();
                return (self.state(), NavigationStep::Hold);
            }
        }
        let next = route.positions.get(self.cursor + 1).copied();
        let from = route.positions[self.cursor];
        let landing = next.map(|to| (to, tile(to)));
        if landing
            .is_some_and(|(to, end)| !crate::planner::low_step_access(from, to, || tile(from), end))
        {
            self.replan();
            return (self.state(), NavigationStep::Hold);
        }
        if let Some(to) = next
            && !route.shafts.contains_key(&from)
            && !vertical_passage_clear(from, to, &tile)
        {
            self.replan();
            return (self.state(), NavigationStep::Hold);
        }
        if let Some(to) = next
            && parkour_span(from, to).is_some()
        {
            if tile(from) == Tile::Open && parkour_clear(from, to, &tile) {
                return (self.state(), NavigationStep::Parkour { from, to });
            }
            self.replan();
            return (self.state(), NavigationStep::Hold);
        }
        if let Some(planned) = route.shafts.get(&from) {
            if current == from
                && grounded
                && tile(from) == Tile::Open
                && shaft(from).is_some_and(|live| {
                    live.landing == planned.landing && live.cost <= planned.cost
                })
            {
                return (self.state(), NavigationStep::DigDown(from));
            }
            // After the support breaks, gravity carries the player to the landing.
            if !matches!(tile(from), Tile::Air | Tile::Bridgeable)
                || tile(planned.landing) != Tile::Open
            {
                self.replan();
            }
            return (self.state(), NavigationStep::Hold);
        }
        match landing {
            Some((next, Tile::Open | Tile::LowStep))
                if diagonal_clear(route.positions[self.cursor], next, &tile) =>
            {
                (self.state(), NavigationStep::MoveTo(next))
            }
            Some((next, Tile::Bridgeable))
                if current == route.positions[self.cursor]
                    && route.bridges.contains(&next)
                    && tile(current) == Tile::Open =>
            {
                (
                    self.state(),
                    NavigationStep::Bridge {
                        from: current,
                        to: next,
                    },
                )
            }
            Some((next, Tile::Excavate { head_first, cost }))
                if route
                    .excavation_costs
                    .get(&next)
                    .is_some_and(|planned| cost <= *planned) =>
            {
                let target = Position {
                    y: next.y.saturating_add(i32::from(head_first)),
                    ..next
                };
                (self.state(), NavigationStep::Break(target))
            }
            _ => {
                self.route = None;
                (
                    NavigationState::Walking { goal, remaining: 0 },
                    NavigationStep::Hold,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> (Grid, Position, Position) {
        let start = Position { x: 0, y: 0, z: 0 };
        let goal = Position { x: 2, y: 0, z: 0 };
        let mut grid = Grid::new();
        for x in 0..=2 {
            grid.set(Position { x, y: 0, z: 0 }, Tile::Open);
        }
        (grid, start, goal)
    }

    #[test]
    fn eta_counts_planned_work_and_the_distance_beyond_the_segment() {
        let (mut grid, start, end) = line();
        let middle = Position { x: 1, ..start };
        grid.set(
            middle,
            Tile::Excavate {
                head_first: false,
                cost: 3_000,
            },
        );
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        let distant = Position { x: 8, ..end };
        engine.set_goal(distant.into());
        assert_eq!(engine.progress(), None);
        engine.tick_window(&grid, start, Some(2));
        // Two blocks of walking plus ten ticks of digging. Six more blocks lie beyond the window.
        assert_eq!(
            engine.progress(),
            Some((
                2,
                RouteEta {
                    segment_ticks: 17,
                    goal_ticks: Some(37)
                }
            ))
        );
        grid.set(middle, Tile::Open);
        engine.tick_window(&grid, middle, Some(2));
        assert_eq!(
            engine.progress(),
            Some((
                1,
                RouteEta {
                    segment_ticks: 4,
                    goal_ticks: Some(24)
                }
            ))
        );
        engine.set_goal(Goal::from(end));
        engine.tick(&grid, middle);
        assert_eq!(
            engine.progress(),
            Some((
                1,
                RouteEta {
                    segment_ticks: 4,
                    goal_ticks: Some(4)
                }
            ))
        );
        engine.set_goal(Goal::from(start).inverted());
        engine.tick_window(&grid, start, Some(2));
        assert_eq!(
            engine.progress(),
            Some((
                2,
                RouteEta {
                    segment_ticks: 7,
                    goal_ticks: None
                }
            ))
        );
        engine.stop();
        assert_eq!(engine.progress(), None);
    }

    #[test]
    fn parkour_rechecks_clearance_before_takeoff_and_finishes_on_landing() {
        let at = |x, y| Position { x, y, z: 0 };
        let from = at(0, 0);
        let to = at(4, 0);
        let mut grid = Grid::new();
        for x in 0..=4 {
            for y in 0..=2 {
                grid.set(at(x, y), Tile::Air);
            }
        }
        grid.set(from, Tile::Open);
        grid.set(to, Tile::Open);
        let mut engine = NavigationEngine::new(&NavigationSettings {
            allow_parkour: true,
            ..Default::default()
        });
        engine.set_goal(to.into());
        let jumping = NavigationStep::Parkour { from, to };
        assert_eq!(engine.tick(&grid, from).1, jumping);
        grid.set(at(3, 2), Tile::Blocked);
        assert_eq!(engine.tick(&grid, from).1, NavigationStep::Hold);
        grid.set(at(3, 2), Tile::Air);
        assert_eq!(engine.tick(&grid, from).1, jumping);
        assert_eq!(
            engine
                .advance(
                    to,
                    false,
                    |_, _, _| panic!("jump still in flight"),
                    |pos| grid.tile(pos),
                    |_| None
                )
                .1,
            jumping
        );
        assert_eq!(engine.tick(&grid, to).1, NavigationStep::Arrived);
    }

    #[test]
    fn shaft_rechecks_support_and_lands_before_the_next_excavation() {
        let at = |y| Position { x: 0, y, z: 0 };
        let mut grid = Grid::new();
        grid.set(at(0), Tile::Open);
        let first = Shaft {
            landing: at(-1),
            cost: 1000,
        };
        let second = Shaft {
            landing: at(-4),
            cost: 1200,
        };
        grid.shafts.extend([(at(0), first), (at(-1), second)]);
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(at(-4).into());
        assert_eq!(engine.tick(&grid, at(0)).1, NavigationStep::DigDown(at(0)));
        grid.shafts.remove(&at(0));
        assert_eq!(engine.tick(&grid, at(0)).1, NavigationStep::Hold);

        grid.shafts.insert(at(0), first);
        assert_eq!(engine.tick(&grid, at(0)).1, NavigationStep::DigDown(at(0)));
        grid.shafts.remove(&at(0));
        grid.set(at(0), Tile::Air);
        grid.set(at(-1), Tile::Open);
        let airborne = |engine: &mut NavigationEngine, pos, grid: &Grid| {
            engine
                .advance(
                    pos,
                    false,
                    |_, _, _| panic!("expected a cached shaft"),
                    |p| grid.tile(p),
                    |p| grid.shafts.get(&p).copied(),
                )
                .1
        };
        assert_eq!(airborne(&mut engine, at(-1), &grid), NavigationStep::Hold);
        assert_eq!(
            engine.tick(&grid, at(-1)).1,
            NavigationStep::DigDown(at(-1))
        );
        grid.set(at(-4), Tile::Open);
        assert_eq!(airborne(&mut engine, at(-4), &grid), NavigationStep::Hold);
        assert_eq!(engine.tick(&grid, at(-4)).1, NavigationStep::Arrived);
    }

    #[test]
    fn a_pillar_finishes_only_after_landing_on_placed_support() {
        let start = Position { x: 1, y: 5, z: 2 };
        let top = Position { y: 6, ..start };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(top, Tile::Bridgeable);
        grid.placement_budget = 1;
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(top.into());
        let placing = NavigationStep::Bridge {
            from: start,
            to: top,
        };
        assert_eq!(engine.tick(&grid, start).1, placing);
        let airborne = |engine: &mut NavigationEngine, grid: &Grid| {
            engine
                .advance(
                    top,
                    false,
                    |_, _, _| panic!("jump should retain its route"),
                    |position| grid.tile(position),
                    |pos| grid.shafts.get(&pos).copied(),
                )
                .1
        };
        assert_eq!(airborne(&mut engine, &grid), placing);
        grid.set(start, Tile::Blocked);
        grid.set(top, Tile::Open);
        assert_eq!(airborne(&mut engine, &grid), NavigationStep::Hold);
        assert_eq!(engine.tick(&grid, top).1, NavigationStep::Arrived);
    }

    #[test]
    fn waits_for_each_bridge_support_before_walking_on_it() {
        let start = Position { x: 0, y: 72, z: 0 };
        let goal = Position { x: 4, ..start };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(goal, Tile::Open);
        for x in 1..4 {
            grid.set(Position { x, ..start }, Tile::Bridgeable);
        }
        let settings = NavigationSettings::default();
        grid.placement_budget = 2;
        assert!(
            Planner::from_settings(&settings)
                .plan(&grid, start, goal)
                .is_err()
        );
        grid.placement_budget = 3;
        let mut engine = NavigationEngine::new(&settings);
        engine.set_goal(goal.into());
        let mut current = start;
        for x in 1..4 {
            let next = Position { x, ..start };
            assert_eq!(
                engine.tick(&grid, current).1,
                NavigationStep::Bridge {
                    from: current,
                    to: next
                }
            );
            grid.set(next, Tile::Open);
            grid.placement_budget -= 1;
            assert_eq!(engine.tick(&grid, current).1, NavigationStep::MoveTo(next));
            current = next;
        }
        assert_eq!(engine.tick(&grid, current).1, NavigationStep::MoveTo(goal));
    }

    #[test]
    fn excavates_only_the_planned_passage_and_waits_for_clearance() {
        let (mut grid, start, goal) = line();
        let feet = Position { x: 1, ..start };
        let head = Position { y: 1, ..feet };
        grid.set(
            feet,
            Tile::Excavate {
                head_first: true,
                cost: 8000,
            },
        );
        let mut settings = NavigationSettings {
            allow_break: false,
            ..Default::default()
        };
        let mut engine = NavigationEngine::new(&settings);
        engine.set_goal(goal.into());
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::Hold);

        settings.allow_break = true;
        engine.update_settings(&settings);
        engine.set_goal(goal.into());
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::Break(head));
        grid.set(
            feet,
            Tile::Excavate {
                head_first: false,
                cost: 4000,
            },
        );
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::Break(feet));
        engine.refuse_block(feet);
        for _ in 0..24 {
            assert_eq!(engine.tick(&grid, start).1, NavigationStep::Hold);
            assert_eq!(engine.goal(), Some(goal.into()));
        }
        grid.set(feet, Tile::Open);
        assert!((0..=20).any(|_| engine.tick(&grid, start).1 == NavigationStep::MoveTo(feet)));
    }

    #[test]
    fn prefers_open_detour_and_replans_before_breaking_a_new_obstruction() {
        let (mut grid, start, goal) = line();
        let middle = Position { x: 1, ..start };
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(middle));
        for x in 0..=2 {
            grid.set(Position { x, z: 1, ..start }, Tile::Open);
        }
        grid.set(
            middle,
            Tile::Excavate {
                head_first: false,
                cost: 12000,
            },
        );
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::Hold);
        assert_eq!(
            engine.tick(&grid, start).1,
            NavigationStep::MoveTo(Position { z: 1, ..start })
        );
    }

    #[test]
    fn axis_follows_an_accessible_diagonal_across_successive_windows() {
        // The z-axis is initially only four blocks away but has no floor.
        // Going east first increases distance to the nearest line. Turning back
        // at the next window would keep the player from reaching the diagonal.
        for z in [-31, 31] {
            let mut engine = NavigationEngine::new(&NavigationSettings::default());
            let mut pos = Position { x: 4, y: 90, z };
            engine.set_goal(Coordinates::Axis { axis_height: 90 }.into());
            for _ in 0..40 {
                let mut window = Grid::new();
                for x in (pos.x - 8).max(4)..=(pos.x + 8).min(31) {
                    window.set(Position { x, ..pos }, Tile::Open);
                }
                match engine.tick_window(&window, pos, Some(8)).1 {
                    NavigationStep::MoveTo(next) => pos = next,
                    NavigationStep::Hold => continue,
                    NavigationStep::Bridge { .. }
                    | NavigationStep::Break(_)
                    | NavigationStep::Parkour { .. }
                    | NavigationStep::DigDown(_) => {
                        panic!("empty highway needs no excavation")
                    }
                    NavigationStep::Arrived => break,
                }
            }
            assert_eq!(pos, Position { x: 31, y: 90, z });
            assert_eq!(engine.goal(), None);
        }
    }

    #[test]
    fn escape_from_a_height_follows_terrain_and_retries_at_a_dead_end() {
        let start = Position { x: 0, y: 64, z: 0 };
        let ledge = Position { x: 1, y: 65, z: 0 };
        let higher = Position { x: 2, y: 66, z: 0 };
        let toward = Goal::from(Coordinates::Height { y: 64 });
        let away = toward.inverted();
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(away);
        let mut grid = Grid::new();
        for x in -6..=0 {
            grid.set(Position { x, ..start }, Tile::Open);
        }
        grid.set(Position { y: 65, ..start }, Tile::Air);
        grid.set(ledge, Tile::Open);
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(ledge));
        assert_eq!(engine.tick(&grid, ledge).1, NavigationStep::Hold);
        assert_eq!(engine.tick(&grid, ledge).1, NavigationStep::Hold);
        assert_eq!(engine.goal(), Some(away));
        grid.set(Position { y: 66, ..ledge }, Tile::Air);
        grid.set(higher, Tile::Open);
        assert!((0..=20).any(|_| engine.tick(&grid, ledge).1 == NavigationStep::MoveTo(higher)));
        engine.set_goal(away.inverted());
        assert_eq!(engine.goal(), Some(toward));
        assert_eq!(engine.tick(&grid, ledge).1, NavigationStep::MoveTo(start));
    }

    #[test]
    fn column_and_height_goals_accept_reachable_landings_on_unspecified_axes() {
        let start = Position { x: 0, y: 64, z: 0 };
        let takeoff = Position { x: 1, ..start };
        let landing = Position { x: 2, y: 65, z: 0 };
        let mut grid = Grid::new();
        for position in [start, takeoff, landing] {
            grid.set(position, Tile::Open);
        }
        let airborne = Position { y: 65, ..takeoff };
        grid.set(airborne, Tile::Air);
        for goal in [
            Coordinates::Column { x: 2, z: 0 },
            Coordinates::Height { y: 65 },
        ] {
            let mut engine = NavigationEngine::new(&NavigationSettings::default());
            engine.set_goal(goal.into());
            for (current, next) in [(start, takeoff), (takeoff, landing), (airborne, landing)] {
                assert_eq!(engine.tick(&grid, current).1, NavigationStep::MoveTo(next));
            }
            assert_eq!(engine.tick(&grid, landing).1, NavigationStep::Arrived);
        }
    }

    #[test]
    fn distant_route_detours_then_continues_into_newly_observed_ground() {
        let start = Position { x: 0, y: 64, z: 0 };
        let goal = Position { x: 4, ..start };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        for x in 0..=2 {
            grid.set(Position { x, z: 1, ..start }, Tile::Open);
        }
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        let mut pos = start;
        for x in 0..=2 {
            let next = Position { x, z: 1, ..start };
            assert_eq!(
                engine.tick_window(&grid, pos, Some(2)).1,
                NavigationStep::MoveTo(next)
            );
            pos = next;
        }
        assert_eq!(
            engine.tick_window(&grid, pos, Some(2)).1,
            NavigationStep::Hold
        );
        assert_eq!(engine.goal(), Some(goal.into()));
        for x in 2..=4 {
            grid.set(Position { x, ..start }, Tile::Open);
        }
        for x in 2..=4 {
            let next = Position { x, ..start };
            assert_eq!(engine.tick(&grid, pos).1, NavigationStep::MoveTo(next));
            pos = next;
        }
        assert_eq!(engine.tick(&grid, pos).1, NavigationStep::Arrived);
    }

    #[test]
    fn crossing_a_diagonal_bridge_requires_both_side_columns_to_stay_clear() {
        let start = Position { x: 0, y: 64, z: 0 };
        let goal = Position {
            x: 1,
            z: 1,
            ..start
        };
        let sides = [Position { x: 1, ..start }, Position { z: 1, ..start }];
        for blocked_side in sides {
            let mut grid = Grid::new();
            grid.set(start, Tile::Open);
            grid.set(goal, Tile::Open);
            for side in sides {
                grid.set(side, Tile::Air);
            }
            let mut engine = NavigationEngine::new(&NavigationSettings::default());
            engine.set_goal(goal.into());
            assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(goal));
            grid.set(blocked_side, Tile::Blocked);
            assert_eq!(engine.tick(&grid, start).1, NavigationStep::Hold);
            let other = if blocked_side == sides[0] {
                sides[1]
            } else {
                sides[0]
            };
            grid.set(other, Tile::Open);
            assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(other));
            assert_eq!(engine.tick(&grid, other).1, NavigationStep::MoveTo(goal));
        }
    }

    #[test]
    fn raised_diagonals_recheck_both_flanks_and_lower_endpoint_headroom() {
        let low = Position { x: 3, y: 15, z: 4 };
        let high = Position { x: 4, y: 16, z: 5 };
        let clearance = [
            Position { y: high.y, ..low },
            Position { z: low.z, ..high },
            Position { x: low.x, ..high },
        ];
        let settings = NavigationSettings {
            allow_diagonal_ascend: true,
            allow_diagonal_descend: true,
            ..Default::default()
        };
        for (from, to) in [(low, high), (high, low)] {
            for obstruction in clearance {
                let mut grid = Grid::new();
                grid.set(low, Tile::Open);
                grid.set(high, Tile::Open);
                for cell in clearance {
                    grid.set(cell, Tile::Air);
                }
                let mut engine = NavigationEngine::new(&settings);
                engine.set_goal(to.into());
                assert_eq!(engine.tick(&grid, from).1, NavigationStep::MoveTo(to));
                grid.set(obstruction, Tile::Blocked);
                assert_eq!(engine.tick(&grid, from).1, NavigationStep::Hold);
                assert_eq!(
                    Planner::from_settings(&settings).plan(&grid, from, to),
                    Err(PlanError::Unreachable)
                );
            }
        }
    }

    #[test]
    fn a_new_obstruction_invalidates_the_cached_step() {
        let (mut grid, start, goal) = line();
        let next = Position { x: 1, ..start };
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(next));

        grid.set(next, Tile::Blocked);
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::Hold);
        for x in 0..=2 {
            grid.set(Position { x, z: 1, ..start }, Tile::Open);
        }
        assert_eq!(
            engine.tick(&grid, start).1,
            NavigationStep::MoveTo(Position { z: 1, ..start })
        );
    }

    #[test]
    fn a_changed_drop_column_invalidates_a_still_open_landing() {
        let start = Position { x: 0, y: 3, z: 0 };
        let landing = Position { x: 1, y: 0, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(landing, Tile::Open);
        for y in 1..=3 {
            grid.set(Position { y, ..landing }, Tile::Air);
        }
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(landing.into());
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(landing));
        grid.set(Position { y: 2, ..landing }, Tile::Blocked);
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::Hold);
        assert!(engine.remaining_path().is_empty());
    }

    #[test]
    fn keeps_steering_during_a_drop_and_replans_if_pushed_sideways() {
        let start = Position { x: 0, y: 2, z: 0 };
        let goal = Position { x: 1, y: 0, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(goal, Tile::Open);
        for y in 1..=2 {
            grid.set(Position { y, ..goal }, Tile::Air);
        }
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        for position in [start, Position { y: 2, ..goal }, Position { y: 1, ..goal }] {
            assert_eq!(engine.tick(&grid, position).1, NavigationStep::MoveTo(goal));
        }
        assert_eq!(
            engine.tick(&grid, Position { z: 1, ..goal }).1,
            NavigationStep::Hold
        );
        assert_eq!(engine.tick(&grid, start).1, NavigationStep::MoveTo(goal));
    }

    #[test]
    fn advances_one_route_step_per_tick() {
        let (grid, start, goal) = line();
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        assert_eq!(
            engine.tick(&grid, start).1,
            NavigationStep::MoveTo(Position { x: 1, y: 0, z: 0 })
        );
        assert_eq!(
            engine.state(),
            NavigationState::Walking {
                goal: goal.into(),
                remaining: 2
            }
        );
        assert_eq!(
            engine.tick(&grid, Position { x: 1, y: 0, z: 0 }).1,
            NavigationStep::MoveTo(goal)
        );
        assert_eq!(engine.tick(&grid, goal).1, NavigationStep::Arrived);
        assert_eq!(engine.state(), NavigationState::Idle);
    }

    #[test]
    fn stop_discards_a_pending_route() {
        let (_grid, _start, goal) = line();
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        engine.stop();
        assert_eq!(engine.state(), NavigationState::Idle);
    }

    #[test]
    fn replan_preserves_the_active_goal() {
        let (_grid, _start, goal) = line();
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(goal.into());
        engine.replan();
        assert_eq!(
            engine.state(),
            NavigationState::Walking {
                goal: goal.into(),
                remaining: 0
            }
        );
    }

    #[test]
    fn settings_update_rebuilds_the_planner_without_dropping_the_goal() {
        let (grid, start, goal) = line();
        let mut constrained = NavigationSettings::default();
        constrained.max_search_nodes = 1;
        let mut engine = NavigationEngine::new(&constrained);
        engine.set_goal(goal.into());
        engine.update_settings(&NavigationSettings::default());
        assert_eq!(
            engine.tick(&grid, start).1,
            NavigationStep::MoveTo(Position { x: 1, y: 0, z: 0 })
        );
    }

    #[test]
    fn direct_step_is_bounded_and_targets_block_centres() {
        let delta = direct_step([0.5, 64.0, 0.5], Position { x: 3, y: 64, z: 0 });
        assert!(delta[0] > 0.0 && delta[0] <= 0.3);
        assert_eq!(
            direct_step([3.5, 64.0, 0.5], Position { x: 3, y: 64, z: 0 }),
            [0.0; 3]
        );
    }
}
