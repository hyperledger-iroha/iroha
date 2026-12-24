//! QMP control channel of one supervised guest.
//!
//! Attestation, forwarding checks and shutdown share the channel, and each of them can give up
//! before QEMU answers. The next command must neither read the rest of an abandoned message as a
//! new one nor accept the answer to an abandoned command. The channel therefore keeps a partly
//! read message, and each command has an id of its own.

use std::{
    io::{self, BufRead as _, BufReader, Write as _},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use eyre::WrapErr as _;
use norito::json::Value;

const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Events and abandoned answers that one command skips before it gives up.
const MAX_MESSAGES_PER_COMMAND: usize = 32;
const IO_POLL: Duration = Duration::from_millis(100);

/// Exclusive client of one QEMU control socket.
pub(super) struct QmpChannel {
    stream: BufReader<UnixStream>,
    /// The part of the next message that has arrived.
    message: Vec<u8>,
    commands: u64,
}

impl QmpChannel {
    /// Read the greeting of a new connection. Only [`Self::negotiate`] can follow.
    pub(super) fn open(stream: UnixStream, deadline: Instant) -> eyre::Result<Self> {
        let mut channel = Self::new(stream);
        let greeting = channel.read_message(deadline, None)?;
        if greeting.get("QMP").and_then(Value::as_object).is_none() {
            eyre::bail!("Inrou QMP endpoint did not send a canonical greeting");
        }
        Ok(channel)
    }

    /// Use a connection on which the capability negotiation is complete.
    pub(super) fn new(stream: UnixStream) -> Self {
        Self {
            stream: BufReader::new(stream),
            message: Vec::new(),
            commands: 0,
        }
    }

    /// Leave the negotiation mode, in which QEMU accepts no other command.
    pub(super) fn negotiate(&mut self, deadline: Instant) -> eyre::Result<()> {
        self.execute_empty("qmp_capabilities", deadline)
    }

    /// Ask the guest to shut down.
    pub(super) fn power_down(&mut self, deadline: Instant) -> eyre::Result<()> {
        self.execute_empty("system_powerdown", deadline)
    }

    /// End the QEMU process.
    pub(super) fn quit(&mut self, deadline: Instant) -> eyre::Result<()> {
        self.execute_empty("quit", deadline)
    }

    /// Return QEMU's own report about KVM.
    pub(super) fn query_kvm(&mut self, deadline: Instant) -> eyre::Result<Value> {
        self.execute("query-kvm", None, deadline, None)
    }

    /// Return the monitor's description of the user-mode network.
    pub(super) fn describe_network(
        &mut self,
        deadline: Instant,
        stop: Option<&AtomicBool>,
    ) -> eyre::Result<String> {
        self.execute(
            "human-monitor-command",
            Some(r#"{"command-line":"info usernet"}"#),
            deadline,
            stop,
        )?
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| eyre::eyre!("Inrou QMP usernet response must be text"))
    }

    fn execute_empty(&mut self, command: &str, deadline: Instant) -> eyre::Result<()> {
        let response = self.execute(command, None, deadline, None)?;
        if response.as_object().is_none_or(|object| !object.is_empty()) {
            eyre::bail!("Inrou QMP `{command}` response must be an empty object");
        }
        Ok(())
    }

    /// Run one command. `arguments` is a JSON object from this module.
    fn execute(
        &mut self,
        command: &str,
        arguments: Option<&str>,
        deadline: Instant,
        stop: Option<&AtomicBool>,
    ) -> eyre::Result<Value> {
        self.commands += 1;
        let id = format!("inrou-{}", self.commands);
        let arguments = arguments.map_or_else(String::new, |arguments| {
            format!(r#","arguments":{arguments}"#)
        });
        let request = format!("{{\"execute\":\"{command}\"{arguments},\"id\":\"{id}\"}}\n");
        wait_time(deadline, stop)
            .and_then(|_| self.write(request.as_bytes()))
            .wrap_err_with(|| format!("send Inrou QMP `{command}`"))?;
        for _ in 0..MAX_MESSAGES_PER_COMMAND {
            let message = self
                .read_message(deadline, stop)
                .wrap_err_with(|| format!("await Inrou QMP `{command}`"))?;
            if message.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                continue;
            }
            if let Some(error) = message.get("error") {
                eyre::bail!("Inrou QMP `{command}` failed: {error:?}");
            }
            return message
                .get("return")
                .cloned()
                .ok_or_else(|| eyre::eyre!("Inrou QMP `{command}` omitted `return`"));
        }
        eyre::bail!("Inrou QMP did not answer `{command}` within its bounded message window")
    }

    /// Requests fit the socket buffer of a live QEMU. After a partial request the stream has no
    /// command boundary, so a failure ends the channel.
    fn write(&self, request: &[u8]) -> eyre::Result<()> {
        let mut stream = self.stream.get_ref();
        let written = stream
            .set_write_timeout(Some(IO_POLL))
            .and_then(|()| stream.write_all(request));
        if written.is_err() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        Ok(written?)
    }

    fn read_message(
        &mut self,
        deadline: Instant,
        stop: Option<&AtomicBool>,
    ) -> eyre::Result<Value> {
        loop {
            let wait = wait_time(deadline, stop)?;
            self.stream
                .get_ref()
                .set_read_timeout(Some(wait))
                .wrap_err("set the bounded Inrou QMP read timeout")?;
            let available = match self.stream.fill_buf() {
                Ok(available) => available,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error).wrap_err("read an Inrou QMP message"),
            };
            if available.is_empty() {
                eyre::bail!("Inrou QMP closed before a complete message");
            }
            let end = available.iter().position(|byte| *byte == b'\n');
            let taken = end.map_or(available.len(), |end| end + 1);
            if self.message.len() + taken > MAX_MESSAGE_BYTES {
                let _ = self.stream.get_ref().shutdown(Shutdown::Both);
                eyre::bail!("an Inrou QMP message exceeds {MAX_MESSAGE_BYTES} bytes");
            }
            self.message.extend_from_slice(&available[..taken]);
            self.stream.consume(taken);
            if end.is_some() {
                let message = std::mem::take(&mut self.message);
                return norito::json::from_slice(message.trim_ascii_end())
                    .wrap_err("decode an Inrou QMP message");
            }
        }
    }
}

