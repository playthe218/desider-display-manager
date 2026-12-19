//! DDM configuration file (`~/.config/desider/display-manager.conf`).

use std::fs;
use std::path::PathBuf;

/// System-wide settings from `/etc/desider/desider-display-manager.conf`.
#[derive(Debug, Clone, Default)]
pub struct SystemConfig {
    pub background: Option<PathBuf>,
    pub banner_text: String,
    pub disable_user_list: bool,
    pub autologin_user: Option<String>,
    pub autologin_session: Option<String>,
}

const SYSTEM_CONFIG_PATH: &str = "/etc/desider/desider-display-manager.conf";

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn parse_quoted(value: &str) -> Option<String> {
    let value = value.trim();
    let bytes = value.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if (quote == b'"' || quote == b'\'') && bytes[bytes.len() - 1] == quote {
        Some(value[1..value.len() - 1].to_string())
    } else {
        None
    }
}

fn unquote(value: &str) -> String {
    parse_quoted(value).unwrap_or_else(|| value.to_string())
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
            let value = value.trim();
            match key.trim() {
                "Background" | "BACKGROUND" if !value.is_empty() => {
                    config.background = Some(PathBuf::from(unquote(value)));
                }
                "BannerText" => {
                    if let Some(text) = parse_quoted(value) {
                        config.banner_text = text;
                    }
                }
                "DisableUserList" | "PASSWORD_ONLY" => {
                    config.disable_user_list = parse_bool(value)
                }
                "AutologinUser" | "AUTOLOGIN_USER" if !value.is_empty() => {
                    config.autologin_user = Some(unquote(value));
                }
                "AutologinSession" | "AUTOLOGIN_SESSION" if !value.is_empty() => {
                    config.autologin_session = Some(unquote(value));
                }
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
UidMin=1000\n\
UidMax=60000\n";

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
                "UidMin" | "uid_min" => {
                    if let Ok(parsed) = value.parse() {
                        config.uid_min = parsed;
                    }
                }
                "UidMax" | "uid_max" => {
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
             Background=\"/usr/share/bg.png\"\n\
             BannerText=\"AUTHORIZED ACCESS ONLY\"\n\
             DisableUserList=on\n\
             AutologinUser=alice\n\
             AutologinSession=desider.desktop\n",
        );
        assert_eq!(config.background, Some(PathBuf::from("/usr/share/bg.png")));
        assert_eq!(config.banner_text, "AUTHORIZED ACCESS ONLY");
        assert!(config.disable_user_list);
        assert_eq!(config.autologin_user.as_deref(), Some("alice"));
        assert_eq!(config.autologin_session.as_deref(), Some("desider.desktop"));
    }

    #[test]
    fn disabled_flags_default_off() {
        let config = SystemConfig::parse(
            "#BannerText=\"hidden\"\nDisableUserList=0\nBannerText=unquoted\n",
        );
        assert!(!config.disable_user_list);
        assert!(config.banner_text.is_empty());
    }
}
