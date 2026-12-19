//! Frame presentation timing.
//!
//! GTK builds frames a while before the compositor actually scans them out.
//! On a cold boot that gap can exceed a second, which used to make the
//! entrance reveal run "off screen": by the time the display lit up, the
//! animation had already advanced.  `presentation_time()` is the moment the
//! compositor reports the frame as displayed (Wayland `wp_presentation`), so
//! animations can be anchored to what the user actually sees.

use gtk4::gdk;

/// Monotonic microseconds at which `frame_counter` was displayed, if the
/// compositor has already reported that frame.
pub fn presented_at(clock: &gdk::FrameClock, frame_counter: i64) -> Option<i64> {
    let timings = clock.timings(frame_counter)?;
    if !timings.is_complete() {
        return None;
    }

    let presentation_time = timings.presentation_time();
    if presentation_time > 0 {
        Some(presentation_time)
    } else {
        None
    }
}
