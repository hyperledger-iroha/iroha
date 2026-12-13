//! Single-store Inrou preseed protocol over an already authenticated local connection.
//!
//! Each control frame is a big-endian u32 length and canonical Norito JSON. The
//! signed inventory fixes the order and length of the payloads. Each manifest
//! frame contains its exact binary Norito bytes. Logical paths are CAR metadata
//! only. No endpoint accepts a source filename or chooses a store by request.

use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use iroha_crypto::{KeyPair, PublicKey, Signature};
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};

use super::{OperatorPreseedFileV1, OperatorPreseedSessionReceiptV1};

/// Fixed socket within the host's owner-private store.
pub const SOCKET_NAME: &str = ".inrou-preseed-v1.sock";
const SIGNING_DOMAIN: &[u8] = b"iroha.soracloud.inrou.live-preseed.v1\0";
const MAX_CONTROL_BYTES: usize = 1024 * 1024;
const IO_POLL: Duration = Duration::from_millis(500);

/// Borrowed, already verified bytes from the publisher's portable plan.
pub struct LivePreseedPayload<'a> {
    /// Canonical binary manifest.
    pub manifest: &'a [u8],
    /// Concatenated payload in the plan's file order.
    pub payload: &'a [u8],
    /// CAR geometry in the same order.
    pub files: Vec<OperatorPreseedFileV1>,
}

#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Inventory {
    network_id: String,
    receipt: OperatorPreseedSessionReceiptV1,
    files: Vec<Vec<OperatorPreseedFileV1>>,
}

impl Inventory {
    fn validate(&self) -> Result<(), String> {
        self.receipt.validate()?;
        if self.network_id.is_empty()
            || self.network_id.trim() != self.network_id
            || self.receipt.targets.len() != 1
            || self.receipt.mode != "ingest"
            || self.files.len() != self.receipt.artifacts.len()
            || self
                .receipt
                .artifacts
                .windows(2)
                .any(|pair| pair[0].manifest_digest_blake3 >= pair[1].manifest_digest_blake3)
        {
            return Err(
                "live preseed requires one exact network, store and ingest inventory".into(),
            );
        }
        let mut total = 0_u64;
        for (files, artifact) in self.files.iter().zip(&self.receipt.artifacts) {
            if files.is_empty()
                || files.iter().try_fold(0_u64, |n, f| n.checked_add(f.size))
                    != Some(artifact.content_length)
            {
                return Err("live preseed file sizes differ from the signed payload length".into());
            }
            total = total
                .checked_add(artifact.content_length)
                .ok_or("live preseed length overflow")?;
        }
        if total > self.receipt.max_capacity_bytes {
            return Err("live preseed batch exceeds the configured capacity".into());
        }
        Ok(())
    }

    fn signing_bytes(&self, challenge: &[u8; 32]) -> Result<Vec<u8>, String> {
        let mut body = SIGNING_DOMAIN.to_vec();
        body.extend_from_slice(challenge);
        body.extend(json::to_vec(self).map_err(|err| err.to_string())?);
        Ok(body)
    }
}

/// One connection's validator authorization. A retained request cannot open a new session.
#[derive(Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct LivePreseedRequestV1 {
    inventory: Inventory,
    signer: PublicKey,
    signature: Signature,
}

impl LivePreseedRequestV1 {
    fn signed(inventory: Inventory, challenge: &[u8; 32], key: &KeyPair) -> Result<Self, String> {
        inventory.validate()?;
        let signature = Signature::try_new(key.private_key(), &inventory.signing_bytes(challenge)?)
            .map_err(|err| format!("sign live preseed inventory: {err}"))?;
        Ok(Self {
            inventory,
            signer: key.public_key().clone(),
            signature,
        })
    }

    /// Verify the network and challenge under the request's own signer key.
    /// The host must bind that key to its configured validator independently
    /// of any identity in the submitted inventory.
    ///
    /// # Errors
    /// Rejects malformed inventories, wrong authority, a stale challenge or any substitution.
    pub fn verify(
        self,
        challenge: &[u8; 32],
        network_id: &str,
        is_validator_key: impl FnOnce(&PublicKey) -> bool,
    ) -> Result<
        (
            OperatorPreseedSessionReceiptV1,
            Vec<Vec<OperatorPreseedFileV1>>,
        ),
        String,
    > {
        if self.inventory.network_id != network_id || !is_validator_key(&self.signer) {
            return Err("live preseed network or validator key mismatch".into());
        }
        self.inventory.validate()?;
        self.signature
            .verify(&self.signer, &self.inventory.signing_bytes(challenge)?)
            .map_err(|_| "invalid live preseed signature or stale challenge".to_owned())?;
        Ok((self.inventory.receipt, self.inventory.files))
    }
}

/// Bounded framing for one connection. Recheck the absolute deadline on partial I/O
/// so a slow peer cannot extend it by trickling bytes.
pub struct LivePreseedChannel<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
    timeouts_set: bool,
}

