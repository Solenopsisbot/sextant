//! Restrict a selection build to matching source block states.
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use mod_api::prelude::BlockStatesHost;
use mod_api::{BlockKey, BlockState, Host, HostBlockStates, StateConstraint, Text};

use crate::{Position, localized_text, selections, start_selection_cells};

#[derive(Debug)]
struct Source {
    block: BlockKey,
    constraints: Vec<StateConstraint>,
}

impl Source {
    fn parse(host: &dyn Host, text: &str) -> Option<Self> {
        // Parse with the same registry and property validation used by /setblock.
        let block = BlockStatesHost::block_state_id(host, text)?.block();
        let mut constraints = Vec::new();
        if let Some((_, suffix)) = text.split_once('[') {
            for pair in suffix
                .strip_suffix(']')?
                .split(',')
                .filter(|s| !s.is_empty())
            {
                let (name, value) = pair.split_once('=')?;
                constraints.push(StateConstraint::new(name, value));
            }
        }
        Some(Self { block, constraints })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Replacement {
    sources: Arc<[Source]>,
    digging: Arc<HashSet<Position>>,
    matched: Arc<Mutex<HashSet<Position>>>,
    offset: [i64; 3],
    replay: bool,
}

impl Replacement {
    pub(super) fn move_to(&mut self, offset: [i64; 3], replay: bool) {
        self.offset = offset;
        self.replay = replay;
        self.digging = Arc::default();
        if !replay {
            self.matched = Arc::default();
        }
    }

    pub(super) fn remember_dig(&mut self, pos: Position) {
        if !self.digging.contains(&pos) {
            Arc::make_mut(&mut self.digging).insert(pos);
        }
    }

    pub(super) fn finish(&mut self, pos: Position) {
        if self.digging.contains(&pos) {
            Arc::make_mut(&mut self.digging).remove(&pos);
        }
    }

    pub(super) fn accepts(
        &self,
        host: &dyn Host,
        pos: Position,
        actual: BlockState,
        empty: bool,
    ) -> bool {
        let [dx, dy, dz] = self.offset;
        // Every position is a translated cell in the original (i32) template.
        let local = Position {
            x: (i64::from(pos.x) - dx) as i32,
            y: (i64::from(pos.y) - dy) as i32,
            z: (i64::from(pos.z) - dz) as i32,
        };
        if self.replay {
            return self.matched.lock().unwrap().contains(&local);
        }
        // Breaking and placing span ticks. Keep the original match while the
        // space is empty, and check the selector again if a new block appears.
        if empty && self.digging.contains(&pos) {
            return true;
        }
        let matches = self.sources.iter().any(|s| {
            s.block == actual.block()
                && (s.constraints.is_empty()
                    || host.block_states().matches(actual, s.block, &s.constraints)
                        == Some(Ok(true)))
        });
        if matches {
            self.matched.lock().unwrap().insert(local);
        }
        matches
    }
}

pub(super) fn handles(name: &str, args: &[String]) -> bool {
    matches!(name, "sel" | "selection" | "s")
        && matches!(args.first().map(String::as_str), Some("replace" | "r"))
}

pub(super) fn start(host: &dyn Host, scope: Option<u128>, args: &[String]) -> Result<(), Text> {
    // The native command's greedy text argument and chat/API argument arrays
    // use the same grammar: one or more source selectors, then a destination.
    let mut blocks = args
        .iter()
        .skip(1)
        .flat_map(|v| v.split_whitespace())
        .collect::<Vec<_>>();
    let Some(destination) = blocks.pop().filter(|_| !blocks.is_empty()) else {
        return Err(localized_text("sextant.replace.usage", vec![]));
    };
    let invalid = |name: &str| localized_text("sextant.replace.invalid", vec![Text::literal(name)]);
    BlockStatesHost::block_state_id(host, destination).ok_or_else(|| invalid(destination))?;
    let sources = blocks
        .into_iter()
        .map(|v| Source::parse(host, v).ok_or_else(|| invalid(v)))
        .collect::<Result<Arc<[_]>, _>>()?;
    let regions = selections::regions(scope);
    if regions.is_empty() {
        return Err(localized_text("sextant.selection.none", vec![]));
    }
    let cells = selections::positions(&regions, "set", "y")
        .ok_or_else(|| localized_text("sextant.replace.size", vec![]))?;
    start_selection_cells(
        scope,
        cells,
        destination,
        Some(Replacement {
            sources,
            digging: Arc::default(),
            matched: Arc::default(),
            offset: [0; 3],
            replay: false,
        }),
    );
    Ok(())
}
