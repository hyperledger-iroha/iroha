//! Source-selected fixed manifests and bounded recovery of the unindexed committed tail.

use super::*;

#[path = "manifest/blacklists.rs"]
mod blacklists;
use crate::kagemusha_wallet_advance_v1::kagemusha_wallet_archive_checkpoint_digest_v1 as manifest_digest;
pub(crate) use blacklists::{LocalBlacklistV1, authenticate as authenticate_local_blacklist};

#[derive(Debug, Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::Manifest")]
pub(super) struct Manifest {
    pub scheme_id: [u8; 32],
    pub wallet_id: [u8; 32],
    pub indexed: Option<u128>,
    pub capsule: [u8; 32],
    pub steps: IndexRoot,
    pub operations: IndexRoot,
    pub credits: IndexRoot,
    pub outgoing: IndexRoot,
    pub folds: IndexRoot,
    pub claims: IndexRoot,
    pub preparations: IndexRoot,
    pub blacklist: Option<LocalBlacklistV1>,
    pub capsule_plans: IndexRoot,
    pub capsule_sources: IndexRoot,
    pub issued_requests: IndexRoot,
    pub sessions: IndexRoot,
    pub activation: Option<[u8; 32]>,
    pub close_loads: IndexRoot,
    pub ledger_checkpoint: Option<[u8; 32]>,
    pub finality_epochs: IndexRoot,
    pub finality_epoch: Option<u64>,
    pub ledger_retired: Option<[u8; 32]>,
    pub ledger_load_plans: IndexRoot,
    pub ledger_load_ordinals: IndexRoot,
    pub ledger_unload_outcomes: IndexRoot,
    pub direct_anchors: IndexRoot,
    pub fold_pending: IndexRoot,
    pub folded: Option<u128>,
    pub checkpoint_count: u32,
    pub checkpoint_digest: [u8; 32],
    pub credit_tree: credit_tree::CreditTree,
    pub collection: Option<super::collection::CollectionIntent>,
}
#[derive(Debug, Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::StepEntry")]
pub(super) struct StepEntry {
    pub capsule: [u8; 32],
    pub operation: [u8; 32],
    pub selected_generation: u128,
    pub completion: [u8; 32],
    pub kind: KagemushaWalletOperationKindV1,
    pub checkpoints: u32,
    pub collected: bool,
}
impl Manifest {
    fn empty(scheme_id: [u8; 32], wallet_id: [u8; 32]) -> Self {
        Self {
            scheme_id,
            wallet_id,
            indexed: None,
            capsule: [0; 32],
            steps: IndexRoot::default(),
            operations: IndexRoot::default(),
            credits: IndexRoot::default(),
            outgoing: IndexRoot::default(),
            folds: IndexRoot::default(),
            claims: IndexRoot::default(),
            preparations: IndexRoot::default(),
            blacklist: None,
            capsule_plans: IndexRoot::default(),
            capsule_sources: IndexRoot::default(),
            issued_requests: IndexRoot::default(),
            sessions: IndexRoot::default(),
            activation: None,
            close_loads: IndexRoot::default(),
            ledger_checkpoint: None,
            finality_epochs: IndexRoot::default(),
            finality_epoch: None,
            ledger_retired: None,
            ledger_load_plans: IndexRoot::default(),
            ledger_load_ordinals: IndexRoot::default(),
            ledger_unload_outcomes: IndexRoot::default(),
            direct_anchors: IndexRoot::default(),
            fold_pending: IndexRoot::default(),
            folded: None,
            checkpoint_count: 0,
            checkpoint_digest: [0; 32],
            credit_tree: credit_tree::CreditTree::default(),
            collection: None,
        }
    }
}
pub(super) fn sequence_key(sequence: u128) -> [u8; 32] {
    let mut key = [0; 32];
    key[16..].copy_from_slice(&sequence.to_be_bytes());
    key
}
impl<C: Custody, A: ArchiveStore, N: NativeProofs> Coordinator<C, A, N> {
    pub(super) fn manifest(&mut self) -> Result<([u8; 32], Manifest), Error> {
        let Some((digest, bytes)) = self.custody.archive_checkpoint()? else {
            return Ok(([0; 32], Manifest::empty(self.scheme_id, self.wallet_id)));
        };
        let selected = suffix_custody::decode_checkpoint(
            &mut self.archive,
            (self.scheme_id, self.wallet_id),
            digest,
            &bytes,
        )?;
        Ok((digest, selected.manifest))
    }
    // These reads cannot synchronize an unindexed tail or publish a replacement.
    // Select the checkpoint inherited by the exact Pending successor, then bracket
    // the bounded original reads with both the checkpoint and the full marker.
    pub(super) fn read_pending_predecessor<T>(
        &mut self,
        status: &SlotStatus,
        mismatch: &'static str,
        changed: &'static str,
        read: impl FnOnce(&mut Self, &Manifest) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let SlotStatus::Pending(marker) = status else {
            return Err(Error::OperationConflict);
        };
        let KagemushaWalletMarkerStateV1::Head {
            sequence,
            predecessor_capsule_digest,
            ..
        } = marker.marker().state
        else {
            return Err(Error::NoHead);
        };
        if sequence == 0 {
            return Err(Error::Pending);
        }
        let (root, manifest) = self.manifest()?;
        if marker.archive_checkpoint() != root
            || manifest.indexed.and_then(|n| n.checked_add(1)) != Some(sequence)
            || manifest.capsule != predecessor_capsule_digest
        {
            return Err(Error::WitnessLost(mismatch));
        }
        // A definitive rejection can be as stale as a replay. Leave Pending and
        // unfinished local reads intact without attempting another custody read.
        let outcome = read(self, &manifest);
        if matches!(
            &outcome,
            Ok(_) | Err(Error::Invalid(_) | Error::OperationConflict | Error::Proof(_))
        ) && (self.manifest()?.0 != root || self.status()? != *status)
        {
            return Err(Error::WitnessLost(changed));
        }
        outcome
    }

