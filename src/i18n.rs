//! Small built-in localization layer for the greeter.
//!
//! English is the fallback language; Chinese is used for `zh*` locales.

use std::sync::OnceLock;

use crate::auth_client::PowerAction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    pub fn from_locale(locale: &str) -> Self {
        let locale = locale
            .split(':')
            .next()
            .unwrap_or("")
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if locale == "zh" || locale.starts_with("zh_") || locale.starts_with("zh-") {
            Self::Zh
        } else {
            Self::En
        }
    }

    pub fn detect() -> Self {
        for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
            if let Ok(value) = std::env::var(key) {
                if !value.is_empty() {
                    return Self::from_locale(&value);
                }
            }
        }
        Self::En
    }
}

pub fn current_lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(Lang::detect)
}

#[derive(Clone, Copy, Debug)]
pub enum Key {
    TestMode,
    TestModeTooltip,
    DefaultUserName,
    UsernamePlaceholder,
    PasswordPlaceholder,
    Login,
    Unavailable,
    TestVerified,
    SessionStartTimeout,
    CapsLockOn,
    SelectSession,
    Continue,
    Cancel,
    TestPowerBlocked,
    OtherUser,
    AuthServiceUnavailable,
    AuthBackendUnavailable,
}

/// Translate a static string.  English is the fallback for every key.
pub fn text(lang: Lang, key: Key) -> &'static str {
    match (lang, key) {
        (Lang::Zh, Key::TestMode) => "测试模式",
        (_, Key::TestMode) => "Test mode",
        (Lang::Zh, Key::TestModeTooltip) => "Desider 不会对您的设备作任何改变",
        (_, Key::TestModeTooltip) => "Desider will not make any changes to your device",
        (Lang::Zh, Key::DefaultUserName) => "Desider 用户",
        (_, Key::DefaultUserName) => "Desider User",
        (Lang::Zh, Key::UsernamePlaceholder) => "输入用户名",
        (_, Key::UsernamePlaceholder) => "Username",
        (Lang::Zh, Key::PasswordPlaceholder) => "输入密码",
        (_, Key::PasswordPlaceholder) => "Password",
        (Lang::Zh, Key::Login) => "登录",
        (_, Key::Login) => "Log in",
        (Lang::Zh, Key::Unavailable) => "不可用",
        (_, Key::Unavailable) => "Unavailable",
        (Lang::Zh, Key::TestVerified) => "验证通过 · 测试模式不启动会话",
        (_, Key::TestVerified) => "Verified · test mode does not start a session",
        (Lang::Zh, Key::SessionStartTimeout) => "会话启动超时",
        (_, Key::SessionStartTimeout) => "Session start timed out",
        (Lang::Zh, Key::CapsLockOn) => "大写锁定已开启",
        (_, Key::CapsLockOn) => "Caps Lock is on",
        (Lang::Zh, Key::SelectSession) => "选择会话",
        (_, Key::SelectSession) => "Choose session",
        (Lang::Zh, Key::Continue) => "继续",
        (_, Key::Continue) => "Continue",
        (Lang::Zh, Key::Cancel) => "取消",
        (_, Key::Cancel) => "Cancel",
        (Lang::Zh, Key::TestPowerBlocked) => "在测试模式下不会继续",
        (_, Key::TestPowerBlocked) => "Not continuing in test mode",
        (Lang::Zh, Key::OtherUser) => "其它",
        (_, Key::OtherUser) => "Other",
        (Lang::Zh, Key::AuthServiceUnavailable) => {
            "认证服务不可用：desider-display-manager.service 未运行或拒绝访问"
        }
        (_, Key::AuthServiceUnavailable) => {
            "Authentication service unavailable: desider-display-manager.service is not running or access was denied"
        }
        (Lang::Zh, Key::AuthBackendUnavailable) => "认证后端不可用",
        (_, Key::AuthBackendUnavailable) => "Authentication backend unavailable",
    }
}

/// Translate a static string using the greeter's current language.
pub fn t(key: Key) -> &'static str {
    text(current_lang(), key)
}

pub fn power_label(lang: Lang, action: PowerAction) -> &'static str {
    match (lang, action) {
        (Lang::Zh, PowerAction::Shutdown) => "关机",
        (Lang::Zh, PowerAction::Reboot) => "重启",
        (Lang::Zh, PowerAction::Suspend) => "挂起",
        (_, PowerAction::Shutdown) => "Shut down",
        (_, PowerAction::Reboot) => "Restart",
        (_, PowerAction::Suspend) => "Suspend",
    }
}

pub fn power_phrase(lang: Lang, action: PowerAction) -> &'static str {
    match (lang, action) {
        (Lang::Zh, PowerAction::Shutdown) => "关机",
        (Lang::Zh, PowerAction::Reboot) => "重启",
        (Lang::Zh, PowerAction::Suspend) => "挂起",
        (_, PowerAction::Shutdown) => "shut down",
        (_, PowerAction::Reboot) => "restart",
        (_, PowerAction::Suspend) => "suspend",
    }
}

