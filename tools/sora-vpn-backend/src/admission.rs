//! Authentication of the relay's bootstrap frame.
use crate::{
    custody::{read_bootstrap_secret, zeroize_secret},
    error::BackendError,
    replay::{DurableBootstrapReplay, unix_time_ms},
    wire::{
        VPN_BACKEND_BOOTSTRAP_MAGIC, VpnBackendBootstrap, VpnBackendBootstrapEnvelope,
        bootstrap_mac_matches, vpn_backend_bootstrap_mac,
    },
};
use std::{path::Path, sync::Mutex};
use tokio::io::{AsyncRead, AsyncReadExt as _};

/// Verifies that a bootstrap came from the paired relay, recently and once.
///
/// The type implements neither `Clone` nor `Debug`, so the shared secret has one
/// owner and cannot be printed.
pub struct BootstrapAuthenticator {
    secret: [u8; 32],
    replay: Mutex<DurableBootstrapReplay>,
}
impl BootstrapAuthenticator {
    /// Loads the shared secret and opens the durable replay directory.
    ///
    /// # Errors
    ///
    /// Returns an error when either has unsafe custody or invalid contents.
    pub fn open(secret_path: &Path, replay_directory: &Path) -> Result<Self, BackendError> {
        Ok(Self {
            secret: read_bootstrap_secret(secret_path)?,
            replay: Mutex::new(DurableBootstrapReplay::open(
                replay_directory,
                unix_time_ms()?,
            )?),
        })
    }
    /// Reads one frame and returns its session parameters.
    ///
    /// # Errors
    ///
    /// Returns an error for a malformed, unauthenticated, stale or repeated frame.
    pub async fn read_bootstrap<R: AsyncRead + Unpin>(
        &self,
        reader: &mut R,
    ) -> Result<VpnBackendBootstrap, BackendError> {
        let mut magic = [0u8; 8];
        reader.read_exact(&mut magic).await?;
        if &magic != VPN_BACKEND_BOOTSTRAP_MAGIC {
            return Err(BackendError::InvalidConfig(
                "vpn backend bootstrap magic prefix is invalid".to_owned(),
            ));
        }
        let mut len = [0u8; 2];
        reader.read_exact(&mut len).await?;
        let mut payload = vec![0u8; usize::from(u16::from_be_bytes(len))];
        reader.read_exact(&mut payload).await?;
        let envelope = VpnBackendBootstrapEnvelope::decode_payload(&payload)?;
        let expected = vpn_backend_bootstrap_mac(
            &self.secret,
            &envelope.bootstrap,
            envelope.timestamp_ms,
            &envelope.nonce,
        );
        if !bootstrap_mac_matches(&expected, &envelope.mac) {
            return Err(BackendError::InvalidConfig(
                "vpn backend bootstrap MAC is invalid".to_owned(),
            ));
        }
        self.replay
            .lock()
            .map_err(|_| BackendError::State("bootstrap nonce cache poisoned".to_owned()))?
            .admit(envelope.nonce, envelope.timestamp_ms, unix_time_ms()?)?;
        Ok(envelope.bootstrap)
    }
}
impl Drop for BootstrapAuthenticator {
    fn drop(&mut self) {
        zeroize_secret(&mut self.secret);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{authenticator, bootstrap, frame, sign},
        wire::VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS,
    };

    async fn read(
        authenticator: &BootstrapAuthenticator,
        envelope: &VpnBackendBootstrapEnvelope,
    ) -> Result<VpnBackendBootstrap, BackendError> {
        authenticator
            .read_bootstrap(&mut frame(envelope).as_slice())
            .await
    }
    #[tokio::test]
    async fn bootstrap_is_accepted_once() {
        let (_directory, authenticator) = authenticator();
        let envelope = sign(bootstrap(), unix_time_ms().expect("clock"), [0x55; 16]);
        assert_eq!(
            read(&authenticator, &envelope).await.expect("valid frame"),
            bootstrap()
        );
        let error = read(&authenticator, &envelope).await.expect_err("replay");
        assert!(error.to_string().contains("replayed"));
    }
    #[tokio::test]
    async fn bootstrap_rejects_bad_mac_stale_time_and_wrong_magic() {
        let (_directory, authenticator) = authenticator();
        let now_ms = unix_time_ms().expect("clock");
        let mut forged = sign(bootstrap(), now_ms, [0x55; 16]);
        forged.mac[0] ^= 0xFF;
        let error = read(&authenticator, &forged).await.expect_err("bad MAC");
        assert!(error.to_string().contains("MAC"));
        let stale = sign(
            bootstrap(),
            now_ms - VPN_BACKEND_BOOTSTRAP_MAX_SKEW_MS - 1,
            [0x66; 16],
        );
        let error = read(&authenticator, &stale).await.expect_err("stale");
        assert!(error.to_string().contains("stale"));
        let error = authenticator
            .read_bootstrap(&mut &b"NOTMAGIC\0\0"[..])
            .await
            .expect_err("magic");
        assert!(error.to_string().contains("magic"));
    }
}