    pub(super) fn publish_manifest(
        &mut self,
        expected: [u8; 32],
        manifest: &Manifest,
    ) -> Result<[u8; 32], Error> {
        let selected = self.selected_suffix_checkpoint()?;
        if selected.as_ref().map_or([0; 32], |value| value.digest) != expected {
            return Err(Error::OperationConflict);
        }
        // Ordinary fold/replay/finality publications retain the authenticated suffix root.
        // Never turn an envelope checkpoint back into an ordinary-only Manifest.
        let suffix = selected.as_ref().and_then(|value| value.suffix.as_ref());
        let bytes = suffix_custody::checkpoint_bytes(&mut self.archive, manifest, suffix)?;
        let expected_digest = manifest_digest(&bytes);
        if self.custody.publish_archive_checkpoint(expected, &bytes)? != expected_digest {
            return Err(Error::WitnessLost("archive manifest publication"));
        }
        Ok(expected_digest)
    }
    pub(super) fn require_retained_output(
        &mut self,
        operation: &[u8; 32],
        retained: &Retained<KagemushaWalletCompletionRecordV1>,
    ) -> Result<(), Error> {
        if self.verify_retained_output(operation, retained)? == KagemushaWalletOperationKindV1::Send
        {
            self.custody.require_payment_authority()?;
        }
        Ok(())
    }

    // Canonical output supplies only an untrusted sequence locator. The selected
    // StepEntry's exact completion hash authenticates h, signed d and every output byte,
    // including after intentional wrapper collection. This never scans history.
    pub(super) fn verify_retained_output(
        &mut self,
        operation: &[u8; 32],
        retained: &Retained<KagemushaWalletCompletionRecordV1>,
    ) -> Result<KagemushaWalletOperationKindV1, Error> {
        self.verify_retained_output_at(operation, retained, None)
    }

