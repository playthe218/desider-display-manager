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

/// Whether the display manager already has a user session running.
///
/// Used to keep the greeter from starting while somebody is logged in.
pub fn user_sessions_active(connection: &Connection) -> Option<bool> {
    let sessions = desider::logind::list(connection)?;
    Some(sessions.iter().any(|session| session.class == "user"))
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
