//! One-time recovery of Taira's two enacted TON-testnet Parliament decisions.
//!
//! This recognizes a closed historical transcript, never a class of new proposals.
//! The historical release reader in `scripts/taira_parliament_archive` checks the
//! original signed schedule, ballot proofs, registration sources, lifecycle events,
//! certificate and closures. This independent current reader requires their exact
//! commitments, checks each native inclusion/absence proof and reconstructs the
//! typed SCCP effects. Output is audit evidence only. It cannot dispatch an
//! instruction, qualify an executor, or authorize an upgrade.
//!
//! The verified historical selection, signed blocks and original frames stay
//! separate from a replacement's selection. In particular, tag 2 never enters
//! the current Parliament purpose decoder. Remove this reader after adoption.

use std::collections::BTreeMap;

use iroha_data_model::sumeragi_finality::keyed_state::StateKeyV1;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::bpng::PublishedTairaCut;

mod checkpoint;
mod effects;
use crate::taira_proofs as proofs;
pub use proofs::ProofError;
mod records;

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Error>;

/// Public, non-identifying reason for refusing an archived transcript.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum Error {
    /// The native historical proof does not match its independently selected cut.
    #[error(transparent)]
    Proof(#[from] ProofError),
    /// Snapshot, block, schema or height differs from the authenticated cut.
    #[error("different Taira checkpoint or schema")]
    Anchor,
    /// A key, row order, selection or batch count differs.
    #[error("different historical positions")]
    Selection,
    /// The original signed plan was not recovered.
    #[error("historical schedule mismatch")]
    Schedule,
    /// The three-field predecessor binding differs.
    #[error("historical purpose mismatch")]
    Purpose,
    /// The old proposal is missing, changed, or out of order.
    #[error("historical proposal lookup mismatch")]
    Proposal,
    /// A certified credential does not match the frozen registrations.
    #[error("registration transcript mismatch")]
    Registration,
    /// A terminal attempt still appears in the due index.
    #[error("unexpected historical due entry")]
    Due,
    /// The stored attempt or ballot board differs from the completed execution.
    #[error("archived terminal record mismatch")]
    Record,
    /// An effect could not be reconstructed from the certified preimages.
    #[error("historical SCCP effect mismatch")]
    Effect,
    /// The computed light client differs from the final signed position.
    #[error("post-advance TON client mismatch")]
    Client,
    /// The independently read historical projection does not match.
    #[error("historical storage reconciliation failed")]
    ReadBack,
}

/// Seven immutable inputs. All byte slices are untrusted until [`replay`] succeeds.
/// Never expose row contents in logs or include them in a release image.
pub struct Originals<'a> {
    /// Adaptive encoding of the approved keyed State certificate at 17,188.
    pub schedule: &'a [u8],
    /// Original proposal enacted at 18,071.
    pub registration: &'a [u8],
    /// Original proposal enacted at 21,669.
    pub activation: &'a [u8],
    /// The 17-position canonical response at 22,411.
    pub parliament: &'a [u8],
    /// The eight-position canonical SCCP response at 22,411.
    pub sccp: &'a [u8],
    /// The independently authenticated destination lookup at 22,412.
    pub destination: &'a [u8],
    /// Joint Parliament and SCCP lookup after the last light-client advance.
    pub tip: &'a [u8],
}

