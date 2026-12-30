//! Durable bounded native verification for the exact original payment and its carrier.

use super::super::finality_custody::{
    BusinessLocator, FinalityLookup, LoadedPendingFinality, PendingBusinessPin, PendingCarrierPin,
    PendingFinalityPrefix,
};
use super::*;
use crate::client::workflow_ledger::{identity_of, signed_hash};
use iroha_data_model::{executor::ValidationFail, sumeragi_finality::SumeragiFinalityCheckpoint};

type Error = NativePaymentObservationError;

struct Walk {
    saved: LoadedPendingFinality,
    cursor: SumeragiFinalityVerifier,
    business: Option<VerifiedPaymentReceipt>,
    carrier: Option<(CommittedOutcome, Option<VerifiedPaymentReceipt>)>,
}

// Both original owners survive cancellation until the native thread, its captured values,
// result and thread-local destructors have completed under the canonical worker lifecycle.
struct WalkCustody {
    _observation: Arc<ObservationCustody>,
    _session: tokio::sync::OwnedMutexGuard<()>,
}

fn import(
    checkpoint: &SumeragiFinalityCheckpoint,
    selected: &SumeragiFinalityVerifier,
) -> Result<(SumeragiFinalityVerifier, VerifiedSumeragiBlock), Error> {
    let (verifier, tip) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        checkpoint,
        &selected.initial_epoch().network_id,
        selected.chain_id(),
        // Every checkpoint of the original Taira network has the genesis of the selected one.
        // Its encoding boundary is what tells one archive from another.
        selected.taira_encoding_boundary(),
    )?;
    if verifier.initial_epoch() != selected.initial_epoch()
        || verifier.instance() != selected.instance()
        || verifier.root_scope() != selected.root_scope()
    {
        return Err(Error::CandidateMismatch);
    }
    Ok((verifier, tip))
}

// A successful payment often pins the very same checkpoint as the prefix,
// carrier and business result. Keep one imported graph within this single
// authenticated record read. Equality includes the full proof wire, genesis,
// committee and retained decisions. Each pin still checks its own effect.
fn pin_tip<'read, 'record>(
    last: &'read mut Option<(&'record SumeragiFinalityCheckpoint, VerifiedSumeragiBlock)>,
    checkpoint: &'record SumeragiFinalityCheckpoint,
    selected: &SumeragiFinalityVerifier,
) -> Result<&'read VerifiedSumeragiBlock, Error> {
    if norito::core::decode_limits_active()
        || last
            .as_ref()
            .is_some_and(|(previous, _)| *previous != checkpoint)
    {
        // Release the previous graph before importing another. An enclosing
        // decoder must observe all original charges, even for equal pins.
        *last = None;
    }
    match last {
        Some((_, block)) => Ok(block),
        None => Ok(&last.insert((checkpoint, import(checkpoint, selected)?.1)).1),
    }
}

#[test]
fn equal_payment_pins_share_one_import_only_outside_enclosing_decoder_limits() {
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
    use norito::core::DecodeBudgetContext;

    const LIMIT: usize = 64 * 1024 * 1024;
    let native = NativeFinalityFixture::new();
    let selected = native.verifier();
    let prefix = native.checkpoint();
    let pin = prefix.clone();
    let mut last = Some((&prefix, import(&prefix, &selected).unwrap().1));
    pin_tip(&mut last, &pin, &selected).unwrap();
    assert!(std::ptr::eq(last.as_ref().unwrap().0, &prefix));

    let run = |budget, reuse| {
        let mut cached = Some((&prefix, import(&prefix, &selected).unwrap().1));
        let limits =
            DecodeBudgetContext::new(norito::DecodeLimits::new(LIMIT, LIMIT, LIMIT, budget, 64));
        let result = limits.with(|| {
            if reuse {
                pin_tip(&mut cached, &pin, &selected).map(|tip| tip.context_id())
            } else {
                import(&pin, &selected).map(|(_, tip)| tip.context_id())
            }
        });
        (
            result.map_err(|error| error.to_string()),
            limits.consumed_allocated_bytes(),
        )
    };
    let (baseline, bytes) = run(LIMIT, false);
    assert!(baseline.is_ok());
    let charge = usize::try_from(bytes).unwrap();
    assert!(charge > 0);
    for budget in [charge, charge - 1] {
        let expected = run(budget, false);
        assert_eq!(expected.0.is_ok(), budget == charge);
        assert_eq!(run(budget, true), expected);
    }
}

