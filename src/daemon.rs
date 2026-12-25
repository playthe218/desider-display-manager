//! Privileged D-Bus backend for the Desider Display Manager.
//!
//! Runs as root (systemd unit `desider-display-manager.service`) while the
//! greeter UI stays unprivileged.  All password verification happens here.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zbus::blocking::Connection;
use zbus::interface;
use zeroize::Zeroizing;

use crate::sessions;
use crate::vt;

/// Account the greeter runs as.
const GREETER_USER: &str = "desider";
/// VT the greeter lives on; user sessions start at tty2.
const GREETER_TTY: &str = "tty1";
/// Upper bound for a password passed to the root session helper via stdin.
const MAX_SESSION_PASSWORD: usize = 4096;
/// Safe fallback PATH for a session when PAM does not provide one.
const SESSION_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// Start the greeter anyway after this many consecutive logind query failures.
const GREETER_WAIT_FAILURE_LIMIT: u32 = 5;
static GREETER_WAIT_FAILURES: AtomicU32 = AtomicU32::new(0);
static FORWARD_SIGNAL: AtomicI32 = AtomicI32::new(0);
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

struct DisplayManager;

struct AuthToken {
    user: String,
    token: String,
    password: Option<Zeroizing<String>>,
    created: Instant,
}

/// How long an authentication token (and its remembered password) stays
/// valid.
const TOKEN_TTL: Duration = Duration::from_secs(120);
/// Background expiry interval; keeps passwords from lingering indefinitely
/// in the root daemon when no further authentication happens.
const TOKEN_JANITOR_INTERVAL: Duration = Duration::from_secs(5);

/// A user session the daemon launched and still owns.
struct SessionRecord {
    tty: String,
    started: Instant,
}

fn tokens() -> &'static Mutex<Vec<AuthToken>> {
    static TOKENS: OnceLock<Mutex<Vec<AuthToken>>> = OnceLock::new();
    TOKENS.get_or_init(|| Mutex::new(Vec::new()))
}

fn session_records() -> &'static Mutex<BTreeMap<String, SessionRecord>> {
    static SESSIONS: OnceLock<Mutex<BTreeMap<String, SessionRecord>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn daemon_connection() -> &'static OnceLock<Connection> {
    static CONNECTION: OnceLock<Connection> = OnceLock::new();
    &CONNECTION
}

fn random_token() -> Result<String, String> {
    use std::io::Read;

    let mut bytes = [0u8; 16];
    let mut urandom = std::fs::File::open("/dev/urandom")
        .map_err(|err| format!("failed to open /dev/urandom: {err}"))?;
    urandom
        .read_exact(&mut bytes)
        .map_err(|err| format!("failed to read /dev/urandom: {err}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn prune_tokens(store: &mut Vec<AuthToken>) {
    store.retain(|entry| entry.created.elapsed() < TOKEN_TTL);
}

fn spawn_token_janitor() {
    std::thread::spawn(|| loop {
        std::thread::sleep(TOKEN_JANITOR_INTERVAL);
        let mut store = tokens().lock().unwrap_or_else(|e| e.into_inner());
        prune_tokens(&mut store);
    });
}

fn issue_token(user: &str, password: &str) -> Result<String, String> {
    let token = random_token()?;
    let mut store = tokens().lock().unwrap_or_else(|e| e.into_inner());
    prune_tokens(&mut store);
    // Only the newest successful authentication for a user may start a
    // session; an older token must not remain usable.
    store.retain(|entry| entry.user != user);
    store.push(AuthToken {
        user: user.to_string(),
        token: token.clone(),
        password: Some(Zeroizing::new(password.to_string())),
        created: Instant::now(),
    });
    Ok(token)
}

fn take_token(user: &str, token: &str) -> Option<Option<Zeroizing<String>>> {
    let mut store = tokens().lock().unwrap_or_else(|e| e.into_inner());
    prune_tokens(&mut store);
    store
        .iter()
        .position(|entry| entry.user == user && entry.token == token)
        .map(|index| store.remove(index).password)
}

/// Failed password attempts before the shared lockout starts.
const LOCKOUT_AFTER: u32 = 5;
/// Failures older than this are forgotten; the shared counter decays so a
/// legitimate user is not locked out forever by ancient failures.
const FAILURE_DECAY: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy)]
struct LockWindow {
    until: Instant,
    total: Duration,
}

#[derive(Default)]
struct SecurityState {
    failures: u32,
    locked: Option<LockWindow>,
    last_failure: Option<Instant>,
}

fn security_state() -> &'static Mutex<SecurityState> {
    static STATE: OnceLock<Mutex<SecurityState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(SecurityState::default()))
}

const SECURITY_STATE_FILE: &str = "/var/lib/desider-display-manager/security-state";

fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[derive(Default)]
struct PersistedSecurity {
    failures: u32,
    last_failure: u64,
    locked_until: u64,
    lock_total: u64,
}

fn parse_security_state(text: &str) -> PersistedSecurity {
    let mut persisted = PersistedSecurity::default();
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
            "failures" => {
                if let Ok(parsed) = value.parse() {
                    persisted.failures = parsed;
                }
            }
            "last_failure" => {
                if let Ok(parsed) = value.parse() {
                    persisted.last_failure = parsed;
                }
            }
            "locked_until" => {
                if let Ok(parsed) = value.parse() {
                    persisted.locked_until = parsed;
                }
            }
            "lock_total" => {
                if let Ok(parsed) = value.parse() {
                    persisted.lock_total = parsed;
                }
            }
            _ => {}
        }
    }
    persisted
}

/// Persist the failure counter and active lockout so a daemon restart or
/// reboot cannot clear the lockout state.
fn persist_security_state() {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let now_instant = Instant::now();
    let now_system = SystemTime::now();
    let (failures, last_failure, locked_until, lock_total) = {
        let state = security_state().lock().unwrap_or_else(|e| e.into_inner());
        let last_failure = state
            .last_failure
            .map(|time| {
                let elapsed = now_instant.saturating_duration_since(time);
                unix_secs(now_system.checked_sub(elapsed).unwrap_or(UNIX_EPOCH))
            })
            .unwrap_or(0);
        let (locked_until, lock_total) = match state.locked {
            Some(window) if window.until > now_instant => {
                let remaining = window.until - now_instant;
                (unix_secs(now_system + remaining), window.total.as_secs())
            }
            _ => (0, 0),
        };
        (state.failures, last_failure, locked_until, lock_total)
    };

    let content = format!(
        "failures={failures}\nlast_failure={last_failure}\n\
         locked_until={locked_until}\nlock_total={lock_total}\n"
    );
    let dir = std::path::Path::new(LAST_LOGIN_DIR);
    if let Err(err) = std::fs::create_dir_all(dir) {
        eprintln!("ddm: cannot create {LAST_LOGIN_DIR}: {err}");
        return;
    }
    let tmp = dir.join("security-state.tmp");
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        file.write_all(content.as_bytes())?;
        drop(file);
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, SECURITY_STATE_FILE)?;
        Ok(())
    })();
    if let Err(err) = result {
        eprintln!("ddm: cannot save security state: {err}");
    }
}

