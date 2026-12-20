//! Greeter UI and the two run modes.
//!
//! The greeter window is built exactly once; only the *host* differs:
//! - real activation (`Mode::Greeter`): fullscreen, no window decoration.
//! - development (`Mode::Test`): the same fullscreen greeter; Esc exits.
//!
//! Login and power actions are dry-run in the test mode, so it never
//! touches the real session or the machine.

use desider::backdrop::BlurredBackdrop;
use desider::dialog::{conceal_when_hidden, hide_modal, show_modal};
use gtk4::prelude::*;
use gtk4::{self as gtk};
use crate::i18n::{self, Key};
use std::cell::Cell;
use std::fs;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// Runtime mode of the display manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Real greeter, started by systemd without arguments.
    Greeter,
    /// Development run inside the current desktop session.
    Test,
}

impl Mode {
    /// 正式激活不带参数；`--test` 只是开发用的测试开关。
    pub fn from_args(args: &[String]) -> Self {
        if args.iter().any(|a| a == "--test") {
            Mode::Test
        } else {
            Mode::Greeter
        }
    }
}

/// Path passed via `--screenshot <path>`.
pub fn screenshot_path(args: &[String]) -> Option<String> {
    args.iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// Command line to hand to `GApplication` — drop our own options so GTK
/// does not reject them as unknown.
pub fn gtk_args(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(program) = raw.first() {
        out.push(program.clone());
    }

    let mut skip_next = false;
    for arg in raw.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--test" || arg == "--greeter" {
            continue;
        }
        if arg == "--screenshot" {
            skip_next = true;
            continue;
        }
        out.push(arg.clone());
    }
    out
}

const GREETER_CSS: &str = include_str!("../resources/greeter.css");

