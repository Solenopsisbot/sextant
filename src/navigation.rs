use crate::planner::{Grid, PlanError, Planner, Position, Route};
use crate::settings::NavigationSettings;

pub use crate::planner::Goal;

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

pub struct NavigationEngine {
    planner: Planner,
    goal: Option<Goal>,
    route: Option<Route>,
    cursor: usize,
}

impl NavigationEngine {
    pub fn new(settings: &NavigationSettings) -> Self {
        Self {
            planner: Planner::from_settings(settings),
            goal: None,
            route: None,
            cursor: 0,
        }
    }

    pub fn set_goal(&mut self, goal: Goal) {
        self.goal = Some(goal);
        self.route = None;
        self.cursor = 0;
    }

    /// Applies updated planner settings while preserving the current goal.
    pub fn update_settings(&mut self, settings: &NavigationSettings) {
        self.planner = Planner::from_settings(settings);
        self.route = None;
        self.cursor = 0;
    }

    pub fn stop(&mut self) {
        self.goal = None;
        self.route = None;
        self.cursor = 0;
    }

    pub fn goal(&self) -> Option<Goal> {
        self.goal
    }

    pub fn replan(&mut self) {
        self.route = None;
        self.cursor = 0;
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
        self.tick_window(grid, current, false)
    }

    pub(crate) fn tick_window(
        &mut self,
        grid: &Grid,
        current: Position,
        partial: bool,
    ) -> (NavigationState, NavigationStep) {
        self.advance(
            current,
            |planner, goal| planner.search(grid, current, goal, partial),
            |next| grid.is_open(next),
        )
    }

    // Building a world snapshot is the expensive part of planning. A cached
    // route needs only a fresh check of the next tile.
    pub(crate) fn advance(
        &mut self,
        current: Position,
        plan: impl FnOnce(&Planner, Goal) -> Result<Route, PlanError>,
        is_open: impl Fn(Position) -> bool,
    ) -> (NavigationState, NavigationStep) {
        let Some(goal) = self.goal else {
            return (NavigationState::Idle, NavigationStep::Hold);
        };
        if current == goal.project(current)
            && (matches!(goal, Goal::Position(_)) || is_open(current))
        {
            self.goal = None;
            self.route = None;
            return (NavigationState::Complete { goal }, NavigationStep::Arrived);
        }

        if self.route.is_none() {
            match plan(&self.planner, goal) {
                Ok(route) => {
                    self.cursor = 0;
                    self.route = Some(route);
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
        match next {
            Some(next) if is_open(next) => (self.state(), NavigationStep::MoveTo(next)),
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
    use crate::planner::Tile;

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
        for goal in [Goal::Column { x: 2, z: 0 }, Goal::Height { y: 65 }] {
            let mut engine = NavigationEngine::new(&NavigationSettings::default());
            engine.set_goal(goal);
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
        engine.set_goal(Goal::Position(goal));
        let mut pos = start;
        for x in 0..=2 {
            let next = Position { x, z: 1, ..start };
            assert_eq!(
                engine.tick_window(&grid, pos, true).1,
                NavigationStep::MoveTo(next)
            );
            pos = next;
        }
        assert_eq!(engine.tick_window(&grid, pos, true).1, NavigationStep::Hold);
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
    fn a_new_obstruction_invalidates_the_cached_step() {
        let (mut grid, start, goal) = line();
        let next = Position { x: 1, ..start };
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(Goal::Position(goal));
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
        engine.set_goal(Goal::Position(goal));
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
        engine.set_goal(Goal::Position(goal));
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
        engine.set_goal(Goal::Position(goal));
        engine.stop();
        assert_eq!(engine.state(), NavigationState::Idle);
    }

    #[test]
    fn replan_preserves_the_active_goal() {
        let (_grid, _start, goal) = line();
        let mut engine = NavigationEngine::new(&NavigationSettings::default());
        engine.set_goal(Goal::Position(goal));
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
        engine.set_goal(Goal::Position(goal));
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
