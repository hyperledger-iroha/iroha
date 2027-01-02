//! Keeps the signer of this node's seat open.
//!
//! A full disk or another passing storage failure ends the use of a signer, never of the seat:
//! the folder is opened again after a pause, and the record in it says what was signed. A record
//! or a key that does not fit ends signing until an operator has looked at the folder.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use iroha_crypto::PublicKey;
use iroha_data_model::NetworkId;

use super::{KEY_LEN, OutboundErrorV1, OutboundSignerV1, Result};

/// First and longest pause before the folder is opened again.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_mins(1);

/// The seat of this node in signed genesis, and when its folder may be opened.
pub(super) struct Seat {
    folder: PathBuf,
    network: NetworkId,
    validator: PublicKey,
    key: [u8; KEY_LEN],
    /// `None` after a failure that time does not heal.
    open_at: Option<Instant>,
    pause: Duration,
}

impl Seat {
    /// `key` is the BLS key that genesis binds to `validator`.
    pub(super) const fn new(
        folder: PathBuf,
        network: NetworkId,
        validator: PublicKey,
        key: [u8; KEY_LEN],
        now: Instant,
    ) -> Self {
        Self {
            folder,
            network,
            validator,
            key,
            open_at: Some(now),
            pause: FIRST_PAUSE,
        }
    }

    /// The signer of the seat, if it is time to open it and its folder can be used.
    pub(super) fn open(&mut self, now: Instant) -> Option<OutboundSignerV1> {
        if self.open_at.is_none_or(|at| at > now) {
            return None;
        }
        match self.signer() {
            Ok(signer) => Some(signer),
            Err(error) => {
                self.failed(&error, now);
                None
            }
        }
    }

    fn signer(&self) -> Result<OutboundSignerV1> {
        let signer = OutboundSignerV1::open(&self.folder, self.network, &self.validator)?;
        if *signer.key() == self.key {
            Ok(signer)
        } else {
            Err(OutboundErrorV1::Identity)
        }
    }

    /// The signer worked: a later failure starts with the short pause again.
    pub(super) const fn worked(&mut self) {
        self.pause = FIRST_PAUSE;
    }

    /// The signer cannot be opened or used. The caller drops it.
    pub(super) fn failed(&mut self, error: &OutboundErrorV1, now: Instant) {
        let passes = matches!(error, OutboundErrorV1::Storage(_))
            && !cfg!(all(test, sumeragi_core_mutation = "HC1160"));
        let folder = self.folder.display();
        if passes {
            iroha_logger::error!(
                %error,
                %folder,
                pause = ?self.pause,
                "this validator signs no SCCP certificates; its outbound folder is opened again"
            );
            self.open_at = Some(now + self.pause);
            self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        } else {
            iroha_logger::error!(
                %error,
                %folder,
                "this validator stops signing SCCP certificates; inspect its outbound folder"
            );
            self.open_at = None;
        }
    }
}

#[cfg(test)]
mod tests;
