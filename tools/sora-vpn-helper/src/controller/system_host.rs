//! The host network as the supervisor changes it.

use std::{
    os::fd::OwnedFd,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use crate::controller::{
    clock::unix_now_ms, command, error::ControllerError, network::Host, state::State, store::Store,
    tun,
};

/// The kernel removes an interface shortly after the end of its last process.
const REMOVAL_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

pub(crate) struct SystemHost {
    pub(crate) store: Store,
}

impl Host for SystemHost {
    type Device = OwnedFd;

    fn save(&mut self, state: &State) -> Result<(), ControllerError> {
        self.store.save(state)
    }

    fn run(&mut self, program: &str, arguments: &[String]) -> Result<String, ControllerError> {
        command::run(program, arguments)
    }

    fn now_ms(&self) -> Result<u64, ControllerError> {
        unix_now_ms()
    }

    fn has_ipv6(&mut self) -> bool {
        Path::new("/proc/net/if_inet6").exists()
    }

    fn create_interface(&mut self, name: &str) -> Result<OwnedFd, ControllerError> {
        let interface = tun::create(name)?;
        tun::enable_ipv6(name)?;
        Ok(interface)
    }

    fn end_persistence(&mut self, device: &OwnedFd) -> Result<(), ControllerError> {
        Ok(tun::end_persistence(device)?)
    }

    fn interface_is_gone(&mut self, name: &str) -> Result<bool, ControllerError> {
        let path = Path::new("/sys/class/net").join(name);
        let deadline = Instant::now() + REMOVAL_TIMEOUT;
        while path.try_exists()? {
            if Instant::now() >= deadline {
                return Ok(false);
            }
            thread::sleep(POLL_INTERVAL);
        }
        Ok(true)
    }
}
