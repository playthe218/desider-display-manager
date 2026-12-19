//! Virtual terminal helpers for the privileged display-manager backend.
//!
//! A display manager hands every graphical session its own VT.  The helpers
//! here keep that bookkeeping boring and observable: parse tty names, pick a
//! free number, switch VTs and put the console into graphics mode so a text
//! login prompt never flashes on top of a freshly started compositor.

use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::time::{Duration, Instant};

/// Number of virtual terminals the kernel hands out by default.
const MAX_VT: u32 = 63;

/// First VT a user session may use; tty1 belongs to the greeter.
const FIRST_USER_VT: u32 = 2;

const VT_ACTIVATE: libc::c_ulong = 0x5606;

/// System-wide "no VT switching" switch (kernel `vt_dont_switch`).
const VT_LOCKSWITCH: libc::c_ulong = 0x560b;
const VT_UNLOCKSWITCH: libc::c_ulong = 0x560c;

const KDSETMODE: libc::c_ulong = 0x4b3a;
const KD_TEXT: libc::c_int = 0x00;
const KD_GRAPHICS: libc::c_int = 0x01;

/// Parse a virtual terminal number out of `tty3` or `/dev/tty3`.
pub fn vtnr(tty: &str) -> Option<u32> {
    tty.trim_start_matches("/dev/")
        .strip_prefix("tty")
        .and_then(|number| number.parse().ok())
}

/// Smallest user VT (>= 2) that is not in `used`.
///
/// `used` is the union of the daemon's own reservations and whatever logind
/// reports, so a session is never placed on a VT someone already owns.
pub fn pick_free_vt(used: &BTreeSet<u32>) -> Option<u32> {
    (FIRST_USER_VT..=MAX_VT).find(|number| !used.contains(number))
}

/// Number of the VT the seat is currently showing.
pub fn active_vt() -> Option<u32> {
    let text = std::fs::read_to_string("/sys/class/tty/tty0/active").ok()?;
    vtnr(text.trim())
}

fn open_vt(number: u32) -> Option<std::fs::File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        // Never acquire the VT as a controlling terminal: the session
        // compositor owns its own tty semantics.
        .custom_flags(libc::O_NOCTTY)
        .open(format!("/dev/tty{number}"))
        .ok()
}

/// The current console, or VT 1 as a fallback.
fn open_console() -> Option<std::fs::File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/tty0")
        .ok()
        .or_else(|| open_vt(1))
}

/// Wake a VT up (equivalent to `chvt`).  Returns `false` if the kernel
/// rejected the request.
pub fn activate(number: u32) -> bool {
    let Some(file) = open_vt(number) else {
        return false;
    };
    unsafe {
        libc::ioctl(file.as_raw_fd(), VT_ACTIVATE, number as libc::c_int) == 0
    }
}

/// Wait until `number` is the active VT, up to `timeout`.
pub fn wait_active(number: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if active_vt() == Some(number) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Suppress the text console on `number` (a black screen until the
/// compositor draws its first frame).
pub fn set_graphics(number: u32) -> bool {
    set_mode(number, KD_GRAPHICS)
}

/// Restore the normal text console on a VT a session just left.
pub fn set_text(number: u32) -> bool {
    set_mode(number, KD_TEXT)
}

fn set_mode(number: u32, mode: libc::c_int) -> bool {
    let Some(file) = open_vt(number) else {
        return false;
    };
    unsafe { libc::ioctl(file.as_raw_fd(), KDSETMODE, mode) == 0 }
}

/// Disallow VT switching for the whole system until [`unlock_switching`].
///
/// This is the kernel's global `vt_dont_switch` flag (`VT_LOCKSWITCH`).  It
/// needs `CAP_SYS_TTY_CONFIG`, i.e. root.
pub fn lock_switching() -> bool {
    let Some(file) = open_console() else {
        return false;
    };
    unsafe { libc::ioctl(file.as_raw_fd(), VT_LOCKSWITCH) == 0 }
}

/// Re-allow VT switching.
pub fn unlock_switching() -> bool {
    let Some(file) = open_console() else {
        return false;
    };
    unsafe { libc::ioctl(file.as_raw_fd(), VT_UNLOCKSWITCH) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tty_names() {
        assert_eq!(vtnr("tty2"), Some(2));
        assert_eq!(vtnr("/dev/tty12"), Some(12));
        assert_eq!(vtnr("seat0"), None);
        assert_eq!(vtnr(""), None);
    }

    #[test]
    fn picks_lowest_free_vt() {
        assert_eq!(pick_free_vt(&BTreeSet::new()), Some(2));
        assert_eq!(pick_free_vt(&BTreeSet::from([1, 2])), Some(3));
        assert_eq!(pick_free_vt(&BTreeSet::from([1, 2, 4])), Some(3));
        assert_eq!(pick_free_vt(&BTreeSet::from([1, 3])), Some(2));
    }

    #[test]
    fn no_free_vt() {
        let all: BTreeSet<u32> = (1..=63).collect();
        assert_eq!(pick_free_vt(&all), None);
    }
}