#[test]
fn a_lower_target_restarts_an_ordinary_walk_at_its_selected_genesis() {
    use super::super::finality_custody::PendingFinalityRecord;
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;

    let mut native = NativeFinalityFixture::start("payment-walk-restart");
    let selected = native.verifier().into_genesis_verifier();
    let mut proofs = vec![native.genesis_proof().clone()];
    for _ in 2..=5 {
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify(block));
    }
    let mut cursor = selected.clone();
    for proof in &proofs {
        cursor.verify(proof).unwrap();
        cursor.retain_recent_decisions(3);
    }
    let mut walk = Walk {
        saved: LoadedPendingFinality {
            record: PendingFinalityRecord::default(),
            digest: None,
        },
        cursor,
        business: None,
        carrier: None,
    };
    walk.select(5, &selected).unwrap();
    assert_eq!(walk.cursor.authenticated_height(), Some(5));
    assert_eq!(walk.cursor.oldest_authenticated_height(), Some(3));

    // Height 2 left the window. The walk must authenticate the genesis execution again.
    walk.select(2, &selected).unwrap();
    assert_eq!(walk.cursor.authenticated_height(), None);
    assert!(walk.cursor.clone().verify(&proofs[1]).is_err());
    for (height, proof) in (1_u64..).zip(&proofs) {
        walk.cursor.verify(proof).unwrap();
        assert_eq!(walk.cursor.authenticated_height(), Some(height));
    }
}

/// On an ordinary network both kinds of restart are the same, so the test above cannot see a
/// return to the older one. Here the older one leaves a walk without a readable next proof.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_lower_target_restarts_a_taira_walk_at_its_last_archived_block() {
    use super::super::finality_custody::PendingFinalityRecord;
    use iroha_data_model::sumeragi_finality::{
        pq::TAIRA_CHAIN_ID_V1,
        test_fixtures::taira_cut::{LAST_ARCHIVED, TairaCutFixture},
    };

    let tip = LAST_ARCHIVED + 5;
    let fixture = TairaCutFixture::new("payment-taira-walk", tip);
    let boundary = fixture.boundary();
    let (selected, _) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        &fixture.checkpoint(tip),
        &boundary.network,
        TAIRA_CHAIN_ID_V1,
        Some(boundary),
    )
    .unwrap();
    let mut walk = Walk {
        saved: LoadedPendingFinality {
            record: PendingFinalityRecord::default(),
            digest: None,
        },
        cursor: selected.clone(),
        business: None,
        carrier: None,
    };
    walk.select(LAST_ARCHIVED + 1, &selected).unwrap();
    assert_eq!(walk.cursor.authenticated_height(), Some(LAST_ARCHIVED));
    for height in LAST_ARCHIVED + 1..=tip {
        walk.cursor.verify(fixture.proof(height)).unwrap();
    }

    // Nobody can read a block at or below A. The refusal says so and moves no walk.
    for height in [2, LAST_ARCHIVED] {
        let error = walk.select(height, &selected).unwrap_err().to_string();
        assert!(error.contains("before the archive boundary"), "{error}");
        assert_eq!(walk.cursor.authenticated_height(), Some(tip));
    }

    // A saved checkpoint must return to the boundary of the selected verifier. The three values
    // that `import` compares are the same for every boundary of this network.
    import(&fixture.checkpoint(LAST_ARCHIVED + 1), &selected).unwrap();
    let other = TairaCutFixture::new("another payment walk", LAST_ARCHIVED + 1);
    assert_eq!(other.start().initial_epoch(), selected.initial_epoch());
    assert_eq!(other.start().instance(), selected.instance());
    assert!(import(&other.checkpoint(LAST_ARCHIVED + 1), &selected).is_err());
}

fn carrier(
    request: &NativePaymentRequest,
    identity: &TransactionIdentityV1,
    block: &VerifiedSumeragiBlock,
) -> Result<
    (
        CommittedOutcome,
        Option<VerifiedPaymentReceipt>,
        Option<BusinessLocator>,
    ),
    Error,
