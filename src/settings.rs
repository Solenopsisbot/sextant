use serde::{Deserialize, Serialize};

/// Navigation settings use Baritone-compatible names so existing profiles can be translated without a
/// second vocabulary. The values are consumed by the clean-room planner and action executor.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct NavigationSettings {
    #[serde(rename = "chatControl")]
    pub chat_control: bool,
    #[serde(rename = "prefixControl")]
    pub prefix_control: bool,
    #[serde(rename = "allowBreak")]
    pub allow_break: bool,
    #[serde(rename = "allowPlace")]
    pub allow_place: bool,
    #[serde(rename = "allowInventory")]
    pub allow_inventory: bool,
    #[serde(rename = "allowSprint")]
    pub allow_sprint: bool,
    #[serde(rename = "sprintAscends")]
    pub sprint_ascends: bool,
    #[serde(rename = "sprintJumping")]
    pub sprint_jumping: bool,
    #[serde(rename = "sprintJumpingDiagonals")]
    pub sprint_jumping_diagonals: bool,
    #[serde(rename = "allowJump")]
    pub allow_jump: bool,
    #[serde(rename = "assumeStep")]
    pub assume_step: bool,
    #[serde(rename = "allowParkour")]
    pub allow_parkour: bool,
    #[serde(rename = "allowParkourAscend")]
    pub allow_parkour_ascend: bool,
    #[serde(rename = "allowDownward")]
    pub allow_downward: bool,
    #[serde(rename = "allowDiagonalAscend")]
    pub allow_diagonal_ascend: bool,
    #[serde(rename = "allowDiagonalDescend")]
    pub allow_diagonal_descend: bool,
    #[serde(rename = "allowWater")]
    pub allow_water: bool,
    #[serde(rename = "allowLava")]
    pub allow_lava: bool,
    #[serde(rename = "legitMine")]
    pub legit_mine: bool,
    #[serde(rename = "maxFallHeight")]
    pub max_fall_height: u32,
    #[serde(rename = "maxSearchNodes")]
    pub max_search_nodes: usize,
    #[serde(rename = "followRadius")]
    pub follow_radius: u32,
    #[serde(rename = "followOffsetDistance")]
    pub follow_offset_distance: f64,
    #[serde(rename = "followOffsetDirection")]
    pub follow_offset_direction: f32,
    #[serde(rename = "followTargetMaxDistance")]
    pub follow_target_max_distance: u32,
    #[serde(rename = "axisHeight")]
    pub axis_height: i32,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        Self {
            chat_control: false,
            prefix_control: true,
            allow_break: true,
            allow_place: true,
            allow_inventory: true,
            allow_sprint: true,
            sprint_ascends: true,
            sprint_jumping: false,
            sprint_jumping_diagonals: true,
            allow_jump: true,
            assume_step: false,
            allow_parkour: false,
            allow_parkour_ascend: true,
            allow_downward: true,
            allow_diagonal_ascend: false,
            allow_diagonal_descend: false,
            allow_water: false,
            allow_lava: false,
            legit_mine: false,
            max_fall_height: 3,
            max_search_nodes: 100_000,
            follow_radius: 3,
            follow_offset_distance: 0.0,
            follow_offset_direction: 0.0,
            follow_target_max_distance: 0,
            axis_height: 120,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    Bool(bool),
    Number(f64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingError {
    Unknown,
    InvalidValue,
}

impl NavigationSettings {
    pub fn validate(&self) -> Result<(), SettingError> {
        if self.max_search_nodes == 0
            || !self.follow_offset_distance.is_finite()
            || self.follow_offset_distance < 0.0
            || !self.follow_offset_direction.is_finite()
        {
            return Err(SettingError::InvalidValue);
        }
        Ok(())
    }

    pub fn names() -> &'static [&'static str] {
        SETTING_NAMES
    }

    pub fn modified_names(&self) -> Vec<&'static str> {
        let defaults = Self::default();
        SETTING_NAMES
            .iter()
            .copied()
            .filter(|name| self.get(name) != defaults.get(name))
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<SettingValue> {
        match canonical_name(name)? {
            "chatControl" => Some(SettingValue::Bool(self.chat_control)),
            "prefixControl" => Some(SettingValue::Bool(self.prefix_control)),
            "allowBreak" => Some(SettingValue::Bool(self.allow_break)),
            "allowPlace" => Some(SettingValue::Bool(self.allow_place)),
            "allowInventory" => Some(SettingValue::Bool(self.allow_inventory)),
            "allowSprint" => Some(SettingValue::Bool(self.allow_sprint)),
            "sprintAscends" => Some(SettingValue::Bool(self.sprint_ascends)),
            "sprintJumping" => Some(SettingValue::Bool(self.sprint_jumping)),
            "sprintJumpingDiagonals" => Some(SettingValue::Bool(self.sprint_jumping_diagonals)),
            "allowJump" => Some(SettingValue::Bool(self.allow_jump)),
            "assumeStep" => Some(SettingValue::Bool(self.assume_step)),
            "allowParkour" => Some(SettingValue::Bool(self.allow_parkour)),
            "allowParkourAscend" => Some(SettingValue::Bool(self.allow_parkour_ascend)),
            "allowDownward" => Some(SettingValue::Bool(self.allow_downward)),
            "allowDiagonalAscend" => Some(SettingValue::Bool(self.allow_diagonal_ascend)),
            "allowDiagonalDescend" => Some(SettingValue::Bool(self.allow_diagonal_descend)),
            "allowWater" => Some(SettingValue::Bool(self.allow_water)),
            "allowLava" => Some(SettingValue::Bool(self.allow_lava)),
            "legitMine" => Some(SettingValue::Bool(self.legit_mine)),
            "maxFallHeight" => Some(SettingValue::Number(self.max_fall_height as f64)),
            "maxSearchNodes" => Some(SettingValue::Number(self.max_search_nodes as f64)),
            "followRadius" => Some(SettingValue::Number(self.follow_radius as f64)),
            "followOffsetDistance" => Some(SettingValue::Number(self.follow_offset_distance)),
            "followOffsetDirection" => {
                Some(SettingValue::Number(self.follow_offset_direction as f64))
            }
            "followTargetMaxDistance" => {
                Some(SettingValue::Number(self.follow_target_max_distance as f64))
            }
            "axisHeight" => Some(SettingValue::Number(self.axis_height as f64)),
            _ => None,
        }
    }

    pub fn set(&mut self, name: &str, value: SettingValue) -> Result<(), SettingError> {
        let name = canonical_name(name).ok_or(SettingError::Unknown)?;
        match (name, value) {
            ("chatControl", SettingValue::Bool(value)) => self.chat_control = value,
            ("prefixControl", SettingValue::Bool(value)) => self.prefix_control = value,
            ("allowBreak", SettingValue::Bool(value)) => self.allow_break = value,
            ("allowPlace", SettingValue::Bool(value)) => self.allow_place = value,
            ("allowInventory", SettingValue::Bool(value)) => self.allow_inventory = value,
            ("allowSprint", SettingValue::Bool(value)) => self.allow_sprint = value,
            ("sprintAscends", SettingValue::Bool(value)) => self.sprint_ascends = value,
            ("sprintJumping", SettingValue::Bool(value)) => self.sprint_jumping = value,
            ("sprintJumpingDiagonals", SettingValue::Bool(value)) => {
                self.sprint_jumping_diagonals = value
            }
            ("allowJump", SettingValue::Bool(value)) => self.allow_jump = value,
            ("assumeStep", SettingValue::Bool(value)) => self.assume_step = value,
            ("allowParkour", SettingValue::Bool(value)) => self.allow_parkour = value,
            ("allowParkourAscend", SettingValue::Bool(value)) => self.allow_parkour_ascend = value,
            ("allowDownward", SettingValue::Bool(value)) => self.allow_downward = value,
            ("allowDiagonalAscend", SettingValue::Bool(value)) => {
                self.allow_diagonal_ascend = value
            }
            ("allowDiagonalDescend", SettingValue::Bool(value)) => {
                self.allow_diagonal_descend = value
            }
            ("allowWater", SettingValue::Bool(value)) => self.allow_water = value,
            ("allowLava", SettingValue::Bool(value)) => self.allow_lava = value,
            ("legitMine", SettingValue::Bool(value)) => self.legit_mine = value,
            ("maxFallHeight", SettingValue::Number(value))
                if value.is_finite()
                    && (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.max_fall_height = value as u32
            }
            ("maxSearchNodes", SettingValue::Number(value))
                if value.is_finite()
                    && (1.0..=usize::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.max_search_nodes = value as usize
            }
            ("followRadius", SettingValue::Number(value))
                if value.is_finite()
                    && (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.follow_radius = value as u32
            }
            ("followOffsetDistance", SettingValue::Number(value))
                if value.is_finite() && value >= 0.0 =>
            {
                self.follow_offset_distance = value
            }
            ("followOffsetDirection", SettingValue::Number(value))
                if value.is_finite() && (f32::MIN as f64..=f32::MAX as f64).contains(&value) =>
            {
                self.follow_offset_direction = value as f32
            }
            ("followTargetMaxDistance", SettingValue::Number(value))
                if value.is_finite()
                    && (0.0..=u32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.follow_target_max_distance = value as u32
            }
            ("axisHeight", SettingValue::Number(value))
                if value.is_finite()
                    && (i32::MIN as f64..=i32::MAX as f64).contains(&value)
                    && value.fract() == 0.0 =>
            {
                self.axis_height = value as i32
            }
            (name, _) if self.get(name).is_some() => return Err(SettingError::InvalidValue),
            _ => return Err(SettingError::Unknown),
        }
        Ok(())
    }

    pub fn toggle(&mut self, name: &str) -> Result<(), SettingError> {
        match self.get(name) {
            Some(SettingValue::Bool(value)) => self.set(name, SettingValue::Bool(!value)),
            Some(SettingValue::Number(_)) => Err(SettingError::InvalidValue),
            None => Err(SettingError::Unknown),
        }
    }
}

const SETTING_NAMES: &[&str] = &[
    "chatControl",
    "prefixControl",
    "allowBreak",
    "allowPlace",
    "allowInventory",
    "allowSprint",
    "sprintAscends",
    "sprintJumping",
    "sprintJumpingDiagonals",
    "allowJump",
    "assumeStep",
    "allowParkour",
    "allowParkourAscend",
    "allowDownward",
    "allowDiagonalAscend",
    "allowDiagonalDescend",
    "allowWater",
    "allowLava",
    "legitMine",
    "maxFallHeight",
    "maxSearchNodes",
    "followRadius",
    "followOffsetDistance",
    "followOffsetDirection",
    "followTargetMaxDistance",
    "axisHeight",
];

fn canonical_name(name: &str) -> Option<&'static str> {
    SETTING_NAMES
        .iter()
        .copied()
        .into_iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_with_baritone_names() {
        let mut settings = NavigationSettings::default();
        settings
            .set("allowBreak", SettingValue::Bool(false))
            .unwrap();
        assert_eq!(settings.get("allowBreak"), Some(SettingValue::Bool(false)));
        assert_eq!(settings.get("allowWater"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("allowInventory"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(settings.get("legitMine"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("sprintAscends"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            settings.get("sprintJumping"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(
            settings.get("sprintJumpingDiagonals"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(settings.get("assumeStep"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("allowParkour"),
            Some(SettingValue::Bool(false))
        );
        assert_eq!(
            settings.get("allowParkourAscend"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            settings.get("followRadius"),
            Some(SettingValue::Number(3.0))
        );
        assert_eq!(
            settings.get("followOffsetDistance"),
            Some(SettingValue::Number(0.0))
        );
        assert_eq!(
            settings.get("followTargetMaxDistance"),
            Some(SettingValue::Number(0.0))
        );
        assert_eq!(
            settings.get("axisHeight"),
            Some(SettingValue::Number(120.0))
        );
        assert_eq!(settings.get("chatControl"), Some(SettingValue::Bool(false)));
        assert_eq!(
            settings.get("allowDownward"),
            Some(SettingValue::Bool(true))
        );
        assert_eq!(
            settings.get("allowDiagonalDescend"),
            Some(SettingValue::Bool(false))
        );
        settings
            .set("allowWater", SettingValue::Bool(true))
            .unwrap();
        assert_eq!(settings.get("allowWater"), Some(SettingValue::Bool(true)));
        settings.set("legitMine", SettingValue::Bool(true)).unwrap();
        assert_eq!(settings.get("legitMine"), Some(SettingValue::Bool(true)));
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains("allowBreak"));
        assert!(!json.contains("allow_break"));
    }

    #[test]
    fn unknown_and_wrong_type_settings_are_rejected() {
        let mut settings = NavigationSettings::default();
        assert_eq!(
            settings.set("unknown", SettingValue::Bool(true)),
            Err(SettingError::Unknown)
        );
        assert_eq!(
            settings.set("allowBreak", SettingValue::Number(1.0)),
            Err(SettingError::InvalidValue)
        );
        assert_eq!(
            settings.set("maxSearchNodes", SettingValue::Number(1.5)),
            Err(SettingError::InvalidValue)
        );
        settings.toggle("allowBreak").unwrap();
        assert_eq!(settings.get("allowBreak"), Some(SettingValue::Bool(false)));
        assert!(settings.modified_names().contains(&"allowBreak"));
        assert_eq!(
            settings.toggle("maxSearchNodes"),
            Err(SettingError::InvalidValue)
        );
        settings
            .set("followRadius", SettingValue::Number(5.0))
            .unwrap();
        assert_eq!(
            settings.get("followRadius"),
            Some(SettingValue::Number(5.0))
        );
        assert!(settings.modified_names().contains(&"followRadius"));
        settings
            .set("followOffsetDistance", SettingValue::Number(4.5))
            .unwrap();
        settings
            .set("followOffsetDirection", SettingValue::Number(90.0))
            .unwrap();
        assert_eq!(
            settings.get("followOffsetDirection"),
            Some(SettingValue::Number(90.0))
        );
        settings
            .set("followTargetMaxDistance", SettingValue::Number(24.0))
            .unwrap();
        assert_eq!(
            settings.get("followTargetMaxDistance"),
            Some(SettingValue::Number(24.0))
        );
        settings
            .set("axisHeight", SettingValue::Number(-32.0))
            .unwrap();
        assert_eq!(
            settings.get("axisHeight"),
            Some(SettingValue::Number(-32.0))
        );
        settings
            .set("ALLOWBREAK", SettingValue::Bool(true))
            .unwrap();
        assert_eq!(settings.get("allowbreak"), Some(SettingValue::Bool(true)));
    }

    #[test]
    fn full_settings_validation_rejects_invalid_search_and_offset_values() {
        let mut settings = NavigationSettings::default();
        assert!(settings.validate().is_ok());
        settings.max_search_nodes = 0;
        assert_eq!(settings.validate(), Err(SettingError::InvalidValue));
        settings.max_search_nodes = 1;
        settings.follow_offset_distance = -1.0;
        assert_eq!(settings.validate(), Err(SettingError::InvalidValue));
        settings.follow_offset_distance = f64::NAN;
        assert_eq!(settings.validate(), Err(SettingError::InvalidValue));
    }
}
