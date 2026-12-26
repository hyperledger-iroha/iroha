//! JSON that the controller prints for the client application.

use norito::json::{self, Value as JsonValue};
use sora_vpn_helper::routes::AddressFamily;

use crate::controller::{
    error::ControllerError,
    state::{JournalPhase, NetworkJournal, Phase, State},
};

const CONTROLLER_KIND: &str = "linux-helperd";

/// Render the state on one line.
pub(crate) fn render(state: &State) -> Result<String, ControllerError> {
    json::to_string(&status(state))
        .map_err(|error| ControllerError::State(format!("cannot render the status: {error}")))
}

fn status(state: &State) -> JsonValue {
    let session = state.session.as_ref();
    let controller_path = std::env::current_exe()
        .ok()
        .and_then(|path| path.to_str().map(ToOwned::to_owned));
    norito::json!({
        "installed": true,
        "active": (state.phase == Phase::Active),
        "controller_kind": CONTROLLER_KIND,
        "version": (env!("CARGO_PKG_VERSION")),
        "controller_path": controller_path,
        "repair_required": (state.phase == Phase::RepairRequired),
        "bytes_in": (state.bytes_in),
        "bytes_out": (state.bytes_out),
        "message": (state.message.as_str()),
        "pid": (state.supervisor.as_ref().map(|process| process.pid)),
        "session_id": (session.map(|session| hex::encode(session.session_id))),
        "relay_endpoint": (session.map(|session| session.relay_endpoint.as_str())),
        "ticket_expires_at_ms": (session.map(|session| session.ticket_expires_at_ms)),
        "applied_network": (state.network.as_ref().map(applied_network)),
    })
}

fn applied_network(network: &NetworkJournal) -> JsonValue {
    let phase = match network.phase {
        JournalPhase::Planned => "planned",
        JournalPhase::Prepared => "prepared",
        JournalPhase::Cleaning => "cleaning",
    };
    let blocked = network.blocked_family.as_ref().map(ToString::to_string);
    let routes = network.routes.len();
    norito::json!({
        "interface_name": (network.interface.as_str()),
        "journal_phase": phase,
        "routes": routes,
        "blocked_address_family": blocked,
    })
}

/// Message for a session whose tunnel is ready. The user learns why one address family is dead.
pub(crate) fn message(connected: bool, blocked_family: Option<AddressFamily>) -> String {
    let state = if connected {
        "connected"
    } else {
        "reconnecting"
    };
    match blocked_family {
        Some(family) => {
            format!("{state}; {family} is blocked because this VPN does not carry it")
        }
        None => state.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{
        state::{
            SessionBinding,
            tests::{OWNER, supervisor_process, worker_process},
        },
        test_policy::SESSION_ID,
    };

    #[test]
    fn an_idle_host_shows_every_key() {
        let status = status(&State::default());
        let object = status.as_object().expect("object");
        let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "active",
                "applied_network",
                "bytes_in",
                "bytes_out",
                "controller_kind",
                "controller_path",
                "installed",
                "message",
                "pid",
                "relay_endpoint",
                "repair_required",
                "session_id",
                "ticket_expires_at_ms",
                "version",
            ]
        );
        for key in ["applied_network", "pid", "relay_endpoint", "session_id"] {
            assert!(object[key].is_null(), "{key}");
        }
        assert_eq!(object["installed"].as_bool(), Some(true));
        assert_eq!(object["active"].as_bool(), Some(false));
        assert_eq!(object["message"].as_str(), Some("ready"));
    }

    #[test]
    fn a_session_shows_its_state_and_what_it_blocks() {
        let mut state = State {
            phase: Phase::Active,
            bytes_in: 7,
            bytes_out: 8,
            message: message(true, Some(AddressFamily::Ipv6)),
            worker: Some(worker_process()),
            session: Some(SessionBinding {
                session_id: hex::decode(SESSION_ID)
                    .expect("session id")
                    .try_into()
                    .expect("session id"),
                relay_endpoint: "/ip4/1.1.1.1/udp/7777/quic".to_owned(),
                ticket_expires_at_ms: 9,
            }),
            network: Some(NetworkJournal {
                interface: "srvpn0".to_owned(),
                phase: JournalPhase::Prepared,
                routes: Vec::new(),
                blocked_family: Some(AddressFamily::Ipv6),
            }),
            ..State::starting(OWNER, supervisor_process())
        };
        let shown = status(&state);
        for (pointer, expected) in [
            ("/active", norito::json!(true)),
            ("/repair_required", norito::json!(false)),
            ("/bytes_in", norito::json!(7)),
            ("/bytes_out", norito::json!(8)),
            ("/pid", norito::json!(100)),
            ("/session_id", norito::json!(SESSION_ID)),
            ("/ticket_expires_at_ms", norito::json!(9)),
            ("/applied_network/interface_name", norito::json!("srvpn0")),
            ("/applied_network/journal_phase", norito::json!("prepared")),
            (
                "/applied_network/blocked_address_family",
                norito::json!("IPv6"),
            ),
            (
                "/message",
                norito::json!("connected; IPv6 is blocked because this VPN does not carry it"),
            ),
        ] {
            assert_eq!(shown.pointer(pointer), Some(&expected), "{pointer}");
        }
        state.require_repair("the relay is gone");
        let shown = status(&state);
        assert_eq!(shown.pointer("/active"), Some(&norito::json!(false)));
        assert_eq!(
            shown.pointer("/repair_required"),
            Some(&norito::json!(true))
        );
        assert!(!render(&state).expect("text").contains('\n'));
        assert_eq!(message(false, None), "reconnecting");
    }
}
