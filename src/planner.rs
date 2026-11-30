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
    fn manhattan(self, other: Self) -> u32 {
        self.x.abs_diff(other.x) + self.y.abs_diff(other.y) + self.z.abs_diff(other.z)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Open,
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

    fn is_open(&self, position: Position) -> bool {
        self.tiles.get(&position).copied().unwrap_or(Tile::Blocked) == Tile::Open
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
    max_fall_height: u32,
}

impl Planner {
    pub fn new(max_nodes: usize) -> Self {
        Self {
            max_nodes,
            allow_jump: true,
            max_fall_height: u32::MAX,
        }
    }

    pub fn from_settings(settings: &NavigationSettings) -> Self {
        Self {
            max_nodes: settings.max_search_nodes,
            allow_jump: settings.allow_jump,
            max_fall_height: settings.max_fall_height,
        }
    }

    pub fn plan(&self, grid: &Grid, start: Position, goal: Position) -> Result<Route, PlanError> {
        if !grid.is_open(start) || !grid.is_open(goal) {
            return Err(PlanError::BlockedEndpoint);
        }

        let mut frontier = BinaryHeap::new();
        let mut came_from = HashMap::new();
        let mut cost = HashMap::from([(start, 0_u32)]);
        frontier.push(Node {
            position: start,
            priority: start.manhattan(goal),
        });

        while let Some(Node { position, .. }) = frontier.pop() {
            if position == goal {
                return Ok(Route {
                    positions: reconstruct(&came_from, start, goal),
                });
            }
            if cost.len() >= self.max_nodes {
                return Err(PlanError::SearchBudgetExceeded);
            }

            for next in neighbors(position) {
                if !grid.is_open(next) {
                    continue;
                }
                if next.y > position.y && !self.allow_jump {
                    continue;
                }
                if position.y > next.y && position.y.abs_diff(next.y) > self.max_fall_height {
                    continue;
                }
                let next_cost = cost[&position] + 1;
                if next_cost < cost.get(&next).copied().unwrap_or(u32::MAX) {
                    cost.insert(next, next_cost);
                    came_from.insert(next, position);
                    frontier.push(Node {
                        position: next,
                        priority: next_cost + next.manhattan(goal),
                    });
                }
            }
        }

        Err(PlanError::Unreachable)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Node {
    position: Position,
    priority: u32,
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

fn neighbors(position: Position) -> [Position; 6] {
    [
        Position {
            x: position.x + 1,
            ..position
        },
        Position {
            x: position.x - 1,
            ..position
        },
        Position {
            y: position.y + 1,
            ..position
        },
        Position {
            y: position.y - 1,
            ..position
        },
        Position {
            z: position.z + 1,
            ..position
        },
        Position {
            z: position.z - 1,
            ..position
        },
    ]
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
        let fall = Position { x: 2, y: -2, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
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
    }
}
