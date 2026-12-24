//! What the controller must remember while a session exists.
//!
//! The supervisor writes the state before it changes the host. Another process can then undo the
//! changes when the supervisor is killed.

use norito::codec::{Decode, Encode};
use sora_vpn_helper::routes::{AddressFamily, HostRoute};

use crate::controller::error::{ControllerError, refused};

/// Marks the format of the state file.
const MAGIC: &[u8; 8] = b"SVPNST3\0";
/// Limit of the state file. The largest session needs a fraction of it.
pub(crate) const MAX_STATE_BYTES: usize = 256 * 1024;

/// Process of the controller. The start time tells it from a later process with the same number,
/// and the state does not survive a restart of the host.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
#[norito(decode_from_slice)]
pub(crate) struct ProcessIdentity {
    pub(crate) pid: u32,
    pub(crate) start_time_ticks: u64,
}

/// Where a session is in its life.
#[derive(Debug, Clone, Copy, Encode, Decode, PartialEq, Eq, Default)]
#[norito(decode_from_slice)]
pub(crate) enum Phase {
    /// There is no session.
    #[default]
    Idle,
    /// A supervisor is setting one up.
    Starting,
    /// Packets can flow.
    Active,
    /// The session is over or damaged. Its routes stay until the user ends it.
    RepairRequired,
}

/// Session that a verified ticket names.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
#[norito(decode_from_slice)]
pub(crate) struct SessionBinding {
    pub(crate) session_id: [u8; 16],
    pub(crate) relay_endpoint: String,
    pub(crate) ticket_expires_at_ms: u64,
}

/// How far the changes of the host network are.
#[derive(Debug, Clone, Copy, Encode, Decode, PartialEq, Eq)]
#[norito(decode_from_slice)]
pub(crate) enum JournalPhase {
    /// Any subset of the changes may be in place.
    Planned,
    /// All changes are in place.
    Prepared,
    /// Any subset of the changes may be undone.
    Cleaning,
}

/// Changes of the host network that outlive the supervisor.
///
/// The addresses, the name servers and the tunnel routes are missing here, because the kernel and
/// the resolver drop them together with the interface.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
#[norito(decode_from_slice)]
pub(crate) struct NetworkJournal {
    pub(crate) interface: String,
    pub(crate) phase: JournalPhase,
    pub(crate) routes: Vec<HostRoute>,
    /// Address family without access because the tunnel does not carry it.
    pub(crate) blocked_family: Option<AddressFamily>,
}

/// State of the controller. There is at most one session per host.
#[derive(Debug, Clone, Encode, Decode, PartialEq, Eq)]
#[norito(decode_from_slice)]
pub(crate) struct State {
    pub(crate) phase: Phase,
    /// Payload bytes from the relay.
    pub(crate) bytes_in: u64,
    /// Payload bytes to the relay.
    pub(crate) bytes_out: u64,
    pub(crate) message: String,
    /// User who started the session and who alone may end it.
    pub(crate) owner_uid: Option<u32>,
    /// Root process that owns the interface, the routes and this state.
    pub(crate) supervisor: Option<ProcessIdentity>,
    /// Process without privileges that talks to the relay.
    pub(crate) worker: Option<ProcessIdentity>,
    pub(crate) session: Option<SessionBinding>,
    pub(crate) network: Option<NetworkJournal>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            bytes_in: 0,
            bytes_out: 0,
            message: "ready".to_owned(),
            owner_uid: None,
            supervisor: None,
            worker: None,
            session: None,
            network: None,
        }
    }
}

impl State {
    /// Session that this supervisor is about to set up.
    pub(crate) fn starting(owner_uid: u32, supervisor: ProcessIdentity) -> Self {
        Self {
            phase: Phase::Starting,
            message: "connecting".to_owned(),
            owner_uid: Some(owner_uid),
            supervisor: Some(supervisor),
            ..Self::default()
        }
    }

    /// Record that the session cannot continue. The routes stay, so nothing leaves the host.
    pub(crate) fn require_repair(&mut self, reason: &str) {
        self.phase = Phase::RepairRequired;
        self.message = format!("{reason}; its traffic stays blocked until the VPN is disconnected");
    }