> {
    let index = block
        .block()
        .network_entrypoints()
        .enumerate()
        .find_map(|(index, entry)| {
            let TransactionEntrypoint::External(transaction) = entry else {
                return None;
            };
            (identity_of(transaction) == *identity).then_some(index)
        })
        .ok_or(Error::CandidateMismatch)?;
    let evidence = evidence(
        block.block(),
        u32::try_from(index).map_err(|_| Error::CandidateMismatch)?,
    )?;
    block.verify_transaction_execution(&request.intent.network_id, &evidence)?;
    let TransactionEntrypoint::External(transaction) = evidence.entrypoint() else {
        return Err(Error::CandidateMismatch);
    };
    request
        .validate_payload(transaction.payload())
        .map_err(|_| Error::CandidateMismatch)?;
    if evidence.result().is_ok() {
        let receipt = VerifiedPaymentReceipt::verify(
            block,
            request.intent.network_id,
            signed_hash(identity),
            &request.intent,
            evidence,
        )?;
        NativePaymentLedger::check_fees(request, &receipt)?;
        Ok((
            CommittedOutcome::Applied {
                block_height: Some(block.height()),
            },
            Some(receipt),
            None,
        ))
    } else {
        use iroha_data_model::{
            block::execution_output::TransactionRejectionRef as R,
            ivm_c10::{TransactionRejectionReasonC10V1 as C, ValidationFailC10V1 as V},
        };
        let replay = match evidence.result().as_ref() {
            Err(R::Baseline(TransactionRejectionReason::Validation(
                ValidationFail::SettlementReplay(replay),
            )))
            | Err(R::C10(C::Validation(V::SettlementReplay(replay))))
                if replay.settlement_id == request.intent.settlement_id =>
            {
                Some(BusinessLocator {
                    height: replay.committed_block_height,
                    block_hash: *Hash::from(replay.committed_block_hash).as_ref(),
                })
            }
            _ => None,
        };
        Ok((
            CommittedOutcome::Rejected {
                detail: "independently authenticated execution rejected this exact signed carrier"
                    .into(),
            },
            None,
            replay,
        ))
    }
}

fn business(
    request: &NativePaymentRequest,
    block: &VerifiedSumeragiBlock,
) -> Result<VerifiedPaymentReceipt, Error> {
    let index = block
        .block()
        .network_entrypoints()
        .enumerate()
        .find_map(|(index, entry)| {
            let TransactionEntrypoint::External(transaction) = entry else {
                return None;
            };
            let iroha_data_model::transaction::Executable::Instructions(instructions) =
                transaction.instructions()
            else {
                return None;
            };
            let [instruction] = instructions.as_ref() else {
                return None;
            };
            let any = instruction.as_any();
            let intent = any.downcast_ref::<SettleAtomic>().or_else(|| {
                match any.downcast_ref::<SettlementInstructionBox>() {
                    Some(SettlementInstructionBox::Atomic(intent)) => Some(intent),
                    _ => None,
                }
            })?;
            let index = u32::try_from(index).ok()?;
            (intent.settlement_id == request.intent.settlement_id
                && block
                    .block()
                    .network_execution_output_at(index)
                    .is_some_and(|(_, output)| output.result().is_ok()))
            .then_some(index)
        })
        .ok_or(Error::CandidateMismatch)?;
    let receipt = VerifiedPaymentReceipt::verify_recovered(
        block,
        request.intent.network_id,
        &request.intent,
        evidence(block.block(), index)?,
    )?;
    NativePaymentLedger::check_fees(request, &receipt)?;
    Ok(receipt)
}

impl Walk {
    fn load(
        custody: &BoundNativePaymentFinality,
        selected: &SumeragiFinalityVerifier,
        request: &NativePaymentRequest,
    ) -> Result<Box<Self>, Error> {
        let saved = custody.load()?;
        let (cursor, mut last) = match &saved.record.prefix {
            Some(prefix) => {
                let (cursor, tip) = import(&prefix.checkpoint, selected)?;
                (cursor, Some((&prefix.checkpoint, tip)))
            }
            None => (selected.clone(), None),
        };
        // Authenticate every saved slot before using any answer. Even a valid successful
        // payment cannot hide a corrupt or substituted current-carrier checkpoint.
        let checked_carrier = saved
            .record
            .carrier
            .as_ref()
            .map(|pin| {
                let block = pin_tip(&mut last, &pin.checkpoint, selected)?;
                let (outcome, receipt, replay) = carrier(request, &pin.identity, block)?;
                if replay != pin.replay {
                    return Err(Error::CandidateMismatch);
                }
                Ok::<_, Error>((outcome, receipt))
            })
            .transpose()?;
        let checked_business = saved
            .record
            .business
            .as_ref()
            .map(|pin| {
                let block = pin_tip(&mut last, &pin.checkpoint, selected)?;
                let receipt = business(request, block)?;
                let TransactionEntrypoint::External(transaction) = receipt.evidence().entrypoint()
                else {
                    return Err(Error::CandidateMismatch);
                };
                if identity_of(transaction) != pin.identity {
                    return Err(Error::CandidateMismatch);
                }
                Ok::<_, Error>(receipt)
            })
            .transpose()?;
        Ok(Box::new(Self {
            saved,
            cursor,
            business: checked_business,
            carrier: checked_carrier,
        }))
    }

