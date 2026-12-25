//! Background system status for the greeter's bottom-right capsule.
//!
//! NetworkManager queries and battery sysfs reads happen on a worker thread so
//! the GTK main loop never blocks on D-Bus.  The actual reads live in
//! `desider::network` and `desider::battery`.

use std::sync::mpsc;
use std::time::Duration;

use desider::battery::Battery;
use desider::network::NetworkState;

#[derive(Clone, Copy, Debug)]
pub struct Status {
    pub network: NetworkState,
    pub battery: Option<Battery>,
}

/// Spawn the status worker.  Battery is sampled every second; NetworkManager
/// is queried every fifth tick (D-Bus is much more expensive than sysfs).
pub fn spawn() -> mpsc::Receiver<Status> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut network = NetworkState::Unknown;
        let mut ticks = 0u64;
        loop {
            if ticks.is_multiple_of(5) {
                network = desider::network::state();
            }
            let status = Status {
                network,
                battery: desider::battery::read(),
            };
            if sender.send(status).is_err() {
                break;
            }
            ticks += 1;
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    receiver
}