    /// Bring the state in line with the processes and the time.
    pub(crate) fn refresh(
        &mut self,
        now_ms: u64,
        mut is_alive: impl FnMut(&ProcessIdentity) -> Result<bool, ControllerError>,
    ) -> Result<(), ControllerError> {
        for process in [&mut self.supervisor, &mut self.worker] {
            if let Some(identity) = process
                && !is_alive(identity)?
            {
                *process = None;
            }
        }
        let expired = self
            .session
            .as_ref()
            .is_some_and(|session| session.ticket_expires_at_ms <= now_ms);
        match self.phase {
            Phase::Active if self.supervisor.is_none() || self.worker.is_none() => {
                self.require_repair("the VPN stopped unexpectedly");
            }
            Phase::Active if expired => self.require_repair("the paid time has ended"),
            Phase::Starting if self.supervisor.is_none() => {
                if self.network.is_some() {
                    self.require_repair("the VPN stopped while it was being set up");
                } else if self.worker.is_none() {
                    *self = Self::default();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether this supervisor has finished its setup. The session may be over again already.
    pub(crate) fn is_set_up_by(&self, supervisor: &ProcessIdentity) -> bool {
        self.supervisor.as_ref() == Some(supervisor)
            && matches!(self.phase, Phase::Active | Phase::RepairRequired)
            && self.has_prepared_network()
    }

    fn has_prepared_network(&self) -> bool {
        self.network
            .as_ref()
            .is_some_and(|network| network.phase == JournalPhase::Prepared)
    }

    /// Fail for a state that no controller has written.
    pub(crate) fn validate(&self) -> Result<(), ControllerError> {
        let has_number = |process: &Option<ProcessIdentity>| {
            process.as_ref().is_none_or(|process| process.pid > 1)
        };
        let has_process = self.supervisor.is_some() || self.worker.is_some();
        let is_empty = !has_process && self.session.is_none() && self.network.is_none();
        let valid = has_number(&self.supervisor)
            && has_number(&self.worker)
            && self.owner_uid != Some(0)
            && self.owner_uid.is_some() == (self.phase != Phase::Idle)
            && (self.network.is_none() || self.session.is_some())
            && match self.phase {
                Phase::Idle => is_empty,
                Phase::Starting => has_process,
                Phase::Active => {
                    self.supervisor.is_some()
                        && self.worker.is_some()
                        && self.has_prepared_network()
                }
                Phase::RepairRequired => self.session.is_some(),
            };
        if valid {
            Ok(())
        } else {
            refused("the VPN state is inconsistent")
        }
    }

    /// Only the owner of a session may see or replace it.
    pub(crate) fn authorize_owner(&self, uid: u32) -> Result<(), ControllerError> {
        match self.owner_uid {
            Some(owner) if owner != uid => {
                refused("the VPN session belongs to another user of this computer")
            }
            _ => Ok(()),
        }
    }

    /// Ending a session needs its identifier, so that a late request cannot end the next one.
    pub(crate) fn authorize_session(
        &self,
        uid: u32,
        session_id: [u8; 16],
    ) -> Result<(), ControllerError> {
        self.authorize_owner(uid)?;
        match &self.session {
            Some(session) if session.session_id == session_id => Ok(()),
            _ => refused("there is no VPN session with this identifier"),
        }
    }

    pub(crate) fn encode_frame(&self) -> Result<Vec<u8>, ControllerError> {
        self.validate()?;
        let mut frame = MAGIC.to_vec();
        self.encode_to(&mut frame);
        if frame.len() > MAX_STATE_BYTES {
            return refused("the VPN state is too large");
        }
        Ok(frame)
    }

    pub(crate) fn decode_frame(frame: &[u8]) -> Result<Self, ControllerError> {
        let state = frame
            .strip_prefix(MAGIC)
            .and_then(|bytes| norito::codec::decode_exact_from_slice::<Self>(bytes).ok());
        let Some(state) = state else {
            return refused("the VPN state file is damaged");
        };
        state.validate()?;
        Ok(state)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use sora_vpn_helper::routes::{Network, RoutePlan, relay_route};

    use super::*;
    use crate::controller::test_policy::{EXPIRES_AT_MS, NOW_MS, policy};

    pub(crate) const OWNER: u32 = 501;

    pub(crate) fn supervisor_process() -> ProcessIdentity {
        ProcessIdentity {
            pid: 100,
            start_time_ticks: 5_000,
        }
    }

    pub(crate) fn worker_process() -> ProcessIdentity {
        ProcessIdentity {
            pid: 101,
            start_time_ticks: 5_001,
        }
    }

    fn journal(phase: JournalPhase) -> NetworkJournal {
        let relay = "1.1.1.1".parse().expect("relay");
        let plan =
            RoutePlan::new(relay, &["0.0.0.0/0".parse().expect("network")], &[]).expect("plan");
        let mut routes = plan.blocks;
        routes.push(relay_route(relay, "1.1.1.1 via 192.168.1.1 dev eth0", None).expect("route"));
        NetworkJournal {
            interface: "srvpn0123456789".to_owned(),
            phase,
            routes,
            blocked_family: plan.blocked_family,
        }
    }

    /// State in every phase, as the controller writes it.
    fn states() -> [State; 7] {
        let starting = State::starting(OWNER, supervisor_process());
        let isolated = State {
            worker: Some(worker_process()),
            ..starting.clone()
        };
        let bound = State {
            session: Some(SessionBinding {
                session_id: policy().session_id,
                relay_endpoint: policy().pins.endpoint,
                ticket_expires_at_ms: EXPIRES_AT_MS,
            }),
            ..isolated.clone()
        };
        let preparing = State {
            network: Some(journal(JournalPhase::Planned)),
            ..bound.clone()
        };
        let active = State {
            phase: Phase::Active,
            bytes_in: 7,
            bytes_out: 8,
            network: Some(journal(JournalPhase::Prepared)),
            ..bound.clone()
        };
        let mut blocked = active.clone();
        blocked.worker = None;
        blocked.require_repair("the relay is gone");
        [
            State::default(),
            starting,
            isolated,
            bound,
            preparing,
            active,
            blocked,
        ]
    }

    #[test]
    fn every_phase_survives_a_round_trip() {
        for state in states() {
            let frame = state.encode_frame().expect("frame");
            assert_eq!(State::decode_frame(&frame).expect("state"), state);
            for damaged in [
                &frame[1..],
                &frame[..frame.len() - 1],
                &[frame.as_slice(), &[0]].concat(),
                b"SVPNST2\0",
                b"",
            ] {
                assert!(State::decode_frame(damaged).is_err());
            }
        }
    }

    #[test]
    fn the_largest_session_fits() {
        let mut state = states()[5].clone();
        let network = |index: u16| -> Network {
            format!("2001:db8:ffff:ffff:ffff:ffff:ffff:{index:x}/128")
                .parse()
                .expect("network")
        };
        let pushed: Vec<_> = (0..64).map(|index| network(0xff00 + index)).collect();
        let excluded: Vec<_> = (64..128).map(|index| network(0xff00 + index)).collect();
        let relay = "2001:db8:ffff:ffff:ffff:ffff:ffff:fff0"
            .parse()
            .expect("relay");
        let plan = RoutePlan::new(relay, &pushed, &excluded).expect("plan");
        let journal = state.network.as_mut().expect("journal");
        journal.routes = plan.blocks;
        let path = "default via fe80:ffff:ffff:ffff:ffff:ffff:ffff:ffff dev enp255s255f7np1d1";
        journal
            .routes
            .extend(plan.exemptions.iter().map(|exemption| {
                exemption
                    .route(path, "srvpn0")
                    .expect("listing")
                    .expect("route")
            }));
        assert_eq!(journal.routes.len(), 3 * 64);
        state.message = "x".repeat(1_024);
        let frame = state.encode_frame().expect("frame");
        assert_eq!(State::decode_frame(&frame).expect("state"), state);
    }

    #[test]
    fn impossible_states_are_refused() {
        type Change = fn(&mut State);
        let changes: [(usize, Change); 15] = [
            (0, |state| state.owner_uid = Some(OWNER)),
            (0, |state| {
                state.supervisor = Some(supervisor_process());
            }),
            (0, |state| state.phase = Phase::Starting),
            (1, |state| state.owner_uid = None),
            (1, |state| state.owner_uid = Some(0)),
            (1, |state| state.supervisor = None),
            (1, |state| {
                state.supervisor.as_mut().expect("process").pid = 1
            }),
            (1, |state| state.phase = Phase::Active),
            (1, |state| state.phase = Phase::RepairRequired),
            (4, |state| state.session = None),
            (4, |state| state.phase = Phase::Active),
            (5, |state| state.worker = None),
            (5, |state| state.supervisor = None),
            (5, |state| state.network = None),
            (6, |state| state.phase = Phase::Idle),
        ];
        for (number, (index, change)) in changes.into_iter().enumerate() {
            let mut state = states()[index].clone();
            state.validate().expect("valid state");
            change(&mut state);
            assert!(state.validate().is_err(), "change {number}");
            assert!(state.encode_frame().is_err(), "change {number}");
        }
    }

    #[test]
    fn a_refresh_reports_what_really_runs() {
        // Phase after a refresh, for each state above and each set of live processes.
        let both = [
            Phase::Idle,
            Phase::Starting,
            Phase::Starting,
            Phase::Starting,
        ];
        let gone = [Phase::Idle, Phase::Idle, Phase::Idle, Phase::Idle];
        for (supervisor, worker, first, last) in [
            (true, true, both, [Phase::Starting, Phase::Active]),
            (true, false, both, [Phase::Starting, Phase::RepairRequired]),
            (
                false,
                true,
                // The orphaned worker is stopped by the next connect.
                [Phase::Idle, Phase::Idle, Phase::Starting, Phase::Starting],
                [Phase::RepairRequired; 2],
            ),
            (false, false, gone, [Phase::RepairRequired; 2]),
        ] {
            let expected = [&first[..], &last, &[Phase::RepairRequired]].concat();
            for (mut state, expected) in states().into_iter().zip(expected) {
                state
                    .refresh(NOW_MS, |process| {
                        Ok(if *process == supervisor_process() {
                            supervisor
                        } else {
                            worker
                        })
                    })
                    .expect("refresh");
                assert_eq!(state.phase, expected, "{supervisor} {worker}");
                state.validate().expect("valid state");
                assert_eq!(state.supervisor.is_some(), {
                    supervisor && expected != Phase::Idle
                });
            }
        }
    }

    #[test]
    fn the_end_of_the_ticket_ends_an_active_session_only() {
        for mut state in states() {
            let before = state.phase;
            state.refresh(EXPIRES_AT_MS, |_| Ok(true)).expect("refresh");
            let expected = match before {
                Phase::Active => Phase::RepairRequired,
                other => other,
            };
            assert_eq!(state.phase, expected);
            state.validate().expect("valid state");
        }
        let mut blocked = states()[6].clone();
        let message = blocked.message.clone();
        blocked.refresh(NOW_MS, |_| Ok(false)).expect("refresh");
        assert_eq!(blocked.message, message, "the first reason is kept");
        // The refresh above forgot the last process, so this needs a state that still has one.
        let mut watched = states()[6].clone();
        assert!(watched.refresh(NOW_MS, |_| refused("unknown")).is_err());
    }

    #[test]
    fn connect_waits_for_the_end_of_the_setup() {
        let mut undoing = states()[6].clone();
        undoing.network = Some(journal(JournalPhase::Cleaning));
        let is_set_up = |state: &State| state.is_set_up_by(&supervisor_process());
        assert_eq!(
            states().each_ref().map(is_set_up),
            [false, false, false, false, false, true, true]
        );
        assert!(!is_set_up(&undoing));
        for state in states() {
            assert!(!state.is_set_up_by(&worker_process()));
        }
    }

    #[test]
    fn only_the_owner_controls_a_session() {
        let id = policy().session_id;
        for state in states() {
            let is_idle = state.phase == Phase::Idle;
            state.authorize_owner(OWNER).expect("owner");
            assert_eq!(state.authorize_owner(OWNER + 1).is_ok(), is_idle);
            assert_eq!(
                state.authorize_session(OWNER, id).is_ok(),
                state.session.is_some()
            );
            assert!(state.authorize_session(OWNER, [9; 16]).is_err());
            assert!(state.authorize_session(OWNER + 1, id).is_err());
        }
    }
}
