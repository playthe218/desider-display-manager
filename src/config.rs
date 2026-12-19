//! DDM configuration file (`~/.config/desider/display-manager.conf`).

use std::fs;
use std::path::PathBuf;

/// System-wide settings from `/etc/desider/desider-display-manager.conf`.
#[derive(Debug, Clone, Default)]
pub struct SystemConfig {
    pub background: Option<PathBuf>,
    pub banner_enabled: bool,
    pub banner_text: String,
    pub banner_image: Option<PathBuf>,
    pub password_only: bool,
}

const SYSTEM_CONFIG_PATH: &str = "/etc/desider/desider-display-manager.conf";

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

impl SystemConfig {
    pub fn load() -> Self {
        match fs::read_to_string(SYSTEM_CONFIG_PATH) {
            Ok(text) => Self::parse(&text),
            Err(_) => Self::default(),
        }
    }

    fn parse(text: &str) -> Self {
        let mut config = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches('"').trim_matches('\'').trim();
            match key.trim() {
                "BACKGROUND" if !value.is_empty() => {
                    config.background = Some(PathBuf::from(value));
                }
                "BANNER_ENABLED" => config.banner_enabled = parse_bool(value),
                "BANNER_TEXT" => config.banner_text = value.to_string(),
                "BANNER_IMAGE" if !value.is_empty() => {
                    config.banner_image = Some(PathBuf::from(value));
                }
                "PASSWORD_ONLY" => config.password_only = parse_bool(value),
                _ => {}
            }
        }
        config
    }
}

/// Which accounts the greeter shows.
#[derive(Debug, Clone)]
pub struct Config {
    /// Inclusive lower bound of shown UIDs.
    pub uid_min: u32,
    /// Inclusive upper bound of shown UIDs.
    pub uid_max: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            uid_min: 1000,
            uid_max: 60000,
        }
    }
}

const DEFAULT_FILE: &str = "# Desider Display Manager configuration\n\
#\n\
# Inclusive range of user ids shown on the greeter.\n\
# Narrow it if you only want some accounts.\n\
uid_min=1000\n\
uid_max=60000\n";

/// The old default file (only uid 1000).  Existing installs are migrated.
const OLD_DEFAULT_FILE: &str = "# Desider Display Manager configuration\n\
#\n\
# Inclusive range of user ids shown on the greeter.  Widen it, e.g. set\n\
# uid_max=60000 to show every normal account.\n\
uid_min=1000\n\
uid_max=1000\n";

pub fn path() -> PathBuf {
    desider::config::config_dir().join("display-manager.conf")
}

impl Config {
    /// Load the config, creating a commented default file on first run.
    pub fn load() -> Self {
        let path = path();
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&path, DEFAULT_FILE);
            return Self::default();
        }

        let mut config = Self::default();
        let Ok(text) = fs::read_to_string(&path) else {
            return config;
        };

        // Upgrade the original "uid 1000 only" default so existing installs
        // start showing every normal account.
        if text.trim() == OLD_DEFAULT_FILE.trim() {
            let _ = fs::write(&path, DEFAULT_FILE);
            return config;
        }

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "uid_min" => {
                    if let Ok(parsed) = value.parse() {
                        config.uid_min = parsed;
                    }
                }
                "uid_max" => {
                    if let Ok(parsed) = value.parse() {
                        config.uid_max = parsed;
                    }
                }
                _ => {}
            }
        }

        if config.uid_min > config.uid_max {
            config.uid_max = config.uid_min;
        }
        config
    }

    pub fn includes(&self, uid: u32) -> bool {
        uid >= self.uid_min && uid <= self.uid_max
    }
}

#[cfg(test)]
mod tests {
    use super::SystemConfig;
    use std::path::PathBuf;

    #[test]
    fn parses_system_config() {
        let config = SystemConfig::parse(
            "# comment\n\
             BACKGROUND=\"/usr/share/bg.png\"\n\
             BANNER_ENABLED=yes\n\
             BANNER_TEXT=欢迎使用\\nDesider\n\
             BANNER_IMAGE=/usr/share/banner.png\n\
             PASSWORD_ONLY=on\n",
        );
        assert_eq!(config.background, Some(PathBuf::from("/usr/share/bg.png")));
        assert!(config.banner_enabled);
        assert_eq!(config.banner_text, "欢迎使用\\nDesider");
        assert_eq!(config.banner_image, Some(PathBuf::from("/usr/share/banner.png")));
        assert!(config.password_only);
    }

    #[test]
    fn disabled_flags_default_off() {
        let config = SystemConfig::parse("BANNER_ENABLED=false\nPASSWORD_ONLY=0\n");
        assert!(!config.banner_enabled);
        assert!(!config.password_only);
        assert!(config.banner_text.is_empty());
    }
}