pub fn power_confirm(lang: Lang, action: PowerAction) -> String {
    match lang {
        Lang::Zh => format!(
            "已有用户登录，如果现在{}，他们将\n丢失未保存的数据。即使这样也要继续吗？",
            power_phrase(lang, action)
        ),
        Lang::En => format!(
            "Other users are logged in. If you {} now, they will\n\
             lose unsaved work. Continue anyway?",
            power_phrase(lang, action)
        ),
    }
}

pub fn power_confirm_unknown(lang: Lang, action: PowerAction) -> String {
    match lang {
        Lang::Zh => format!(
            "无法确认是否已有其他用户登录，现在{}可能会丢失未保存的数据。仍要继续吗？",
            power_phrase(lang, action)
        ),
        Lang::En => format!(
            "Could not determine whether other users are logged in. Continuing to {} now may \
             lose unsaved work. Continue anyway?",
            power_phrase(lang, action)
        ),
    }
}

pub fn power_failed(lang: Lang, action: PowerAction, error: &str) -> String {
    match lang {
        Lang::Zh => format!("{}失败：{error}", power_label(lang, action)),
        Lang::En => format!("Failed to {}: {error}", power_phrase(lang, action)),
    }
}

pub fn battery_tooltip(lang: Lang, percent: u8, charging: bool, plugged: bool) -> String {
    match (lang, charging, plugged) {
        (Lang::Zh, true, _) => format!("电池 {percent}% · 充电中"),
        (Lang::Zh, false, true) => format!("电池 {percent}% · 已接通电源"),
        (Lang::Zh, false, false) => format!("电池 {percent}%"),
        (_, true, _) => format!("Battery {percent}% · Charging"),
        (_, false, true) => format!("Battery {percent}% · Plugged in"),
        (_, false, false) => format!("Battery {percent}%"),
    }
}

pub fn retry_minutes(lang: Lang, minutes: u64) -> String {
    match lang {
        Lang::Zh => format!("请 {minutes} 分钟后再试"),
        Lang::En if minutes == 1 => "Try again in 1 minute".into(),
        Lang::En => format!("Try again in {minutes} minutes"),
    }
}

/// Live countdown for the full-screen security lockout (updated every second).
pub fn lockout_countdown(lang: Lang, seconds: u64) -> String {
    let minutes = seconds.div_ceil(60).max(1);
    retry_minutes(lang, minutes)
}

pub fn session_start_failed(lang: Lang, error: &str) -> String {
    match lang {
        Lang::Zh => format!("会话启动失败：{error}"),
        Lang::En => format!("Session failed to start: {error}"),
    }
}

const HELP_EN: &str = include_str!("../resources/help_en.txt");
const HELP_ZH: &str = include_str!("../resources/help_zh.txt");

pub fn help_text(version: &str) -> String {
    let template = match current_lang() {
        Lang::Zh => HELP_ZH,
        Lang::En => HELP_EN,
    };
    template.replace("{version}", version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_chinese_locales_and_falls_back_to_english() {
        assert_eq!(Lang::from_locale("zh_CN.UTF-8"), Lang::Zh);
        assert_eq!(Lang::from_locale("zh_TW.UTF-8"), Lang::Zh);
        assert_eq!(Lang::from_locale("zh"), Lang::Zh);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("fr_FR.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("C"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
    }

    #[test]
    fn english_is_the_fallback() {
        assert_eq!(text(Lang::En, Key::TestMode), "Test mode");
        assert_eq!(text(Lang::En, Key::Unavailable), "Unavailable");
        assert_eq!(text(Lang::Zh, Key::TestMode), "测试模式");
    }

    #[test]
    fn formats_messages_in_both_languages() {
        assert_eq!(lockout_countdown(Lang::Zh, 60), "请 1 分钟后再试");
        assert_eq!(lockout_countdown(Lang::En, 60), "Try again in 1 minute");
        assert_eq!(lockout_countdown(Lang::Zh, 300), "请 5 分钟后再试");
        assert_eq!(lockout_countdown(Lang::En, 300), "Try again in 5 minutes");
        assert_eq!(lockout_countdown(Lang::Zh, 3600), "请 60 分钟后再试");
        assert_eq!(
            lockout_countdown(Lang::En, 3600),
            "Try again in 60 minutes"
        );
        assert_eq!(
            session_start_failed(Lang::En, "boom"),
            "Session failed to start: boom"
        );
        assert_eq!(
            power_confirm(Lang::En, PowerAction::Shutdown),
            "Other users are logged in. If you shut down now, they will\n\
             lose unsaved work. Continue anyway?"
        );
        assert_eq!(
            battery_tooltip(Lang::En, 80, true, true),
            "Battery 80% · Charging"
        );
        assert!(HELP_EN.contains("Usage:"));
        assert!(HELP_ZH.contains("用法:"));
    }
}
