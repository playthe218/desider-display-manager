//! DDM system configuration (`/etc/desider/desider-display-manager.conf`).

use std::fs;
use std::path::{Path, PathBuf};

/// System-wide settings from `/etc/desider/desider-display-manager.conf`.
#[derive(Debug, Clone)]
pub struct SystemConfig {
    pub background: Option<PathBuf>,
    pub banner_text: String,
    pub disable_user_list: bool,
    pub autologin_user: Option<String>,
    pub autologin_session: Option<String>,
    pub uid_min: u32,
    pub uid_max: u32,
}

const SYSTEM_CONFIG_PATH: &str = "/etc/desider/desider-display-manager.conf";
const DEFAULT_UID_MIN: u32 = 1000;
/// By default allow every regular UID above `uid_min`, including systemd
/// homed (60001–60513) and high UIDs from sssd/AD.
const DEFAULT_UID_MAX: u32 = u32::MAX;

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            background: None,
            banner_text: String::new(),
            disable_user_list: false,
            autologin_user: None,
            autologin_session: None,
            uid_min: DEFAULT_UID_MIN,
            uid_max: DEFAULT_UID_MAX,
        }
    }
}

/// A shell is usable for login unless it is empty, nologin or false.
pub fn shell_allowed(shell: &str) -> bool {
    if shell.trim().is_empty() {
        return false;
    }
    let name = Path::new(shell)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    !matches!(name, "nologin" | "false")
}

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

    pub fn includes_uid(&self, uid: u32) -> bool {
        uid >= self.uid_min && uid <= self.uid_max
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
             AutologinSession=desider.desktop\n\
             UidMin=1000\n\
             UidMax=200000\n",
        );
        assert_eq!(config.background, Some(PathBuf::from("/usr/share/bg.png")));
        assert_eq!(config.banner_text, "AUTHORIZED ACCESS ONLY");
        assert!(config.disable_user_list);
        assert_eq!(config.autologin_user.as_deref(), Some("alice"));
        assert_eq!(config.autologin_session.as_deref(), Some("desider.desktop"));
        assert!(config.includes_uid(60100));
        assert!(config.includes_uid(200000));
        assert!(!config.includes_uid(999));
        assert!(!config.includes_uid(200001));
    }

    #[test]
    fn disabled_flags_default_off() {
        let config = SystemConfig::parse(
            "#BannerText=\"hidden\"\nDisableUserList=0\nBannerText=unquoted\n",
        );
        assert!(!config.disable_user_list);
        assert!(config.banner_text.is_empty());
        // Defaults cover homed (60001–60513) and high sssd/AD UIDs.
        assert!(config.includes_uid(60100));
        assert!(config.includes_uid(200000));
    }

    #[test]
    fn shell_policy_rejects_nologin_and_false() {
        assert!(!super::shell_allowed("/usr/bin/nologin"));
        assert!(!super::shell_allowed("/usr/sbin/nologin"));
        assert!(!super::shell_allowed("/bin/false"));
        assert!(!super::shell_allowed(""));
        assert!(super::shell_allowed("/bin/bash"));
        assert!(super::shell_allowed("/usr/bin/git-shell"));
    }
}