/// Restore the persisted lockout after startup.  If a lockout is still
/// active, keep VT switching locked; otherwise clear a stale kernel lock.
fn restore_security_state() {
    let now_system = SystemTime::now();
    let now_instant = Instant::now();
    let now_epoch = unix_secs(now_system);
    let persisted = std::fs::read_to_string(SECURITY_STATE_FILE)
        .map(|text| parse_security_state(&text))
        .unwrap_or_default();

    let mut state = SecurityState::default();
    let mut last_recent = false;
    if persisted.last_failure != 0 && now_epoch >= persisted.last_failure {
        let elapsed = now_epoch - persisted.last_failure;
        if elapsed < FAILURE_DECAY.as_secs() {
            state.failures = persisted.failures;
            state.last_failure =
                Some(now_instant.checked_sub(Duration::from_secs(elapsed)).unwrap_or(now_instant));
            last_recent = true;
        }
    }
    if persisted.locked_until > now_epoch {
        let remaining = Duration::from_secs(persisted.locked_until - now_epoch);
        let total = if persisted.lock_total > 0 {
            Duration::from_secs(persisted.lock_total)
        } else {
            remaining
        };
        state.locked = Some(LockWindow {
            until: now_instant + remaining,
            total,
        });
        if !last_recent {
            state.failures = persisted.failures;
        }
    }

    let locked_remaining = {
        let mut guard = security_state().lock().unwrap_or_else(|e| e.into_inner());
        *guard = state;
        guard
            .locked
            .filter(|window| window.until > Instant::now())
            .map(|window| window.until.saturating_duration_since(Instant::now()))
    };
    if let Some(remaining) = locked_remaining {
        let blocked = vt::lock_switching();
        eprintln!(
            "ddm: restoring security lockout ({}s remaining); VT switching {}",
            remaining.as_secs(),
            if blocked { "blocked" } else { "NOT blocked" }
        );
        schedule_lock_expiry(remaining);
    } else {
        let unlocked = vt::unlock_switching();
        if unlocked {
            eprintln!("ddm: cleared stale VT switching lock");
        }
    }
    persist_security_state();
}

fn schedule_lock_expiry(duration: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(duration);
        expire_security_lock();
    });
}

/// Lockout duration for the n-th failed password attempt (all users share the
/// counter): 5 → 1 min, 6 → 5 min, 7 → 15 min, 8+ → 1 hour.
fn lockout_duration(failures: u32) -> Option<Duration> {
    if failures < LOCKOUT_AFTER {
        return None;
    }
    match failures {
        5 => Some(Duration::from_secs(60)),
        6 => Some(Duration::from_secs(300)),
        7 => Some(Duration::from_secs(900)),
        _ => Some(Duration::from_secs(3600)),
    }
}

/// `(locked, remaining_secs, total_secs)` for the shared lockout.
fn security_lock_info() -> (bool, u64, u64) {
    let state = security_state().lock().unwrap_or_else(|e| e.into_inner());
    match state.locked {
        Some(window) if window.until > Instant::now() => {
            let remaining = window.until - Instant::now();
            (true, remaining.as_secs().max(1), window.total.as_secs())
        }
        _ => (false, 0, 0),
    }
}

/// Count one failed password and start a lockout when the ladder says so.
fn note_failed_authentication() {
    let now = Instant::now();
    let (failures, duration) = {
        let mut state = security_state().lock().unwrap_or_else(|e| e.into_inner());
        if state.locked.is_some_and(|window| window.until > now) {
            return;
        }
        if state
            .last_failure
            .is_some_and(|last| now.saturating_duration_since(last) >= FAILURE_DECAY)
        {
            state.failures = 0;
            state.locked = None;
        }

        state.failures += 1;
        state.last_failure = Some(now);
        let duration = lockout_duration(state.failures);
        if let Some(duration) = duration {
            state.locked = Some(LockWindow {
                until: now + duration,
                total: duration,
            });
        }
        (state.failures, duration)
    };

    persist_security_state();
    let Some(duration) = duration else {
        eprintln!("ddm: failed password ({failures} total) — not locked out yet");
        return;
    };

    let blocked = vt::lock_switching();
    eprintln!(
        "ddm: security lockout after {failures} failed attempts: {}s; VT switching {}",
        duration.as_secs(),
        if blocked { "blocked" } else { "NOT blocked" }
    );

    // The daemon owns the lock: unlock even if the greeter goes away.
    schedule_lock_expiry(duration);
}

fn expire_security_lock() {
    let expired = {
        let mut state = security_state().lock().unwrap_or_else(|e| e.into_inner());
        // A timer from an older lockout must not clear a newer, still-running
        // lockout.
        if state
            .locked
            .is_some_and(|window| window.until <= Instant::now())
        {
            state.locked.take()
        } else {
            None
        }
    };
    if expired.is_none() {
        return;
    }

    let unlocked = vt::unlock_switching();
    persist_security_state();
    eprintln!(
        "ddm: security lockout ended; VT switching {}",
        if unlocked { "unblocked" } else { "could not be unblocked" }
    );
}

fn auth_gate() -> &'static Mutex<()> {
    static AUTH_GATE: OnceLock<Mutex<()>> = OnceLock::new();
    AUTH_GATE.get_or_init(|| Mutex::new(()))
}

/// Accounts allowed to log in through DDM.
///
/// The greeter only lists regular accounts, but manual login and autologin
/// must enforce the same policy in the privileged backend: root, system
/// accounts and accounts without a login shell are rejected.  Lookup goes
/// through NSS (`getpwnam_r`), so LDAP/SSSD users are supported.  The UID
/// range comes from the same system config the greeter uses.
fn account_allowed(user: &str) -> Result<(), String> {
    let Some(info) = desider::auth::passwd_info(user) else {
        return Err("unknown account".into());
    };
    let config = crate::config::SystemConfig::load();
    if info.uid == 0 || !config.includes_uid(info.uid) {
        return Err("account is not a regular login account".into());
    }
    if !crate::config::shell_allowed(&info.shell) {
        return Err("account is not allowed to log in".into());
    }
    Ok(())
}

