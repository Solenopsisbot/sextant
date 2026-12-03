use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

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
    pub(crate) fn offset(self, x: i32, y: i32, z: i32) -> Option<Self> {
        Some(Self {
            x: self.x.checked_add(x)?,
            y: self.y.checked_add(y)?,
            z: self.z.checked_add(z)?,
        })
    }

    fn differences(self, other: Self) -> [u32; 3] {
        [
            self.x.abs_diff(other.x),
            self.y.abs_diff(other.y),
            self.z.abs_diff(other.z),
        ]
    }
}

// Fixed-point distances keep path ordering deterministic. A diagonal covers
// sqrt(2) blocks horizontally, while a cardinal step covers one.
const CARDINAL_COST: i64 = 1_000;
const DIAGONAL_COST: i64 = 1_414;
const COST_PER_TICK: u64 = 300;

fn movement_cost(differences: [u32; 3]) -> i64 {
    let [x, y, z] = differences.map(i64::from);
    let diagonal = x.min(z);
    diagonal * DIAGONAL_COST + ((x - z).abs() + y) * CARDINAL_COST
}

/// The supplied coordinates are the constraints on the route's landing block.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum Coordinates {
    Position(Position),
    Column { x: i32, z: i32 },
    PreferredColumn { x: i32, z: i32, preferred_y: i32 },
    Height { y: i32 },
    Axis { axis_height: i32 },
}

impl Coordinates {
    fn differences(self, position: Position) -> [u32; 3] {
        match self {
            Self::Position(target) => position.differences(target),
            Self::Column { x, z } | Self::PreferredColumn { x, z, .. } => {
                [position.x.abs_diff(x), 0, position.z.abs_diff(z)]
            }
            Self::Height { y } => [0, position.y.abs_diff(y), 0],
            Self::Axis { axis_height } => {
                let x = position.x.unsigned_abs();
                let z = position.z.unsigned_abs();
                [
                    x.min(z).min(x.abs_diff(z)),
                    position.y.abs_diff(axis_height),
                    0,
                ]
            }
        }
    }

    fn distance(self, position: Position) -> i64 {
        if let Self::Axis { axis_height } = self {
            return HighwayLine::ALL
                .into_iter()
                .map(|line| line.distance(position, axis_height))
                .min()
                .expect("four highway lines");
        }
        movement_cost(self.differences(position))
    }
}

impl std::fmt::Display for Coordinates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Position(p) => write!(f, "{} {} {}", p.x, p.y, p.z),
            Self::PreferredColumn { x, z, preferred_y } => write!(f, "{x} ~{preferred_y} {z}"),
            Self::Column { x, z } => write!(f, "{x} * {z}"),
            Self::Height { y } => write!(f, "* {y} *"),
            Self::Axis { axis_height } => write!(f, "axis {axis_height}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum Goal {
    Away { away_from: Coordinates },
    Toward(Coordinates),
}

impl From<Position> for Goal {
    fn from(position: Position) -> Self {
        Self::Toward(Coordinates::Position(position))
    }
}

impl From<Coordinates> for Goal {
    fn from(coordinates: Coordinates) -> Self {
        Self::Toward(coordinates)
    }
}

impl Goal {
    pub fn inverted(self) -> Self {
        match self {
            Self::Toward(origin) => Self::Away { away_from: origin },
            Self::Away { away_from } => Self::Toward(away_from),
        }
    }

    fn score(self, position: Position) -> i64 {
        match self {
            Self::Toward(coords @ Coordinates::PreferredColumn { preferred_y, .. }) => {
                let horizontal = coords.distance(position);
                // Height biases route choice. Any walkable height in the column satisfies the goal.
                horizontal + (i64::from(position.y.abs_diff(preferred_y)) * 1000).min(horizontal)
            }
            Self::Toward(coords) => coords.distance(position),
            Self::Away { away_from } => -away_from.distance(position),
        }
    }