    fn select(&mut self, height: u64, warm: &SumeragiFinalityVerifier) -> Result<(), Error> {
        if height < 2 {
            return Err(Error::CandidateMismatch);
        }
        warm.check_readable_height(height)?;
        if self
            .cursor
            .authenticated_height()
            .is_some_and(|tip| tip > height)
        {
            self.cursor = self.cursor.clone().into_start_verifier();
        }
        // A corrected untrusted locator only resets this pending walk. Shared warm progress
        // is never rewound; a later authenticated warm tip is usable only below the target.
        if warm.authenticated_height().is_some_and(|tip| {
            tip <= height && tip > self.cursor.authenticated_height().unwrap_or(0)
        }) {
            self.cursor = warm.clone();
        }
        for checkpoint in self
            .saved
            .record
            .carrier
            .iter()
            .map(|pin| &pin.checkpoint)
            .chain(self.saved.record.business.iter().map(|pin| &pin.checkpoint))
        {
            if checkpoint.height() <= height
                && checkpoint.height() > self.cursor.authenticated_height().unwrap_or(0)
            {
                self.cursor = import(checkpoint, warm)?.0;
            }
        }
        Ok(())
    }

    fn pin(
        &mut self,
        request: &NativePaymentRequest,
        lookup: &FinalityLookup,
        checkpoint: &SumeragiFinalityCheckpoint,
        block: &VerifiedSumeragiBlock,
    ) -> Result<Answer, Error> {
        let receipt = match lookup {
            FinalityLookup::Business(locator) => {
                if Hash::from(block.header().hash()).as_ref() != &locator.block_hash {
                    return Err(Error::CandidateMismatch);
                }
                business(request, block)?
            }
            FinalityLookup::Carrier { identity, .. } => {
                let (outcome, receipt, replay) = carrier(request, identity, block)?;
                self.saved.record.carrier = Some(PendingCarrierPin {
                    identity: *identity,
                    checkpoint: checkpoint.clone(),
                    replay,
                });
                if let Some(receipt) = &receipt {
                    self.pin_business(receipt, checkpoint)?;
                }
                return Ok(Answer::Carrier(outcome, receipt));
            }
        };
        self.pin_business(&receipt, checkpoint)?;
        Ok(Answer::Business(receipt))
    }

    fn pin_business(
        &mut self,
        receipt: &VerifiedPaymentReceipt,
        checkpoint: &SumeragiFinalityCheckpoint,
    ) -> Result<(), Error> {
        if self.saved.record.business.is_none() {
            let TransactionEntrypoint::External(transaction) = receipt.evidence().entrypoint()
            else {
                return Err(Error::CandidateMismatch);
            };
            self.saved.record.business = Some(PendingBusinessPin {
                identity: identity_of(transaction),
                checkpoint: checkpoint.clone(),
            });
        }
        Ok(())
    }
}

enum Selection {
    Business(Option<BusinessLocator>),
    Carrier(TransactionIdentityV1),
}
enum Answer {
    Business(VerifiedPaymentReceipt),
    Carrier(CommittedOutcome, Option<VerifiedPaymentReceipt>),
}

impl NativePaymentLedger {
    pub(super) async fn finality_business(
        &self,
        marker: Option<&NativePaymentCompletionV1>,
    ) -> Result<Option<VerifiedPaymentReceipt>, Error> {
        let selected = Selection::Business(marker.map(|marker| BusinessLocator {
            height: marker.block_height,
            block_hash: marker.block_hash,
        }));
        match self.resolve(selected).await? {
            Some(Answer::Business(receipt)) => Ok(Some(receipt)),
            None => Ok(None),
            _ => Err(Error::CandidateMismatch),
        }
    }

    pub(super) async fn finality_carrier(
        &self,
        identity: TransactionIdentityV1,
    ) -> Result<(CommittedOutcome, Option<VerifiedPaymentReceipt>), Error> {
        match self.resolve(Selection::Carrier(identity)).await? {
            Some(Answer::Carrier(outcome, receipt)) => Ok((outcome, receipt)),
            _ => Err(Error::CandidateMismatch),
        }
    }