#[interface(name = "io.github.playthe218.DisplayManager")]
impl DisplayManager {
    /// Verify `user`/`password` against PAM.  Returns `(ok, message)`.
    #[zbus(name = "Authenticate")]
    fn authenticate(&self, user: String, password: String) -> (bool, String) {
        // The D-Bus reply never contains the password; wipe the owned copy on
        // every return path (Zeroizing's Drop).
        let password = Zeroizing::new(password);
        let _guard = auth_gate().lock().unwrap_or_else(|e| e.into_inner());
        if let (true, remaining, _) = security_lock_info() {
            return (false, format!("locked:{remaining}"));
        }
        if let Err(message) = account_allowed(&user) {
            // Never reject an unknown or disallowed name before doing a full
            // password verification: an immediate error would let an attacker
            // enumerate accounts by response time.  Authenticate the supplied
            // password against the `nobody` account as a decoy so both paths
            // spend the same PAM/hash time, then return the same generic
            // failure as a wrong password.
            let _ = desider::auth::authenticate("nobody", password.as_str());
            eprintln!("ddmd: rejected login for {user}: {message}");
            note_failed_authentication();
            return (false, "authentication failed".into());
        }

        match desider::auth::authenticate(&user, password.as_str()) {
            Ok(()) => {
                match issue_token(&user, password.as_str()) {
                    Ok(token) => {
                        eprintln!("ddmd: authenticated {user}");
                        (true, token)
                    }
                    Err(err) => {
                        eprintln!("ddmd: token generation failed for {user}: {err}");
                        (false, err)
                    }
                }
            }
            Err(err) => {
                match &err {
                    desider::auth::AuthError::Failed(message) => {
                        eprintln!("ddmd: authentication failed for {user}: {message}");
                    }
                    desider::auth::AuthError::Account(message) => {
                        eprintln!("ddmd: account check failed for {user}: {message}");
                    }
                    _ => eprintln!("ddmd: authentication error for {user}: {err}"),
                }
                note_failed_authentication();
                // Keep the externally visible message identical for unknown
                // and existing accounts so it cannot be used for enumeration.
                (false, "authentication failed".into())
            }
        }
    }

    /// Shared security lockout: `(locked, remaining_secs, total_secs)`.
    #[zbus(name = "AuthLockInfo")]
    fn auth_lock_info(&self) -> (bool, u64, u64) {
        security_lock_info()
    }

    /// Launch the selected session for an authenticated user.
    #[zbus(name = "StartSession")]
    fn start_session(&self, user: String, token: String, exec: String) -> (bool, String) {
        let Some(password) = take_token(&user, &token) else {
            return (false, "invalid or expired authentication token".into());
        };
        match start_user_session(
            &user,
            &exec,
            password.as_ref().map(|value| value.as_str()),
        ) {
            Ok(()) => (true, String::new()),
            Err(err) => {
                eprintln!("ddmd: session start failed for {user}: {err}");
                (false, err)
            }
        }
    }

    /// Power actions for the greeter, performed by the privileged backend.
    #[zbus(name = "PowerOff")]
    fn power_off(&self) -> (bool, String) {
        power_action("PowerOff")
    }

    #[zbus(name = "Reboot")]
    fn reboot(&self) -> (bool, String) {
        power_action("Reboot")
    }

    #[zbus(name = "Suspend")]
    fn suspend(&self) -> (bool, String) {
        power_action("Suspend")
    }

    /// Whether the account is locked (AccountsService, shadow or faillock).
    /// The backend runs as root, so the greeter does not need to read
    /// privileged lock files itself.
    #[zbus(name = "AccountLocked")]
    fn account_locked(&self, user: String) -> bool {
        self.account_lock_info(user).0
    }

    /// Lock state plus remaining lockout seconds (0 = permanent).
    ///
    /// Per-account throttling stays in PAM (`pam_faillock`); the shared
    /// lockout below is DDM's own cross-account defence and is independent
    /// of PAM.
    #[zbus(name = "AccountLockInfo")]
    fn account_lock_info(&self, user: String) -> (bool, u64) {
        if let Some(status) = desider::auth::faillock_status(&user) {
            return (true, status.remaining_secs);
        }
        let locked = desider::auth::account_locked(&user)
            .or_else(|| desider::users::accounts_locked(&user))
            .unwrap_or(false);
        (locked, 0)
    }

    /// Accounts with a real login session right now (greeter excluded).
    ///
    /// The greeter asks this before shutting down or rebooting: if somebody
    /// else is logged in, the action would throw away their unsaved work.
    #[zbus(name = "LoggedInUsers")]
    fn logged_in_users(&self) -> zbus::fdo::Result<Vec<String>> {
        desider::logind::connection()
            .and_then(|connection| desider::logind::logged_in_users(&connection))
            .ok_or_else(|| zbus::fdo::Error::Failed("cannot query logind".into()))
    }

    /// Emitted after a user session ended: the greeter clears its login
    /// state and gets focus back (the daemon also switches to its VT).
    #[zbus(signal)]
    async fn greeter_wake(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        reason: String,
    ) -> zbus::Result<()>;
}

fn power_action(method: &str) -> (bool, String) {
    if let (true, remaining, _) = security_lock_info() {
        return (false, format!("system is locked for {remaining}s"));
    }
    let result = Connection::system()
        .and_then(|connection| {
            connection.call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                method,
                &(false,),
            )
        })
        .map(|_| ())
        .map_err(|err| err.to_string());

    match result {
        Ok(()) => (true, String::new()),
        Err(err) => (false, err),
    }
}

/// Reserve a VT for `user` and remember it until the session ends.
fn reserve_tty(user: &str) -> Result<String, String> {
    let mut store = session_records().lock().unwrap_or_else(|e| e.into_inner());
    if store.contains_key(user) {
        return Err(format!("{user} already has a running session"));
    }

    let mut used = BTreeSet::new();
    for record in store.values() {
        if let Some(number) = vt::vtnr(&record.tty) {
            used.insert(number);
        }
    }
    match desider::logind::connection().and_then(|connection| desider::logind::used_vts(&connection)) {
        Some(vts) => used.extend(vts),
        None => eprintln!("ddm: cannot read logind sessions; using local VT reservations only"),
    }
    // Never allocate the VT that is currently on screen: it may be a text
    // getty prompt that logind does not know about yet.
    if let Some(active) = vt::active_vt() {
        used.insert(active);
    }

    let Some(number) = vt::pick_free_vt(&used) else {
        return Err("no free virtual terminal (tty2-tty63 are in use)".into());
    };
    let tty = format!("tty{number}");
    eprintln!(
        "ddm: VTs in use: {:?}; giving {user} {tty}",
        used.iter().collect::<Vec<_>>()
    );

    store.insert(
        user.to_string(),
        SessionRecord {
            tty: tty.clone(),
            started: Instant::now(),
        },
    );
    Ok(tty)
}