impl<'a> LivePreseedChannel<'a> {
    /// Wrap an authenticated, blocking stream with a deadline and shutdown signal.
    pub fn new(
        stream: &'a mut UnixStream,
        deadline: Instant,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            stream,
            deadline,
            cancelled,
            timeouts_set: false,
        }
    }

    fn transfer<T>(
        &mut self,
        mut op: impl FnMut(&mut UnixStream) -> io::Result<T>,
    ) -> io::Result<T> {
        loop {
            if (self.cancelled)() {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "live preseed stopped",
                ));
            }
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "live preseed deadline expired",
                ));
            }
            // Darwin rejects timeout changes after a half-close. Install both
            // before the handshake and poll for cancellation on idle sockets.
            if !self.timeouts_set {
                let timeout = Some(remaining.min(IO_POLL));
                self.stream.set_read_timeout(timeout)?;
                self.stream.set_write_timeout(timeout)?;
                self.timeouts_set = true;
            }
            let result = op(self.stream);
            if Instant::now() >= self.deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "live preseed deadline expired",
                ));
            }
            match result {
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                result => return result,
            }
        }
    }

    /// Read a nonempty length-delimited frame, checking the limit before allocation.
    ///
    /// # Errors
    /// Rejects zero-length, oversized or truncated frames and elapsed deadlines.
    pub fn read_frame(&mut self, maximum: usize) -> Result<Vec<u8>, String> {
        let mut size = [0; 4];
        self.read_exact(&mut size).map_err(io_error)?;
        let size = u32::from_be_bytes(size) as usize;
        if size == 0 || size > maximum {
            return Err("live preseed frame is empty or exceeds its limit".into());
        }
        let mut bytes = vec![0; size];
        self.read_exact(&mut bytes).map_err(io_error)?;
        Ok(bytes)
    }

    fn write_frame(&mut self, bytes: &[u8], maximum: usize) -> Result<(), String> {
        if bytes.is_empty() || bytes.len() > maximum {
            return Err("live preseed frame is empty or exceeds its limit".into());
        }
        let size = u32::try_from(bytes.len()).map_err(|err| err.to_string())?;
        self.write_all(&size.to_be_bytes()).map_err(io_error)?;
        self.write_all(bytes).map_err(io_error)
    }

    /// Send a canonical bounded control message.
    ///
    /// # Errors
    /// Rejects encoding, size or transport failures.
    pub fn send<T: json::JsonSerialize>(&mut self, message: &T) -> Result<(), String> {
        self.write_frame(
            &json::to_vec(message).map_err(|err| err.to_string())?,
            MAX_CONTROL_BYTES,
        )
    }

    /// Receive a control message in its unique canonical encoding.
    ///
    /// # Errors
    /// Rejects unknown, ambiguous, oversized or incomplete input.
    pub fn receive<T: json::JsonSerialize + json::JsonDeserialize>(&mut self) -> Result<T, String> {
        let bytes = self.read_frame(MAX_CONTROL_BYTES)?;
        let message = json::from_slice::<T>(&bytes).map_err(|err| err.to_string())?;
        if json::to_vec(&message).map_err(|err| err.to_string())? != bytes {
            return Err("noncanonical live preseed control frame".into());
        }
        Ok(message)
    }

    /// Require the sender to end its side of this single-session stream.
    ///
    /// # Errors
    /// Rejects excess data and missing EOF.
    pub fn require_eof(&mut self) -> Result<(), String> {
        if self.read(&mut [0]).map_err(io_error)? != 0 {
            return Err("trailing bytes after live preseed session".into());
        }
        Ok(())
    }
}

fn io_error(err: io::Error) -> String {
    format!("live preseed transport: {err}")
}

impl Read for LivePreseedChannel<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.transfer(|stream| stream.read(buffer))
    }
}

impl Write for LivePreseedChannel<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.transfer(|stream| stream.write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// Submit a verified portable release to the running host. Require the daemon's
/// exact post-publication receipt and EOF before producing portable evidence.
///
/// # Errors
/// Rejects mismatched inventory, a missing grant, a changed receipt or incomplete I/O.
pub fn submit_session(
    stream: &mut UnixStream,
    network_id: &str,
    key: &KeyPair,
    expected: &OperatorPreseedSessionReceiptV1,
    artifacts: &[LivePreseedPayload<'_>],
    deadline: Instant,
) -> Result<OperatorPreseedSessionReceiptV1, String> {
    let mut channel = LivePreseedChannel::new(stream, deadline, &|| false);
    let challenge: [u8; 32] = channel.receive()?;
    let request = LivePreseedRequestV1::signed(
        Inventory {
            network_id: network_id.to_owned(),
            receipt: expected.clone(),
            files: artifacts
                .iter()
                .map(|artifact| artifact.files.clone())
                .collect(),
        },
        &challenge,
        key,
    )?;
    for (artifact, binding) in artifacts.iter().zip(&expected.artifacts) {
        if artifact.payload.len() as u64 != binding.content_length
            || blake3::hash(artifact.manifest).to_hex().as_str() != binding.manifest_digest_blake3
            || blake3::hash(artifact.payload).to_hex().as_str() != binding.payload_digest_blake3
        {
            return Err("live preseed bytes differ from the authorized release".into());
        }
    }
    channel.send(&request)?;
    // A grant permits transfer only. It cannot be mistaken for the final receipt.
    let grant: [u8; 32] = channel.receive()?;
    if grant != challenge {
        return Err("unexpected live preseed transfer grant".into());
    }
    for artifact in artifacts {
        channel.write_frame(artifact.manifest, crate::MAX_MANIFEST_ENCODED_BYTES)?;
        channel.write_all(artifact.payload).map_err(io_error)?;
    }
    channel.stream.shutdown(Shutdown::Write).map_err(io_error)?;
    let receipt: OperatorPreseedSessionReceiptV1 = channel.receive()?;
    if &receipt != expected {
        return Err("live preseed host did not return the exact verified receipt".into());
    }
    channel.require_eof()?;
    Ok(receipt)
}

#[cfg(test)]
mod tests;
