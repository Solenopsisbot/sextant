use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::settings::NavigationSettings;

#[derive(Clone, Copy, Debug, Deserialize, Hash, Ord, PartialEq, Eq, PartialOrd, Serialize)]
pub struct Position {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Position {
    fn manhattan(self, other: Self) -> u64 {
        u64::from(self.x.abs_diff(other.x))
            + u64::from(self.y.abs_diff(other.y))
            + u64::from(self.z.abs_diff(other.z))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Open,
    Air,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grid {
    tiles: HashMap<Position, Tile>,
}

impl Grid {
    pub fn new() -> Self {
        Self {
            tiles: HashMap::new(),
        }
    }

    pub fn set(&mut self, position: Position, tile: Tile) {
        self.tiles.insert(position, tile);
    }

    pub(crate) fn is_open(&self, position: Position) -> bool {
        self.tiles.get(&position).copied().unwrap_or(Tile::Blocked) == Tile::Open
    }

    fn is_air(&self, position: Position) -> bool {
        self.tiles.get(&position).copied().unwrap_or(Tile::Blocked) == Tile::Air
    }

    fn fall_target(&self, position: Position, max_fall_height: u32) -> Option<Position> {
        if max_fall_height < 2 {
            return None;
        }
        let max_fall_height = max_fall_height.min(i32::MAX as u32) as i32;
        for distance in 2..=max_fall_height {
            let intermediate = Position {
                y: position.y.saturating_sub(distance - 1),
                ..position
            };
            if !self.is_air(intermediate) {
                return None;
            }
            let landing = Position {
                y: position.y.saturating_sub(distance),
                ..position
            };
            if self.is_open(landing) {
                return Some(landing);
            }
        }
        None
    }
}

impl Default for Grid {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub positions: Vec<Position>,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum PlanError {
    #[error("the start or goal is blocked")]
    BlockedEndpoint,
    #[error("the goal is unreachable")]
    Unreachable,
    #[error("the planner reached its search budget")]
    SearchBudgetExceeded,
}

pub struct Planner {
    max_nodes: usize,
    allow_jump: bool,
    assume_step: bool,
    allow_parkour: bool,
    allow_parkour_ascend: bool,
    allow_downward: bool,
    allow_diagonal_ascend: bool,
    allow_diagonal_descend: bool,
    max_fall_height: u32,
}

impl Planner {
    pub fn new(max_nodes: usize) -> Self {
        Self {
            max_nodes,
            allow_jump: true,
            assume_step: false,
            allow_parkour: false,
            allow_parkour_ascend: true,
            allow_downward: true,
            allow_diagonal_ascend: false,
            allow_diagonal_descend: false,
            max_fall_height: u32::MAX,
        }
    }

    pub fn from_settings(settings: &NavigationSettings) -> Self {
        Self {
            max_nodes: settings.max_search_nodes,
            allow_jump: settings.allow_jump,
            assume_step: settings.assume_step,
            allow_parkour: settings.allow_parkour,
            allow_parkour_ascend: settings.allow_parkour_ascend,
            allow_downward: settings.allow_downward,
            allow_diagonal_ascend: settings.allow_diagonal_ascend,
            allow_diagonal_descend: settings.allow_diagonal_descend,
            max_fall_height: settings.max_fall_height,
        }
    }

    pub fn plan(&self, grid: &Grid, start: Position, goal: Position) -> Result<Route, PlanError> {
        self.search(grid, start, goal, false)
    }

    /// Search the loaded window for a route that gets closer to a distant goal.
    /// Ties prefer fewer moves and then stable block order.
    pub(crate) fn search(
        &self,
        grid: &Grid,
        start: Position,
        goal: Position,
        partial: bool,
    ) -> Result<Route, PlanError> {
        if !grid.is_open(start) || (!partial && !grid.is_open(goal)) {
            return Err(PlanError::BlockedEndpoint);
        }

        let mut frontier = BinaryHeap::new();
        let mut came_from = HashMap::new();
        let mut cost = HashMap::from([(start, 0_u32)]);
        frontier.push(Node {
            position: start,
            priority: start.manhattan(goal),
        });

        let mut best = (start.manhattan(goal), 0, start);
        let mut error = PlanError::Unreachable;
        while let Some(Node { position, .. }) = frontier.pop() {
            if position == goal {
                return Ok(Route {
                    positions: reconstruct(&came_from, start, goal),
                });
            }
            if partial {
                best = best.min((position.manhattan(goal), cost[&position], position));
            }
            if cost.len() >= self.max_nodes {
                error = PlanError::SearchBudgetExceeded;
                break;
            }

            let mut consider = |next: Position| {
                if !grid.is_open(next) {
                    return;
                }
                let horizontal_distance = position.x.abs_diff(next.x) + position.z.abs_diff(next.z);
                if next.y > position.y
                    && !self.allow_jump
                    && !(self.assume_step && horizontal_distance <= 1)
                {
                    return;
                }
                if next.y < position.y && !self.allow_downward {
                    return;
                }
                if position.y > next.y && position.y.abs_diff(next.y) > self.max_fall_height {
                    return;
                }
                let next_cost = cost[&position] + 1;
                if next_cost < cost.get(&next).copied().unwrap_or(u32::MAX) {
                    cost.insert(next, next_cost);
                    came_from.insert(next, position);
                    frontier.push(Node {
                        position: next,
                        priority: u64::from(next_cost) + next.manhattan(goal),
                    });
                }
            };

            for next in neighbors(
                position,
                self.assume_step,
                self.allow_diagonal_ascend,
                self.allow_diagonal_descend,
                self.allow_parkour && self.allow_jump,
                self.allow_parkour_ascend,
            )
            .into_iter()
            .flatten()
            {
                consider(next);
            }
            if self.allow_downward {
                if let Some(next) = grid.fall_target(position, self.max_fall_height) {
                    consider(next);
                }
            }
        }

        if partial && best.2 != start {
            Ok(Route {
                positions: reconstruct(&came_from, start, best.2),
            })
        } else {
            Err(error)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Node {
    position: Position,
    priority: u64,
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.position.cmp(&self.position))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn neighbors(
    position: Position,
    allow_step: bool,
    allow_diagonal_ascend: bool,
    allow_diagonal_descend: bool,
    allow_parkour: bool,
    allow_parkour_ascend: bool,
) -> [Option<Position>; 26] {
    let mut neighbors = [
        Some(Position {
            x: position.x + 1,
            ..position
        }),
        Some(Position {
            x: position.x - 1,
            ..position
        }),
        Some(Position {
            y: position.y + 1,
            ..position
        }),
        Some(Position {
            y: position.y - 1,
            ..position
        }),
        Some(Position {
            z: position.z + 1,
            ..position
        }),
        Some(Position {
            z: position.z - 1,
            ..position
        }),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    ];
    let mut index = 6;
    if allow_step {
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            neighbors[index] = Some(Position {
                x: position.x + x,
                y: position.y + 1,
                z: position.z + z,
            });
            index += 1;
        }
    }
    if allow_diagonal_ascend {
        for (x, z) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            neighbors[index] = Some(Position {
                x: position.x + x,
                y: position.y + 1,
                z: position.z + z,
            });
            index += 1;
        }
    }
    if allow_diagonal_descend {
        for (x, z) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            neighbors[index] = Some(Position {
                x: position.x + x,
                y: position.y - 1,
                z: position.z + z,
            });
            index += 1;
        }
    }
    if allow_parkour {
        for (x, z) in [(2, 0), (-2, 0), (0, 2), (0, -2)] {
            neighbors[index] = Some(Position {
                x: position.x + x,
                y: position.y,
                z: position.z + z,
            });
            index += 1;
        }
        if allow_parkour_ascend {
            for (x, z) in [(2, 0), (-2, 0), (0, 2), (0, -2)] {
                neighbors[index] = Some(Position {
                    x: position.x + x,
                    y: position.y + 1,
                    z: position.z + z,
                });
                index += 1;
            }
        }
    }
    neighbors
}

fn reconstruct(
    came_from: &HashMap<Position, Position>,
    start: Position,
    goal: Position,
) -> Vec<Position> {
    let mut path = vec![goal];
    let mut current = goal;
    while current != start {
        current = came_from[&current];
        path.push(current);
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_line() -> (Grid, Position, Position) {
        let start = Position { x: 0, y: 0, z: 0 };
        let goal = Position { x: 2, y: 0, z: 0 };
        let mut grid = Grid::new();
        for x in 0..=2 {
            grid.set(Position { x, y: 0, z: 0 }, Tile::Open);
        }
        (grid, start, goal)
    }

    #[test]
    fn finds_a_shortest_route() {
        let (grid, start, goal) = open_line();
        let route = Planner::new(32).plan(&grid, start, goal).unwrap();
        assert_eq!(
            route.positions,
            vec![start, Position { x: 1, y: 0, z: 0 }, goal]
        );
    }

    #[test]
    fn refuses_a_blocked_endpoint() {
        let (grid, start, goal) = open_line();
        let blocked = Position { x: 9, y: 0, z: 0 };
        assert_eq!(
            Planner::new(32).plan(&grid, start, blocked),
            Err(PlanError::BlockedEndpoint)
        );
        assert_eq!(
            Planner::new(32).plan(&grid, blocked, goal),
            Err(PlanError::BlockedEndpoint)
        );
    }

    #[test]
    fn respects_jump_and_fall_settings() {
        let start = Position { x: 0, y: 1, z: 0 };
        let jump = Position { x: 1, y: 2, z: 0 };
        let fall = Position { x: 0, y: -2, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(Position { x: 0, y: 0, z: 0 }, Tile::Air);
        grid.set(Position { x: 0, y: -1, z: 0 }, Tile::Air);
        grid.set(jump, Tile::Open);
        grid.set(fall, Tile::Open);
        let mut settings = NavigationSettings::default();
        settings.allow_jump = false;
        settings.max_fall_height = 2;
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, jump),
            Err(PlanError::Unreachable)
        );
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, fall),
            Err(PlanError::Unreachable)
        );
        settings.max_fall_height = 3;
        assert!(
            Planner::from_settings(&settings)
                .plan(&grid, start, fall)
                .is_ok()
        );
        settings.allow_downward = false;
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, fall),
            Err(PlanError::Unreachable)
        );
    }