/// A checked historical transcript. Retains only the inert historical table
/// projection and a public summary. No new authority can be derived from it.
pub struct ArchivedExecution {
    records: BTreeMap<StateKeyV1, Vec<u8>>,
    effects: effects::SccpReplay,
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Replay just the two authenticated enactments in original order, without
/// starting a validator or writing any World. Roots are fixed by the original
/// signed NPoS proofs, independent of the files the caller supplies.
///
/// # Errors
/// Rejects substituted originals, failed witnesses, policy or identity changes,
/// mismatched ballots and effects, or a different deployment.
pub fn replay(input: &Originals<'_>) -> Result<ArchivedExecution> {
    let parliament = proofs::PARLIAMENT.authenticate(input.parliament)?;
    let sccp = proofs::SCCP.authenticate(input.sccp)?;
    let destination = proofs::DESTINATION.authenticate(input.destination)?;
    let tip = proofs::TIP.authenticate(input.tip)?;
    if parliament.rows[16].position != sccp.rows[0].position
        || parliament.rows[16].value != sccp.rows[0].value
    {
        return Err(Error::Selection);
    }
    // Merge the prior selections in canonical order, using the correctly
    // encoded destination instead of the proved-absent raw key. Exactly one
    // selected value changes at 22,412. The expected client is computed
    // separately from the entire suffix by scripts/taira_sccp_suffix.
    let selected = parliament
        .rows
        .iter()
        .chain(&destination.rows)
        .chain(&sccp.rows[2..]);
    for (expected, observed) in selected.zip(&tip.rows) {
        if observed.position != expected.position {
            return Err(Error::Selection);
        }
        if expected.position.table == "world.sccp_light_clients" {
            let client = observed.value.as_deref().ok_or(Error::Record)?;
            if observed.value == expected.value || hash(client) != proofs::TIP_CLIENT {
                return Err(Error::Client);
            }
        } else if observed.value != expected.value {
            return Err(Error::ReadBack);
        }
    }
    records::check(
        &parliament,
        input.schedule,
        input.registration,
        input.activation,
    )?;
    let effects = effects::replay(input.registration, input.activation, &sccp, &destination)
        .map_err(|_| Error::Effect)?;
    // Two attempts, two boards and ten credentials. Both selected due keys
    // are absent. Runtime selection is checked above and never migrated here.
    let records: BTreeMap<_, _> = parliament
        .rows
        .into_iter()
        .take(16)
        .filter_map(|r| r.value.map(|v| (r.position, v)))
        .collect();
    if records.len() != 14 {
        return Err(Error::Record);
    }
    Ok(ArchivedExecution { records, effects })
}

impl ArchivedExecution {
    /// Check consecutive pairs of joint and wallet responses from 22412
    /// through 22413, 22414 or 22415. The wallet records and both proved absences must
    /// remain unchanged. This does not qualify an upgrade or a full restore.
    ///
    /// # Errors
    /// Rejects a substituted response, changed position, invalid witness,
    /// unexpected write, or mismatch against the replayed TON head.
    pub fn check_continuation(&self, responses: &[(&[u8], &[u8])]) -> Result<()> {
        let cuts = [
            (proofs::TIP, proofs::WALLET, proofs::TIP_CLIENT),
            (proofs::HEAD, proofs::HEAD_WALLET, proofs::HEAD_CLIENT),
            (
                proofs::FOLLOWING,
                proofs::FOLLOWING_WALLET,
                proofs::FOLLOWING_CLIENT,
            ),
            (proofs::LAST, proofs::LAST_WALLET, proofs::LAST_CLIENT),
        ];
        if !(2..=cuts.len()).contains(&responses.len()) {
            return Err(Error::Selection);
        }
        let verified = responses
            .iter()
            .zip(cuts)
            .map(|((joint, wallet), (batch, records, client))| {
                Ok((
                    batch.authenticate(joint)?,
                    records.authenticate(wallet)?,
                    client,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        for [(before, wallet, from), (after, retained, to)] in verified.array_windows::<2>() {
            let mut advances = 0;
            for (a, b) in before
                .rows
                .iter()
                .chain(&wallet.rows)
                .zip(after.rows.iter().chain(&retained.rows))
            {
                if a.position != b.position {
                    return Err(Error::Selection);
                }
                if a.position.table == "world.sccp_light_clients" {
                    if a.value == b.value
                        || hash(a.value.as_deref().ok_or(Error::Client)?) != *from
                        || hash(b.value.as_deref().ok_or(Error::Client)?) != *to
                    {
                        return Err(Error::Client);
                    }
                    advances += 1;
                } else if a.value != b.value {
                    return Err(Error::ReadBack);
                }
            }
            if advances != 1 {
                return Err(Error::Client);
            }
        }
        Ok(())
    }

    /// A public diagnostic suitable for offline release qualification reports.
    /// No fields grant live execution or payment rights.
    #[must_use]
    pub fn summary(&self) -> String {
        let e = &self.effects;
        format!(
            "historical_decisions={} actions={} subject_counters={} profiles={} profile_activation={} registered={} activated={} route_revision={} later_outbound_nonce={} bootstrap_seqno={} bootstrap_time_ms={} matched_records={} tip_positions=24 tip_height=22412 tip_client_matches_suffix=true profile_v2_rules_verified=false live_authority=false",
            e.decisions,
            e.actions,
            e.subject_counters,
            e.profiles,
            e.profile_activation_height,
            e.registered_at,
            e.activated_at,
            e.route_revision,
            e.later_outbound_nonce,
            e.bootstrap_seqno,
            e.bootstrap_time_ms,
            self.records.len()
        )
    }

    /// Compare an independent, complete scan of all four historical Parliament
    /// tables at the signed published cut. The expected set includes no due rows.
    /// The caller must read every original row, including any unexpected extra.
    /// Repeat this check on the isolated replacement's archived projection.
    /// A match makes no statement about other tables or the successor's authority.
    ///
    /// # Errors
    /// Rejects the execution root in place of the published root, another cut,
    /// duplicates, missing or substituted originals, or a nonempty due index.
    pub fn reconcile<'a>(
        &self,
        cut: &PublishedTairaCut,
        rows: impl IntoIterator<Item = (&'a StateKeyV1, &'a [u8])>,
    ) -> Result<()> {
        let anchor = cut.anchor();
        if anchor.height != 22_411
            || hex::encode(anchor.block_hash) != proofs::BLOCK
            || hex::encode(anchor.world_root) != proofs::PUBLISHED
        {
            return Err(Error::Anchor);
        }
        compare(&self.records, rows)
    }
}

fn compare<'a>(
    records: &BTreeMap<StateKeyV1, Vec<u8>>,
    rows: impl IntoIterator<Item = (&'a StateKeyV1, &'a [u8])>,
) -> Result<()> {
    let mut missing = records.iter().collect::<BTreeMap<_, _>>();
    for (key, observed) in rows {
        if missing.remove(key).map(Vec::as_slice) != Some(observed) {
            return Err(Error::ReadBack);
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Error::ReadBack)
    }
}
