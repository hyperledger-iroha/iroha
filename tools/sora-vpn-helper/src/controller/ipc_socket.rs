//! Connection between the supervisor and the network worker.
//!
//! Both ends exist before the worker starts and are never visible to another process. The kernel
//! adds the identity of the sender to every message, so no secret is needed to recognize it.

use std::{
    io,
    io::{IoSlice, IoSliceMut},
    os::fd::{AsFd, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd, RawFd},
};

use nix::sys::socket::{
    AddressFamily, ControlMessage, ControlMessageOwned, MsgFlags, SockFlag, SockType,
    UnixCredentials, getsockopt, recvmsg, sendmsg, setsockopt, socketpair, sockopt,
};
use tokio::io::{Interest, unix::AsyncFd};
use zeroize::Zeroizing;

use crate::controller::{
    error::{ControllerError, refused},
    ipc::{FRAME_BYTES, Message},
    plan::{self, PLAN_BYTES},
    policy::SessionPolicy,
};

/// Largest number of descriptors that the kernel accepts in one message.
const MAX_DESCRIPTORS: usize = 253;

/// Process at the other end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Peer {
    pub(crate) pid: u32,
    pub(crate) uid: u32,
    pub(crate) gid: u32,
}

impl Peer {
    fn new(credentials: UnixCredentials) -> Option<Self> {
        Some(Self {
            pid: u32::try_from(credentials.pid()).ok()?,
            uid: credentials.uid(),
            gid: credentials.gid(),
        })
    }
}

/// Create both ends of a connection. They close when a program is started.
pub(crate) fn pair() -> Result<(OwnedFd, OwnedFd), ControllerError> {
    // This type keeps the borders of messages, and unlike datagrams it shows when the other end
    // is gone.
    let (left, right) = socketpair(
        AddressFamily::Unix,
        SockType::SeqPacket,
        None,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
    )?;
    for end in [&left, &right] {
        setsockopt(end, sockopt::PassCred, &true)?;
    }
    Ok((left, right))
}

/// Process that created this connection, with its effective user and group.
pub(crate) fn creator(end: &impl AsFd) -> Result<Peer, ControllerError> {
    match Peer::new(getsockopt(end, sockopt::PeerCredentials)?) {
        Some(peer) => Ok(peer),
        None => refused("the creator of a connection is unknown"),
    }
}

/// One end of the connection in use.
pub(crate) struct Socket {
    descriptor: AsyncFd<OwnedFd>,
    /// The only accepted sender, with its real user and group.
    peer: Peer,
}

impl Socket {
    /// Use one end of a [`pair`] inside a runtime.
    pub(crate) fn new(descriptor: OwnedFd, peer: Peer) -> Result<Self, ControllerError> {
        // SAFETY: the value owns the open descriptor, and nothing replaces it before the value is
        // dropped.
        let descriptor = unsafe { AsyncFd::register(descriptor) }.map_err(io::Error::from)?;
        Ok(Self { descriptor, peer })
    }

    pub(crate) async fn send(
        &self,
        message: Message,
        descriptor: Option<BorrowedFd<'_>>,
    ) -> Result<(), ControllerError> {
        self.send_frame(&message.encode(), descriptor).await
    }

    pub(crate) async fn send_plan(&self, policy: &SessionPolicy) -> Result<(), ControllerError> {
        self.send_frame(&plan::encode(policy)?, None).await
    }

    /// Next message with its descriptor. Only [`Message::Tun`] has one. The result is `None` when
    /// the other end is gone.
    pub(crate) async fn receive(
        &self,
    ) -> Result<Option<(Message, Option<OwnedFd>)>, ControllerError> {
        let mut frame = [0; FRAME_BYTES];
        let Some(received) = self.receive_frame(&mut frame).await? else {
            return Ok(None);
        };
        let message = Message::decode(&frame[..received.bytes])?;
        let mut descriptors = received.descriptors.into_iter();
        let descriptor = descriptors.next();
        if descriptor.is_some() != (message == Message::Tun) || descriptors.next().is_some() {
            return refused("a message between the VPN processes has a wrong descriptor");
        }
        Ok(Some((message, descriptor)))
    }

