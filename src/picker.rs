//! Account picker for the greeter.
//!
//! Collapsed it shows the current account on top with the other avatars
//! tucked behind it (`[]]]]`).  Hovering spreads them (`[][][][]`); clicking
//! a chip selects that account and animates the chips into their new slots
//! (selected account slides to the left and is painted on top).
//!
//! A final chip with a person silhouette represents "other user": selecting
//! it switches the greeter to typing a user name and password by hand.

use gtk4::prelude::*;
use gtk4 as gtk;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const CHIP: i32 = 36;
const COLLAPSED_STEP: f64 = 14.0;
const SPREAD_STEP: f64 = 42.0;
const FRAME_MS: u64 = 16;
const STEP_EASING: f64 = 0.28;
const POSITION_EASING: f64 = 0.30;

/// Tooltip for the manual entry ("other user") chip.
const MANUAL_TOOLTIP: &str = "其他用户（输入用户名和密码）";

pub struct AvatarPicker {
    pub root: gtk::Box,
    _inner: Rc<Inner>,
}

struct Chip {
    user: usize,
    button: gtk::Button,
    position: Cell<f64>,
}

struct Inner {
    users: Vec<desider::users::User>,
    current: Cell<usize>,
    on_select: Rc<dyn Fn(usize)>,
    root: gtk::Box,
    fixed: gtk::Fixed,
    chips: std::cell::RefCell<Vec<Chip>>,
    hovered: Cell<bool>,
    step: Cell<f64>,
    animating: Cell<bool>,
}

impl AvatarPicker {
    pub fn new(
        users: Vec<desider::users::User>,
        current: usize,
        on_select: Rc<dyn Fn(usize)>,
    ) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("ddm-user-picker");
        root.set_valign(gtk::Align::Center);
        root.set_halign(gtk::Align::Start);
        root.set_hexpand(false);

        let fixed = gtk::Fixed::new();
        fixed.add_css_class("ddm-user-stack");
        // The avatars' separation ring is drawn as a box-shadow outside the
        // 36 px chip; let it paint outside the fixed, otherwise the top and
        // bottom of the ring get clipped.
        fixed.set_overflow(gtk::Overflow::Visible);
        root.set_overflow(gtk::Overflow::Visible);
        root.append(&fixed);

        // `users.len()` is the sentinel index of the manual-entry chip.
        let current = current.min(users.len());

        let inner = Rc::new(Inner {
            users,
            current: Cell::new(current),
            on_select,
            root: root.clone(),
            fixed,
            chips: Default::default(),
            hovered: Cell::new(false),
            step: Cell::new(COLLAPSED_STEP),
            animating: Cell::new(false),
        });

        inner.build_chips();

        let motion = gtk::EventControllerMotion::new();
        {
            let weak = Rc::downgrade(&inner);
            motion.connect_enter(move |_, _, _| {
                if let Some(inner) = weak.upgrade() {
                    inner.enter();
                }
            });
        }
        {
            let weak = Rc::downgrade(&inner);
            motion.connect_leave(move |_| {
                if let Some(inner) = weak.upgrade() {
                    inner.leave();
                }
            });
        }
        root.add_controller(motion);

        Self {
            root,
            _inner: inner,
        }
    }
}

impl Inner {
    /// Number of chips: one per account plus the manual-entry chip.
    fn count(&self) -> usize {
        self.users.len() + 1
    }

    fn enter(self: &Rc<Self>) {
        if self.hovered.get() {
            return;
        }
        self.hovered.set(true);
        self.ensure_animation();
    }

    fn leave(self: &Rc<Self>) {
        if !self.hovered.get() {
            return;
        }
        self.hovered.set(false);
        self.ensure_animation();
    }

    fn display_position(&self, user: usize) -> f64 {
        let count = self.count();
        let current = self.current.get() % count;
        ((user + count - current) % count) as f64
    }

    fn apply_step(self: &Rc<Self>, step: f64) {
        for chip in self.chips.borrow().iter() {
            self.fixed
                .move_(&chip.button, chip.position.get() * step, 0.0);
        }

        let width = CHIP as f64 + step * (self.count() as f64 - 1.0);
        let width = width.round() as i32;
        self.fixed.set_size_request(width, CHIP);
        self.root.set_size_request(width, CHIP);
    }