    async fn resolve(&self, selection: Selection) -> Result<Option<Answer>, Error> {
        let observation = lock(&self.observation)?
            .upgrade()
            .ok_or(Error::Synchronization)?;
        let mut custody = WalkCustody {
            _observation: observation,
            _session: self.session.owner.catch_up.clone().lock_owned().await,
        };
        let finality = self.finality.clone();
        let session = self.session.clone();
        let request = self.request.clone();
        let permit = self
            .worker
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Capacity)?;
        let (loaded, returned) =
            super::super::super::run_native_worker(permit, custody, move || {
                Walk::load(&finality, &*session.verifier()?, &request)
            })
            .await?;
        custody = returned;
        let mut walk = loaded?;
        let lookup = match selection {
            Selection::Business(marker) => {
                if let Some(receipt) = walk.business.take() {
                    return Ok(Some(Answer::Business(receipt)));
                }
                let replay = walk
                    .saved
                    .record
                    .carrier
                    .as_ref()
                    .and_then(|pin| pin.replay);
                let locator = if let Some(locator) = marker.or(replay) {
                    Some(locator)
                } else {
                    self.source
                        .settlement(&self.request.intent.settlement_id)
                        .await?
                        .map(|locator| BusinessLocator {
                            height: locator.height,
                            block_hash: *Hash::from(locator.block_hash).as_ref(),
                        })
                };
                let Some(locator) = locator else {
                    return Ok(None);
                };
                FinalityLookup::Business(locator)
            }
            Selection::Carrier(identity) => {
                if walk
                    .saved
                    .record
                    .carrier
                    .as_ref()
                    .is_some_and(|pin| pin.identity == identity)
                    && let Some((outcome, receipt)) = walk.carrier.take()
                {
                    return Ok(Some(Answer::Carrier(outcome, receipt)));
                }
                match self.source.carrier(signed_hash(&identity)).await? {
                    CarrierLocation::Absent => {
                        return Ok(Some(Answer::Carrier(CommittedOutcome::ExactAbsence, None)));
                    }
                    CarrierLocation::Observed(None) => {
                        return Ok(Some(Answer::Carrier(
                            CommittedOutcome::ObservedNotFinal,
                            None,
                        )));
                    }
                    CarrierLocation::Observed(Some(height)) => {
                        FinalityLookup::Carrier { identity, height }
                    }
                }
            }
        };
        let target = lookup.height();
        let session = self.session.clone();
        let permit = self
            .worker
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Capacity)?;
        let (selected, returned) =
            super::super::super::run_native_worker(permit, custody, move || {
                walk.select(target, &*session.verifier()?)?;
                Ok::<_, Error>(walk)
            })
            .await?;
        custody = returned;
        walk = selected?;
        loop {
            let next = walk
                .cursor
                .authenticated_height()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(Error::CandidateMismatch)?
                .min(target);
            let response = self.read_proof(next).await?;
            let request = self.request.clone();
            let session = self.session.clone();
            let finality = self.finality.clone();
            let lookup = lookup.clone();
            let permit = self
                .worker
                .clone()
                .try_acquire_owned()
                .map_err(|_| Error::Capacity)?;
            let (advanced, returned) =
                super::super::super::run_native_worker(permit, custody, move || {
                    // This walk is private to the worker. Any refusal drops it,
                    // including its cursor, without changing the shared session.
                    let (mut candidate, checkpoint, block) = response.advance(next, walk.cursor)?;
                    candidate.retain_recent_decisions(session.owner.retained_decisions);
                    walk.cursor = candidate;
                    let answer =
                        (next == target).then(|| walk.pin(&request, &lookup, &checkpoint, &block));
                    walk.saved.record.prefix = Some(PendingFinalityPrefix { lookup, checkpoint });
                    let digest = finality
                        .compare_and_publish(walk.saved.digest.as_ref(), &walk.saved.record)?;
                    // Only a successful durable publication may advance the warm cache.
                    let mut warm = session.verifier()?;
                    if walk.cursor.authenticated_height() > warm.authenticated_height() {
                        *warm = walk.cursor.clone();
                    }
                    walk.saved.digest = Some(digest);
                    Ok::<_, Error>((walk, answer))
                })
                .await?;
            custody = returned;
            let (advanced, answer) = advanced?;
            walk = advanced;
            if let Some(answer) = answer {
                return answer.map(Some);
            }
        }
    }
}