    // A claim read already holds the selected preparation manifest. Reuse that exact
    // selection for its completion instead of taking a second, potentially different cut.
    pub(super) fn verify_retained_output_at(
        &mut self,
        operation: &[u8; 32],
        retained: &Retained<KagemushaWalletCompletionRecordV1>,
        selected: Option<&Manifest>,
    ) -> Result<KagemushaWalletOperationKindV1, Error> {
        let record = &retained.record;
        if record.output.len() > KAGEMUSHA_WALLET_MESSAGE_MAX_BYTES_V1 {
            return Err(Error::WitnessLost("retry output bound"));
        }
        let header = norito::core::Header::read(record.output.as_slice())
            .map_err(|_| Error::WitnessLost("retry output header"))?;
        // These are the two current wire types, selected by their declared schema.
        // A failed parse never falls through to another type or retired layout.
        let package = if header.schema
            == norito::schema::identity::frame_hash::<KagemushaWalletPaymentV1>()
        {
            read_model_original(
                || KagemushaWalletPaymentV1::decode_canonical(&record.output, &self.scheme_id),
                Error::Invalid("G1 validation"),
            )?
            .send
        } else if header.schema
            == norito::schema::identity::frame_hash::<KagemushaWalletPackageV1>()
        {
            let package = read_model_original(
                || KagemushaWalletPackageV1::decode_canonical(&record.output, &self.scheme_id),
                Error::Invalid("G1 validation"),
            )?;
            if package.statement.effect.kind() == KagemushaWalletOperationKindV1::Send {
                return Err(Error::WitnessLost("retry Send output type"));
            }
            package
        } else {
            return Err(Error::WitnessLost("retry output schema"));
        };
        if package.receipt != record.receipt
            || record.operation_id != *operation
            || retained.operation_id != *operation
            || record.wallet_id != self.wallet_id
            || valid(package.statement.operation_id(&self.wallet_id))? != *operation
            || retained.capsule_digest != record.capsule_digest
            || retained.frame != valid(record.to_canonical_bytes())?
            || retained.completion_digest != valid(record.completion_digest())?
        {
            return Err(Error::WitnessLost("retry completion binding"));
        }
        let sequence = package.statement.sequence;
        let current;
        let manifest = if let Some(selected) = selected {
            selected
        } else {
            current = self.manifest()?.1;
            &current
        };
        if manifest.indexed.is_none_or(|last| sequence > last) {
            // Advance may release just before its StepEntry is published. Admit only
            // that exact current marker and W; never scan/reconstruct the history.
            let SlotStatus::Released(marker) = self.status()? else {
                return Err(Error::WitnessLost("unindexed retry source"));
            };
            if marker.head() != Some((sequence, *operation, retained.capsule_digest))
                || marker.completion_digest() != Some(retained.completion_digest)
                || marker.selected_generation() != Some(retained.selected_generation)
            {
                return Err(Error::WitnessLost("unindexed retry marker"));
            }
            let frozen = self.frozen(retained.capsule_digest)?;
            valid(record.verify(&frozen.credential, &frozen.capsule))?;
            return Ok(package.statement.effect.kind());
        }
        let entry = self.step_entry(manifest, sequence)?;
        if entry.operation != *operation
            || entry.capsule != retained.capsule_digest
            || entry.selected_generation != retained.selected_generation
            || entry.completion != retained.completion_digest
            || entry.kind != package.statement.effect.kind()
        {
            return Err(Error::WitnessLost("retry selected completion binding"));
        }
        Ok(package.statement.effect.kind())
    }

    /// Common output provenance after the exact schema-specific record verified.
    pub(super) fn require_released_output(&mut self, step: &ReleasedStep) -> Result<(), Error> {
        step.verify_completion()?;
        if step.capsule().body().kind == KagemushaWalletOperationKindV1::Send {
            self.custody.require_payment_authority()?;
        }
        let sequence = step.capsule().body().statement.sequence;
        let (_, manifest) = self.manifest()?;
        if manifest.indexed.is_none_or(|last| sequence > last) {
            let SlotStatus::Released(marker) = self.status()? else {
                return Err(Error::WitnessLost("unindexed released output"));
            };
            if marker.head() != Some((sequence, step.operation_id(), step.capsule_digest()))
                || marker.completion_digest() != Some(step.completion_digest())
                || marker.selected_generation() != Some(step.selected_generation())
            {
                return Err(Error::WitnessLost("released output marker"));
            }
        } else {
            let entry = self.step_entry(&manifest, sequence)?;
            if entry.operation != step.operation_id()
                || entry.capsule != step.capsule_digest()
                || entry.completion != step.completion_digest()
                || entry.selected_generation != step.selected_generation()
                || entry.kind != step.capsule().body().kind
            {
                return Err(Error::WitnessLost("released output selected index"));
            }
        }
        Ok(())
    }

