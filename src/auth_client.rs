//! Greeter-side client for the privileged `desider-ddmd` backend.
//!
//! The greeter never opens PAM or `/etc/shadow` itself: unprivileged it asks
//! the system D-Bus service; only a root-run greeter falls back to in-process
//! PAM (development/transitional).

use std::time::Duration;

use zbus::blocking::Connection;
use zbus::proxy;

const BUS_NAME: &str = "io.github.playthe218.DisplayManager";
const OBJECT_PATH: &str = "/io/github/playthe218/DisplayManager";
const INTERFACE: &str = "io.github.playthe218.DisplayManager";
const QUICK_TIMEOUT: Duration = Duration::from_secs(5);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);

/// Signals the daemon sends to the greeter.
#[proxy(
    interface = "io.github.playthe218.DisplayManager",
    default_service = "io.github.playthe218.DisplayManager",
    default_path = "/io/github/playthe218/DisplayManager"
)]
trait WakeSignals {
    #[zbus(signal)]
    fn greeter_wake(&self, reason: String) -> zbus::Result<()>;
}

enum BackendError {
    Unavailable,
    Denied,
    Rejected(String),
}

/// Backend power operations.
#[derive(Clone, Copy, Debug)]
pub enum PowerAction {
    Shutdown,
    Reboot,
    Suspend,
}

/// Authenticate `user` with `password` through the DDM backend.
///
/// On success returns the one-shot session token that `start_session` needs.
pub fn authenticate(user: &str, password: &str) -> Result<String, String> {
    match backend_authenticate(user, password) {
        Ok(token) => Ok(token),
        Err(BackendError::Rejected(message)) => Err(message),
        Err(BackendError::Unavailable) | Err(BackendError::Denied) => {
            if is_root() {
                desider::auth::authenticate(user, password)
                    .map(|()| String::new())
                    .map_err(|err| err.to_string())
            } else {
                Err(crate::i18n::t(crate::i18n::Key::AuthServiceUnavailable).into())
            }
        }
    }
}

/// Ask the backend to launch the user's session after a successful login.
pub fn start_session(user: &str, token: &str, exec: &str) -> Result<(), String> {
    let connection =
        bus().ok_or_else(|| crate::i18n::t(crate::i18n::Key::AuthBackendUnavailable))?;
    let reply = connection
        .call_method(
            Some(BUS_NAME),
            OBJECT_PATH,
            Some(INTERFACE),
            "StartSession",
            &(user, token, exec),
        )
        .map_err(|err| err.to_string())?;

    let (ok, message): (bool, String) = reply
        .body()
        .deserialize()
        .map_err(|err| err.to_string())?;
    if ok { Ok(()) } else { Err(message) }
}

/// Lock state plus remaining lockout seconds (0 = permanent/unavailable).
pub fn account_lock_info(user: &str) -> Option<(bool, u64)> {
    if let Some(connection) = quick_bus() {
        let result = connection.call_method(
            Some(BUS_NAME),
            OBJECT_PATH,
            Some(INTERFACE),
            "AccountLockInfo",
            &(user,),
        );
        if let Ok(reply) = result {
            if let Ok(info) = reply.body().deserialize::<(bool, u64)>() {
                return Some(info);
            }
        }
    }

    if let Some(status) = desider::auth::faillock_status(user) {
        return Some((true, status.remaining_secs));
    }
    let locked = desider::users::accounts_locked(user).unwrap_or(false)
        || desider::auth::account_locked(user).unwrap_or(false);
    Some((locked, 0))
}

/// Accounts logged in right now, through the backend when available and
/// logind directly otherwise.
///
/// `None` means "could not find out"; an empty list means nobody is logged
/// in (only the greeter is running).
pub fn logged_in_users() -> Option<Vec<String>> {
    if let Some(connection) = quick_bus() {
        if let Ok(reply) = connection.call_method(
            Some(BUS_NAME),
            OBJECT_PATH,
            Some(INTERFACE),
            "LoggedInUsers",
            &(),
        ) {
            if let Ok(users) = reply.body().deserialize::<Vec<String>>() {
                return Some(users);
            }
        }
    }

    let connection = desider::logind::connection()?;
    desider::logind::logged_in_users(&connection)
}

/// Shared security lockout: `(locked, remaining_secs, total_secs)`.
pub fn auth_lock_info() -> Option<(bool, u64, u64)> {
    let connection = quick_bus()?;
    let reply = connection
        .call_method(
            Some(BUS_NAME),
            OBJECT_PATH,
            Some(INTERFACE),
            "AuthLockInfo",
            &(),
        )
        .ok()?;
    reply.body().deserialize::<(bool, u64, u64)>().ok()
}

/// Watch for `GreeterWake` signals from the backend.
///
/// The returned channel yields `()` whenever a user session ended and the
/// greeter should go back to its initial state.
pub fn spawn_wake_watcher() -> Option<std::sync::mpsc::Receiver<()>> {
    let connection = bus()?;
    let (sender, receiver) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
        let Ok(proxy) = WakeSignalsProxyBlocking::new(&connection) else {
            return;
        };
        let Ok(signals) = proxy.receive_greeter_wake() else {
            return;
        };

        for _signal in signals {
            if sender.send(()).is_err() {
                break;
            }
        }
    });

    Some(receiver)
}


/// Ask the backend to shut down / reboot / suspend.
pub fn power(action: PowerAction) -> Result<(), String> {
    let method = match action {
        PowerAction::Shutdown => "PowerOff",
        PowerAction::Reboot => "Reboot",
        PowerAction::Suspend => "Suspend",
    };

    let connection =
        quick_bus().ok_or_else(|| crate::i18n::t(crate::i18n::Key::AuthBackendUnavailable))?;
    let reply = connection
        .call_method(Some(BUS_NAME), OBJECT_PATH, Some(INTERFACE), method, &())
        .map_err(|err| err.to_string())?;

    let (ok, message): (bool, String) = reply
        .body()
        .deserialize()
        .map_err(|err| err.to_string())?;
    if ok { Ok(()) } else { Err(message) }
}

fn backend_authenticate(user: &str, password: &str) -> Result<String, BackendError> {
    let connection = bus().ok_or(BackendError::Unavailable)?;

    let reply = connection
        .call_method(
            Some(BUS_NAME),
            OBJECT_PATH,
            Some(INTERFACE),
            "Authenticate",
            &(user, password),
        )
        .map_err(classify)?;

    let (ok, message): (bool, String) = reply
        .body()
        .deserialize()
        .map_err(|_| BackendError::Unavailable)?;

    if ok {
        Ok(message)
    } else {
        Err(BackendError::Rejected(message))
    }
}

fn bus() -> Option<Connection> {
    connect(AUTH_TIMEOUT)
}

fn quick_bus() -> Option<Connection> {
    connect(QUICK_TIMEOUT)
}

fn connect(timeout: Duration) -> Option<Connection> {
    let builder = if std::env::var("DESIDER_DDM_BUS").as_deref() == Ok("session") {
        zbus::blocking::connection::Builder::session().ok()?
    } else {
        zbus::blocking::connection::Builder::system().ok()?
    };
    builder.method_timeout(timeout).build().ok()
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

fn classify(err: zbus::Error) -> BackendError {
    let text = err.to_string();
    if text.contains("AccessDenied") || text.contains("not allowed") {
        BackendError::Denied
    } else {
        BackendError::Unavailable
    }
}
