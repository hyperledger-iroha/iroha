//! Restore the independently approved decision at H without manufacturing a sync entry.
//! Signing keys that served at H retain their own original, installation-bound records.

use super::*;
use crate::sumeragi::driver::{StartupHistoryError, traits::RecordStore as _};
use iroha_data_model::runtime::adoption::certificate::VerifiedAdoption;
use iroha_sumeragi::{
    api::{CommittedTip, Init},
    crypto::{Crypto, Verifier},
    safety::{RecordState, SafetyRecord, read_record},
    types::ConfigSlot,
};
use std::io;

/// Evidence of a first local activation. This file confers no authority to sign. It distinguishes
/// a reservation made after activation from one the previous runtime left above the checkpoint.
pub(super) struct Continuity {
    dir: iroha_fs::OwnerDirectory,
    name: String,
    approved: [u8; 32],
    original: RecordState,
}

fn invalid(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

/// Do this before installation can create a fresh record. Normal startup still enforces the
/// installation log, retirement, handover fences and Core's restart rules on every open.
pub(super) fn continuity(
    approval: &VerifiedAdoption,
    store: &FileRecordStore,
    crypto: &dyn Crypto,
    key: &PublicKey,
    instance: Hash32,
    fresh: bool,
) -> io::Result<Option<Continuity>> {
    if instance != approval.instance() {
        return Err(invalid("checkpoint signing instance differs"));
    }
    let Some(seat) = approval
        .committee()
        .iter()
        .position(|member| core_key(member).as_ref().ok() == Some(key))
    else {
        return Ok(None);
    };
    if fresh {
        return Err(invalid(
            "a checkpoint validator cannot assert a fresh signing key",
        ));
    }
    // A new log entry must never manufacture provenance for an orphaned file.
    let _installation = store.installation();
    let log = store.log()?;
    if !log.iter().any(|entry| {
        matches!(entry,crate::sumeragi::driver::traits::LogEntry::Instance {
        key: installed, instance: chain, ..
    } if installed==key && *chain==instance)
    }) || log
        .last()
        .map(crate::sumeragi::driver::traits::LogEntry::store_id)
        != store.store_id()?
    {
        return Err(invalid(
            "original validator installation log is missing or belongs to another store",
        ));
    }
    let original = store.load(&instance, key)?;
    let record = read_record(crypto, &instance, key, &original)
        .map_err(|e| invalid(format!("invalid original safety record: {e:?}")))?
        .ok_or_else(|| invalid("checkpoint validator is missing its original safety record"))?;
    let dir = iroha_fs::OwnerDirectory::open(store.instance_dir(&instance))?;
    let name = format!("{}.adoption", FileRecordStore::record_name(key));
    if let Some(id) = dir.read_private_optional(&name, 32)? {
        if id.as_slice() != approval.record_id() {
            return Err(invalid("signing key was activated for another checkpoint"));
        }
        return Ok(None);
    }
    let h = approval.record().height;
    let schedule = &approval.certified_result().commitment().schedule;
    if record.height <= h {
        // R3: an honest member can learn the decision without signing at H.
        // If the approved QC does name this key, its own durable lock must
        // cover that vote, exactly as in Core's SR46 record coverage test.
        let qc = &approval.facts().commit_qc;
        let index = u32::try_from(seat).map_err(|_| invalid("invalid checkpoint seat"))?;
        if record.height == h && record.epoch != qc.epoch {
            return Err(invalid("original safety record has a different epoch at H"));
        }
        if qc.signers.get(index)
            && (record.height < h || record.lock.as_ref().is_none_or(|lock| lock.view < qc.view))
        {
            return Err(invalid(
                "original safety record does not cover the checkpoint vote",
            ));
        }
    } else {
        let next = h
            .checked_add(1)
            .ok_or_else(|| invalid("checkpoint has no successor"))?;
        let qc = record
            .parent_commit_qc
            .as_ref()
            .ok_or_else(|| invalid("checkpoint decision is missing from original safety record"))?;
        // The active window can already have rotated. Validate a seat's own QC
        // against H's authenticated committee and proofs of possession.
        let verifier = BlsCrypto::new();
        let members = verifier
            .admit_committee(schedule.current.committee.iter().map(|member| {
                (
                    member.validator.public_key(),
                    member.proof_of_possession.as_slice(),
                )
            }))
            .map_err(|(i, e)| invalid(format!("invalid checkpoint member {i}: {e}")))?;
        let current = iroha_data_model::sumeragi_finality::global_committee(members)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(header) = approval.facts().core_headers.last() else {
            return Err(invalid("missing checkpoint header"));
        };
        if record.height != next
            || qc.result != approval.result()
            || !Verifier::new(
                &verifier,
                &instance,
                &approval.facts().commit_qc.epoch,
                &current,
            )
            .verify_commit_qc(qc, Some(header))
            || record
                != SafetyRecord::fresh(instance, record.epoch, key.clone(), next, Some(qc.clone()))
        {
            return Err(invalid(
                "original safety record conflicts with adoption or has activity above H",
            ));
        }
        let iroha_data_model::sumeragi_finality::ScheduledSlot::Ready(config) = &schedule.next
        else {
            return Err(invalid("checkpoint has no ready successor schedule"));
        };
        if config.height != next
            || config
                .height_config()
                .map_err(|e| invalid(e.to_string()))?
                .epoch
                .id
                != record.epoch
        {
            return Err(invalid("safety record has the wrong successor epoch"));
        }
    }
    Ok(Some(Continuity {
        dir,
        name,
        approved: *approval.record_id(),
        original,
    }))
}

impl Continuity {
    /// Install the local activation marker only after the original active record survived the
    /// ordinary installation checks unchanged, before the driver can reserve any signature.
    pub(super) fn confirm(
        self,
        key: &PublicKey,
        installed: &[(PublicKey, RecordState, bool)],
    ) -> io::Result<()> {
        if !installed.iter().any(|(candidate, record, retired)| {
            candidate == key && !retired && *record == self.original
        }) {
            return Err(invalid(
                "original signing record changed during installation",
            ));
        }
        self.dir
            .write_atomic(self.name, &self.approved, iroha_fs::PublishMode::CreateNew)
    }
}

#[expect(
    clippy::result_large_err,
    reason = "Retain original typed startup failures."
)]
pub(super) fn init(
    approval: &VerifiedAdoption,
    blocks: &KuraBlockStore,
    demotion_window: u64,
    records: Vec<(PublicKey, RecordState, bool)>,
    configs: Vec<(u64, ConfigSlot)>,
) -> Result<Init, NodeError> {
    let height = approval.record().height;
    let first = height
        .saturating_sub(demotion_window.saturating_add(1))
        .max(GENESIS_HEIGHT + 1);
    let failure = |source| StartupHistoryError::Read {
        height: first,
        source,
    };
    let recent_headers = blocks
        .startup_headers(first, height)
        .map_err(|error| NodeError::History(error.map_rejection(failure)))?
        .ok_or_else(|| NodeError::Input("missing approved checkpoint window".into()))?;
    if recent_headers.last() != approval.facts().core_headers.last()
        || u64::try_from(recent_headers.len()).ok() != Some(height - first + 1)
    {
        return Err(NodeError::Input(
            "incomplete approved checkpoint header window".into(),
        ));
    }
    Ok(Init {
        instance: approval.instance(),
        records,
        genesis_height: GENESIS_HEIGHT,
        demotion_window,
        nonce: startup_nonce(),
        tip: CommittedTip {
            height,
            block_hash: approval.core_hash(),
            result: approval.result(),
            header: recent_headers.last().cloned(),
            commit_qc: Some(approval.facts().commit_qc.clone()),
        },
        configs,
        recent_headers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::runtime::adoption::certificate::test_fixtures::synthetic_adoption_certificate;
    use iroha_sumeragi::safety::RecordedVote;

    #[test]
    fn adopted_checkpoint_requires_the_original_quiet_record_and_one_activation() {
        let (certificate, _) = synthetic_adoption_certificate();
        let record = certificate.record;
        let pin = record.id().unwrap();
        let approval = certificate.verify(record.network, &pin).unwrap();
        let instance = approval.instance();
        let signers = &approval.facts().commit_qc.signers;
        let seat = (0..approval.committee().len())
            .find(|i| signers.get(u32::try_from(*i).unwrap()))
            .unwrap();
        let key = core_key(&approval.committee()[seat]).unwrap();
        let crypto = BlsCrypto::new();
        let directory = tempfile::tempdir().unwrap();
        let store = FileRecordStore::open(
            directory.path().join("records"),
            directory.path().join("keys/installation.log"),
        )
        .unwrap();
        let check = || continuity(&approval, &store, &crypto, &key, instance, false);
        assert!(check().is_err());
        assert!(continuity(&approval, &store, &crypto, &key, instance, true).is_err());
        let qc = approval.facts().commit_qc.clone();
        let iroha_data_model::sumeragi_finality::ScheduledSlot::Ready(next) =
            &approval.certified_result().commitment().schedule.next
        else {
            panic!("fixture successor")
        };
        let fresh = SafetyRecord::fresh(
            instance,
            next.height_config().unwrap().epoch.id,
            key.clone(),
            record.height + 1,
            Some(qc.clone()),
        );
        let write = |r: &SafetyRecord| {
            store
                .write(&instance, &key, &r.encode(&crypto).unwrap())
                .unwrap()
        };
        write(&fresh);
        assert!(
            check().is_err(),
            "an orphaned record cannot authorize adoption"
        );
        install(
            &store,
            &crypto,
            &instance,
            approval.facts().genesis.epoch,
            &[(key.clone(), false)],
            GENESIS_HEIGHT,
            None,
        )
        .unwrap();
        let path = store.record_path(&instance, &key);
        std::fs::remove_file(&path).unwrap();
        assert!(
            check().is_err(),
            "the log is not a substitute for the record"
        );
        let mut earlier =
            SafetyRecord::fresh(instance, qc.epoch, key.clone(), record.height - 1, None);
        write(&earlier);
        assert!(check().is_err(), "the approved QC names this signing key");
        earlier.height = record.height;
        write(&earlier);
        assert!(check().is_err(), "the vote requires its original lock");
        let mut conflict = fresh.clone();
        conflict.parent_commit_qc.as_mut().unwrap().result.0[0] ^= 1;
        write(&conflict);
        assert!(check().is_err());
        let mut reserved = fresh.clone();
        reserved.prepare = Some(RecordedVote {
            view: 0,
            block_hash: Hash32([1; 32]),
            result: Hash32([2; 32]),
        });
        write(&reserved);
        assert!(check().is_err());
        write(&fresh);
        let original = store.load(&instance, &key).unwrap();
        assert!(check().unwrap().unwrap().confirm(&key, &[]).is_err());
        let install = check().unwrap().unwrap();
        let path = store.instance_dir(&instance).join(&install.name);
        install
            .confirm(&key, &[(key.clone(), original.clone(), false)])
            .unwrap();
        assert_eq!(store.load(&instance, &key).unwrap(), original);
        assert_eq!(std::fs::read(&path).unwrap(), pin);
        // The active driver may now reserve a vote. Core must recover that very reservation.
        write(&reserved);
        assert!(check().unwrap().is_none());
        assert_eq!(
            read_record(
                &crypto,
                &instance,
                &key,
                &store.load(&instance, &key).unwrap()
            )
            .unwrap(),
            Some(reserved)
        );
        std::fs::write(path, [1; 32]).unwrap();
        assert!(check().is_err());
    }
}
