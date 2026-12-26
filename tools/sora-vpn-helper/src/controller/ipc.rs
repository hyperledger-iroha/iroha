//! Messages between the supervisor and the network worker.
//!
//! The supervisor has root rights and trusts nothing that the worker says. Every message has one
//! place in the course of a session, and the same table decides on both sides whether it is due.

use std::net::{IpAddr, Ipv6Addr};

use crate::controller::error::{ControllerError, refused};

pub(crate) const FRAME_BYTES: usize = 32;
const MAGIC: &[u8; 8] = b"SVPNIPC1";

/// One step of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Message {
    /// Worker: I have given up all rights, so the credentials can be sent.
    Isolated,
    /// Worker: the relay at this address has accepted the session. The parameters of the session
    /// came earlier, in the only frame of another kind.
    Ready(IpAddr),
    /// Supervisor: here is the interface. The descriptor comes with this message.
    Tun,
    /// Worker: the interface is the right one.
    TunAccepted,
    /// Supervisor: the routes are in place and the state is saved.
    Start,
    /// Worker: packets flow from now on.
    Started,
    /// Worker: the counters, and whether a circuit exists at the moment.
    Status(Status),
    /// Supervisor: finish and exit.
    Stop,
}

/// What the worker reports while a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Status {
    /// Payload bytes to the relay.
    pub(crate) sent: u64,
    /// Payload bytes from the relay.
    pub(crate) received: u64,
    pub(crate) connected: bool,
}

impl Message {
    pub(crate) fn encode(self) -> [u8; FRAME_BYTES] {
        let (kind, connected, value) = match self {
            Self::Isolated => (1, false, 0),
            Self::Ready(address) => {
                let address = match address {
                    IpAddr::V4(address) => address.to_ipv6_mapped(),
                    IpAddr::V6(address) => address,
                };
                (2, false, address.to_bits())
            }
            Self::Tun => (3, false, 0),
            Self::TunAccepted => (4, false, 0),
            Self::Start => (5, false, 0),
            Self::Started => (6, false, 0),
            Self::Status(status) => (
                7,
                status.connected,
                u128::from(status.sent) << 64 | u128::from(status.received),
            ),
            Self::Stop => (8, false, 0),
        };
        let mut frame = [0; FRAME_BYTES];
        frame[..8].copy_from_slice(MAGIC);
        frame[8] = kind;
        frame[9] = connected.into();
        frame[16..].copy_from_slice(&value.to_be_bytes());
        frame
    }

    pub(crate) fn decode(frame: &[u8]) -> Result<Self, ControllerError> {
        match Self::parse(frame) {
            // Encoding the result again shows that every other byte is as it must be.
            Some(message) if message.encode() == *frame => Ok(message),
            _ => refused("the VPN processes disagree about their protocol"),
        }
    }

    fn parse(frame: &[u8]) -> Option<Self> {
        if frame.len() != FRAME_BYTES {
            return None;
        }
        let value = u128::from_be_bytes(*frame.last_chunk()?);
        let half = |shift: u32| u64::try_from((value >> shift) & u128::from(u64::MAX)).ok();
        Some(match frame[8] {
            1 => Self::Isolated,
            2 => Self::Ready(IpAddr::V6(Ipv6Addr::from_bits(value)).to_canonical()),
            3 => Self::Tun,
            4 => Self::TunAccepted,
            5 => Self::Start,
            6 => Self::Started,
            7 => Self::Status(Status {
                sent: half(64)?,
                received: half(0)?,
                connected: frame[9] == 1,
            }),
            8 => Self::Stop,
            _ => return None,
        })
    }
}

/// Progress of a session as both processes see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Progress {
    Launched,
    Isolated,
    Ready,
    TunSent,
    TunAccepted,
    Starting,
    Running,
    Stopping,
}

