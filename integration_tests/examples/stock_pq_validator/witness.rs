//! Local Stock witness for one disposable test validator. The harness can
//! supply a candidate row and membership, never a finality tip or signing key.

use super::*;
use iroha_core::sumeragi::finality::pq::archive::PqArchivedDecisionV1;
use iroha_crypto::Hash;
use iroha_data_model::game::ReplayGameSessionV1;
use iroha_fs::PublishMode;
use iroha_wallet::stock::{StockMembershipV1, StockTrustV1, StockWitnessCollectorV1};

const REQUEST_LIMIT: usize = 64 * 1024 * 1024;
const SESSION: &[u8] = b"stock-retained-checkpoint-four-validator-gate-v1";

pub(super) struct Worker {
    pub(super) key: KeyPair,
    pub(super) slot: u8,
    pub(super) local: PrivateDirectory,
    pub(super) requests: PrivateDirectory,
    pub(super) verifier: SumeragiPqVerifierV1,
    pub(super) trust: StockTrustV1,
}

impl Worker {
    /// Five reads per wallet action, for settlement and an optional deferred claim.
    /// Repeated requests for the same height still authenticate the exact row.
    pub(super) fn run(mut self, stop: mpsc::Receiver<()>) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(20 * 60);
        let mut tip = None;
        let expected = Hash::new(SESSION);
        for index in 0..16 {
            let request = format!("request-{index}.norito");
            let bytes = loop {
                if Instant::now() >= deadline {
                    return Ok(());
                }
                if let Some(bytes) = self.requests.read_optional(&request, REQUEST_LIMIT)? {
                    break bytes;
                }
                if !matches!(
                    stop.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    return Ok(());
                }
            };
            let (height, session, membership): (u64, ReplayGameSessionV1, StockMembershipV1) =
                norito::decode_canonical_with_limits(
                    &bytes,
                    norito::canonical_decode_limits(bytes.len()),
                )
                .map_err(|_| refused("invalid Stock test witness request"))?;
            drop(bytes);
            let prior = self
                .verifier
                .authenticated_height()
                .ok_or_else(|| refused("missing Stock test witness genesis"))?;
            if !(2..=16).contains(&height) || height < prior || session.session_id != expected {
                return Err(refused("unrequested Stock test session or height"));
            }
            for next in (prior + 1)..=height {
                self.local.revalidate()?;
                let decision = PqArchivedDecisionV1::read(self.local.path(), next)?;
                self.local.revalidate()?;
                decision
                    .verify(&mut self.verifier)
                    .map_err(|_| refused("invalid local Stock test decision"))?;
                if !decision.votes.iter().any(|(slot, _)| *slot == self.slot) {
                    return Err(refused("local validator did not sign Stock test decision"));
                }
                tip = Some(decision.proof);
            }
            let proof = tip
                .as_ref()
                .ok_or_else(|| refused("missing local Stock test tip"))?;
            let response = self
                .trust
                .prepare(&self.verifier, proof, &membership, expected, &session)
                .and_then(|pending| pending.publish_witness(self.slot, &self.key))
                .map_err(|_| refused("unverified Stock test read"))?;
            if !(1..=StockWitnessCollectorV1::MAX_RESPONSE_BYTES).contains(&response.len()) {
                return Err(refused("invalid Stock test witness frame"));
            }
            self.requests.write_atomic(
                format!("response-{index}.norito"),
                &response,
                PublishMode::CreateNew,
            )?;
        }
        Ok(())
    }
}