pub fn build(app: &gtk::Application, mode: Mode, screenshot: Option<String>) {
    load_greeter_css();
    let system_config = crate::config::SystemConfig::load();
    let disable_user_list = system_config.disable_user_list;

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Desider")
        .default_width(1024)
        .default_height(768)
        .build();
    window.add_css_class("ddm-window");

    let overlay = gtk::Overlay::new();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("ddm-root");
    root.set_vexpand(true);
    root.set_hexpand(true);

    // ── Test badge ──
    if mode == Mode::Test {
        let badge_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        badge_row.set_halign(gtk::Align::End);
        badge_row.set_margin_top(10);
        badge_row.set_margin_end(14);

        let badge = gtk::Label::new(Some(i18n::t(Key::TestMode)));
        badge.add_css_class("ddm-badge");
        badge.set_tooltip_text(Some(i18n::t(Key::TestModeTooltip)));
        badge_row.append(&badge);
        root.append(&badge_row);
    }

    // ── Optional top banner ──
    let banner_widget = build_banner(&system_config);

    // Push the bottom bar to the bottom of the screen.
    let filler = gtk::Box::new(gtk::Orientation::Vertical, 0);
    filler.set_vexpand(true);
    root.append(&filler);

    // ── Lightweight toast (shown at bottom centre) ──
    let toast_label = gtk::Label::new(None);
    toast_label.add_css_class("ddm-toast");
    let toast_revealer = gtk::Revealer::new();
    toast_revealer.set_transition_type(gtk::RevealerTransitionType::SlideUp);
    toast_revealer.set_child(Some(&toast_label));
    toast_revealer.set_halign(gtk::Align::Center);
    toast_revealer.set_valign(gtk::Align::End);
    toast_revealer.set_margin_bottom(150);
    toast_revealer.set_reveal_child(false);

    let toast_gen = Rc::new(Cell::new(0u64));
    let show_toast: Rc<dyn Fn(String)> = {
        let label = toast_label.clone();
        let revealer = toast_revealer.clone();
        let gen = toast_gen.clone();
        Rc::new(move |text: String| {
            label.set_label(&text);
            revealer.set_reveal_child(true);
            gen.set(gen.get() + 1);
            let this_gen = gen.get();
            let gen2 = gen.clone();
            let revealer2 = revealer.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(2000), move || {
                if gen2.get() == this_gen {
                    revealer2.set_reveal_child(false);
                }
            });
        })
    };

    // ── Users in the configured uid range ──
    // In password-only mode the account picker is disabled, so do not even
    // enumerate accounts for the greeter.
    let mut users: Vec<_> = if disable_user_list {
        Vec::new()
    } else {
        desider::users::list()
            .into_iter()
            .filter(|user| {
                user.uid != 0
                    && system_config.includes_uid(user.uid)
                    && desider::auth::passwd_info(&user.name)
                        .map(|info| crate::config::shell_allowed(&info.shell))
                        .unwrap_or(false)
            })
            .collect()
    };
    users.sort_by_key(|user| user.uid);
    // `users.len()` is the picker's sentinel index for manual entry.
    let manual_index = users.len();
    let manual_login = users.is_empty();

    let (last_user, last_session) = load_last_login();
    let default_index = last_user
        .as_deref()
        .and_then(|name| users.iter().position(|user| user.name == name))
        .or_else(|| users.iter().position(|user| user.uid == 1000))
        .unwrap_or(0);
    let users = Rc::new(users);
    let initial_index = if manual_login { manual_index } else { default_index };
    let current = Rc::new(Cell::new(initial_index));
    let manual_mode = Rc::new(Cell::new(manual_login));

    let current_user = users.get(default_index).cloned().unwrap_or(desider::users::User {
        uid: 0,
        name: "desider".into(),
        real_name: i18n::t(Key::DefaultUserName).into(),
        icon: None,
        locked: false,
    });

    let sessions = Rc::new({
        let mut sessions = desider::sessions::scan();
        if sessions.is_empty() {
            sessions.push(desider::sessions::DesktopSession {
                id: "desider".into(),
                name: "Desider (Wayland)".into(),
                exec: String::new(),
                desktop_names: vec!["Desider".into()],
                kind: desider::sessions::SessionKind::Wayland,
            });
        }
        sessions
    });
    let default_session_index = last_session
        .as_deref()
        .and_then(|exec| {
            sessions
                .iter()
                .position(|session| session.cleaned_exec() == exec)
        })
        .unwrap_or(0);
    let selected_session = Rc::new(Cell::new(default_session_index));

    // ── User avatar + name (floats on the blurred wallpaper, no panel) ──
    // Two pages let account switches crossfade instead of popping.
    let page_a = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let page_b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // The avatar's separation ring paints just outside the 168 px avatar.
    page_a.set_overflow(gtk::Overflow::Visible);
    page_b.set_overflow(gtk::Overflow::Visible);
    if manual_login {
        fill_manual_page(&page_a);
    } else {
        fill_account_page(&page_a, &current_user);
    }

    let account_stack = gtk::Stack::new();
    account_stack.set_overflow(gtk::Overflow::Visible);
    account_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    account_stack.set_transition_duration(220);
    account_stack.add_named(&page_a, Some("a"));
    account_stack.add_named(&page_b, Some("b"));
    account_stack.set_visible_child_name("a");

    // ── Password + round check button ──
    let username_entry = gtk::Entry::new();
    username_entry.add_css_class("ddm-password");
    username_entry.set_placeholder_text(Some(i18n::t(Key::UsernamePlaceholder)));
    username_entry.set_width_request(200);

    // The user name entry lives in the account page's name slot (overlaid on
    // the avatar stack) rather than above the password field.  That keeps the
    // avatar and password at exactly the same place in both modes; switching
    // accounts only crossfades the avatar/name.
    let username_holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    username_holder.set_halign(gtk::Align::Center);
    username_holder.set_valign(gtk::Align::End);
    // Same lead/trail geometry as the password row so both capsules line up.
    username_holder.append(&spacer_w(42));
    username_holder.append(&username_entry);
    username_holder.append(&spacer_w(10));
    username_holder.append(&spacer_w(36));
    username_holder.set_visible(manual_login);

    let account_overlay = gtk::Overlay::new();
    account_overlay.set_overflow(gtk::Overflow::Visible);
    account_overlay.set_child(Some(&account_stack));
    account_overlay.add_overlay(&username_holder);

    let password = gtk::PasswordEntry::new();
    password.add_css_class("ddm-password");
    password.set_placeholder_text(Some(i18n::t(Key::PasswordPlaceholder)));
    password.set_width_request(200);
    // The warning text below replaces GTK's own Caps Lock icon; make the
    // hidden icon inert so its English tooltip never appears.
    if let Some(indicator) = find_caps_indicator(password.upcast_ref::<gtk::Widget>()) {
        indicator.set_can_target(false);
        indicator.set_tooltip_text(None);
    }

    let login_btn = gtk::Button::new();
    login_btn.add_css_class("ddm-check");
    login_btn.set_focus_on_click(false);
    login_btn.set_tooltip_text(Some(i18n::t(Key::Login)));
    let check_icon = gtk::Image::from_icon_name("object-select-symbolic");
    check_icon.set_pixel_size(14);
    login_btn.set_child(Some(&check_icon));
    login_btn.set_valign(gtk::Align::Center);

    let status = gtk::Label::new(None);
    status.add_css_class("ddm-status");
    status.set_visible(false);
    status.set_halign(gtk::Align::Center);
    status.set_valign(gtk::Align::Center);

    // Only the password capsule itself is centred; the round check is pushed
    // out to its right.  Symmetric lead/trail spacers keep the capsule exactly
    // on the screen centre while the check escapes to the right.
    let field_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    field_row.set_halign(gtk::Align::Center);
    field_row.append(&spacer_w(42));
    field_row.append(&password);
    field_row.append(&spacer_w(10));
    field_row.append(&login_btn);

    // ── Shared security lockout: full-screen black frosted overlay ──
    // Five failed passwords (counted across all users) lock the greeter down
    // and ask the daemon to block VT switching until the lockout expires.
    let lockout_active = Rc::new(Cell::new(false));
    let lockout_until: Rc<Cell<Option<std::time::Instant>>> = Rc::new(Cell::new(None));
    let lockout_displayed: Rc<Cell<u64>> = Rc::new(Cell::new(0));

    let lockout_title = gtk::Label::new(Some(i18n::t(Key::Unavailable)));
    lockout_title.add_css_class("ddm-lockout-title");
    lockout_title.set_halign(gtk::Align::Center);
    let lockout_detail = gtk::Label::new(None);
    lockout_detail.add_css_class("ddm-lockout-detail");
    lockout_detail.set_halign(gtk::Align::Center);

    let lockout_inner = gtk::Box::new(gtk::Orientation::Vertical, 10);
    lockout_inner.set_halign(gtk::Align::Center);
    lockout_inner.set_valign(gtk::Align::Center);
    lockout_inner.append(&lockout_title);
    lockout_inner.append(&lockout_detail);

    let lockout_scrim = gtk::Box::new(gtk::Orientation::Vertical, 0);
    lockout_scrim.add_css_class("ddm-lockout");
    lockout_scrim.set_hexpand(true);
    lockout_scrim.set_vexpand(true);
    let lockout_top = gtk::Box::new(gtk::Orientation::Vertical, 0);
    lockout_top.set_vexpand(true);
    let lockout_bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
    lockout_bottom.set_vexpand(true);
    lockout_scrim.append(&lockout_top);
    lockout_scrim.append(&lockout_inner);
    lockout_scrim.append(&lockout_bottom);

    let lockout_revealer = gtk::Revealer::new();
    lockout_revealer.set_transition_type(gtk::RevealerTransitionType::Crossfade);
    lockout_revealer.set_transition_duration(260);
    lockout_revealer.set_hexpand(true);
    lockout_revealer.set_vexpand(true);
    lockout_revealer.set_reveal_child(false);
    lockout_revealer.set_visible(false);
    lockout_revealer.set_child(Some(&lockout_scrim));
    conceal_when_hidden(&lockout_revealer);

    let show_lockout: Rc<dyn Fn(u64, u64)> = {
        let scrim = lockout_revealer.clone();
        let detail = lockout_detail.clone();
        let active = lockout_active.clone();
        let until = lockout_until.clone();
        let displayed = lockout_displayed.clone();
        let password = password.clone();
        let username = username_entry.clone();
        Rc::new(move |total_secs: u64, remaining_secs: u64| {
            active.set(true);
            let seconds = if remaining_secs > 0 {
                remaining_secs
            } else {
                total_secs
            };
            displayed.set(seconds);
            detail.set_label(&i18n::lockout_countdown(i18n::current_lang(), seconds));
            until.set(Some(std::time::Instant::now() + Duration::from_secs(seconds)));
            password.set_text("");
            password.set_editable(false);
            username.set_editable(false);
            show_modal(&scrim);
        })
    };
    let hide_lockout: Rc<dyn Fn()> = {
        let scrim = lockout_revealer.clone();
        let active = lockout_active.clone();
        let until = lockout_until.clone();
        let password = password.clone();
        let username = username_entry.clone();
        let manual_mode = manual_mode.clone();
        Rc::new(move || {
            if !active.get() {
                return;
            }
            active.set(false);
            until.set(None);
            hide_modal(&scrim);
            password.set_editable(true);
            username.set_editable(true);
            if manual_mode.get() && username.text().trim().is_empty() {
                username.grab_focus();
            } else {
                password.grab_focus();
            }
        })
    };

    // The daemon owns the deadline; locally just hide the overlay once it is
    // over (and confirm with the backend before re-enabling the form).
    {
        let active = lockout_active.clone();
        let until = lockout_until.clone();
        let displayed = lockout_displayed.clone();
        let detail = lockout_detail.clone();
        let hide = hide_lockout.clone();
        gtk::glib::timeout_add_local(Duration::from_secs(1), move || {
            if active.get() {
                if let Some(deadline) = until.get() {
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        // Avoid stacking requests while one is in flight.
                        until.set(Some(now + Duration::from_secs(1)));
                        let hide = hide.clone();
                        let active = active.clone();
                        let until = until.clone();
                        spawn_async(
                            crate::auth_client::auth_lock_info,
                            move |info: Option<(bool, u64, u64)>| match info {
                                Some((true, remaining, _)) if remaining > 0 => {
                                    until.set(Some(
                                        std::time::Instant::now()
                                            + Duration::from_secs(remaining),
                                    ));
                                }
                                Some(_) => {
                                    if active.get() {
                                        hide();
                                    }
                                }
                                None => {
                                    // D-Bus unreachable: keep locked and retry shortly.
                                    until.set(Some(
                                        std::time::Instant::now() + Duration::from_secs(2),
                                    ));
                                }
                            },
                        );
                    } else {
                        let remaining = deadline.saturating_duration_since(now);
                        let seconds = (remaining.as_secs()
                            + u64::from(remaining.subsec_nanos() > 0))
                        .max(1);
                        if displayed.get() != seconds {
                            displayed.set(seconds);
                            detail.set_label(&i18n::lockout_countdown(
                                i18n::current_lang(),
                                seconds,
                            ));
                        }
                    }
                }
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    // Block every key (Tab/Space/Enter included) while the lockout is shown.
    {
        let active = lockout_active.clone();
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        key.connect_key_pressed(move |_, _, _, _| {
            if active.get() {
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        window.add_controller(key);
    }

    // A lockout may already be running when the greeter (re)starts.
    {
        let show = show_lockout.clone();
        spawn_async(
            crate::auth_client::auth_lock_info,
            move |info: Option<(bool, u64, u64)>| {
                if let Some((true, remaining, total)) = info {
                    if remaining > 0 {
                        show(total, remaining);
                    }
                }
            },
        );
    }

    let authenticating = Rc::new(Cell::new(false));

    {
        let row = field_row.clone();
        let user_row = username_holder.clone();
        let user_entry_c = username_entry.clone();
        let password_c = password.clone();
        let status_c = status.clone();
        let users_login = users.clone();
        let current_login = current.clone();
        let sessions_login = sessions.clone();
        let selected_login = selected_session.clone();
        let authenticating = authenticating.clone();
        let lockout = lockout_active.clone();
        let show_lockout = show_lockout.clone();
        let manual_mode = manual_mode.clone();
        login_btn.clone().connect_clicked(move |btn| {
            if !btn.is_sensitive() || authenticating.get() || lockout.get() {
                return;
            }
            let user_name = if manual_mode.get() {
                let entered = user_entry_c.text().trim().to_string();
                if entered.is_empty() {
                    shake_row(&user_row);
                    user_entry_c.grab_focus();
                    return;
                }
                entered
            } else {
                let index = current_login
                    .get()
                    .min(users_login.len().saturating_sub(1));
                users_login[index].name.clone()
            };
            if password_c.text().is_empty() {
                // Empty password counts as a wrong password: just shake.
                shake_row(&row);
                password_c.grab_focus();
                return;
            }

            // Prevent duplicate submissions with `authenticating` without
            // toggling widget sensitivity (which can strand Wayland pointer
            // state on Weston).
            authenticating.set(true);
            status_c.set_visible(false);
            status_c.remove_css_class("ddm-ok");
            status_c.remove_css_class("ddm-error");
            status_c.set_label("");

            // PAM can block (faillock, smartcards, network modules), so run it
            // on a worker thread and poll the result from the main loop.
            let password_t = password_c.clone();
            let status_t = status_c.clone();
            let row_t = row.clone();
            let auth_t = authenticating.clone();
            let user_for_start = user_name.clone();
            let session_exec = sessions_login
                .get(selected_login.get())
                .map(|session| session.exec.clone())
                .unwrap_or_default();
            let password_text = password_c.text().to_string();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(crate::auth_client::authenticate(&user_name, &password_text));
            });

            let show_lockout_poll = show_lockout.clone();
            gtk::glib::timeout_add_local(Duration::from_millis(40), move || {
                match receiver.try_recv() {
                    Ok(Ok(token)) => {
                        password_t.set_text("");
                        status_t.set_visible(false);
                        status_t.set_label("");

                        if mode == Mode::Test {
                            auth_t.set(false);
                            status_t.add_css_class("ddm-ok");
                            status_t.set_label(i18n::t(Key::TestVerified));
                            status_t.set_visible(true);
                            return gtk::glib::ControlFlow::Break;
                        }

                        // Hand over only once the greeter's final frame (the
                        // cleared password field) is actually on screen.
                        // Switching VTs mid-repaint made the handoff feel too
                        // early.
                        let auth_start = auth_t.clone();
                        let status_start = status_t.clone();
                        let user_start = user_for_start.clone();
                        let exec_start = session_exec.clone();
                        let password_start = password_t.clone();
                        after_next_frame_presented(&password_start, move || {
                            let (tx, rx) = mpsc::channel();
                            let user = user_start.clone();
                            std::thread::spawn(move || {
                                let result = crate::auth_client::start_session(
                                    &user, &token, &exec_start,
                                );
                                let _ = tx.send(result);
                            });

                            let started = std::time::Instant::now();
                            let auth_poll = auth_start.clone();
                            let status_poll = status_start.clone();
                            gtk::glib::timeout_add_local(Duration::from_millis(40), move || {
                                match rx.try_recv() {
                                    Ok(Ok(())) => {
                                        auth_poll.set(false);
                                        gtk::glib::ControlFlow::Break
                                    }
                                    Ok(Err(err)) => {
                                        auth_poll.set(false);
                                        status_poll.remove_css_class("ddm-ok");
                                        status_poll.add_css_class("ddm-error");
                                        status_poll.set_label(&i18n::session_start_failed(
                                            i18n::current_lang(),
                                            &err,
                                        ));
                                        status_poll.set_visible(true);
                                        gtk::glib::ControlFlow::Break
                                    }
                                    Err(mpsc::TryRecvError::Empty) => {
                                        if started.elapsed() >= Duration::from_secs(20) {
                                            auth_poll.set(false);
                                            status_poll.remove_css_class("ddm-ok");
                                            status_poll.add_css_class("ddm-error");
                                            status_poll.set_label(i18n::t(Key::SessionStartTimeout));
                                            status_poll.set_visible(true);
                                            return gtk::glib::ControlFlow::Break;
                                        }
                                        gtk::glib::ControlFlow::Continue
                                    }
                                    Err(mpsc::TryRecvError::Disconnected) => {
                                        auth_poll.set(false);
                                        gtk::glib::ControlFlow::Break
                                    }
                                }
                            });
                        });

                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        auth_t.set(false);

                        // A failed password may have started the shared
                        // lockout; ask the backend for its state.
                        let show_lock = show_lockout_poll.clone();
                        spawn_async(
                            crate::auth_client::auth_lock_info,
                            move |info: Option<(bool, u64, u64)>| {
                                if let Some((true, remaining, total)) = info {
                                    if remaining > 0 {
                                        show_lock(total, remaining);
                                    }
                                }
                            },
                        );

                        // No text hint: flash the password red, shake, then
                        // clear it once the shake settles.
                        eprintln!("ddm: PAM authentication failed: {err}");
                        status_t.set_visible(false);
                        status_t.set_label("");
                        password_t.add_css_class("ddm-error");
                        shake_row(&row_t);

                        let pw = password_t.clone();
                        gtk::glib::timeout_add_local_once(Duration::from_millis(380), move || {
                            pw.remove_css_class("ddm-error");
                            pw.set_text("");
                            pw.grab_focus();
                        });
                        gtk::glib::ControlFlow::Break
                    }
                    Err(mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        auth_t.set(false);
                        eprintln!("ddm: authentication worker disappeared");
                        status_t.set_visible(false);
                        status_t.set_label("");
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });

        let pw_for_user_enter = password.clone();
        username_entry.connect_activate(move |_| {
            pw_for_user_enter.grab_focus();
        });

        // Enter in the password field triggers login.
        let login_for_enter = login_btn.clone();
        password.connect_activate(move |_| login_for_enter.emit_clicked());
    }

    // Fixed-height slot: a hint can never push the centred layout around.
    let status_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    status_slot.set_size_request(-1, 30);
    status_slot.append(&status);

    // Caps Lock warning shares the status slot; it yields to real login
    // messages and reappears when they are cleared.
    let caps_warning = gtk::Label::new(Some(i18n::t(Key::CapsLockOn)));
    caps_warning.add_css_class("ddm-caps-warning");
    caps_warning.set_halign(gtk::Align::Center);
    caps_warning.set_valign(gtk::Align::Center);
    let caps_revealer = gtk::Revealer::new();
    caps_revealer.set_transition_type(gtk::RevealerTransitionType::Crossfade);
    caps_revealer.set_transition_duration(180);
    caps_revealer.set_halign(gtk::Align::Center);
    caps_revealer.set_valign(gtk::Align::Center);
    caps_revealer.set_child(Some(&caps_warning));
    caps_revealer.set_reveal_child(false);
    status_slot.append(&caps_revealer);
    {
        let caps_on = Rc::new(Cell::new(false));
        let sync: Rc<dyn Fn()> = {
            let caps_revealer = caps_revealer.clone();
            let status = status.clone();
            let caps_on = caps_on.clone();
            Rc::new(move || {
                caps_revealer.set_reveal_child(caps_on.get() && !status.is_visible());
            })
        };
        let status_sync = sync.clone();
        status.connect_visible_notify(move |_| status_sync());

        if let Some(keyboard) = gtk::gdk::Display::default()
            .and_then(|display| display.default_seat())
            .and_then(|seat| seat.keyboard())
        {
            let keyboard_sync = sync.clone();
            caps_on.set(keyboard.is_caps_locked());
            keyboard_sync();
            keyboard.connect_caps_lock_state_notify(move |device| {
                caps_on.set(device.is_caps_locked());
                keyboard_sync();
            });
        }
    }

    // Locked account: hide the password field and the check, showing a
    // same-sized notice instead so the layout does not move.
    let locked_inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let locked_title = gtk::Label::new(Some(i18n::t(Key::Unavailable)));
    locked_title.add_css_class("ddm-locked-title");
    let locked_detail = gtk::Label::new(None);
    locked_detail.add_css_class("ddm-locked-detail");
    locked_inner.append(&locked_title);
    locked_inner.append(&locked_detail);
    let locked_row = gtk::CenterBox::new();
    locked_row.set_center_widget(Some(&locked_inner));
    locked_row.set_size_request(-1, 38);
    locked_row.add_css_class("ddm-locked");
    locked_row.set_valign(gtk::Align::Center);

    let field_stack = gtk::Stack::new();
    field_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    field_stack.add_named(&field_row, Some("password"));
    field_stack.add_named(&locked_row, Some("locked"));

    field_stack.set_visible_child_name("password");

    let apply_lock_state: Rc<dyn Fn(bool, u64)> = {
        let stack = field_stack.clone();
        let title = locked_title.clone();
        let detail = locked_detail.clone();
        Rc::new(move |locked, remaining| {
            if locked {
                stack.set_visible_child_name("locked");
                title.set_label(i18n::t(Key::Unavailable));
                if remaining > 0 {
                    let minutes = (remaining + 59) / 60;
                    detail.set_label(&i18n::retry_minutes(i18n::current_lang(), minutes));
                    detail.set_visible(true);
                } else {
                    detail.set_label("");
                    detail.set_visible(false);
                }
            } else {
                stack.set_visible_child_name("password");
            }
        })
    };

    // Lock state is queried on a worker thread: the GTK main loop must never
    // block on a D-Bus call (that used to freeze the pointer after a failed
    // authentication).  Only the selected account is polled at a fixed rate,
    // so a hundred accounts do not cause a hundred D-Bus calls per second;
    // switching accounts triggers one immediate fetch for the new account.
    let lock_cache: LockCache = Arc::new(Mutex::new(vec![None; users.len()]));
    let lock_current = Arc::new(AtomicUsize::new(initial_index));
    {
        let names: Vec<String> = users.iter().map(|user| user.name.clone()).collect();
        let cache = Arc::clone(&lock_cache);
        let selected = Arc::clone(&lock_current);
        if !names.is_empty() {
            std::thread::spawn(move || loop {
                let index = selected.load(Ordering::Relaxed);
                if index < names.len() {
                    fetch_account_lock(&names[index], index, &cache);
                }
                std::thread::sleep(Duration::from_secs(1));
            });
        }
    }
    {
        let current = current.clone();
        let cache = Arc::clone(&lock_cache);
        let apply_lock_state = apply_lock_state.clone();
        gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
            let index = current.get();
            let state = cache
                .lock()
                .ok()
                .and_then(|states| states.get(index).copied().flatten());
            if let Some((locked, remaining)) = state {
                apply_lock_state(locked, remaining);
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    // Selecting another account updates the avatar, name and lock state.
    let apply_user: Rc<dyn Fn(usize)> = {
        let users = users.clone();
        let current = current.clone();
        let lock_cache = Arc::clone(&lock_cache);
        let lock_current = Arc::clone(&lock_current);
        let apply_lock_state = apply_lock_state.clone();
        let page_a = page_a.clone();
        let page_b = page_b.clone();
        let account_stack = account_stack.clone();
        let password = password.clone();
        let status = status.clone();
        let username_holder = username_holder.clone();
        let username_entry = username_entry.clone();
        let manual_mode = manual_mode.clone();
        Rc::new(move |index| {
            if index > users.len() {
                return;
            }
            let manual = index == users.len();
            current.set(index);
            lock_current.store(index, Ordering::Relaxed);

            let (target_name, target_page) =
                if account_stack.visible_child_name().as_deref() == Some("a") {
                    ("b", &page_b)
                } else {
                    ("a", &page_a)
                };
            if manual {
                manual_mode.set(true);
                username_holder.set_visible(true);
                username_entry.set_text("");
                fill_manual_page(target_page);
            } else {
                manual_mode.set(false);
                username_holder.set_visible(false);
                username_entry.set_text("");
                fill_account_page(target_page, &users[index]);
            }
            account_stack.set_visible_child_name(target_name);

            password.set_text("");
            status.set_visible(false);
            if manual {
                apply_lock_state(false, 0);
                username_entry.grab_focus();
            } else {
                let state = lock_cache
                    .lock()
                    .ok()
                    .and_then(|states| states.get(index).copied().flatten());
                let (locked, remaining) = state.unwrap_or((false, 0));
                apply_lock_state(locked, remaining);
                if !locked {
                    password.grab_focus();
                }
                // Do not wait for the one-second poll tick after switching.
                let name = users[index].name.clone();
                let cache = Arc::clone(&lock_cache);
                std::thread::spawn(move || fetch_account_lock(&name, index, &cache));
            }
        })
    };

    let picker = crate::picker::AvatarPicker::new(
        users.as_ref().clone(),
        initial_index,
        apply_user,
    );

    // The avatar sits a touch above the screen centre: the top spacer is
    // shorter than everything below the avatar, which lifts it slightly.
    let centre = gtk::Box::new(gtk::Orientation::Vertical, 0);
    centre.add_css_class("ddm-centre");
    centre.set_halign(gtk::Align::Center);
    centre.set_valign(gtk::Align::Center);
    centre.append(&spacer(40));
    centre.append(&account_overlay);
    centre.append(&spacer(16));
    centre.append(&field_stack);
    centre.append(&spacer(18));
    centre.append(&status_slot);

    // ── Bottom bar: time + session capsules on the left, power on the right ──
    let clock = gtk::Label::new(None);
    clock.add_css_class("ddm-pill-text");
    tick_clock(&clock);

    let clock_pill = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    clock_pill.add_css_class("ddm-pill");
    clock_pill.append(&clock);

    let current_session = sessions
        .get(selected_session.get())
        .map(|session| session.name.clone())
        .unwrap_or_else(|| "Desider".to_string());

    let session_button = gtk::Button::with_label(&current_session);
    session_button.add_css_class("ddm-session-button");
    session_button.set_focus_on_click(false);
    session_button.set_tooltip_text(Some(i18n::t(Key::SelectSession)));

    let session_menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    session_menu.add_css_class("ddm-menu-panel");

    let session_revealer = gtk::Revealer::new();
    session_revealer.set_transition_type(gtk::RevealerTransitionType::SlideUp);
    session_revealer.set_child(Some(&session_menu));
    session_revealer.set_halign(gtk::Align::Start);
    session_revealer.set_valign(gtk::Align::End);
    session_revealer.set_margin_bottom(96);
    session_revealer.set_margin_start(36);
    session_revealer.set_reveal_child(false);

    for (index, session) in sessions.iter().enumerate() {
        let item = gtk::Button::with_label(&session.name);
        item.add_css_class("ddm-menu-item");
        item.set_focus_on_click(false);

        let btn = session_button.clone();
        let rev = session_revealer.clone();
        let selected = selected_session.clone();
        let label = session.name.clone();
        let focus_after = password.clone();
        item.connect_clicked(move |_| {
            selected.set(index);
            btn.set_label(&label);
            rev.set_reveal_child(false);
            focus_after.grab_focus();
        });

        session_menu.append(&item);
    }

    {
        let rev = session_revealer.clone();
        session_button.connect_clicked(move |_| {
            rev.set_reveal_child(!rev.reveals_child());
        });
    }

    let session_pill = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    session_pill.add_css_class("ddm-pill");
    session_pill.add_css_class("ddm-interactive");
    session_pill.append(&session_button);

    let bottom_left = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    bottom_left.add_css_class("ddm-bottom-left");
    // The picker's avatar ring paints outside the 36 px bar.
    bottom_left.set_overflow(gtk::Overflow::Visible);
    bottom_left.append(&clock_pill);
    bottom_left.append(&session_pill);
    if !disable_user_list {
        bottom_left.append(&picker.root);
    }
    // Keep the picker's state alive for the greeter's lifetime.
    std::mem::forget(picker);

    // ── Bottom-right status capsule: network + battery ──
    let network_icon = gtk::Image::from_icon_name("network-wireless-symbolic");
    network_icon.set_pixel_size(14);
    network_icon.add_css_class("ddm-status-icon");

    let battery_icon = gtk::Image::from_icon_name("battery-good-symbolic");
    battery_icon.set_pixel_size(14);
    battery_icon.add_css_class("ddm-status-icon");

    let status_pill = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    status_pill.add_css_class("ddm-pill");
    status_pill.add_css_class("ddm-status-pill");
    status_pill.set_valign(gtk::Align::Center);
    status_pill.append(&network_icon);
    status_pill.append(&battery_icon);
    status_pill.set_visible(false);

    // ── Power confirmation when other users are logged in ──
    // Shutting down or rebooting would throw away their unsaved work, so
    // those two ask first; suspend does not.
    let confirm_dialog = desider::dialog::ConfirmDialog::new();
    confirm_dialog.set_cancel_label(i18n::t(Key::Cancel));
    confirm_dialog.set_confirm_label(i18n::t(Key::Continue));
    confirm_dialog.set_confirm_danger(true);

    let pending_power: Rc<
        std::cell::RefCell<Option<crate::auth_client::PowerAction>>,
    > = Rc::new(std::cell::RefCell::new(None));

    let run_power: Rc<dyn Fn(crate::auth_client::PowerAction)> = {
        let toast = show_toast.clone();
        Rc::new(move |action| {
            let toast = toast.clone();
            spawn_async(
                move || crate::auth_client::power(action),
                move |result: Result<(), String>| {
                    if let Err(err) = result {
                        eprintln!("ddm: power action {action:?} failed: {err}");
                        toast(i18n::power_failed(i18n::current_lang(), action, &err));
                    }
                },
            );
        })
    };

    let ask_power: Rc<dyn Fn(crate::auth_client::PowerAction)> = {
        let run_power = run_power.clone();
        let toast = show_toast.clone();
        let dialog = confirm_dialog.clone();
        let pending = pending_power.clone();
        Rc::new(move |action| {
            if mode == Mode::Test {
                toast(i18n::t(Key::TestPowerBlocked).into());
                return;
            }

            let run_power = run_power.clone();
            let dialog = dialog.clone();
            let pending = pending.clone();

            spawn_async(
                crate::auth_client::logged_in_users,
                move |users: Option<Vec<String>>| {
                    match users {
                        Some(users) if users.is_empty() => run_power(action),
                        Some(_) => {
                            *pending.borrow_mut() = Some(action);
                            dialog.show(&i18n::power_confirm(i18n::current_lang(), action));
                        }
                        None => {
                            // Never fail open when the logged-in user list
                            // cannot be determined.
                            *pending.borrow_mut() = Some(action);
                            dialog.show(&i18n::power_confirm_unknown(
                                i18n::current_lang(),
                                action,
                            ));
                        }
                    }
                },
            );
        })
    };

    {
        let password = password.clone();
        confirm_dialog.connect_cancelled(move || {
            password.grab_focus();
        });
    }
    {
        let pending = pending_power.clone();
        let run_power = run_power.clone();
        confirm_dialog.connect_confirmed(move || {
            if let Some(action) = pending.borrow_mut().take() {
                run_power(action);
            }
        });
    }

    let (power_button, power_menu) = build_power_menu(ask_power);

    let bottom_end = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    bottom_end.set_valign(gtk::Align::Center);
    bottom_end.append(&status_pill);
    bottom_end.append(&power_button);

    let bottom = gtk::CenterBox::new();
    bottom.add_css_class("ddm-bottom");
    bottom.set_overflow(gtk::Overflow::Visible);
    bottom.set_start_widget(Some(&bottom_left));
    bottom.set_end_widget(Some(&bottom_end));
    root.append(&bottom);

    // ── Background wallpaper + content stacking ──
    // The wallpaper is decoded and blurred once the window is mapped; the
    // entrance reveal only starts afterwards, so neither the PNG decode nor
    // the one-off blur can stutter the animation.
    let backdrop = BlurredBackdrop::new();
    overlay.set_child(Some(&backdrop));
    overlay.add_overlay(&root);
    if let Some(banner) = &banner_widget {
        banner.set_valign(gtk::Align::Start);
        banner.set_margin_top(144);
        overlay.add_overlay(banner);
    }
    overlay.add_overlay(&centre);
    overlay.add_overlay(&session_revealer);
    overlay.add_overlay(&power_menu);
    overlay.add_overlay(&toast_revealer);
    overlay.add_overlay(confirm_dialog.widget());
    overlay.add_overlay(&lockout_revealer);

    let overlay_r = overlay.clone();
    let backdrop_r = backdrop.clone();
    let reveal = screenshot.is_none();
    let started = Rc::new(Cell::new(false));
    window.connect_map(move |window| {
        if started.replace(true) {
            return;
        }
        let ready = Rc::new(Cell::new(false));
        let mask = if reveal {
            Some(start_circular_reveal(&overlay_r, ready.clone()))
        } else {
            None
        };

        // The window is mapped before its first allocation, so the wallpaper
        // can only be decoded and baked once the size is known.  The reveal
        // mask covers the screen at full black until the wallpaper is ready.
        let window = window.clone();
        let backdrop = backdrop_r.clone();
        let attempts = Rc::new(Cell::new(0u32));
        gtk::glib::timeout_add_local(Duration::from_millis(16), move || {
            attempts.set(attempts.get() + 1);
            if window.width() > 1 && window.height() > 1 {
                if let Some(texture) = load_background() {
                    backdrop.set_texture(texture);
                    if !backdrop.bake_blur(&window) {
                        eprintln!("ddm: pre-blur setup failed; using live blur");
                    }
                }
                ready.set(true);
                if let Some(mask) = &mask {
                    mask.queue_draw();
                }
                return gtk::glib::ControlFlow::Break;
            }

            if attempts.get() > 120 {
                ready.set(true);
                if let Some(mask) = &mask {
                    mask.queue_draw();
                }
                return gtk::glib::ControlFlow::Break;
            }
            gtk::glib::ControlFlow::Continue
        });
    });

    // Dev-only: start with the power menu open, for screenshots.
    if std::env::var_os("DDM_SCREENSHOT_POWER").is_some() {
        power_menu.set_reveal_child(true);
    }
    if std::env::var_os("DDM_SCREENSHOT_SESSION").is_some() {
        session_revealer.set_reveal_child(true);
    }
    if std::env::var_os("DDM_SCREENSHOT_CONFIRM").is_some() {
        confirm_dialog.show(&i18n::power_confirm(
            i18n::current_lang(),
            crate::auth_client::PowerAction::Shutdown,
        ));
    }
    if let Ok(minutes) = std::env::var("DDM_SCREENSHOT_LOCK") {
        let minutes = minutes.parse::<u64>().unwrap_or(1).max(1);
        show_lockout(minutes * 60, minutes * 60);
    }
    window.set_child(Some(&overlay));

    // 铺满整个屏幕，没有窗口边框 —— Esc 先关确认框，测试模式下再退出。
    window.fullscreen();
    {
        let key = gtk::EventControllerKey::new();
        let win = window.clone();
        let confirm = confirm_dialog.clone();
        let session_esc = session_revealer.clone();
        let power_esc = power_menu.clone();
        key.connect_key_pressed(move |_, keyval, _, _| {
            if keyval == gtk::gdk::Key::Escape {
                if confirm.is_open() {
                    confirm.cancel();
                    return gtk::glib::Propagation::Stop;
                }
                if session_esc.reveals_child() || power_esc.reveals_child() {
                    session_esc.set_reveal_child(false);
                    power_esc.set_reveal_child(false);
                    return gtk::glib::Propagation::Stop;
                }
                if mode == Mode::Test {
                    win.close();
                    return gtk::glib::Propagation::Stop;
                }
            }
            gtk::glib::Propagation::Proceed
        });
        window.add_controller(key);
    }

    window.present();

    // Diagnostic for pointer/click delivery (enabled in test mode only).
    if mode == Mode::Test {
        let window_for_pick = window.clone();
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_pressed(move |_, _, x, y| {
            let picked = window_for_pick.pick(x, y, gtk::PickFlags::DEFAULT);
            let target = match picked {
                Some(widget) => {
                    let classes: Vec<String> = widget
                        .css_classes()
                        .iter()
                        .map(|class| class.to_string())
                        .collect();
                    format!(
                        "{} [{}]",
                        widget.type_().name(),
                        classes.join(" ")
                    )
                }
                None => "nothing".into(),
            };
            eprintln!("ddm: click at ({x:.0}, {y:.0}) on {target}");
        });
        window.add_controller(click);
    }

    // The greeter is a login form: the password field (or the user name when
    // accounts are entered manually) owns the keyboard from the start.
    if manual_login {
        username_entry.grab_focus();
    } else {
        password.grab_focus();
    }

    // Poll the worker once per redraw; the worker itself samples every 5 s.
    {
        let receiver = crate::status::spawn();
        let status_pill = status_pill.clone();
        let network_icon = network_icon.clone();
        let battery_icon = battery_icon.clone();
        gtk::glib::timeout_add_local(Duration::from_millis(400), move || {
            while let Ok(status) = receiver.try_recv() {
                update_system_status(&status, &network_icon, &battery_icon);
                status_pill.set_visible(true);
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    // The daemon wakes the greeter when a user session ends: reset the login
    // state so the next person gets a clean screen.
    if let Some(receiver) = crate::auth_client::spawn_wake_watcher() {
        let password = password.clone();
        let username = username_entry.clone();
        let username_focus = username_entry.clone();
        let password_focus = password.clone();
        let status = status.clone();
        let authenticating = authenticating.clone();
        let confirm = confirm_dialog.clone();
        let session_menu = session_revealer.clone();
        let power_menu = power_menu.clone();
        let field_stack = field_stack.clone();
        let manual_mode = manual_mode.clone();
        let hide_lockout = hide_lockout.clone();
        gtk::glib::timeout_add_local(Duration::from_millis(200), move || {
            let mut woke = false;
            while receiver.try_recv().is_ok() {
                woke = true;
            }

            if woke {
                password.set_text("");
                username.set_text("");
                status.remove_css_class("ddm-ok");
                status.remove_css_class("ddm-error");
                status.set_visible(false);
                status.set_label("");
                authenticating.set(false);
                confirm.hide();
                hide_lockout();
                session_menu.set_reveal_child(false);
                power_menu.set_reveal_child(false);
                field_stack.set_visible_child_name("password");
                if manual_mode.get() {
                    username_focus.grab_focus();
                } else {
                    password_focus.grab_focus();
                }
            }

            gtk::glib::ControlFlow::Continue
        });
    }

    // Align each menu with its control once the bottom bar has been
    // allocated: the session menu shares the session pill's left edge, the
    // power menu shares the power button's right edge (left-aligning it would
    // run off the screen).
    {
        let overlay_menus = overlay.clone();
        let session_pill_menus = session_pill.clone();
        let session_menu_menus = session_menu.clone();
        let session_revealer_menus = session_revealer.clone();
        let power_button_menus = power_button.clone();
        let power_menu_menus = power_menu.clone();
        let menu_tries = Rc::new(Cell::new(0u32));
        gtk::glib::timeout_add_local(Duration::from_millis(16), move || {
            menu_tries.set(menu_tries.get() + 1);
            if overlay_menus.width() <= 1 && menu_tries.get() < 120 {
                return gtk::glib::ControlFlow::Continue;
            }
            position_bottom_menus(
                &overlay_menus,
                &session_pill_menus,
                &session_menu_menus,
                &session_revealer_menus,
                &power_button_menus,
                &power_menu_menus,
            );
            gtk::glib::ControlFlow::Break
        });
    }

    // ── Dev helper: render one frame to PNG, then exit ──
    if let Some(path) = screenshot {
        let win = window.clone();
        let started = std::time::Instant::now();
        let delay = std::env::var("DDM_SCREENSHOT_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(600);
        let attempts = Rc::new(Cell::new(0u32));
        gtk::glib::timeout_add_local(Duration::from_millis(150), move || {
            if started.elapsed() < Duration::from_millis(delay) {
                return gtk::glib::ControlFlow::Continue;
            }
            match capture_window(&win, &path) {
                Ok(()) => {
                    eprintln!("ddm: screenshot written to {path}");
                    if let Some(app) = win.application() {
                        app.quit();
                    }
                    return gtk::glib::ControlFlow::Break;
                }
                Err(err) => {
                    attempts.set(attempts.get() + 1);
                    if attempts.get() >= 8 {
                        eprintln!("ddm: screenshot failed: {err}");
                        if let Some(app) = win.application() {
                            app.quit();
                        }
                        return gtk::glib::ControlFlow::Break;
                    }
                    gtk::glib::ControlFlow::Continue
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------

/// Anchor the two bottom-bar menus to their controls.
fn position_bottom_menus(
    overlay: &gtk::Overlay,
    session_pill: &gtk::Box,
    session_menu: &gtk::Box,
    session_revealer: &gtk::Revealer,
    power_button: &gtk::Button,
    power_revealer: &gtk::Revealer,
) {
    let width = overlay.width() as f64;
    let height = overlay.height() as f64;
    if width <= 1.0 || height <= 1.0 {
        return;
    }

    if let Some(bounds) = session_pill.compute_bounds(overlay) {
        let pill_left = bounds.x() as f64;
        let pill_right = pill_left + bounds.width() as f64;
        let menu_width = session_menu.measure(gtk::Orientation::Horizontal, -1).1 as f64;
        if pill_left + menu_width <= width - 8.0 {
            session_revealer.set_halign(gtk::Align::Start);
            session_revealer.set_margin_start(pill_left.round() as i32);
            session_revealer.set_margin_end(0);
        } else {
            // Left-aligning would push the menu past the right screen edge.
            session_revealer.set_halign(gtk::Align::End);
            session_revealer.set_margin_start(0);
            session_revealer.set_margin_end((width - pill_right).round() as i32);
        }
        session_revealer.set_margin_bottom((height - bounds.y() as f64 + 12.0).round() as i32);
    }

    if let Some(bounds) = power_button.compute_bounds(overlay) {
        let button_right = (bounds.x() + bounds.width()) as f64;
        power_revealer.set_margin_end((width - button_right).round() as i32);
        power_revealer.set_margin_bottom((height - bounds.y() as f64 + 12.0).round() as i32);
    }
}

/// Circular power button that toggles a small in-window menu above it.
fn build_power_menu(
    ask: Rc<dyn Fn(crate::auth_client::PowerAction)>,
) -> (gtk::Button, gtk::Revealer) {
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu.add_css_class("ddm-menu-panel");

    let revealer = gtk::Revealer::new();
    revealer.set_transition_type(gtk::RevealerTransitionType::SlideUp);
    revealer.set_child(Some(&menu));
    revealer.set_halign(gtk::Align::End);
    revealer.set_valign(gtk::Align::End);
    revealer.set_margin_bottom(150);
    revealer.set_margin_end(36);
    revealer.set_reveal_child(false);
    revealer.set_can_target(true);

    for action in [
        crate::auth_client::PowerAction::Shutdown,
        crate::auth_client::PowerAction::Reboot,
        crate::auth_client::PowerAction::Suspend,
    ] {
        let item = gtk::Button::with_label(i18n::power_label(i18n::current_lang(), action));
        item.add_css_class("ddm-menu-item");
        item.set_focus_on_click(false);

        let ask = ask.clone();
        let rev = revealer.clone();
        item.connect_clicked(move |_| {
            rev.set_reveal_child(false);
            ask(action);
        });

        menu.append(&item);
    }

    let button = gtk::Button::new();
    button.set_focus_on_click(false);
    let image = gtk::Image::from_icon_name("system-shutdown-symbolic");
    image.set_pixel_size(14);
    button.set_child(Some(&image));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("ddm-power-btn");

    let rev = revealer.clone();
    button.connect_clicked(move |_| {
        rev.set_reveal_child(!rev.reveals_child());
    });

    (button, revealer)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn update_system_status(
    status: &crate::status::Status,
    network_icon: &gtk::Image,
    battery_icon: &gtk::Image,
) {
    use desider::network::NetworkState;

    let icon = match status.network {
        NetworkState::Wifi => "network-wireless-symbolic",
        NetworkState::Wired => "network-wired-symbolic",
        NetworkState::Offline => "network-wireless-offline-symbolic",
        NetworkState::Unknown => "network-offline-symbolic",
    };
    network_icon.set_icon_name(Some(icon));

    match status.battery {
        Some(battery) => {
            battery_icon.set_visible(true);
            battery_icon.set_icon_name(Some(&battery_icon_name(battery)));
            let tooltip = battery_tooltip(battery);
            battery_icon.set_tooltip_text(Some(&tooltip));
        }
        None => {
            battery_icon.set_visible(false);
            battery_icon.set_tooltip_text(None);
        }
    }
}

fn battery_tooltip(battery: desider::battery::Battery) -> String {
    i18n::battery_tooltip(
        i18n::current_lang(),
        battery.percent,
        battery.charging,
        battery.plugged,
    )
}

fn battery_icon_name(battery: desider::battery::Battery) -> String {
    let level = (((battery.percent as f32) / 10.0).round() as u32 * 10).min(100);
    let suffix = if battery.charging {
        "-charging"
    } else if battery.plugged {
        "-plugged-in"
    } else {
        ""
    };
    format!("battery-level-{level}{suffix}-symbolic")
}

fn find_caps_indicator(widget: &gtk::Widget) -> Option<gtk::Widget> {
    if widget.css_classes().iter().any(|class| class == "caps-lock-indicator") {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_caps_indicator(&current) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

/// Account lock check: shadow lock plus a current pam_faillock lockout.

fn load_greeter_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(GREETER_CSS);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Default wallpaper, embedded into the binary.
const DEFAULT_BACKGROUND: &[u8] = include_bytes!("../resources/default-background.png");

/// Load the greeter background texture.
///
/// `~/.config/desider/background.png` overrides the built‑in default, so a
fn load_last_login() -> (Option<String>, Option<String>) {
    let Ok(text) = fs::read_to_string("/var/lib/desider-display-manager/last-login") else {
        return (None, None);
    };
    let mut user = None;
    let mut session = None;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            match k.trim() {
                "user" => user = Some(v.to_string()),
                "session" => session = Some(v.to_string()),
                _ => {}
            }
        }
    }
    (user, session)
}

/// custom wallpaper can be tried in test mode without rebuilding.
const MAX_BACKGROUND_BYTES: u64 = 32 * 1024 * 1024;

fn load_texture_bounded(path: &std::path::Path, max_bytes: u64) -> Option<gtk::gdk::Texture> {
    use std::io::Read;

    let file = fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return None;
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max_bytes {
        return None;
    }
    gtk::gdk::Texture::from_bytes(&gtk::glib::Bytes::from(&bytes)).ok()
}

fn load_background() -> Option<gtk::gdk::Texture> {
    if let Some(path) = crate::config::SystemConfig::load().background {
        if let Some(texture) = load_texture_bounded(&path, MAX_BACKGROUND_BYTES) {
            return Some(texture);
        }
    }

    let custom = desider::config::config_dir().join("background.png");
    if let Some(texture) = load_texture_bounded(&custom, MAX_BACKGROUND_BYTES) {
        return Some(texture);
    }

    gtk::gdk::Texture::from_bytes(&gtk::glib::Bytes::from_static(DEFAULT_BACKGROUND)).ok()
}

/// Build the optional top banner from the system configuration.
fn build_banner(config: &crate::config::SystemConfig) -> Option<gtk::Box> {
    if config.banner_text.is_empty() {
        return None;
    }

    let banner = gtk::Box::new(gtk::Orientation::Vertical, 0);
    banner.add_css_class("ddm-banner");
    banner.set_halign(gtk::Align::Center);
    let label = gtk::Label::new(Some(&config.banner_text));
    label.add_css_class("ddm-banner-text");
    label.set_wrap(true);
    label.set_justify(gtk::Justification::Center);
    label.set_max_width_chars(80);
    banner.append(&label);
    Some(banner)
}

/// Circular reveal from the bottom-right corner when the greeter starts.
///
/// Until `ready` is set the mask stays fully black, so the animation only
/// begins once the wallpaper has been decoded and blurred.  The clock is then
/// anchored to the moment the compositor reports the first frame as actually
/// displayed: on a cold boot GTK paints well before the display lights up, so
/// an `Instant` taken at paint time made the reveal run off screen.
fn start_circular_reveal(overlay: &gtk::Overlay, ready: Rc<Cell<bool>>) -> gtk::DrawingArea {
    const HOLD_MS: f64 = 500.0;
    const DURATION_MS: f64 = 2000.0;
    /// Give up waiting for presentation feedback after this long.
    const PRESENTATION_TIMEOUT_MS: u128 = 1200;

    let mask = gtk::DrawingArea::new();
    mask.set_hexpand(true);
    mask.set_vexpand(true);
    mask.set_can_target(false);
    overlay.add_overlay(&mask);

    // Monotonic microseconds at which the reveal clock starts (presentation
    // of the first ready frame plus the hold).  `None` keeps the screen black.
    let anchor: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
    let probe: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
    let waiting_since: Rc<Cell<Option<std::time::Instant>>> = Rc::new(Cell::new(None));

    let anchor_draw = anchor.clone();
    let ready_draw = ready.clone();
    mask.set_draw_func(move |_, cr, width, height| {
        let w = width as f64;
        let h = height as f64;

        let elapsed_ms = match (ready_draw.get(), anchor_draw.get()) {
            (true, Some(start)) => (gtk::glib::monotonic_time() - start) as f64 / 1000.0,
            _ => {
                paint_black(cr, w, h);
                return;
            }
        };
        if elapsed_ms < 0.0 {
            paint_black(cr, w, h);
            return;
        }

        let t = (elapsed_ms / DURATION_MS).clamp(0.0, 1.0);
        if t >= 1.0 {
            return;
        }
        let eased = 1.0 - (1.0 - t).powi(2);
        let radius = eased * w.hypot(h);

        cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
        cr.rectangle(0.0, 0.0, w, h);
        cr.new_sub_path();
        cr.arc(w, h, radius, 0.0, std::f64::consts::TAU);
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.fill();
    });

    let overlay_c = overlay.clone();
    let mask_c = mask.clone();
    let ready_tick = ready.clone();
    let anchor_tick = anchor.clone();
    let probe_tick = probe.clone();
    let waiting_tick = waiting_since.clone();
    gtk::glib::timeout_add_local(Duration::from_millis(16), move || {
        if !ready_tick.get() {
            return gtk::glib::ControlFlow::Continue;
        }

        let Some(clock) = mask_c.frame_clock() else {
            return gtk::glib::ControlFlow::Continue;
        };

        if anchor_tick.get().is_none() {
            let counter = match probe_tick.get() {
                Some(counter) => counter,
                None => {
                    // The next frame is the first one that can show the baked
                    // wallpaper; wait until the compositor says it was really
                    // displayed.
                    let counter = clock.frame_counter() + 1;
                    probe_tick.set(Some(counter));
                    waiting_tick.set(Some(std::time::Instant::now()));
                    counter
                }
            };

            if let Some(presented) = crate::presentation::presented_at(&clock, counter) {
                let anchor_us = presented + (HOLD_MS * 1000.0) as i64;
                anchor_tick.set(Some(anchor_us));
                eprintln!(
                    "ddm: entrance reveal anchored to presented frame {counter} ({:.0} ms from now)",
                    (anchor_us - gtk::glib::monotonic_time()) as f64 / 1000.0
                );
            } else if waiting_tick
                .get()
                .is_some_and(|since| since.elapsed().as_millis() >= PRESENTATION_TIMEOUT_MS)
            {
                anchor_tick.set(Some(gtk::glib::monotonic_time() + (HOLD_MS * 1000.0) as i64));
                eprintln!("ddm: no presentation feedback for the entrance reveal; starting anyway");
            }

            mask_c.queue_draw();
            return gtk::glib::ControlFlow::Continue;
        }

        mask_c.queue_draw();
        let start = anchor_tick.get().unwrap_or_default();
        let elapsed_ms = (gtk::glib::monotonic_time() - start) as f64 / 1000.0;
        if elapsed_ms >= DURATION_MS {
            overlay_c.remove_overlay(&mask_c);
            return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
    });

    mask
}

/// Fill the whole area with black.
fn paint_black(cr: &gtk::cairo::Context, width: f64, height: f64) {
    cr.set_source_rgb(0.0, 0.0, 0.0);
    cr.rectangle(0.0, 0.0, width, height);
    let _ = cr.fill();
}

/// Run `callback` once the next frame containing `widget` was really shown.
///
/// Falls back to calling it after 150 ms when the compositor does not report
/// presentation timings.
fn after_next_frame_presented<W, F>(widget: &W, callback: F)
where
    W: IsA<gtk::Widget>,
    F: FnOnce() + 'static,
{
    let Some(clock) = widget.frame_clock() else {
        callback();
        return;
    };

    let counter = clock.frame_counter() + 1;
    let started = std::time::Instant::now();
    let mut callback = Some(callback);

    gtk::glib::timeout_add_local(Duration::from_millis(8), move || {
        let presented = crate::presentation::presented_at(&clock, counter).is_some();
        if presented || started.elapsed() >= Duration::from_millis(150) {
            if let Some(callback) = callback.take() {
                callback();
            }
            gtk::glib::ControlFlow::Break
        } else {
            gtk::glib::ControlFlow::Continue
        }
    });
}

/// Run `work` on a worker thread and `done` back on the main loop.
fn spawn_async<T, W, D>(work: W, done: D)
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
    D: FnOnce(T) + 'static,
{
    const ASYNC_TIMEOUT: Duration = Duration::from_secs(10);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });

    let started = std::time::Instant::now();
    let mut done = Some(done);
    gtk::glib::timeout_add_local(Duration::from_millis(30), move || {
        match receiver.try_recv() {
            Ok(value) => {
                if let Some(done) = done.take() {
                    done(value);
                }
                gtk::glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => {
                if started.elapsed() >= ASYNC_TIMEOUT {
                    eprintln!("ddm: UI backend request timed out");
                    gtk::glib::ControlFlow::Break
                } else {
                    gtk::glib::ControlFlow::Continue
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
        }
    });
}

type LockCache = Arc<Mutex<Vec<Option<(bool, u64)>>>>;

/// Query one account's lock state and store it in the shared cache.
fn fetch_account_lock(name: &str, index: usize, cache: &LockCache) {
    let info = crate::auth_client::account_lock_info(name).unwrap_or((false, 0));
    if let Ok(mut states) = cache.lock() {
        if index < states.len() {
            states[index] = Some(info);
        }
    }
}

/// Shake a row left and right a few times (wrong-password feedback).
fn shake_row(row: &gtk::Box) {
    let row = row.clone();
    let mut step: i32 = 0;
    gtk::glib::timeout_add_local(Duration::from_millis(22), move || {
        step += 1;
        if step > 16 {
            row.set_margin_start(0);
            row.set_margin_end(0);
            return gtk::glib::ControlFlow::Break;
        }

        let progress = step as f64 / 16.0;
        let amplitude = 8.0 * (1.0 - progress);
        let phase = step as f64 * std::f64::consts::PI * 0.8;
        let shift = amplitude * phase.sin();

        // Keep margin_start + margin_end constant so the row centre stays put.
        row.set_margin_start((16.0 + shift).max(0.0) as i32);
        row.set_margin_end((16.0 - shift).max(0.0) as i32);
        gtk::glib::ControlFlow::Continue
    });
}

/// Fill one account page (avatar, gap, name) for the switch animation.
fn fill_account_page(page: &gtk::Box, user: &desider::users::User) {
    while let Some(child) = page.first_child() {
        page.remove(&child);
    }
    page.append(&desider::avatar::avatar_widget(user, 168, "ddm-avatar"));
    page.append(&spacer(14));

    let name = gtk::Label::new(Some(&user.real_name));
    name.add_css_class("ddm-user");
    // Same 36 px slot as the user name entry on the manual page, so the
    // password field stays put when switching accounts.
    name.set_size_request(-1, 36);
    name.set_halign(gtk::Align::Center);
    page.append(&name);
}

/// Fill one account page with the silhouette avatar for manual entry.
fn fill_manual_page(page: &gtk::Box) {
    while let Some(child) = page.first_child() {
        page.remove(&child);
    }
    page.append(&crate::picker::silhouette_avatar(168, "ddm-avatar", 84));
    page.append(&spacer(14));
    page.append(&spacer(36));
}

/// Empty fixed-height spacer used to balance the centred login block.
fn spacer(height: i32) -> gtk::Box {
    let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    spacer.set_size_request(-1, height);
    spacer
}

/// Empty fixed-width spacer used to offset the password row.
fn spacer_w(width: i32) -> gtk::Box {
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_size_request(width, -1);
    spacer
}

/// Render the window's widget tree with the gsk renderer and save it as PNG.
///
/// This avoids compositor screenshot permissions entirely and renders
/// exactly what GTK painted.
fn capture_window(window: &gtk::ApplicationWindow, path: &str) -> Result<(), String> {
    let width = window.width() as f64;
    let height = window.height() as f64;
    if width <= 0.0 || height <= 0.0 {
        return Err("window has not been allocated yet".into());
    }

    let paintable = gtk::WidgetPaintable::new(Some(window));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width, height);

    let node = snapshot.to_node().ok_or("empty paint node")?;
    let renderer = window
        .native()
        .and_then(|native| native.renderer())
        .ok_or("no gsk renderer for window")?;

    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).map_err(|err| err.to_string())
}

/// Keep the bottom-left clock in sync with local time.
fn tick_clock(clock: &gtk::Label) {
    refresh_clock(clock);
    let clock = clock.clone();
    gtk::glib::timeout_add_local(Duration::from_secs(1), move || {
        refresh_clock(&clock);
        gtk::glib::ControlFlow::Continue
    });
}

fn refresh_clock(clock: &gtk::Label) {
    if let Ok(now) = gtk::glib::DateTime::now_local() {
        if let Ok(time) = now.format("%H:%M") {
            clock.set_label(&time);
        }
    }
}
