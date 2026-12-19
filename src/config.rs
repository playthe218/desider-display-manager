//! DDM configuration file (`~/.config/desider/display-manager.conf`).

use std::fs;
use std::path::PathBuf;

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