    fn ensure_animation(self: &Rc<Self>) {
        if self.animating.get() {
            return;
        }
        self.animating.set(true);

        let weak = Rc::downgrade(self);
        gtk::glib::timeout_add_local(Duration::from_millis(FRAME_MS), move || {
            let Some(inner) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };

            let target_step = if inner.hovered.get() {
                SPREAD_STEP
            } else {
                COLLAPSED_STEP
            };
            let step = inner.step.get();
            let next_step = step + (target_step - step) * STEP_EASING;
            let step_done = (target_step - next_step).abs() < 0.2;
            let step = if step_done { target_step } else { next_step };
            inner.step.set(step);

            let mut busy = !step_done;

            for chip in inner.chips.borrow().iter() {
                let target = inner.display_position(chip.user);
                let position = chip.position.get();
                let next = position + (target - position) * POSITION_EASING;

                if (target - next).abs() < 0.01 {
                    chip.position.set(target);
                } else {
                    chip.position.set(next);
                    busy = true;
                }

                inner
                    .fixed
                    .move_(&chip.button, chip.position.get() * step, 0.0);
            }

            let width = CHIP as f64 + step * (inner.count() as f64 - 1.0);
            let width = width.round() as i32;
            inner.fixed.set_size_request(width, CHIP);
            inner.root.set_size_request(width, CHIP);

            if busy {
                gtk::glib::ControlFlow::Continue
            } else {
                inner.animating.set(false);
                gtk::glib::ControlFlow::Break
            }
        });
    }

    fn build_chips(self: &Rc<Self>) {
        while let Some(child) = self.fixed.first_child() {
            self.fixed.remove(&child);
        }
        self.chips.borrow_mut().clear();

        let count = self.count();
        self.current.set(self.current.get().min(count - 1));

        for user in 0..count {
            let chip = self.make_chip(user);
            let position = self.display_position(user);
            self.chips.borrow_mut().push(Chip {
                user,
                button: chip,
                position: Cell::new(position),
            });
        }

        self.reorder_z();
        self.apply_step(self.step.get());
    }

    fn reorder_z(self: &Rc<Self>) {
        let chips = self.chips.borrow();

        for chip in chips.iter() {
            // `build_chips` reorders before the chips have been added to the
            // fixed; removing them there trips a GTK assertion.
            if chip.button.parent().is_some() {
                self.fixed.remove(&chip.button);
            }
        }

        let mut ordered: Vec<(f64, &Chip)> = chips
            .iter()
            .map(|chip| (self.display_position(chip.user), chip))
            .collect();
        ordered.sort_by(|a, b| b.0.total_cmp(&a.0));

        let step = self.step.get();
        for (_, chip) in ordered {
            self.fixed
                .put(&chip.button, chip.position.get() * step, 0.0);
        }
    }

    fn make_chip(self: &Rc<Self>, index: usize) -> gtk::Button {
        let chip = gtk::Button::new();
        chip.add_css_class("ddm-user-chip");
        chip.set_hexpand(false);
        chip.set_halign(gtk::Align::Center);
        // Keep keyboard focus on the password field: clicking an avatar must
        // not move the caret out of the login form.
        chip.set_focus_on_click(false);
        if index == self.users.len() {
            chip.set_tooltip_text(Some(MANUAL_TOOLTIP));
            chip.set_child(Some(&silhouette_avatar(CHIP, "ddm-mini-avatar", 20)));
        } else {
            let user = &self.users[index];
            chip.set_tooltip_text(Some(&user.real_name));
            chip.set_child(Some(&desider::avatar::avatar_widget(
                user,
                CHIP,
                "ddm-mini-avatar",
            )));
        }

        let weak = Rc::downgrade(self);
        chip.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.select(index);
            }
        });
        chip
    }

    fn select(self: &Rc<Self>, index: usize) {
        if index >= self.count() || index == self.current.get() {
            return;
        }
        self.current.set(index);
        (self.on_select)(index);

        let weak = Rc::downgrade(self);
        gtk::glib::idle_add_local_once(move || {
            if let Some(inner) = weak.upgrade() {
                inner.reorder_z();
                inner.ensure_animation();
            }
        });
    }
}

/// Circular frosted-glass avatar with a person silhouette, drawn the same way
/// as an account without a custom avatar.
///
/// Used both for the picker's "other user" chip and for the large avatar on
/// the manual-entry page.
pub fn silhouette_avatar(size: i32, css_class: &str, icon_size: i32) -> gtk::Box {
    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    container.add_css_class(css_class);
    container.add_css_class("desider-avatar-fallback");
    container.set_size_request(size, size);
    container.set_halign(gtk::Align::Center);
    container.set_valign(gtk::Align::Center);

    // Paint the glass circle and its ring ourselves for the same reason as
    // `libdesider::avatar`: a CSS border-radius can clip a corner during a
    // stack transition, and a circle tangent to the widget bounds gets its
    // top antialiased edge clipped.
    let glass = gtk::DrawingArea::new();
    glass.set_hexpand(true);
    glass.set_vexpand(true);
    glass.set_draw_func(|_, cr, width, height| {
        let w = width as f64;
        let h = height as f64;
        let min = w.min(h);
        let ring = (min * 0.012).clamp(1.0, 2.0);
        let radius = (min / 2.0 - 1.0 - ring / 2.0).max(0.0);
        let (cx, cy) = (w / 2.0, h / 2.0);

        cr.set_source_rgba(20.0 / 255.0, 20.0 / 255.0, 24.0 / 255.0, 0.34);
        cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();

        cr.set_source_rgba(6.0 / 255.0, 6.0 / 255.0, 8.0 / 255.0, 0.40);
        cr.set_line_width(ring);
        cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
    });

    let icon = gtk::Image::from_icon_name("avatar-default-symbolic");
    icon.set_pixel_size(icon_size);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    icon.add_css_class("ddm-silhouette-icon");

    let overlay = gtk::Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);
    overlay.set_child(Some(&glass));
    overlay.add_overlay(&icon);
    container.append(&overlay);

    container
}