    pub(crate) fn needs_segments(self, start: Position, radius: u32) -> bool {
        match self {
            Self::Away { .. } | Self::Toward(Coordinates::Axis { .. }) => true,
            Self::Toward(coords) => coords.differences(start).into_iter().any(|d| d > radius),
        }
    }

    pub(crate) fn contains(self, position: Position) -> bool {
        matches!(self, Self::Toward(coords) if coords.differences(position) == [0; 3])
    }
}

impl std::fmt::Display for Goal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Toward(coords) => coords.fmt(f),
            Self::Away { away_from } => write!(f, "!({away_from})"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Open,
    /// A walkable cell on a partial-height surface, including beds, slabs and planting soil.
    LowStep,
    Air,
    /// Clear body space with a known empty cell for a new supporting block.
    Bridgeable,
    /// Supported after excavation. Remove head obstructions first so the player
    /// has a clear line of sight when aiming down at the feet block.
    Excavate {
        head_first: bool,
        cost: u32,
    },
    Blocked,
}

// Raised floors support ordinary steps. Bridge, shaft, and parkour moves
// require the level takeoff/landing geometry they were planned against.
pub(crate) fn low_step_access(
    from: Position,
    to: Position,
    start: impl FnOnce() -> Tile,
    end: Tile,
) -> bool {
    if from.y == to.y
        && from.x.abs_diff(to.x) <= 1
        && from.z.abs_diff(to.z) <= 1
        && matches!(end, Tile::Open | Tile::LowStep)
    {
        return true;
    }
    end != Tile::LowStep && start() != Tile::LowStep
}

