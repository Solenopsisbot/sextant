//! A bounded farm stays anchored as the player moves between crops.
use mod_api::{Host, LevelRef};
use std::sync::Arc;

use crate::{Position, observation, settings::NavigationSettings};

#[derive(Clone, Debug)]
pub(super) struct Field {
    pub center: Position,
    radius: i32,
    sections: Arc<[[i32; 3]]>,
    next_section: usize,
}

impl Field {
    pub fn new(center: Position, radius: i32) -> Self {
        let axes = [center.x, center.y, center.z];
        let [xs, ys, zs] =
            axes.map(|n| (n.saturating_sub(radius) >> 4)..=(n.saturating_add(radius) >> 4));
        let mut sections = Vec::new();
        for x in xs {
            for y in ys.clone() {
                for z in zs.clone() {
                    let start = [x, y, z].map(|n| n << 4);
                    let d2: i32 = axes
                        .iter()
                        .zip(start)
                        .map(|(&n, s)| (n - n.clamp(s, s + 15)).pow(2))
                        .sum();
                    if d2 <= radius * radius {
                        sections.push((d2, start));
                    }
                }
            }
        }
        sections.sort_unstable();
        Self {
            center,
            radius,
            sections: sections.into_iter().map(|(_, start)| start).collect(),
            next_section: 0,
        }
    }

    pub fn contains(&self, p: Position) -> bool {
        let delta = [
            p.x.abs_diff(self.center.x),
            p.y.abs_diff(self.center.y),
            p.z.abs_diff(self.center.z),
        ];
        let radius = self.radius as u32;
        delta.iter().all(|&d| d <= radius)
            && delta.iter().map(|d| d * d).sum::<u32>() <= radius * radius
    }

    /// Spread a large field across ticks. Unloaded sections are revisited on the next sweep.
    pub fn scan(
        &mut self,
        host: &dyn Host,
        level: LevelRef,
        current: Position,
        crop: &str,
        settings: &NavigationSettings,
    ) -> Scan {
        for _ in 0..4 {
            let Some(&[sx, sy, sz]) = self.sections.get(self.next_section) else {
                self.next_section = 0;
                return Scan::Exhausted;
            };
            self.next_section += 1;
            if level.block_state(host, [sx, sy, sz]).is_none() {
                continue;
            }
            let mut nearest = None;
            let bounds = |start: i32, center: i32| {
                start.max(center.saturating_sub(self.radius))
                    ..=(start + 15).min(center.saturating_add(self.radius))
            };
            for x in bounds(sx, self.center.x) {
                for y in bounds(sy, self.center.y) {
                    for z in bounds(sz, self.center.z) {
                        let pos = Position { x, y, z };
                        if !self.contains(pos)
                            || !observation::is_mature_crop(host, level, pos, crop, |id| {
                                settings.can_break(id)
                            })
                        {
                            continue;
                        }
                        let distance = u64::from(current.x.abs_diff(x))
                            + u64::from(current.y.abs_diff(y))
                            + u64::from(current.z.abs_diff(z));
                        if nearest.is_none_or(|(best, _)| distance < best) {
                            nearest = Some((distance, pos));
                        }
                    }
                }
            }
            if let Some((_, pos)) = nearest {
                // Revisit the rest of this section after harvesting.
                self.next_section -= 1;
                return Scan::Found(pos);
            }
        }
        Scan::Pending
    }
}

pub(super) enum Scan {
    Found(Position),
    Pending,
    Exhausted,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_includes_radius_boundary_and_visits_all_intersecting_sections() {
        let center = Position {
            x: -16,
            y: 64,
            z: 15,
        };
        let f = Field::new(center, 5);
        assert!(f.contains(Position {
            x: -19,
            y: 64,
            z: 19
        }));
        assert!(!f.contains(Position {
            x: -20,
            y: 64,
            z: 19
        }));
        assert!(!f.contains(Position {
            x: i32::MAX,
            ..center
        }));
        for x in -21..=-11 {
            for y in 59..=69 {
                for z in 10..=20 {
                    if (x + 16_i32).pow(2) + (y - 64_i32).pow(2) + (z - 15_i32).pow(2) <= 25 {
                        assert!(f.sections.contains(&[x & !15, y & !15, z & !15]));
                    }
                }
            }
        }
    }
}