fn release_tty(user: &str) -> Option<SessionRecord> {
    session_records()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(user)
}

fn start_user_session(user: &str, exec: &str, password: Option<&str>) -> Result<(), String> {
    let user = user.trim();
    if user.is_empty()
        || !user
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return Err("invalid user name".into());
    }
    account_allowed(user)?;

    let raw_exec = exec.trim();
    if desider::sessions::strip_desktop_codes(raw_exec).is_empty() {
        return Err("no session command".into());
    }
    let Some(session) = desider::sessions::find_by_exec(raw_exec) else {
        return Err("session command is not in system session definitions".into());
    };
    let exec = session.cleaned_exec();

    let tty = reserve_tty(user)?;
    match spawn_user_session(user, &tty, &exec, password, &session) {
        Ok(child) => {
            eprintln!("ddm: started session for {user} on {tty}");
            let user_owned = user.to_string();
            save_last_login(user, &exec);
            std::thread::spawn(move || monitor_user_session(user_owned, tty, child));
            Ok(())
        }
        Err(err) => {
            release_tty(user);
            if let Some(number) = vt::vtnr(&tty) {
                vt::set_text(number);
                // The helper may already have switched to the target VT
                // before failing; bring the greeter back so it can show the
                // error instead of leaving a black screen behind.
                if vt::active_vt() == Some(number) {
                    activate_greeter();
                }
            }
            Err(err)
        }
    }
}

fn spawn_user_session(
    user: &str,
    tty: &str,
    exec: &str,
    password: Option<&str>,
    session: &desider::sessions::DesktopSession,
) -> Result<std::process::Child, String> {
    // The newly active VT would otherwise get a getty prompt on top of the
    // compositor (logind's autovt does not know about our sessions).
    stop_getty(tty);

    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.args(["--user-session", user, tty, exec]);
    // Desktop identity for the session helper; it sets XDG_SESSION_DESKTOP /
    // XDG_CURRENT_DESKTOP / XDG_SESSION_TYPE from these instead of
    // hard-coding Desider.
    cmd.env("DDM_SESSION_DESKTOP", &session.id);
    cmd.env("DDM_SESSION_NAMES", session.current_desktop());
    cmd.env("DDM_SESSION_TYPE", session.kind.xdg_type());
    if password.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    let mut child = cmd.spawn().map_err(|err| err.to_string())?;
    if let Some(pw) = password {
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(pw.as_bytes());
        }
    }

    // "Started" must mean the session really exists: wait for logind to
    // report it instead of sleeping for an arbitrary moment, then wait for
    // the seat to actually show its VT.
    let connection = desider::logind::connection();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut found = None;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("user session exited immediately ({status})"));
        }

        if let Some(connection) = &connection {
            if let Some(session) = sessions::find_login(connection, user, tty) {
                found = Some(session);
                break;
            }
        }

        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    if let Some(session) = &found {
        if !session.tty.is_empty() && session.tty != tty {
            eprintln!(
                "ddm: {user} session reports {}/VT{} (expected {tty})",
                session.tty, session.vt_nr
            );
        }
    } else {
        // Never kill a session just because logind looks wrong: the helper
        // may already have exec'd a working desktop.  Only a child that
        // exited is a real failure.
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("user session exited ({status})"));
        }
        eprintln!(
            "ddm: warning: {user}'s session on {tty} is running but logind does not report it"
        );
    }

    if let Some(number) = vt::vtnr(tty) {
        let switch_deadline = Instant::now() + Duration::from_secs(3);
        while vt::active_vt() != Some(number) && Instant::now() < switch_deadline {
            std::thread::sleep(Duration::from_millis(30));
        }
        if vt::active_vt() != Some(number) {
            eprintln!("ddm: {user} session on {tty} never became the active VT");
        }
    }

    // logind's autovt can still spawn a getty while the VT is being switched
    // to; stop it once more now that the session owns the terminal.
    stop_getty(tty);

    Ok(child)
}

/// Watch one session until logind says it is gone.
///
/// The session's process exiting is only a hint: some session managers
/// daemonize, and a crashed compositor can leave applications behind.  The
/// logind session is the authority for "this login is over".
fn monitor_user_session(user: String, tty: String, mut child: std::process::Child) {
    let started = Instant::now();
    let mut connection = desider::logind::connection();
    let mut absent_since: Option<Instant> = None;
    let mut seen = false;
    let mut child_status: Option<std::process::ExitStatus> = None;
    loop {
        std::thread::sleep(Duration::from_secs(1));

        if child_status.is_none() {
            if let Ok(Some(status)) = child.try_wait() {
                child_status = Some(status);
                if started.elapsed() < Duration::from_secs(10) {
                    if status.success() {
                        eprintln!("ddm: user session for {user} ended shortly after start");
                    } else if !seen {
                        eprintln!("ddm: user session for {user} failed to start ({status})");
                    } else {
                        eprintln!(
                            "ddm: user session for {user} exited shortly after start ({status})"
                        );
                    }
                }
            }
        }

        if connection.is_none() {
            connection = desider::logind::connection();
        }
        let present = connection
            .as_ref()
            .map(|connection| sessions::find_login(connection, &user, &tty).is_some());

        match present {
            Some(true) => {
                absent_since = None;
                seen = true;
            }
            Some(false) => {
                // Once logind has seen the session, its disappearance is the
                // authority.  If it never reported the session, only the
                // process exiting means the login is over.
                if seen || child_status.is_some() {
                    absent_since.get_or_insert_with(Instant::now);
                } else {
                    absent_since = None;
                }
            }
            None => {
                // logind is unreachable; the child exiting is all we have.
                if child_status.is_some() {
                    absent_since.get_or_insert_with(Instant::now);
                }
            }
        }

        // A brief logind hiccup must not kill a live desktop.  Require the
        // logind session to stay missing for a grace period while the helper
        // is still alive; if the helper itself exited, ending is quicker.
        let grace = if child_status.is_some() {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(10)
        };
        if absent_since.is_some_and(|since| since.elapsed() >= grace) {
            let _ = child.kill();
            let _ = child.wait();
            end_user_session(&user, &tty);
            return;
        }
    }
}