/// A diagonal sweeps both flank columns at the higher floor. The lower
/// endpoint also needs headroom for the player to rise out of or drop into it.
pub(crate) fn diagonal_clear(
    from: Position,
    to: Position,
    tile: impl Fn(Position) -> Tile,
) -> bool {
    if from.x == to.x || from.z == to.z {
        return true;
    }
    let y = from.y.max(to.y);
    let clear = |p| matches!(tile(p), Tile::Air | Tile::Bridgeable | Tile::Open);
    let lower = if from.y < to.y { from } else { to };
    (from.y == to.y || clear(Position { y, ..lower }))
        && clear(Position {
            x: to.x,
            y,
            z: from.z,
        })
        && clear(Position {
            x: from.x,
            y,
            z: to.z,
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shaft {
    pub landing: Position,
    pub cost: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grid {
    tiles: HashMap<Position, Tile>,
    pub(crate) shafts: HashMap<Position, Shaft>,
    pub(crate) placement_budget: u32,
    pub(crate) sprint_available: bool,
}

impl Grid {
    pub fn new() -> Self {
        Self {
            tiles: HashMap::new(),
            shafts: HashMap::new(),
            placement_budget: 0,
            sprint_available: true,
        }
    }

    pub fn set(&mut self, position: Position, tile: Tile) {
        self.tiles.insert(position, tile);
    }

    pub(crate) fn tile(&self, position: Position) -> Tile {
        self.tiles.get(&position).copied().unwrap_or(Tile::Blocked)
    }

    pub(crate) fn is_open(&self, position: Position) -> bool {
        matches!(self.tile(position), Tile::Open | Tile::LowStep)
    }

    fn is_air(&self, position: Position) -> bool {
        matches!(self.tile(position), Tile::Air | Tile::Bridgeable)
    }

    fn fall_target(&self, position: Position, max_fall_height: u32) -> Option<Position> {
        let mut landing = position;
        for _ in 0..max_fall_height {
            landing = landing.offset(0, -1, 0)?;
            if self.is_open(landing) {
                return Some(landing);
            }
            if !self.is_air(landing) {
                break;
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
    pub(crate) remaining_cost: Vec<u64>,
    pub(crate) shafts: HashMap<Position, Shaft>,
    pub(crate) bridges: HashSet<Position>,
    pub(crate) excavation_costs: HashMap<Position, u32>,
    pub(crate) actions: Vec<crate::route_actions::Marker>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RouteEta {
    pub segment_ticks: u64,
    pub goal_ticks: Option<u64>,
}

impl Route {
    pub(crate) fn eta(&self, cursor: usize, goal: Goal) -> RouteEta {
        let segment = self.remaining_cost[cursor];
        let goal_ticks = match goal {
            Goal::Toward(coords) => {
                let end = *self.positions.last().expect("a route contains its start");
                let beyond_segment = coords.distance(end) as u64;
                Some((segment + beyond_segment).div_ceil(COST_PER_TICK))
            }
            Goal::Away { .. } => None,
        };
        RouteEta {
            segment_ticks: segment.div_ceil(COST_PER_TICK),
            goal_ticks,
        }
    }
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

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum HighwayLine {
    X,
    Z,
    Diagonal,
    AntiDiagonal,
}

impl HighwayLine {
    const ALL: [Self; 4] = [Self::X, Self::Z, Self::Diagonal, Self::AntiDiagonal];

    fn distance(self, p: Position, height: i32) -> i64 {
        let x = i64::from(p.x);
        let z = i64::from(p.z);
        let horizontal = match self {
            Self::X => z.abs() * CARDINAL_COST,
            Self::Z => x.abs() * CARDINAL_COST,
            Self::Diagonal | Self::AntiDiagonal => {
                let gap = if self == Self::Diagonal { x - z } else { x + z }.abs();
                (gap / 2) * DIAGONAL_COST + (gap % 2) * CARDINAL_COST
            }
        };
        horizontal + i64::from(p.y.abs_diff(height)) * CARDINAL_COST
    }
}

/// A highway can be close but inaccessible. At the edge of the observed area,
/// retain progress toward any reachable direction, preferring the line pursued
/// by the previous segment. A complete landing on any line always wins.
struct HighwayFrontier {
    height: i32,
    radius: u32,
    preferred: Option<HighwayLine>,
    initial: [i64; 4],
    best: Option<(bool, i64, i64, SearchPoint, HighwayLine)>,
}

impl HighwayFrontier {
    fn new(start: Position, height: i32, radius: u32, preferred: Option<HighwayLine>) -> Self {
        Self {
            height,
            radius,
            preferred,
            initial: HighwayLine::ALL.map(|line| line.distance(start, height)),
            best: None,
        }
    }

    fn visit(&mut self, start: Position, point: SearchPoint, cost: i64) {
        let position = point.position;
        if !start.differences(position).contains(&self.radius) {
            return;
        }
        for (line, initial) in HighwayLine::ALL.into_iter().zip(self.initial) {
            let remaining = line.distance(position, self.height);
            if remaining < initial {
                let candidate = (self.preferred != Some(line), remaining, cost, point, line);
                if self.best.is_none_or(|best| candidate < best) {
                    self.best = Some(candidate);
                }
            }
        }
    }
}

pub(crate) fn parkour_span(from: Position, to: Position) -> Option<u32> {
    let [dx, dy, dz] = from.differences(to);
    let span = dx.max(dz);
    (dx.min(dz) == 0 && dy <= 1 && to.y >= from.y && (2..=4).contains(&span)).then_some(span)
}

pub(crate) fn parkour_needs_sprint(from: Position, to: Position) -> bool {
    parkour_span(from, to).is_some_and(|span| span + u32::from(to.y > from.y) >= 4)
}

pub(crate) fn parkour_clear(from: Position, to: Position, tile: impl Fn(Position) -> Tile) -> bool {
    let Some(span) = parkour_span(from, to) else {
        return false;
    };
    let air = |pos: Position| matches!(tile(pos), Tile::Air | Tile::Bridgeable);
    let dx = (to.x - from.x).signum();
    let dz = (to.z - from.z).signum();
    tile(to) == Tile::Open
        && from.offset(0, 1, 0).is_some_and(air)
        && to.offset(0, 1, 0).is_some_and(air)
        && (1..span as i32)
            .all(|i| (0..=2).all(|dy| from.offset(i * dx, dy, i * dz).is_some_and(air)))
}

pub(crate) fn jump_required(
    current: Position,
    next: Position,
    settings: &NavigationSettings,
) -> bool {
    if !settings.allow_jump {
        return false;
    }
    let horizontal_distance =
        u64::from(current.x.abs_diff(next.x)) + u64::from(current.z.abs_diff(next.z));
    let diagonal = current.x != next.x && current.z != next.z;
    (next.y > current.y && (!settings.assume_step || horizontal_distance > 1))
        || (settings.allow_parkour && parkour_span(current, next).is_some())
        || (settings.sprint_jumping
            && next.y == current.y
            && (horizontal_distance == 1 || (diagonal && horizontal_distance == 2))
            && (!diagonal || settings.sprint_jumping_diagonals))
}

pub struct Planner {
    settings: NavigationSettings,
    placement_penalty: i64,
    jump_penalty: i64,
    refused: HashSet<Position>,
}

impl Planner {
    pub fn new(max_nodes: usize) -> Self {
        Self::from_settings(&NavigationSettings {
            max_search_nodes: max_nodes,
            max_fall_height: u32::MAX,
            ..NavigationSettings::default()
        })
    }

    pub fn from_settings(settings: &NavigationSettings) -> Self {
        // Route costs use a thousand units per walking block, about 300 per tick.
        let tick_cost =
            |ticks: f64| (ticks * COST_PER_TICK as f64).round().min(i32::MAX as f64) as i64;
        Self {
            settings: settings.clone(),
            placement_penalty: tick_cost(settings.block_placement_penalty),
            jump_penalty: tick_cost(settings.jump_penalty),
            refused: HashSet::new(),
        }
    }

    pub(crate) fn refuse(&mut self, block: Position) {
        self.refused.insert(block);
    }

    pub(crate) fn has_refusals(&self) -> bool {
        !self.refused.is_empty()
    }

    pub(crate) fn clear_refusals(&mut self) {
        self.refused.clear();
    }

    fn entry_cost(&self, tile: Tile, from: Position, to: Position) -> Option<i64> {
        match tile {
            Tile::Open | Tile::LowStep => Some(0),
            Tile::Bridgeable
                if self.settings.allow_place
                    && ((self.settings.allow_jump && from.offset(0, 1, 0) == Some(to))
                        || (from.y == to.y
                            && matches!(
                                (from.x.abs_diff(to.x), from.z.abs_diff(to.z)),
                                (1, 0) | (0, 1)
                            ))) =>
            {
                (!self.refused.contains(&to.offset(0, -1, 0)?)).then_some(self.placement_penalty)
            }
            Tile::Excavate { head_first, cost }
                if self.settings.may_excavate()
                    && from.y == to.y
                    && matches!(
                        (from.x.abs_diff(to.x), from.z.abs_diff(to.z)),
                        (1, 0) | (0, 1)
                    ) =>
            {
                let block = to.offset(0, i32::from(head_first), 0)?;
                (!self.refused.contains(&block)).then_some(i64::from(cost))
            }
            _ => None,
        }
    }

    pub fn plan(
        &self,
        grid: &Grid,
        start: Position,
        goal: impl Into<Goal>,
    ) -> Result<Route, PlanError> {
        self.search(grid, start, goal.into(), None, &mut None)
    }

    /// Search the loaded window for a route that gets closer to a distant goal.
    /// Ties prefer lower travel cost and then stable block order.
    pub(crate) fn search(
        &self,
        grid: &Grid,
        start: Position,
        goal: Goal,
        window_radius: Option<u32>,
        highway_line: &mut Option<HighwayLine>,
    ) -> Result<Route, PlanError> {
        self.search_grid(grid, start, Some(goal), window_radius, highway_line, |p| {
            goal.contains(p)
        })
    }

    /// Find the least-cost reachable footing satisfying a terrain-dependent goal.
    pub(crate) fn nearest_route(
        &self,
        grid: &Grid,
        start: Position,
        reached: impl FnMut(Position) -> bool,
    ) -> Result<Route, PlanError> {
        self.search_grid(grid, start, None, None, &mut None, reached)
    }

    fn search_grid(
        &self,
        grid: &Grid,
        start: Position,
        goal: Option<Goal>,
        window_radius: Option<u32>,
        highway_line: &mut Option<HighwayLine>,
        mut reached: impl FnMut(Position) -> bool,
    ) -> Result<Route, PlanError> {
        let score = |position| goal.map_or(0, |g| g.score(position));
        let partial = window_radius.is_some() || matches!(goal, Some(Goal::Away { .. }));
        let mut highways = match (goal, window_radius) {
            (Some(Goal::Toward(Coordinates::Axis { axis_height })), Some(radius)) => Some(
                HighwayFrontier::new(start, axis_height, radius, *highway_line),
            ),
            _ => None,
        };
        if !grid.is_open(start) {
            return Err(PlanError::BlockedEndpoint);
        }
        if !partial && let Some(Goal::Toward(Coordinates::Position(target))) = goal {
            let reachable = match grid.tile(target) {
                Tile::Open | Tile::LowStep => true,
                Tile::Excavate { .. } => self.settings.may_excavate(),
                Tile::Bridgeable => self.settings.allow_place && grid.placement_budget > 0,
                _ => false,
            };
            if !reachable && !grid.shafts.values().any(|shaft| shaft.landing == target) {
                return Err(PlanError::BlockedEndpoint);
            }
        }

        let origin = SearchPoint {
            position: start,
            placed: 0,
        };
        let mut frontier = BinaryHeap::new();
        let mut came_from = HashMap::new();
        let mut cost = HashMap::from([(origin, 0_i64)]);
        frontier.push(Node {
            point: origin,
            priority: score(start),
        });

        let mut best = (score(start), 0, origin);
        let mut error = PlanError::Unreachable;
        while let Some(Node { point, priority }) = frontier.pop() {
            let position = point.position;
            let walked = cost[&point];
            if priority != walked + score(position) {
                continue;
            }
            if reached(position) {
                return Ok(reconstruct(grid, &came_from, origin, point));
            }
            if let Some(highways) = highways.as_mut() {
                highways.visit(start, point, walked);
            } else if partial {
                best = best.min((score(position), walked, point));
            }
            if cost.len() >= self.settings.max_search_nodes {
                error = PlanError::SearchBudgetExceeded;
                break;
            }

            let start_tile = grid.tile(position);
            let mut consider = |next: Position| {
                let tile = grid.tile(next);
                if !low_step_access(position, next, || start_tile, tile) {
                    return;
                }
                let shaft = grid.shafts.get(&position).filter(|s| s.landing == next);
                let placed = point.placed + u32::from(shaft.is_none() && tile == Tile::Bridgeable);
                if placed > grid.placement_budget {
                    return;
                }
                let action_cost = match shaft {
                    Some(s)
                        if self.settings.allow_downward
                            && self.settings.may_excavate()
                            && next.y.abs_diff(position.y) <= self.settings.max_fall_height
                            && position
                                .offset(0, -1, 0)
                                .is_some_and(|p| !self.refused.contains(&p)) =>
                    {
                        Some(i64::from(s.cost))
                    }
                    Some(_) => None,
                    None => self.entry_cost(tile, position, next),
                };
                let Some(action_cost) = action_cost else {
                    return;
                };
                if !diagonal_clear(position, next, |p| grid.tile(p)) {
                    return;
                }
                let pillar = tile == Tile::Bridgeable && position.offset(0, 1, 0) == Some(next);
                let jump = pillar || jump_required(position, next, &self.settings);
                let edge_cost = movement_cost(position.differences(next))
                    + action_cost
                    + if jump { self.jump_penalty } else { 0 };
                let next_cost = walked + edge_cost;
                let label = SearchPoint {
                    position: next,
                    placed,
                };
                // A cheaper route to the same block can have too few materials left.
                if !(0..=placed).any(|used| {
                    cost.get(&SearchPoint {
                        position: next,
                        placed: used,
                    })
                    .is_some_and(|&earlier| earlier <= next_cost)
                }) {
                    cost.insert(label, next_cost);
                    came_from.insert(label, (point, edge_cost));
                    frontier.push(Node {
                        point: label,
                        priority: next_cost + score(next),
                    });
                }
            };

            self.visit_neighbors(grid, position, &mut consider);
        }

        if let Some(highways) = highways {
            let (_, _, _, end, line) = highways.best.ok_or(error)?;
            *highway_line = Some(line);
            return Ok(reconstruct(grid, &came_from, origin, end));
        }
        if partial && best.2.position != start {
            Ok(reconstruct(grid, &came_from, origin, best.2))
        } else {
            Err(error)
        }
    }

    fn visit_neighbors(&self, grid: &Grid, start: Position, mut visit: impl FnMut(Position)) {
        let above = start.offset(0, 1, 0);
        let can_rise = self.settings.allow_jump || self.settings.assume_step;
        let overhead_clear = above.is_some_and(|p| grid.is_air(p));
        if can_rise && let Some(next) = above {
            visit(next);
        }
        if let Some(shaft) = grid.shafts.get(&start) {
            visit(shaft.landing);
        } else if grid.tile(start) != Tile::Bridgeable
            && let Some(next) = grid.fall_target(start, self.settings.max_fall_height)
        {
            visit(next);
        }
        for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let Some(adjacent) = start.offset(x, 0, z) else {
                continue;
            };
            visit(adjacent);
            if can_rise
                && overhead_clear
                && let Some(next) = adjacent.offset(0, 1, 0)
            {
                visit(next);
            }
            if !grid.is_air(adjacent) {
                continue;
            }
            if let Some(next) = grid.fall_target(adjacent, self.settings.max_fall_height) {
                visit(next);
            }
            if self.settings.allow_jump && self.settings.allow_parkour && overhead_clear {
                let max_span = if self.settings.allow_sprint && grid.sprint_available {
                    4
                } else {
                    3
                };
                for span in 2..=max_span {
                    let Some(next) = start.offset(span * x, 0, span * z) else {
                        break;
                    };
                    if parkour_clear(start, next, |p| grid.tile(p)) {
                        visit(next);
                    }
                    if self.settings.allow_parkour_ascend
                        && span < max_span
                        && let Some(raised) = next.offset(0, 1, 0)
                        && parkour_clear(start, raised, |p| grid.tile(p))
                    {
                        visit(raised);
                    }
                    if !grid.is_air(next) {
                        break;
                    }
                }
            }
        }
        for (x, z) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            if let Some(next) = start.offset(x, 0, z) {
                visit(next);
            }
            if self.settings.allow_jump
                && self.settings.allow_diagonal_ascend
                && overhead_clear
                && let Some(next) = start.offset(x, 1, z)
            {
                visit(next);
            }
            if self.settings.allow_diagonal_descend
                && self.settings.max_fall_height >= 1
                && let Some(next) = start.offset(x, -1, z)
            {
                visit(next);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, Ord, PartialOrd, Eq, PartialEq)]
struct SearchPoint {
    position: Position,
    placed: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Node {
    point: SearchPoint,
    priority: i64,
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| other.point.cmp(&self.point))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn reconstruct(
    grid: &Grid,
    came_from: &HashMap<SearchPoint, (SearchPoint, i64)>,
    start: SearchPoint,
    goal: SearchPoint,
) -> Route {
    let mut path = vec![goal.position];
    let mut remaining_cost = vec![0];
    let mut remaining = 0;
    let mut current = goal;
    while current != start {
        let (previous, cost) = came_from[&current];
        remaining += cost as u64;
        remaining_cost.push(remaining);
        current = previous;
        path.push(current.position);
    }
    path.reverse();
    remaining_cost.reverse();
    let excavation_costs = path
        .iter()
        .filter_map(|p| match grid.tile(*p) {
            Tile::Excavate { cost, .. } => Some((*p, cost)),
            _ => None,
        })
        .collect();
    Route {
        bridges: path
            .iter()
            .copied()
            .filter(|p| grid.tile(*p) == Tile::Bridgeable)
            .collect(),
        shafts: path
            .windows(2)
            .filter_map(|edge| {
                let shaft = *grid.shafts.get(&edge[0])?;
                (shaft.landing == edge[1]).then_some((edge[0], shaft))
            })
            .collect(),
        actions: Vec::new(),
        positions: path,
        remaining_cost,
        excavation_costs,
    }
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
    fn low_landings_can_be_approached_along_the_floor() {
        let start = Position { x: 0, y: 0, z: 0 };
        let landing = Position { x: 1, y: 1, z: 0 };
        let approach = Position { x: 0, y: 1, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(landing, Tile::LowStep);
        let planner = Planner::new(128);
        assert!(
            planner
                .search(&grid, start, landing.into(), None, &mut None)
                .is_err()
        );
        grid.set(approach, Tile::Open);
        let route = planner
            .search(&grid, approach, landing.into(), None, &mut None)
            .unwrap();
        assert_eq!(route.positions, [approach, landing]);
    }

    #[test]
    fn jump_penalty_can_favor_a_longer_grounded_route() {
        let at = |x, y, z| Position { x, y, z };
        let start = at(0, 0, 0);
        let goal = at(2, 0, 0);
        let mut grid = Grid::new();
        for p in [start, goal, at(0, 0, 1), at(1, 0, 1), at(2, 0, 1)] {
            grid.set(p, Tile::Open);
        }
        for p in [
            at(1, 0, 0),
            at(0, 1, 0),
            at(1, 1, 0),
            at(1, 2, 0),
            at(2, 1, 0),
        ] {
            grid.set(p, Tile::Air);
        }
        let mut settings = NavigationSettings {
            allow_parkour: true,
            jump_penalty: 0.0,
            ..Default::default()
        };
        assert_eq!(
            Planner::from_settings(&settings)
                .plan(&grid, start, goal)
                .unwrap()
                .positions,
            [start, goal]
        );
        settings.jump_penalty = 20.0;
        let detour = Planner::from_settings(&settings)
            .plan(&grid, start, goal)
            .unwrap();
        assert!(detour.positions.iter().any(|p| p.z == 1));
    }

    #[test]
    fn preserves_material_for_a_required_gap_after_a_dry_detour() {
        let start = Position { x: 0, y: 60, z: 0 };
        let goal = Position { x: 4, ..start };
        let at = |x, z| Position { x, z, ..start };
        let mut grid = Grid::new();
        for (x, z) in [
            (0, 0),
            (2, 0),
            (4, 0),
            (0, 1),
            (0, 2),
            (1, 2),
            (2, 2),
            (2, 1),
        ] {
            grid.set(at(x, z), Tile::Open);
        }
        grid.set(at(1, 0), Tile::Bridgeable);
        grid.set(at(3, 0), Tile::Bridgeable);
        let settings = NavigationSettings {
            block_placement_penalty: 0.0,
            ..Default::default()
        };
        let planner = Planner::from_settings(&settings);
        grid.placement_budget = 2;
        assert_eq!(planner.plan(&grid, start, goal).unwrap().bridges.len(), 2);
        grid.placement_budget = 1;
        let route = planner.plan(&grid, start, goal).unwrap();
        assert_eq!(route.bridges, HashSet::from([at(3, 0)]));
        assert!(route.positions.contains(&at(1, 2)));
        assert!(
            Planner::from_settings(&NavigationSettings {
                allow_place: false,
                ..settings
            })
            .plan(&grid, start, goal)
            .is_err()
        );
    }

    #[test]
    fn highway_goal_accepts_cardinal_and_diagonal_coordinates_at_its_height() {
        let goal = Goal::from(Coordinates::Axis { axis_height: 120 });
        for (x, z) in [(0, 79), (-93, 0), (-17, 17), (18, 18), (i32::MIN, i32::MIN)] {
            assert!(goal.contains(Position { x, y: 120, z }));
            assert!(!goal.contains(Position { x, y: 119, z }));
        }
        for (x, z) in [(5, 6), (-5, 6), (i32::MIN, i32::MAX)] {
            assert!(!goal.contains(Position { x, y: 120, z }));
        }
    }

    #[test]
    fn equal_step_routes_prefer_less_horizontal_travel() {
        let mut grid = Grid::new();
        let start = Position { x: 0, y: 64, z: 1 };
        let goal = Position { x: 4, ..start };
        for x in 0..=4 {
            for z in 0..=1 {
                grid.set(Position { x, z, ..start }, Tile::Open);
            }
        }
        let route = Planner::new(32).plan(&grid, start, goal).unwrap();
        assert_eq!(
            route.positions,
            (0..=4).map(|x| Position { x, ..start }).collect::<Vec<_>>()
        );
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
        assert!(
            Planner::from_settings(&settings)
                .plan(&grid, start, fall)
                .is_ok()
        );
    }

    #[test]
    fn traverses_ordinary_ledges_with_clearance_and_a_bounded_drop() {
        let start = Position { x: 0, y: 0, z: 0 };
        let ledge = Position { x: 1, y: 1, z: 0 };
        let landing = Position { x: 2, y: -1, z: 0 };
        let ceiling = Position { y: 1, ..start };
        let mut grid = Grid::new();
        for pos in [start, ledge, landing] {
            grid.set(pos, Tile::Open);
        }
        for pos in [
            ceiling,
            Position { y: 0, ..landing },
            Position { y: 1, ..landing },
        ] {
            grid.set(pos, Tile::Air);
        }
        let mut settings = NavigationSettings::default();
        assert_eq!(
            Planner::from_settings(&settings)
                .plan(&grid, start, landing)
                .unwrap()
                .positions,
            vec![start, ledge, landing]
        );
        settings.max_fall_height = 1;
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, ledge, landing),
            Err(PlanError::Unreachable)
        );
        grid.set(ceiling, Tile::Blocked);
        assert_eq!(
            Planner::from_settings(&settings).plan(&grid, start, ledge),
            Err(PlanError::Unreachable)
        );
    }

    #[test]
    fn assume_step_allows_one_block_ascents_without_jump() {
        let start = Position { x: 0, y: 0, z: 0 };
        let goal = Position { x: 1, y: 1, z: 0 };
        let mut grid = Grid::new();
        grid.set(start, Tile::Open);
        grid.set(Position { y: 1, ..start }, Tile::Air);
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
        ascend_grid.set(Position { y: 1, ..start }, Tile::Air);
        ascend_grid.set(ascend, Tile::Open);
        let mut descend_grid = Grid::new();
        descend_grid.set(descend_start, Tile::Open);
        descend_grid.set(descend, Tile::Open);

        for grid in [&mut ascend_grid, &mut descend_grid] {
            grid.set(Position { x: 1, y: 1, z: 0 }, Tile::Air);
            grid.set(Position { x: 0, y: 1, z: 1 }, Tile::Air);
        }
        descend_grid.set(Position { y: 1, ..descend }, Tile::Air);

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
        grid.set(Position { y: 1, ..start }, Tile::Air);
        grid.set(Position { x: 1, ..start }, Tile::Air);
        grid.set(
            Position {
                x: 1,
                y: 1,
                ..start
            },
            Tile::Air,
        );
        grid.set(goal, Tile::Open);
        grid.set(goal.offset(0, 1, 0).unwrap(), Tile::Air);
        grid.set(start.offset(1, 2, 0).unwrap(), Tile::Air);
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
        grid.set(Position { y: 1, ..start }, Tile::Air);
        grid.set(Position { x: 1, ..start }, Tile::Air);
        grid.set(
            Position {
                x: 1,
                y: 1,
                ..start
            },
            Tile::Air,
        );
        grid.set(goal, Tile::Open);
        grid.set(goal.offset(0, 1, 0).unwrap(), Tile::Air);
        grid.set(start.offset(1, 2, 0).unwrap(), Tile::Air);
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