    pub(super) fn checked_step(&mut self, digest: [u8; 32]) -> Result<ReleasedStep, Error> {
        use custody::NativeCompletionV1;
        use released::RecordedTransitionV1;
        let frozen = self.frozen_any(digest)?;
        let operation = frozen.capsule().body().operation_id;
        let Lookup::Retained(retained) = self.custody.lookup_any(&operation)? else {
            return Err(Error::WitnessLost("released completion"));
        };
        let Retained {
            operation_id,
            capsule_digest,
            selected_generation,
            completion_digest,
            frame,
            record,
        } = *retained;
        let step = match (frozen, record) {
            (RecordedTransitionV1::Ordinary(frozen), NativeCompletionV1::Ordinary(record)) => {
                ReleasedStep::Ordinary {
                    frozen,
                    retained: Retained {
                        operation_id,
                        capsule_digest,
                        selected_generation,
                        completion_digest,
                        frame,
                        record,
                    },
                }
            }
            (RecordedTransitionV1::Suffix(frozen), NativeCompletionV1::Suffix(record)) => {
                ReleasedStep::selected_suffix(
                    frozen,
                    Retained {
                        operation_id,
                        capsule_digest,
                        selected_generation,
                        completion_digest,
                        frame,
                        record,
                    },
                )?
            }
            _ => return Err(Error::WitnessLost("capsule completion schema disagreement")),
        };
        step.verify_completion()?;
        Ok(step)
    }
    pub(super) fn indexed_step(
        &mut self,
        manifest: &Manifest,
        sequence: u128,
    ) -> Result<ReleasedStep, Error> {
        let entry = self.step_entry(manifest, sequence)?;
        if entry.collected {
            return Err(Error::Collected);
        }
        let step = self.checked_step(entry.capsule)?;
        if step.operation_id() != entry.operation
            || step.selected_generation() != entry.selected_generation
            || step.completion_digest() != entry.completion
            || step.capsule().body().kind != entry.kind
        {
            return Err(Error::WitnessLost("step metadata"));
        }
        if step.capsule().body().statement.sequence != sequence {
            return Err(Error::WitnessLost("indexed sequence"));
        }
        Ok(step)
    }
    pub(super) fn step_entry(
        &mut self,
        manifest: &Manifest,
        sequence: u128,
    ) -> Result<StepEntry, Error> {
        let bytes = manifest
            .steps
            .get(&mut self.archive, &sequence_key(sequence))?
            .ok_or(Error::WitnessLost("step index"))?;
        archive::decode(&bytes)
    }

    // Low-level absence cannot erase an indexed commit. This permanent locator is published
    // with StepEntry and survives collection; its sequence is only a bounded lookup locator.
    // A preparation may bind an operation before Advance, so authenticated absence still
    // means unselected. Missing/corrupt index objects are errors, never that absence.
    pub(super) fn missing_retained_output(
        &mut self,
        operation: &[u8; 32],
        capsule: Option<&[u8; 32]>,
    ) -> Result<Option<Completion>, Error> {
        let (_, manifest) = self.manifest()?;
        let Some(locator) = manifest.operations.get(&mut self.archive, operation)? else {
            return Ok(None);
        };
        let locator: [u8; 32] = locator
            .try_into()
            .map_err(|_| Error::WitnessLost("committed operation locator"))?;
        let sequence = u128::from_be_bytes(
            locator[16..]
                .try_into()
                .map_err(|_| Error::WitnessLost("committed operation locator"))?,
        );
        if locator != sequence_key(sequence) || manifest.indexed.is_none_or(|head| sequence > head)
        {
            return Err(Error::WitnessLost("committed operation sequence"));
        }
        let entry = self.step_entry(&manifest, sequence)?;
        if entry.operation != *operation || capsule.is_some_and(|digest| entry.capsule != *digest) {
            return Err(Error::WitnessLost("committed operation binding"));
        }
        Ok(Some(Completion::DeliveryDataLoss))
    }