    #[test]
    fn assume_step_allows_one_block_ascents_without_jump() {
        let start = Position { x: 0, y: 0, z: 0 };
        let goal = Position { x: 1, y: 1, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(goal, Tile::Open);
        let mut settings = NavigationSettings::default();
        settings.allow_jump = false;
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, goal),
            Err(PlanError::Unreachable)
        );
        settings.assume_step = true;
        assert!(
            Planner::from_settings(&settings)
                .plan(&grid, start, goal)
                .is_ok()
        );
    }

    #[test]
    fn diagonal_ascend_and_descend_follow_their_settings() {
        let start = Position { x: 0, y: 0, z: 0 };
        let ascend = Position { x: 1, y: 1, z: 1 };
        let descend_start = Position { x: 0, y: 1, z: 0 };
        let descend = Position { x: 1, y: 0, z: 1 };
        let mut ascend_grid = Grid::new();
        ascend_grid.set(start, Tile::Open);
        ascend_grid.set(ascend, Tile::Open);
        let mut descend_grid = Grid::new();
        descend_grid.set(descend_start, Tile::Open);
        descend_grid.set(descend, Tile::Open);

        let mut settings = NavigationSettings::default();
        assert_eq!(
            Planner::from_settings(&settings).plan(&ascend_grid, start, ascend),
            Err(PlanError::Unreachable)
        );
        settings.allow_diagonal_ascend = true;
        assert!(
            Planner::from_settings(&settings)
                .plan(&ascend_grid, start, ascend)
                .is_ok()
        );

        assert_eq!(
            Planner::from_settings(&settings).plan(&descend_grid, descend_start, descend),
            Err(PlanError::Unreachable)
        );
        settings.allow_diagonal_descend = true;
        assert!(
            Planner::from_settings(&settings)
                .plan(&descend_grid, descend_start, descend)
                .is_ok()
        );
    }

    #[test]
    fn parkour_can_clear_one_block_gaps_only_when_enabled() {
        let start = Position { x: 0, y: 0, z: 0 };
        let goal = Position { x: 2, y: 0, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(goal, Tile::Open);
        let settings = NavigationSettings::default();
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, goal),
            Err(PlanError::Unreachable)
        );
        let mut settings = settings;
        settings.allow_parkour = true;
        assert_eq!(
            Planner::from_settings(&settings)
                .plan(&grid, start, goal)
                .unwrap()
                .positions,
            vec![start, goal]
        );
    }

    #[test]
    fn parkour_can_clear_one_block_ascending_gaps_only_when_ascending_is_enabled() {
        let start = Position { x: 0, y: 0, z: 0 };
        let goal = Position { x: 2, y: 1, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(goal, Tile::Open);
        let mut settings = NavigationSettings::default();
        settings.allow_parkour = true;
        assert_eq!(
            Planner::from_settings(&settings)
                .plan(&grid, start, goal)
                .unwrap()
                .positions,
            vec![start, goal]
        );
        settings.allow_parkour_ascend = false;
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, goal),
            Err(PlanError::Unreachable)
        );
    }
}
