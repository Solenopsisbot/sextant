//! Clean-room Sunrise navigation and automation core.
//!
//! The game-facing adapter will depend on `sunrise-mod-api` from the launcher-provided SDK. The planner and
//! control contracts stay engine-independent so they can be tested without booting a game.

pub mod config;
pub mod commands;
pub mod control;
pub mod planner;

pub use config::SextantConfig;
pub use commands::{CommandSpec, command_catalog};
pub use control::{ControlRequest, ControlResponse, RequestKind};
pub use planner::{Grid, PlanError, Planner, Position, Route, Tile};
