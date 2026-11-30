use serde::{Deserialize, Serialize};

use crate::settings::NavigationSettings;

/// Runtime settings shared by the in-game adapter and optional control transports.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct SextantConfig {
    pub api_enabled: bool,
    pub api_host: String,
    pub api_port: u16,
    pub api_key: Option<String>,
    pub http_enabled: bool,
    pub websocket_enabled: bool,
    pub navigation: NavigationSettings,
}

impl Default for SextantConfig {
    fn default() -> Self {
        Self {
            api_enabled: false,
            api_host: "127.0.0.1".to_owned(),
            api_port: 8765,
            api_key: None,
            http_enabled: true,
            websocket_enabled: true,
            navigation: NavigationSettings::default(),
        }
    }
}

impl SextantConfig {
    pub fn from_env() -> Self {
        let mut config = Self::default();
        config.api_enabled = std::env::var("SEXTANT_API")
            .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
        if let Ok(host) = std::env::var("SEXTANT_API_HOST") {
            config.api_host = host;
        }
        if let Some(port) = std::env::var("SEXTANT_API_PORT")
            .ok()
            .and_then(|value| value.parse().ok())
        {
            config.api_port = port;
        }
        config.http_enabled = bool_env("SEXTANT_API_HTTP", config.http_enabled);
        config.websocket_enabled = bool_env("SEXTANT_API_WEBSOCKET", config.websocket_enabled);
        config.api_key = std::env::var("SEXTANT_API_KEY")
            .ok()
            .filter(|key| !key.is_empty());
        config
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.api_port == 0 {
            return Err(ConfigError::InvalidPort);
        }
        if self.api_enabled && self.api_host.trim().is_empty() {
            return Err(ConfigError::EmptyHost);
        }
        if self.api_enabled && !self.http_enabled && !self.websocket_enabled {
            return Err(ConfigError::NoTransport);
        }
        if self.navigation.max_search_nodes == 0 {
            return Err(ConfigError::ZeroSearchBudget);
        }
        Ok(())
    }
}

fn bool_env(name: &str, default: bool) -> bool {
    match std::env::var(name).ok().as_deref() {
        Some(value) if value.eq_ignore_ascii_case("true") || value == "1" => true,
        Some(value) if value.eq_ignore_ascii_case("false") || value == "0" => false,
        _ => default,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    InvalidPort,
    EmptyHost,
    NoTransport,
    ZeroSearchBudget,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_the_api_off_and_bind_to_loopback() {
        let config = SextantConfig::default();
        assert!(!config.api_enabled);
        assert_eq!(config.api_host, "127.0.0.1");
        assert!(config.validate().is_ok());
    }

    #[test]
    fn enabled_api_requires_a_transport() {
        let config = SextantConfig {
            api_enabled: true,
            http_enabled: false,
            websocket_enabled: false,
            ..SextantConfig::default()
        };
        assert_eq!(config.validate(), Err(ConfigError::NoTransport));
    }

    #[test]
    fn defaults_are_the_source_for_environment_configuration() {
        let config = SextantConfig::default();
        assert_eq!(config.api_host, "127.0.0.1");
        assert_eq!(config.api_port, 8765);
    }
}
