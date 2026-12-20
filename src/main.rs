//! Desider Display Manager (DDM).
//!
//! One binary, several modes:
//! - `--display-manager`: privileged supervisor (systemd service, root)
//! - `--greeter-session USER TTY`: internal, opens the greeter PAM session,
//!   drops privileges and execs weston + the greeter
//! - `--user-session USER TTY EXEC`: internal, opens a user PAM session and
//!   execs the selected desktop session
//! - `--greeter` / no args: the GTK greeter window itself
//! - `--test` / `--screenshot`: development modes

mod auth_client;
mod config;
mod daemon;
mod i18n;
mod picker;
mod presentation;
mod sessions;
mod status;
mod ui;
mod vt;

use gtk4 as gtk;
use gtk4::prelude::*;

/// Version reported by `--version`.
///
/// The packager passes the real package version (`pkgver-pkgrel`) in
/// `DDM_VERSION`; a plain developer build falls back to the crate version.
fn version() -> &'static str {
    option_env!("DDM_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

const HELP: &str = include_str!("../resources/help.txt");

fn print_help() {
    print!("{}", HELP.replace("{version}", version()));
}

/// Name resolution for the account that started this process.
fn current_user() -> Option<String> {
    // SAFETY: getpwuid only reads the password database; the returned
    // pointer is used immediately, while the process is still single
    // threaded (GTK has not been initialised yet).
    unsafe {
        let entry = libc::getpwuid(libc::geteuid());
        if entry.is_null() || (*entry).pw_name.is_null() {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr((*entry).pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("desider-display-manager {}", version());
        return;
    }

    match args.first().map(String::as_str) {
        Some("--display-manager") => {
            daemon::run_display_manager(false);
            return;
        }
        Some("--session") => {
            // Development: backend on the session bus, no greeter spawned.
            daemon::run_display_manager(true);
            return;
        }
        Some("--greeter-session") => {
            require_root("--greeter-session");
            let user = args.get(1).cloned().unwrap_or_else(|| "desider".into());
            let tty = args.get(2).cloned().unwrap_or_else(|| "/dev/tty1".into());
            if let Err(err) = daemon::greeter_session(&user, &tty) {
                eprintln!("ddm: greeter session failed: {err}");
                std::process::exit(1);
            }
            return;
        }
        Some("--user-session") => {
            require_root("--user-session");
            let user = args.get(1).cloned().unwrap_or_default();
            let tty = args.get(2).cloned().unwrap_or_default();
            let exec = args.get(3..).map(|rest| rest.join(" ")).unwrap_or_default();
            if let Err(err) = daemon::user_session(&user, &tty, &exec) {
                eprintln!("ddm: user session failed: {err}");
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }

    let raw: Vec<String> = std::env::args().collect();
    let screenshot = ui::screenshot_path(&raw);
    let mode = if screenshot.is_some() {
        ui::Mode::Test
    } else {
        ui::Mode::from_args(&raw)
    };

    // The real greeter is only allowed to run as the unprivileged greeter
    // account.  Anything else must opt into the test mode explicitly, so a
    // stray root invocation can never take over the display.
    if mode == ui::Mode::Greeter {
        match current_user() {
            Some(user) if user == "desider" => {}
            Some(user) => {
                eprintln!(
                    "ddm: refusing to run the greeter as '{user}': the greeter must run as \
                     'desider'; use --test for a development run"
                );
                std::process::exit(1);
            }
            None => {
                eprintln!(
                    "ddm: refusing to run the greeter: cannot determine the current user"
                );
                std::process::exit(1);
            }
        }
    }

    let app = gtk::Application::builder()
        .application_id("io.github.playthe218.display-manager")
        .build();

    app.connect_activate(move |app| {
        desider::theme::init();
        ui::build(app, mode, screenshot.clone());
    });

    app.run_with_args(&ui::gtk_args(&raw));
}

/// Internal session modes must only run as root: they open PAM sessions and
/// switch users on behalf of the display manager.
fn require_root(mode: &str) {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("ddm: {mode} requires root");
        std::process::exit(1);
    }
}