    /// Parameters of the session, or `None` when the other end is gone.
    pub(crate) async fn receive_plan(&self) -> Result<Option<SessionPolicy>, ControllerError> {
        // The parameters contain the ticket.
        let mut frame = Zeroizing::new(vec![0; PLAN_BYTES]);
        match self.receive_frame(&mut frame).await? {
            Some(received) if received.descriptors.is_empty() => {
                plan::decode(&frame[..received.bytes]).map(Some)
            }
            Some(_) => refused("the session parameters came with a descriptor"),
            None => Ok(None),
        }
    }

    async fn send_frame(
        &self,
        frame: &[u8],
        descriptor: Option<BorrowedFd<'_>>,
    ) -> Result<(), ControllerError> {
        let descriptors: Vec<RawFd> = descriptor.iter().map(BorrowedFd::as_raw_fd).collect();
        let rights = [ControlMessage::ScmRights(&descriptors)];
        let control: &[ControlMessage<'_>] = if descriptors.is_empty() { &[] } else { &rights };
        let sent = self
            .descriptor
            .async_io(Interest::WRITABLE, |socket| {
                let message = [IoSlice::new(frame)];
                let flags = MsgFlags::MSG_NOSIGNAL;
                Ok(sendmsg::<()>(
                    socket.as_raw_fd(),
                    &message,
                    control,
                    flags,
                    None,
                )?)
            })
            .await?;
        if sent == frame.len() {
            Ok(())
        } else {
            refused("a message between the VPN processes was cut")
        }
    }

    async fn receive_frame(&self, frame: &mut [u8]) -> Result<Option<Received>, ControllerError> {
        let received = self
            .descriptor
            .async_io(Interest::READABLE, |socket| {
                receive_once(socket.as_fd(), &mut *frame)
            })
            .await;
        let received = match received {
            Ok(received) => received,
            // The other process has ended without reading everything.
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if received.bytes == 0 {
            return Ok(None);
        }
        if received.is_cut || received.sender != Some(self.peer) {
            return refused("a message between the VPN processes is not genuine");
        }
        Ok(Some(received))
    }
}

struct Received {
    bytes: usize,
    is_cut: bool,
    sender: Option<Peer>,
    descriptors: Vec<OwnedFd>,
}

fn receive_once(socket: BorrowedFd<'_>, frame: &mut [u8]) -> io::Result<Received> {
    // With room for everything that a message can contain, the kernel never drops a part of it.
    let mut control = nix::cmsg_space!([RawFd; MAX_DESCRIPTORS], UnixCredentials);
    let mut buffers = [IoSliceMut::new(frame)];
    let message = recvmsg::<()>(
        socket.as_raw_fd(),
        &mut buffers,
        Some(control.as_mut_slice()),
        MsgFlags::MSG_CMSG_CLOEXEC,
    )?;
    let mut received = Received {
        bytes: message.bytes,
        is_cut: message.flags.contains(MsgFlags::MSG_TRUNC),
        sender: None,
        descriptors: Vec::new(),
    };
    for control in message.cmsgs()? {
        match control {
            ControlMessageOwned::ScmRights(descriptors) => {
                received
                    .descriptors
                    .extend(descriptors.into_iter().map(|descriptor| {
                        // SAFETY: the kernel has just created this descriptor for this process.
                        unsafe { OwnedFd::from_raw_fd(descriptor) }
                    }));
            }
            ControlMessageOwned::ScmCredentials(sender) => received.sender = Peer::new(sender),
            _ => {}
        }
    }
    Ok(received)
}

#[cfg(test)]
mod tests {
    use std::{io::Read as _, os::unix::net::UnixStream, time::Duration};

    use nix::unistd::{getgid, getuid};

    use super::*;
    use crate::controller::test_policy::policy;

    fn myself() -> Peer {
        Peer {
            pid: std::process::id(),
            uid: getuid().as_raw(),
            gid: getgid().as_raw(),
        }
    }

    fn sockets() -> (Socket, Socket) {
        let (left, right) = pair().expect("pair");
        let socket = |end| Socket::new(end, myself()).expect("socket");
        (socket(left), socket(right))
    }

    #[tokio::test]
    async fn messages_arrive_with_their_descriptors_until_the_end() {
        let (left, right) = sockets();
        let creator = creator(right.descriptor.get_ref()).expect("creator");
        assert_eq!(creator.pid, std::process::id());

        left.send(Message::Isolated, None).await.expect("send");
        left.send_plan(&policy()).await.expect("send");
        let (mut near, far) = UnixStream::pair().expect("sockets");
        left.send(Message::Tun, Some(far.as_fd()))
            .await
            .expect("send");
        drop(far);
        let (message, descriptor) = right.receive().await.expect("receive").expect("message");
        assert_eq!((message, descriptor.is_none()), (Message::Isolated, true));
        let plan = right.receive_plan().await.expect("receive").expect("plan");
        assert_eq!(plan, policy());
        let (message, descriptor) = right.receive().await.expect("receive").expect("message");
        assert_eq!(message, Message::Tun);
        let descriptor = descriptor.expect("descriptor");
        let flags = nix::fcntl::fcntl(&descriptor, nix::fcntl::FcntlArg::F_GETFD).expect("flags");
        assert_ne!(flags & nix::libc::FD_CLOEXEC, 0);
        nix::unistd::write(&descriptor, b"x").expect("write");
        near.read_exact(&mut [0]).expect("the same connection");

        // What was sent before the end still arrives.
        left.send(Message::Stop, None).await.expect("send");
        drop(left);
        let (message, _) = right.receive().await.expect("receive").expect("message");
        assert_eq!(message, Message::Stop);
        assert!(right.receive().await.expect("receive").is_none());
        assert!(right.send(Message::Stop, None).await.is_err());
    }

    #[tokio::test]
    async fn an_end_with_unread_messages_is_an_end() {
        let (left, right) = sockets();
        right.send(Message::Stop, None).await.expect("send");
        drop(left);
        assert!(right.receive().await.expect("receive").is_none());
    }

    #[tokio::test]
    async fn a_message_of_another_process_is_refused() {
        let changes: [fn(&mut Peer); 3] = [
            |peer| peer.pid += 1,
            |peer| peer.uid += 1,
            |peer| peer.gid += 1,
        ];
        for change in changes {
            let mut other = myself();
            change(&mut other);
            let (left, right) = pair().expect("pair");
            let left = Socket::new(left, myself()).expect("socket");
            let right = Socket::new(right, other).expect("socket");
            left.send(Message::Isolated, None).await.expect("send");
            assert!(right.receive().await.is_err());
        }
    }

    #[tokio::test]
    async fn refused_messages_leave_no_descriptor_behind() {
        let (left, right) = sockets();
        let start = Message::Start.encode();
        let tun = Message::Tun.encode();
        for (reason, message, count) in [
            ("missing descriptor", &tun[..], 0),
            ("two descriptors", &tun[..], 2),
            ("as many as possible", &tun[..], MAX_DESCRIPTORS),
            ("unexpected descriptor", &start[..], 1),
            ("short", &start[1..], 0),
            ("long", &[&start[..], &[0]].concat(), 0),
        ] {
            let (mut near, far) = UnixStream::pair().expect("sockets");
            near.set_read_timeout(Some(Duration::from_secs(20)))
                .expect("timeout");
            let descriptors = vec![far.as_raw_fd(); count];
            let rights = [ControlMessage::ScmRights(&descriptors)];
            let control: &[ControlMessage<'_>] = if count == 0 { &[] } else { &rights };
            let buffers = [IoSlice::new(message)];
            let socket = left.descriptor.as_raw_fd();
            sendmsg::<()>(socket, &buffers, control, MsgFlags::empty(), None).expect("send");
            drop(far);
            assert!(right.receive().await.is_err(), "{reason}");
            let end = near.read(&mut [0]).expect("every copy is closed");
            assert_eq!(end, 0, "{reason}");
        }
        left.send(Message::Start, None).await.expect("send");
        assert!(right.receive().await.expect("receive").is_some());
    }
}
