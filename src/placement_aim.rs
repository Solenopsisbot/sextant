//! The input-dependent parts of a vanilla block placement.
use mod_api::{BlockState, Host, HostBlockStates};

use crate::{NavigationSettings, Position};

#[derive(Clone, Copy)]
enum Facing {
    Along,
    Opposite,
    Clockwise,
    Nearest,
    OppositeNearest,
    Face,
    Trapdoor,
}

impl Facing {
    fn for_block(id: &str) -> Option<Self> {
        Some(match id {
            "furnace" | "smoker" | "blast_furnace" | "beehive" | "bee_nest" | "carved_pumpkin"
            | "jack_o_lantern" | "chiseled_bookshelf" | "repeater" | "comparator" | "loom"
            | "stonecutter" | "vault" | "end_portal_frame" | "lectern" | "chest"
            | "trapped_chest" | "ender_chest" | "dried_ghast" | "small_dripleaf"
            | "pink_petals" | "leaf_litter" | "wildflowers" => Self::Opposite,
            "anvil" | "chipped_anvil" | "damaged_anvil" => Self::Clockwise,
            "campfire" | "soul_campfire" | "calibrated_sculk_sensor" | "decorated_pot" => {
                Self::Along
            }
            "observer" => Self::Nearest,
            "barrel"
            | "dispenser"
            | "dropper"
            | "piston"
            | "sticky_piston"
            | "command_block"
            | "chain_command_block"
            | "repeating_command_block" => Self::OppositeNearest,
            "amethyst_cluster"
            | "small_amethyst_bud"
            | "medium_amethyst_bud"
            | "large_amethyst_bud" => Self::Face,
            _ if id.ends_with("_glazed_terracotta")
                || id.ends_with("_copper_golem_statue")
                || id.ends_with("_shelf")
                || id.ends_with("_copper_chest")
                || id == "copper_chest" =>
            {
                Self::Opposite
            }
            _ if id.ends_with("_stairs")
                || id.ends_with("_door")
                || id.ends_with("_fence_gate")
                || id.ends_with("_bed") =>
            {
                Self::Along
            }
            _ if id.ends_with("_trapdoor") => Self::Trapdoor,
            _ => return None,
        })
    }
}

#[derive(Default)]
pub(crate) struct PlacementAim {
    axis: Option<usize>,
    facing: Option<(Facing, [i32; 3])>,
    top: Option<bool>,
}

impl PlacementAim {
    pub(crate) fn new(
        host: &dyn Host,
        state: BlockState,
        settings: &NavigationSettings,
        client_input: bool,
    ) -> Self {
        let metadata = host.block_states();
        let property = |name: &str| {
            let value = state.property(&metadata, name).ok().flatten()?;
            if (settings.build_ignore_direction || !settings.build_ignore_properties.is_empty())
                && metadata.definition(state.block()).is_some_and(|def| {
                    def.iter()
                        .any(|p| p.name == name && crate::building::ignores_property(settings, p))
                })
            {
                return None;
            }
            Some(value)
        };
        let axis = property("axis").and_then(|v| ["x", "y", "z"].iter().position(|&a| a == v));
        let mut aim = Self {
            axis,
            ..Self::default()
        };
        if !client_input {
            return aim;
        }
        let Some(id) = state
            .block()
            .id(host)
            .and_then(|s| s.strip_prefix("minecraft:"))
        else {
            return aim;
        };
        aim.facing = property("facing")
            .and_then(|v| Some((Facing::for_block(id)?, crate::direction_vector(v)?)));
        let half = if id.ends_with("_stairs") || id.ends_with("_trapdoor") {
            property("half")
        } else if id.ends_with("_slab") {
            property("type")
        } else {
            None
        };
        aim.top = match half {
            Some("top") => Some(true),
            Some("bottom") => Some(false),
            _ => None,
        };
        aim
    }

    pub(crate) fn allows_face(&self, normal: [i32; 3]) -> bool {
        self.axis.is_none_or(|axis| normal[axis] != 0)
    }

    pub(crate) fn allows_hit(
        &self,
        eye: [f64; 3],
        target: Position,
        normal: [i32; 3],
        point: [f64; 3],
    ) -> bool {
        let top = normal[1] < 0 || (normal[1] == 0 && point[1] - f64::from(target.y) > 0.5);
        if self.top.is_some_and(|wanted| wanted != top) {
            return false;
        }
        let Some((rule, wanted)) = self.facing else {
            return true;
        };
        let [dx, dy, dz] = std::array::from_fn(|i| point[i] - eye[i]);
        let horizontal = if dx.abs() > dz.abs() {
            [if dx > 0.0 { 1 } else { -1 }, 0, 0]
        } else {
            [0, 0, if dz >= 0.0 { 1 } else { -1 }]
        };
        let nearest = if dy.abs() > dx.abs().max(dz.abs()) {
            [0, if dy > 0.0 { 1 } else { -1 }, 0]
        } else {
            horizontal
        };
        let predicted = match rule {
            Facing::Along => horizontal,
            Facing::Opposite => horizontal.map(|n| -n),
            Facing::Clockwise => [-horizontal[2], 0, horizontal[0]],
            Facing::Nearest => nearest,
            Facing::OppositeNearest => nearest.map(|n| -n),
            Facing::Face => normal,
            Facing::Trapdoor if normal[1] == 0 => normal,
            Facing::Trapdoor => horizontal.map(|n| -n),
        };
        predicted == wanted
    }
}