fn end_user_session(user: &str, tty: &str) {
    let lifetime = release_tty(user).map(|record| record.started.elapsed());
    let ended_vt = vt::vtnr(tty);
    if let Some(number) = vt::vtnr(tty) {
        // Do not leave a permanently black text console behind.
        vt::set_text(number);
    }

    eprintln!(
        "ddm: session for {user} on {tty} ended{}",
        lifetime
            .map(|elapsed| format!(" after {}s", elapsed.as_secs()))
            .unwrap_or_default()
    );

    wake_greeter("session-ended");

    // Only take the display back when it is not being used for something
    // else: another logged-in user may be looking at their own VT.
    if !should_return_to_greeter(ended_vt) {
        return;
    }

    // Give the greeter's main loop a moment to clear its login state before
    // the VT becomes visible again.
    std::thread::sleep(Duration::from_millis(120));
    activate_greeter();
}

fn should_return_to_greeter(ended_vt: Option<u32>) -> bool {
    let Some(active) = vt::active_vt() else {
        return false;
    };
    let greeter_vt = vt::vtnr(GREETER_TTY);
    if Some(active) == greeter_vt {
        return false;
    }
    // Only switch back when the VT that just ended is still the active one.
    // If the user moved to another VT (another session, or a text getty
    // prompt with no logind session), never steal the screen.
    ended_vt == Some(active)
}

fn wake_greeter(reason: &str) {
    let Some(connection) = daemon_connection().get() else {
        return;
    };
    let Ok(interface) = connection
        .object_server()
        .interface::<_, DisplayManager>("/io/github/playthe218/DisplayManager")
    else {
        eprintln!("ddm: cannot emit GreeterWake: interface unavailable");
        return;
    };

    let emitter = interface.signal_emitter();
    if let Err(err) = zbus::block_on(DisplayManager::greeter_wake(emitter, reason.to_string())) {
        eprintln!("ddm: cannot emit GreeterWake: {err}");
    }
}

fn activate_greeter() {
    let number = vt::vtnr(GREETER_TTY).unwrap_or(1);

    if let Some(connection) = desider::logind::connection() {
        if let Some(greeter) = sessions::find_greeter(&connection) {
            if desider::logind::activate(&connection, &greeter.id)
                && vt::wait_active(number, Duration::from_millis(1500))
            {
                eprintln!("ddm: switched back to the greeter (VT {number})");
                return;
            }
        }
    }

    if vt::activate(number) {
        eprintln!("ddm: switched back to VT {number} (chvt fallback)");
    } else {
        eprintln!("ddm: could not switch back to the greeter VT {number}");
    }
}

/// Take a VT away from logind's autovt before a session starts there.
fn stop_getty(tty: &str) {
    let Some(number) = vt::vtnr(tty) else {
        return;
    };
    let unit = format!("getty@tty{number}.service");
    let Some(connection) = desider::logind::connection() else {
        return;
    };
    let _ = connection.call_method(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        Some("org.freedesktop.systemd1.Manager"),
        "StopUnit",
        &(unit.as_str(), "replace"),
    );
}

// ---------------------------------------------------------------------------
// Modes
// ---------------------------------------------------------------------------

/// Run the privileged backend.  When `session_bus` is true (development),
/// the greeter is not spawned.
/// Directory for the last-login hint.  It must stay root-owned: the greeter
/// runs as `desider` and must not be able to replace the file (in particular
/// not with a symlink that the root daemon would follow).
const LAST_LOGIN_DIR: &str = "/var/lib/desider-display-manager";
const LAST_LOGIN_FILE: &str = "/var/lib/desider-display-manager/last-login";

fn save_last_login(user: &str, exec: &str) {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let dir = std::path::Path::new(LAST_LOGIN_DIR);
    if let Err(err) = std::fs::create_dir_all(dir) {
        eprintln!("ddm: cannot create {LAST_LOGIN_DIR}: {err}");
        return;
    }

    let content = format!("user={user}\nsession={exec}\n");
    let tmp = dir.join("last-login.tmp");
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        file.write_all(content.as_bytes())?;
        drop(file);
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        std::fs::rename(&tmp, LAST_LOGIN_FILE)?;
        Ok(())
    })();
    if let Err(err) = result {
        eprintln!("ddm: cannot save last-login: {err}");
    }
}

fn first_available_session_exec() -> Option<String> {
    let sessions = desider::sessions::scan();
    sessions
        .iter()
        .find(|session| session.kind == desider::sessions::SessionKind::Wayland)
        .or_else(|| sessions.first())
        .map(|session| session.exec.clone())
}

fn try_autologin() {
    let config = crate::config::SystemConfig::load();
    let Some(user) = config.autologin_user else {
        return;
    };
    if config.disable_user_list {
        eprintln!("ddmd: autologin skipped for {user}: the user list is disabled");
        return;
    }

    // Never start a second session (for example after a daemon restart or a
    // crash restart): if anybody is logged in, leave the seat alone.
    match desider::logind::connection().and_then(|connection| desider::logind::logged_in_users(&connection)) {
        Some(users) if users.is_empty() => {}
        Some(_) => {
            eprintln!("ddmd: autologin skipped for {user}: a user session is already active");
            return;
        }
        None => {
            eprintln!("ddmd: autologin skipped for {user}: cannot query logind");
            return;
        }
    }

    // Autologin skips Authenticate (and its pam_acct_mgmt), so enforce the
    // account lock checks here too.
    let shadow_locked = desider::auth::account_locked(&user);
    let service_locked = desider::users::accounts_locked(&user);
    if shadow_locked == Some(true) || service_locked == Some(true) {
        eprintln!("ddmd: autologin skipped for {user}: account is locked");
        return;
    }
    if shadow_locked.is_none() && service_locked.is_none() {
        // NSS users (sssd/AD/homed) may not appear in /etc/shadow or
        // AccountsService.  PAM account management still runs when the
        // session is opened, so do not reject autologin solely for that.
        eprintln!(
            "ddmd: autologin warning for {user}: cannot verify account lock state; \
             relying on PAM account checks"
        );
    }
    if desider::auth::faillock_status(&user).is_some() {
        eprintln!("ddmd: autologin skipped for {user}: account is locked out by pam_faillock");
        return;
    }

    let exec = config.autologin_session.or_else(first_available_session_exec);
    let Some(exec) = exec else {
        eprintln!("ddmd: autologin skipped for {user}: no session found");
        return;
    };
    match start_user_session(&user, &exec, None) {
        Ok(()) => eprintln!("ddmd: autologin started session for {user}"),
        Err(err) => eprintln!("ddmd: autologin failed for {user}: {err}"),
    }
}