/// How long the next wait may last, unless the caller has given up.
fn wait_time(deadline: Instant, stop: Option<&AtomicBool>) -> eyre::Result<Duration> {
    if stop.is_some_and(|stop| stop.load(Ordering::Acquire)) {
        eyre::bail!("the Inrou QMP command was cancelled");
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        eyre::bail!("the Inrou QMP command exceeded its absolute deadline");
    }
    Ok(remaining.min(IO_POLL))
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    fn channel() -> (QmpChannel, BufReader<UnixStream>) {
        let (supervisor, qemu) = UnixStream::pair().expect("QMP socket pair");
        (QmpChannel::new(supervisor), BufReader::new(qemu))
    }

    fn request(qemu: &mut BufReader<UnixStream>) -> String {
        let mut line = String::new();
        qemu.read_line(&mut line).expect("QMP request");
        line
    }

    fn answer(qemu: &BufReader<UnixStream>, message: &str) {
        qemu.get_ref()
            .write_all(message.as_bytes())
            .expect("QMP answer");
    }

    #[test]
    fn a_connection_is_greeted_and_negotiated_before_its_first_command() {
        let (supervisor, qemu) = UnixStream::pair().expect("QMP socket pair");
        let mut qemu = BufReader::new(qemu);
        let server = thread::spawn(move || {
            answer(&qemu, "{\"QMP\":{\"version\":{}}}\r\n");
            assert_eq!(
                request(&mut qemu),
                "{\"execute\":\"qmp_capabilities\",\"id\":\"inrou-1\"}\n"
            );
            answer(&qemu, "{\"return\":{},\"id\":\"inrou-1\"}\r\n");
            assert_eq!(
                request(&mut qemu),
                "{\"execute\":\"system_powerdown\",\"id\":\"inrou-2\"}\n"
            );
            answer(
                &qemu,
                "{\"event\":\"POWERDOWN\"}\r\n{\"return\":{},\"id\":\"inrou-2\"}\r\n",
            );
            assert_eq!(
                request(&mut qemu),
                "{\"execute\":\"quit\",\"id\":\"inrou-3\"}\n"
            );
            answer(&qemu, "{\"return\":{},\"id\":\"inrou-3\"}\r\n");
        });
        let mut channel = QmpChannel::open(supervisor, soon()).expect("greeting");
        channel.negotiate(soon()).expect("negotiation");
        channel.power_down(soon()).expect("powerdown");
        channel.quit(soon()).expect("quit");
        server.join().expect("QMP server");

        let (supervisor, qemu) = UnixStream::pair().expect("QMP socket pair");
        (&qemu)
            .write_all(b"{\"hello\":{}}\n")
            .expect("foreign greeting");
        assert!(QmpChannel::open(supervisor, soon()).is_err());
    }

    #[test]
    fn a_refused_or_nonempty_answer_is_an_error() {
        for answered in [
            "{\"error\":{\"class\":\"GenericError\",\"desc\":\"denied\"},\"id\":\"inrou-1\"}\n",
            "{\"return\":{\"unexpected\":1},\"id\":\"inrou-1\"}\n",
            "{\"id\":\"inrou-1\"}\n",
        ] {
            let (mut channel, qemu) = channel();
            answer(&qemu, answered);
            assert!(channel.power_down(soon()).is_err(), "{answered}");
        }
    }

    #[test]
    fn a_command_continues_after_one_that_was_cancelled_within_its_answer() {
        let (mut channel, mut qemu) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&stop);
        let server = thread::spawn(move || {
            assert!(request(&mut qemu).contains("inrou-1"));
            answer(&qemu, "{\"return\":\"stale");
            thread::sleep(2 * IO_POLL);
            cancel.store(true, Ordering::Release);
            assert!(request(&mut qemu).contains("inrou-2"));
            answer(
                &qemu,
                "\",\"id\":\"inrou-1\"}\n{\"return\":\"live\",\"id\":\"inrou-2\"}\n",
            );
            // A live QEMU keeps its end open until the answer is read.
            qemu
        });
        let error = channel
            .describe_network(soon(), Some(&stop))
            .expect_err("cancelled command");
        assert!(format!("{error:#}").contains("cancelled"), "{error:#}");
        assert_eq!(
            channel
                .describe_network(soon(), None)
                .expect("next command"),
            "live"
        );
        server.join().expect("QMP server");
    }

    #[test]
    fn an_answer_is_bounded_in_time_and_size() {
        let (mut channel, _silent) = channel();
        let started = Instant::now();
        let error = channel
            .query_kvm(started + Duration::from_millis(50))
            .expect_err("silent QEMU");
        assert!(format!("{error:#}").contains("deadline"), "{error:#}");

        let (mut channel, qemu) = self::channel();
        let flood = thread::spawn(move || {
            let chunk = [b' '; 4 * 1024];
            while qemu.get_ref().write_all(&chunk).is_ok() {}
        });
        let error = channel.query_kvm(soon()).expect_err("endless message");
        assert!(format!("{error:#}").contains("exceeds"), "{error:#}");
        drop(channel);
        flood.join().expect("QMP flood");
    }
}