    /// Recover only the unindexed tail. Each iteration retains one capsule and bounded index
    /// paths; permanent history is never collected into a vector on a payment/fold operation.
    pub(super) fn sync_manifest(&mut self) -> Result<([u8; 32], Manifest), Error> {
        let status = self.status()?;
        let (old, mut manifest) = self.manifest()?;
        let marker = match status {
            SlotStatus::Enrollment(_) => {
                if manifest.indexed.is_some() {
                    return Err(Error::WitnessLost("manifest before bootstrap"));
                }
                return Ok((old, manifest));
            }
            SlotStatus::Released(marker) => marker,
            SlotStatus::Pending(_) => return Err(Error::Pending),
            _ => return Err(Error::NoHead),
        };
        let (sequence, _, mut digest) = marker.head().ok_or(Error::NoHead)?;
        if manifest.indexed.is_some_and(|indexed| indexed > sequence) {
            return Err(Error::WitnessLost("manifest ahead of custody"));
        }
        if manifest.indexed == Some(sequence) {
            if manifest.capsule != digest {
                return Err(Error::WitnessLost("manifest head conflict"));
            }
            return Ok((old, manifest));
        }
        let mut head = match marker.marker().state {
            KagemushaWalletMarkerStateV1::Head { head, .. } => head,
            _ => return Err(Error::NoHead),
        };
        let mut current = sequence;
        loop {
            if manifest.indexed == Some(current) {
                if digest != manifest.capsule {
                    return Err(Error::WitnessLost("indexed boundary"));
                }
                let boundary = self.indexed_step(&manifest, current)?;
                if boundary.capsule().body().statement.successor != head {
                    return Err(Error::WitnessLost("indexed boundary head"));
                }
                break;
            }
            let step = self.checked_step(digest)?;
            let c = &step.capsule();
            if c.body().statement.sequence != current || c.body().statement.successor != head {
                return Err(Error::WitnessLost("capsule chain"));
            }
            let entry = StepEntry {
                capsule: digest,
                operation: c.body().operation_id,
                selected_generation: step.selected_generation(),
                completion: step.completion_digest(),
                kind: c.body().kind,
                checkpoints: 0,
                collected: false,
            };
            self.index_source_custody(&mut manifest, digest, c.body().kind)?;
            if manifest
                .operations
                .get(&mut self.archive, &entry.operation)?
                .is_some()
            {
                return Err(Error::WitnessLost("duplicate committed operation"));
            }
            manifest.steps = manifest.steps.set(
                &mut self.archive,
                sequence_key(current),
                &archive::encode(&entry)?,
            )?;
            manifest.operations = manifest.operations.set(
                &mut self.archive,
                entry.operation,
                &sequence_key(current),
            )?;
            if let KagemushaWalletEffectV1::Send { credit_id, .. } = c.body().statement.effect {
                if manifest
                    .outgoing
                    .get(&mut self.archive, &credit_id)?
                    .is_some()
                {
                    return Err(Error::WitnessLost("duplicate committed Send"));
                }
                manifest.outgoing =
                    manifest
                        .outgoing
                        .set(&mut self.archive, credit_id, &sequence_key(current))?;
            }
            if let KagemushaWalletEffectV1::Receive {
                credit_id, amount, ..
            } = c.body().statement.effect
            {
                if manifest
                    .credits
                    .get(&mut self.archive, &credit_id)?
                    .is_some()
                {
                    return Err(Error::WitnessLost("duplicate committed Receive"));
                }
                let entry = ConsumedCredit {
                    payment_digest: c.body().payment_digest,
                    amount,
                    sequence: current,
                };
                manifest.credits = manifest.credits.set(
                    &mut self.archive,
                    credit_id,
                    &archive::encode(&entry)?,
                )?;
            }
            self.retain_fee_claim(&mut manifest, &step)?;
            digest = c.body().predecessor_capsule_digest;
            head = c.body().statement.predecessor;
            if current == 0 {
                if digest != [0; 32] || !head.is_zero() || manifest.indexed.is_some() {
                    return Err(Error::WitnessLost("bootstrap boundary"));
                }
                break;
            }
            current -= 1;
        }
        manifest.indexed = Some(sequence);
        manifest.capsule = marker.head().ok_or(Error::NoHead)?.2;
        let published = self.publish_manifest(old, &manifest)?;
        Ok((published, manifest))
    }
    pub(super) fn indexed_credit(
        &mut self,
        manifest: &Manifest,
        id: &[u8; 32],
    ) -> Result<Option<ConsumedCredit>, Error> {
        manifest
            .credits
            .get(&mut self.archive, id)?
            .map(|bytes| archive::decode(&bytes))
            .transpose()
    }
}