pub fn run_display_manager(session_bus: bool) {
    install_shutdown_handlers();
    check_pam_clear_module();
    spawn_token_janitor();
    if !session_bus {
        // Restore a persisted lockout before starting anything else.  A
        // previous daemon may have died while the lockout held VT switching;
        // only clear the kernel flag when no lockout is still active.
        restore_security_state();
    }

    let connection = if session_bus {
        Connection::session()
    } else {
        Connection::system()
    }
    .unwrap_or_else(|err| {
        eprintln!("ddm: cannot connect to the bus: {err}");
        std::process::exit(1);
    });

    connection
        .object_server()
        .at("/io/github/playthe218/DisplayManager", DisplayManager)
        .unwrap_or_else(|err| {
            eprintln!("ddm: cannot export interface: {err}");
            std::process::exit(1);
        });

    connection
        .request_name("io.github.playthe218.DisplayManager")
        .unwrap_or_else(|err| {
            eprintln!("ddm: cannot own io.github.playthe218.DisplayManager: {err}");
            std::process::exit(1);
        });

    let _ = daemon_connection().set(connection.clone());

    // Only start the greeter (and autologin) after the D-Bus name is owned so
    // the greeter's very first backend call cannot race the daemon startup.
    if !session_bus {
        try_autologin();
        std::thread::spawn(supervise_greeter);
    }

    eprintln!(
        "ddm: serving on {} bus as io.github.playthe218.DisplayManager",
        if session_bus { "session" } else { "system" }
    );

    loop {
        if SHUTDOWN_REQUESTED.load(Ordering::SeqCst) {
            // On a clean stop, release the kernel VT lock so systemctl stop
            // does not leave the machine without VT switching until reboot.
            // The lockout state itself stays on disk and is restored on the
            // next start.
            let unlocked = if session_bus {
                false
            } else {
                vt::unlock_switching()
            };
            eprintln!(
                "ddm: shutting down; VT switching {}",
                if unlocked { "unblocked" } else { "could not be unblocked" }
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

extern "C" fn shutdown_handler(_signal: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

fn install_shutdown_handlers() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = shutdown_handler as *const () as usize;
        action.sa_flags = 0;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGINT] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

/// Warn early when the PAM helper module is missing: the session stack's
/// `optional` line would otherwise silently skip clearing PAM_AUTHTOK.
fn check_pam_clear_module() {
    const MODULE: &str = "/usr/lib/security/pam_desider_clear.so";
    if !std::path::Path::new(MODULE).is_file() {
        eprintln!(
            "ddm: warning: {MODULE} is missing; PAM_AUTHTOK will not be cleared \
             after opening a session"
        );
    }
}

fn supervise_greeter() {
    let mut backoff = Duration::from_secs(2);
    loop {
        // Never start the greeter while one of our own user sessions runs:
        // its startup would switch the VT away from the logged-in user.
        if greeter_should_wait() || greeter_session_running() {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }

        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                eprintln!("ddm: current_exe failed: {err}");
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        };

        let started = Instant::now();
        let quick_exit = match Command::new(exe)
            .args(["--greeter-session", GREETER_USER, "/dev/tty1"])
            .spawn()
        {
            Ok(mut child) => {
                let _ = child.wait();
                let lived = started.elapsed();
                eprintln!("ddm: greeter exited after {}s", lived.as_secs());
                lived < Duration::from_secs(30)
            }
            Err(err) => {
                eprintln!("ddm: cannot spawn greeter: {err}");
                true
            }
        };

        if quick_exit {
            backoff = (backoff * 2).min(Duration::from_secs(60));
        } else {
            backoff = Duration::from_secs(2);
        }
        eprintln!("ddm: restarting greeter in {}s", backoff.as_secs());
        std::thread::sleep(backoff);
    }
}

fn greeter_session_running() -> bool {
    desider::logind::connection()
        .and_then(|connection| sessions::find_greeter(&connection))
        .is_some()
}

fn greeter_should_wait() -> bool {
    let locally_running = session_records()
        .lock()
        .map(|records| !records.is_empty())
        .unwrap_or(false);
    if locally_running {
        GREETER_WAIT_FAILURES.store(0, Ordering::Relaxed);
        return true;
    }

    match desider::logind::connection()
        .and_then(|connection| sessions::user_sessions_active(&connection))
    {
        Some(active) => {
            GREETER_WAIT_FAILURES.store(0, Ordering::Relaxed);
            active
        }
        None => {
            let failures = GREETER_WAIT_FAILURES
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            if failures >= GREETER_WAIT_FAILURE_LIMIT {
                if failures == GREETER_WAIT_FAILURE_LIMIT {
                    eprintln!(
                        "ddm: cannot query logind after {failures} attempts; \
                         starting the greeter without the login check"
                    );
                }
                false
            } else {
                true
            }
        }
    }
}

/// Child mode: open the greeter PAM session, drop to the greeter user and
/// exec weston with the greeter inside it.
pub fn greeter_session(user: &str, tty: &str) -> Result<(), String> {
    let pam_tty = format!("/dev/{}", tty.trim_start_matches("/dev/"));
    let (pam, mut session_env) = desider::auth::open_session("desider-greeter", user, &pam_tty)
        .map_err(|err| err.to_string())?;
    set_env_entry(&mut session_env, "XDG_SESSION_TYPE", "wayland");
    set_env_entry(&mut session_env, "XDG_SESSION_CLASS", "greeter");
    set_env_entry(&mut session_env, "XDG_CURRENT_DESKTOP", "Desider");
    set_env_entry(&mut session_env, "XDG_SESSION_DESKTOP", "Desider");
    // The greeter only draws a simple UI; keep GTK off the GPU so it never
    // probes or renders on a discrete card.
    set_env_entry(&mut session_env, "GSK_RENDERER", "cairo");
    let igpu = integrated_drm_device();
    let mesa_vendor = mesa_egl_vendor();
    let use_igpu_gl = igpu.is_some() && mesa_vendor.is_some();
    if let Some(vendor) = mesa_vendor.as_deref() {
        if use_igpu_gl {
            // Weston's GL renderer otherwise picks the NVIDIA EGL vendor on
            // hybrid systems.  Restrict EGL to Mesa so GL runs on the iGPU.
            set_env_entry(
                &mut session_env,
                "__EGL_VENDOR_LIBRARY_FILENAMES",
                vendor,
            );
        }
    }
    prepare_session_environment(&mut session_env, tty);
    apply_environment(&session_env);

    stop_getty(tty);
    activate_own_session(user, tty);

    let mut command = Command::new("/usr/bin/weston");
    command.arg("--config=/etc/desider/weston.ini");
    if let Some(device) = igpu {
        command.arg(format!("--drm-device={device}"));
        command.arg("--renderer=gl");
    } else {
        // No integrated card available: stay on the software renderer rather
        // than falling back to a discrete GPU.
        command.arg("--renderer=pixman");
    }
    command.args([
        "--shell=kiosk",
        "--",
        "/usr/bin/desider-display-manager",
        "--greeter",
    ]);
    let result = run_session_child(user, command, &session_env);
    drop(pam);
    finish_session(result, "greeter session")
}

/// Child mode: open a user PAM session and exec the selected session.
pub fn user_session(user: &str, tty: &str, exec: &str) -> Result<(), String> {
    // Re-validate the exec command against the installed system session
    // definitions instead of trusting argv/env from the caller.
    let raw_exec = exec.trim();
    if desider::sessions::strip_desktop_codes(raw_exec).is_empty() {
        return Err("no session command".into());
    }
    let Some(session) = desider::sessions::find_by_exec(raw_exec) else {
        return Err("session command is not in system session definitions".into());
    };
    let session_kind = session.kind;
    let desktop_names = session.current_desktop();
    let exec = session.cleaned_exec();
    let desktop_id = session.id;
    for name in ["DDM_SESSION_DESKTOP", "DDM_SESSION_NAMES", "DDM_SESSION_TYPE"] {
        std::env::remove_var(name);
    }

    // PAM_TTY is conventionally the absolute device path (the greeter passes
    // `/dev/tty1` too); logind derives the session's TTY from it.
    let pam_tty = format!("/dev/{}", tty.trim_start_matches("/dev/"));
    // Read optional password passed via stdin pipe for keyring unlock.  It is
    // zeroized as soon as PAM has consumed it, before this helper waits for
    // the session to end.
    let (pam, mut session_env) = {
        let mut pw_buf = Zeroizing::new(vec![0u8; MAX_SESSION_PASSWORD + 1]);
        let mut len = 0usize;
        {
            use std::io::Read;
            let mut stdin = std::io::stdin().lock();
            loop {
                match stdin.read(&mut pw_buf[len..]) {
                    Ok(0) => break,
                    Ok(read) => {
                        len += read;
                        if len > MAX_SESSION_PASSWORD {
                            return Err("session password too long".into());
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(err) => return Err(format!("cannot read session password: {err}")),
                }
            }
        }
        let password = if len == 0 {
            None
        } else {
            Some(
                std::str::from_utf8(&pw_buf[..len])
                    .map_err(|_| "invalid session password".to_string())?,
            )
        };
        desider::auth::open_session_with_password(
            session_kind.pam_service(),
            user,
            &pam_tty,
            password,
        )
        .map_err(|err| err.to_string())?
    };
    set_env_entry(&mut session_env, "XDG_SESSION_TYPE", session_kind.xdg_type());
    set_env_entry(&mut session_env, "XDG_SESSION_CLASS", "user");
    set_env_entry(&mut session_env, "XDG_CURRENT_DESKTOP", &desktop_names);
    set_env_entry(&mut session_env, "XDG_SESSION_DESKTOP", &desktop_id);
    prepare_session_environment(&mut session_env, tty);
    apply_environment(&session_env);

    stop_getty(tty);
    activate_own_session(user, tty);
    // The autovt may have been started while the VT was switching.
    stop_getty(tty);

    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(&exec);
    let result = run_session_child(user, command, &session_env);
    drop(pam);
    finish_session(result, "session")
}

/// A session terminated by the signals the helper forwards (SIGTERM/SIGHUP)
/// is a normal logout, not a startup failure.
fn finish_session(
    result: Result<std::process::ExitStatus, String>,
    what: &str,
) -> Result<(), String> {
    match result {
        Ok(status) if status.success() => Ok(()),
        Ok(status)
            if matches!(
                status.signal(),
                Some(libc::SIGTERM) | Some(libc::SIGHUP)
            ) =>
        {
            Ok(())
        }
        Ok(status) => Err(format!("{what} process exited with {status}")),
        Err(err) => Err(err),
    }
}

/// Fork the real session process while this root helper keeps the PAM
/// session open and waits for it.  Dropping the returned guard (in the
/// caller) then runs `pam_close_session` and deletes PAM credentials.
///
/// SIGTERM and SIGHUP received by the helper are forwarded to the session's
/// process group, so killing the helper also terminates the desktop and lets
/// the caller close the PAM session.
fn run_session_child(
    user: &str,
    mut command: Command,
    environment: &[String],
) -> Result<std::process::ExitStatus, String> {
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!(
            "fork failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if pid == 0 {
        unsafe {
            libc::setsid();
            // The password pipe (if any) must not stay attached as stdin.
            let null = b"/dev/null\0";
            let fd = libc::open(null.as_ptr() as *const libc::c_char, libc::O_RDONLY);
            if fd >= 0 {
                libc::dup2(fd, libc::STDIN_FILENO);
                if fd > libc::STDIN_FILENO {
                    libc::close(fd);
                }
            }
        }
        if let Err(err) = desider::auth::switch_user(user) {
            eprintln!("ddm: cannot switch to {user}: {err}");
            unsafe { libc::_exit(127) };
        }
        apply_environment(environment);
        let err = command.exec();
        eprintln!("ddm: session exec failed: {err}");
        unsafe { libc::_exit(127) };
    }

    // The child called setsid(), so its pid is also its process-group id.
    FORWARD_SIGNAL.store(0, Ordering::SeqCst);
    install_signal_forwarding();
    loop {
        // Poll instead of blocking in waitpid: a signal that arrives after
        // this check is picked up on the next iteration, so it can never be
        // stuck waiting for the child to exit.
        let signal = FORWARD_SIGNAL.swap(0, Ordering::SeqCst);
        if signal != 0 {
            // A process group may not exist yet in the tiny window before the
            // child's setsid(); fall back to the child pid itself.
            if unsafe { libc::kill(-pid, signal) } != 0 {
                unsafe {
                    libc::kill(pid, signal);
                }
            }
        }

        let mut status = 0;
        let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if rc == -1 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("waitpid failed: {err}"));
        }
        if rc == pid {
            return Ok(std::process::ExitStatus::from_raw(status));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

extern "C" fn forward_signal_handler(signal: libc::c_int) {
    FORWARD_SIGNAL.store(signal, Ordering::SeqCst);
}

fn install_signal_forwarding() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = forward_signal_handler as *const () as usize;
        // No SA_RESTART: a signal must interrupt waitpid so we can forward it.
        action.sa_flags = 0;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGHUP] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

fn env_has(entries: &[String], key: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.split_once('=').is_some_and(|(name, _)| name == key))
}

fn set_env_entry(entries: &mut Vec<String>, key: &str, value: &str) {
    entries.retain(|entry| entry.split_once('=').is_none_or(|(name, _)| name != key));
    entries.push(format!("{key}={value}"));
}

/// Find the DRM card for the integrated GPU so Weston's kiosk compositor
/// never probes or renders on a discrete card.  Integrated Intel/AMD GPUs are
/// preferred; NVIDIA (0x10de) is skipped, and systems with no usable integrated
/// card fall back to Weston's default device selection.
fn integrated_drm_device() -> Option<String> {
    integrated_drm_device_in(std::path::Path::new("/sys/class/drm"))
}

/// Path to Mesa's EGL vendor JSON so GLVND never loads the NVIDIA EGL vendor
/// for the greeter compositor.  Returns `None` if Mesa is not installed; the
/// caller then falls back to Weston's pixman renderer.
fn mesa_egl_vendor() -> Option<String> {
    let path = std::path::Path::new("/usr/share/glvnd/egl_vendor.d/50_mesa.json");
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

fn integrated_drm_device_in(drm: &std::path::Path) -> Option<String> {
    let mut cards: Vec<(u32, String, bool)> = Vec::new();
    for entry in std::fs::read_dir(drm).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(number) = name.strip_prefix("card").and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let device = entry.path().join("device");
        let vendor = std::fs::read_to_string(device.join("vendor"))
            .ok()
            .map(|v| v.trim().to_ascii_lowercase());
        // Only integrated vendors are candidates; skip NVIDIA discrete GPUs.
        if !matches!(vendor.as_deref(), Some("0x8086") | Some("0x1002")) {
            continue;
        }
        let boot_vga = std::fs::read_to_string(device.join("boot_vga"))
            .map(|v| v.trim() == "1")
            .unwrap_or(false);
        cards.push((number, format!("card{number}"), boot_vga));
    }
    cards.sort_by_key(|(number, _, _)| *number);
    cards
        .iter()
        .find(|(_, _, boot_vga)| *boot_vga)
        .or_else(|| cards.first())
        .map(|(_, name, _)| name.clone())
}

fn prepare_session_environment(entries: &mut Vec<String>, tty: &str) {
    if !env_has(entries, "PATH") {
        set_env_entry(entries, "PATH", SESSION_PATH);
    }
    // The session stack has no pam_env; keep the daemon's locale/timezone
    // unless PAM already supplied one.
    for (key, value) in std::env::vars() {
        if (key == "LANG" || key == "LANGUAGE" || key == "TZ" || key.starts_with("LC_"))
            && !env_has(entries, &key)
        {
            entries.push(format!("{key}={value}"));
        }
    }
    if !env_has(entries, "XDG_VTNR") {
        if let Some(number) = vt::vtnr(tty) {
            set_env_entry(entries, "XDG_VTNR", &number.to_string());
        }
    }
    if !env_has(entries, "XDG_SEAT") {
        set_env_entry(entries, "XDG_SEAT", "seat0");
    }
}

/// Switch the seat to `tty` and put the console into graphics mode.
fn activate_own_session(user: &str, tty: &str) {
    let Some(number) = vt::vtnr(tty) else {
        return;
    };

    if vt::active_vt() != Some(number) {
        let mut activated = false;
        if let Some(connection) = desider::logind::connection() {
            if let Ok(id) = std::env::var("XDG_SESSION_ID") {
                activated = desider::logind::activate(&connection, &id);
            }
            if !activated {
                if let Some(session) = sessions::find_login(&connection, user, tty) {
                    activated = desider::logind::activate(&connection, &session.id);
                }
            }
        }

        if activated {
            activated = vt::wait_active(number, Duration::from_millis(1500));
        }
        if !activated {
            vt::activate(number);
            activated = vt::wait_active(number, Duration::from_millis(1500));
        }
        if !activated {
            eprintln!("ddm: VT {number} did not become active");
        }
    }

    // Black until the compositor draws its first frame: no text-console
    // flash between the VT switch and the session.
    vt::set_graphics(number);
}

fn apply_environment(entries: &[String]) {
    for entry in entries {
        if let Some((key, value)) = entry.split_once('=') {
            std::env::set_var(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{integrated_drm_device_in, lockout_duration, parse_security_state};
    use std::time::Duration;

    #[test]
    fn picks_integrated_drm_card_not_nvidia() {
        let dir = std::env::temp_dir().join(format!(
            "desider-ddm-drm-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (card, vendor, boot) in [
            ("card0", "0x10de\n", None),
            ("card1", "0x8086\n", Some("1\n")),
            ("card1-DP-1", "0x8086\n", Some("1\n")),
        ] {
            let device = dir.join(card).join("device");
            std::fs::create_dir_all(&device).unwrap();
            std::fs::write(device.join("vendor"), vendor).unwrap();
            if let Some(boot) = boot {
                std::fs::write(device.join("boot_vga"), boot).unwrap();
            }
        }
        assert_eq!(integrated_drm_device_in(&dir).as_deref(), Some("card1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lockout_ladder() {
        assert_eq!(lockout_duration(0), None);
        assert_eq!(lockout_duration(4), None);
        assert_eq!(lockout_duration(5), Some(Duration::from_secs(60)));
        assert_eq!(lockout_duration(6), Some(Duration::from_secs(300)));
        assert_eq!(lockout_duration(7), Some(Duration::from_secs(900)));
        assert_eq!(lockout_duration(8), Some(Duration::from_secs(3600)));
        assert_eq!(lockout_duration(99), Some(Duration::from_secs(3600)));
    }

    #[test]
    fn parses_persisted_security_state() {
        let state = parse_security_state(
            "failures=6\nlast_failure=1700000000\nlocked_until=1700000300\nlock_total=300\n",
        );
        assert_eq!(state.failures, 6);
        assert_eq!(state.last_failure, 1_700_000_000);
        assert_eq!(state.locked_until, 1_700_000_300);
        assert_eq!(state.lock_total, 300);
    }
}