impl Progress {
    /// Record a message that is about to be sent or was just received.
    pub(crate) fn advance(&mut self, message: &Message) -> Result<(), ControllerError> {
        *self = match (*self, message) {
            (Self::Launched, Message::Isolated) => Self::Isolated,
            (Self::Isolated, Message::Ready(_)) => Self::Ready,
            (Self::Ready, Message::Tun) => Self::TunSent,
            (Self::TunSent, Message::TunAccepted) => Self::TunAccepted,
            (Self::TunAccepted, Message::Start) => Self::Starting,
            (Self::Starting, Message::Started) => Self::Running,
            (Self::Running, Message::Status(_)) => Self::Running,
            // The worker may have sent these before it saw the request to stop.
            (
                Self::Stopping,
                Message::Isolated
                | Message::Ready(_)
                | Message::TunAccepted
                | Message::Started
                | Message::Status(_),
            ) => Self::Stopping,
            (progress, Message::Stop) if progress != Self::Stopping => Self::Stopping,
            (progress, message) => {
                return refused(format!(
                    "the VPN processes disagree about their progress: {message:?} while {progress:?}"
                ));
            }
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages() -> [Message; 10] {
        [
            Message::Isolated,
            Message::Ready([1, 1, 1, 1].into()),
            Message::Ready("2606:4700::1".parse().expect("address")),
            Message::Tun,
            Message::TunAccepted,
            Message::Start,
            Message::Started,
            Message::Status(Status {
                sent: 1,
                received: u64::MAX,
                connected: true,
            }),
            Message::Status(Status {
                sent: u64::MAX,
                received: 2,
                connected: false,
            }),
            Message::Stop,
        ]
    }

    #[test]
    fn every_message_has_one_frame() {
        for message in messages() {
            let frame = message.encode();
            assert_eq!(Message::decode(&frame).expect("message"), message);
            assert!(Message::decode(&frame[1..]).is_err());
            assert!(Message::decode(&[&frame[..], &[0]].concat()).is_err());
            // Every bit of the header counts, and every value bit of a message without a value.
            let has_value = matches!(message, Message::Ready(_) | Message::Status(_));
            let checked_bits = 8 * if has_value { 16 } else { FRAME_BYTES };
            for bit in 0..checked_bits {
                let mut changed = frame;
                changed[bit / 8] ^= 1 << (bit % 8);
                let decoded = Message::decode(&changed);
                assert!(
                    decoded.is_err() || changed[8] != frame[8] || changed[9] != frame[9],
                    "{message:?}, bit {bit}"
                );
            }
        }
        assert!(Message::decode(&[0; FRAME_BYTES]).is_err());
        assert!(Message::decode(&[]).is_err());
    }

    #[test]
    fn a_session_has_one_course() {
        let status = Message::Status(Status::default());
        let ready = Message::Ready([1, 1, 1, 1].into());
        let course = [
            (Message::Isolated, Progress::Isolated),
            (ready, Progress::Ready),
            (Message::Tun, Progress::TunSent),
            (Message::TunAccepted, Progress::TunAccepted),
            (Message::Start, Progress::Starting),
            (Message::Started, Progress::Running),
            (status, Progress::Running),
            (Message::Stop, Progress::Stopping),
        ];
        let mut progress = Progress::Launched;
        for (step, (due, next)) in course.into_iter().enumerate() {
            for (message, _) in course {
                let mut attempt = progress;
                let allowed = message == due
                    || message == Message::Stop
                    || (progress == Progress::Running && message == status);
                assert_eq!(
                    attempt.advance(&message).is_ok(),
                    allowed,
                    "{message:?} in step {step}"
                );
            }
            progress.advance(&due).expect("next step");
            assert_eq!(progress, next);
        }
        // A worker that was busy when the request came is not treated as an attacker.
        for (message, _) in course {
            let from_worker = !matches!(message, Message::Tun | Message::Start | Message::Stop);
            assert_eq!(
                progress.advance(&message).is_ok(),
                from_worker,
                "{message:?}"
            );
            assert_eq!(progress, Progress::Stopping);
        }
    }
}
