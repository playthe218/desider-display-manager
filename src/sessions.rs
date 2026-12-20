//! DDM-specific logind queries.
//!
//! Generic session listing lives in `desider::logind`; this module adds the
//! queries that know about DDM's PAM service and greeter session.

use zbus::blocking::Connection;

pub use desider::logind::Session;

/// PAM services opened by DDM for user sessions.
const DDM_USER_SERVICES: [&str; 2] = ["desider-session", "desider-session-x11"];

fn is_ddm_user_service(service: &str) -> bool {
    DDM_USER_SERVICES.contains(&service)
}

fn blocks_greeter(session: &Session) -> bool {
    session.class == "user" && is_ddm_user_service(&session.service)
}

/// Whether the display manager already has a local user session running.
///
/// Only sessions opened through DDM's own PAM services count: SSH, remote
/// desktop and other non-local sessions must not keep the greeter from
/// starting.
pub fn user_sessions_active(connection: &Connection) -> Option<bool> {
    let sessions = desider::logind::list(connection)?;
    Some(sessions.iter().any(blocks_greeter))
}

/// The logind session belonging to `user`'s DDM login on `tty`.
///
/// The exact terminal is preferred.  Some PAM/systemd combinations do not
/// record the TTY, so a session opened through the DDM PAM service for that
/// user also counts.
pub fn find_login(connection: &Connection, user: &str, tty: &str) -> Option<Session> {
    let sessions = desider::logind::list(connection)?;
    sessions
        .iter()
        .find(|session| session.user == user && session.tty == tty)
        .or_else(|| {
            sessions.iter().find(|session| {
                session.user == user
                    && session.class == "user"
                    && is_ddm_user_service(&session.service)
            })
        })
        .cloned()
}

/// The running greeter session.
pub fn find_greeter(connection: &Connection) -> Option<Session> {
    let sessions = desider::logind::list(connection)?;
    sessions
        .iter()
        .find(|session| session.class == "greeter")
        .cloned()
        .or_else(|| {
            sessions
                .iter()
                .find(|session| session.service == "desider-greeter")
                .cloned()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(class: &str, service: &str) -> Session {
        Session {
            id: "1".into(),
            user: "someone".into(),
            tty: String::new(),
            vt_nr: 0,
            class: class.into(),
            service: service.into(),
        }
    }

    #[test]
    fn remote_sessions_do_not_block_the_greeter() {
        assert!(!blocks_greeter(&session("user", "sshd")));
        assert!(blocks_greeter(&session("user", "desider-session")));
        assert!(blocks_greeter(&session("user", "desider-session-x11")));
        assert!(!blocks_greeter(&session("greeter", "desider-greeter")));
    }
}
