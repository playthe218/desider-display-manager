//! Account picker for the greeter.
//!
//! Collapsed it shows the current account on top with the other avatars
//! tucked behind it (`[]]]]`).  Hovering spreads them (`[][][][]`); clicking
//! a chip selects that account and animates the chips into their new slots
//! (selected account slides to the left and is painted on top).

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

        let current = current.min(users.len().saturating_sub(1));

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
        let count = self.users.len();
        if count == 0 {
            return 0.0;
        }
        let current = self.current.get() % count;
        ((user + count - current) % count) as f64
    }

    fn apply_step(self: &Rc<Self>, step: f64) {
        let count = self.users.len();
        for chip in self.chips.borrow().iter() {
            self.fixed
                .move_(&chip.button, chip.position.get() * step, 0.0);
        }

        let width = if count == 0 {
            CHIP as f64
        } else {
            CHIP as f64 + step * (count as f64 - 1.0)
        };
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

            let count = inner.users.len();
            let width = if count == 0 {
                CHIP as f64
            } else {
                CHIP as f64 + step * (count as f64 - 1.0)
            };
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

        let count = self.users.len();
        if count == 0 {
            return;
        }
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
        let user = &self.users[index];
        let chip = gtk::Button::new();
        chip.add_css_class("ddm-user-chip");
        chip.set_hexpand(false);
        chip.set_halign(gtk::Align::Center);
        // Keep keyboard focus on the password field: clicking an avatar must
        // not move the caret out of the login form.
        chip.set_focus_on_click(false);
        chip.set_tooltip_text(Some(&user.real_name));
        chip.set_child(Some(&desider::avatar::avatar_widget(
            user,
            CHIP,
            "ddm-mini-avatar",
        )));

        let weak = Rc::downgrade(self);
        chip.connect_clicked(move |_| {
            if let Some(inner) = weak.upgrade() {
                inner.select(index);
            }
        });
        chip
    }

    fn select(self: &Rc<Self>, index: usize) {
        if index >= self.users.len() || index == self.current.get() {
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
