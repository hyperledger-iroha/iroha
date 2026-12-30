//! Canonical economic records. A single operation can publish each key at most once.

use super::*;

pub(super) fn key(kind: &str, id: Id) -> String {
    format!("producer-finance/{kind}/{}", hex::encode(id))
}

/// Classify the bounded command before losing the decoder's original refusal.
pub(super) fn input<T>(bytes: &[u8]) -> Attempt<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    use iroha_data_model::governance::{
        anonymous_ballot::{AnonymousBallotCodecErrorV1, framing::decode_enc_bounded},
        economics::MAX_OPERATION_BYTES,
    };
    decode_enc_bounded(bytes, "economic record", MAX_OPERATION_BYTES).map_err(|error| match error {
        AnonymousBallotCodecErrorV1::DecodeUnavailable(original) => {
            ExecutionAttemptError::Deferred(original.into())
        }
        _ => ExecutionAttemptError::Rejected(R::InvalidTerms),
    })
}

/// The stored state of a whole facility can exceed the signed command bound.
/// Always use the canonical frame and its payload-derived decode limits.
pub(super) fn load<T>(world: &impl WorldReadOnly, name: &String) -> Attempt<Option<T>>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    world
        .economic_records()
        .get(name)
        .map(|bytes| {
            norito::core::classify_decode_attempt(|| norito::decode_canonical(bytes))
                .map_err(|error| canonical_decode_attempt_error(error, |_| R::Evidence))
        })
        .transpose()
}

/// Unpublished row replacements. Encode every value before touching any balance.
#[derive(Default)]
pub(super) struct Changes(BTreeMap<String, Option<Vec<u8>>>);

impl Changes {
    pub(super) fn put<T: norito::NoritoSerialize>(&mut self, name: String, row: &T) -> Result<()> {
        let bytes = norito::encode_canonical(row).map_err(|_| R::InvalidTerms)?;
        if self.0.contains_key(&name) {
            return Err(R::Duplicate);
        }
        self.0.insert(name, Some(bytes));
        Ok(())
    }

    pub(super) fn release(&mut self, title: Id) -> Result<()> {
        let name = key("title", title);
        if self.0.contains_key(&name) {
            return Err(R::Duplicate);
        }
        self.0.insert(name, None);
        Ok(())
    }

    pub(super) fn publish(self, world: &mut WorldTransaction<'_, '_>) {
        for (name, row) in self.0 {
            if let Some(bytes) = row {
                world.economic_records.insert(name, bytes);
            } else {
                world.economic_records.remove(name);
            }
        }
    }
}

/// Re-read the immutable version cited by the order, even after a handoff.
pub(super) fn retained(
    world: &impl WorldReadOnly,
    id: Id,
    facility: Id,
) -> Attempt<(MandateV1, AuthorizationV1)> {
    let (terms, auth) =
        load::<(MandateV1, AuthorizationV1)>(world, &key("mandate", id))?.ok_or(R::Evidence)?;
    auth.validate(&terms)?;
    if auth.mandate != id
        || terms.facility != facility
        || load::<Id>(world, &key("certificate", auth.certificate))? != Some(id)
    {
        return Err(R::Evidence.into());
    }
    Ok((terms, auth))
}

pub(super) fn current(world: &impl WorldReadOnly, facility: Id) -> Attempt<Option<Book>> {
    let Some(book) = load::<Book>(world, &key("book", facility))? else {
        return Ok(None);
    };
    book.validate()?;
    let (terms, auth) = retained(world, book.terms.id()?, facility)?;
    if terms != book.terms
        || auth.action != book.action
        || book.totals.custody < add(book.totals.administration, book.civic_balance)?
    {
        return Err(R::Evidence.into());
    }
    Ok(Some(book))
}

pub(super) fn advance(
    previous: Option<Book>,
    auth: &AuthorizationV1,
    terms: &MandateV1,
) -> Result<Book> {
    auth.validate(terms)?;
    match previous {
        None if auth.action == EconomicActionV1::Grant => Book::new(terms),
        None => Err(R::Stale),
        Some(mut book) => {
            book.successor(auth, terms)?;
            Ok(book)
        }
    }
}

/// A different signer cannot claim a successful retry of somebody else's action.
pub(super) fn request_id(signer: &AccountId, op: &OperationV1) -> Result<Id> {
    if [op.facility, op.mandate, op.business, op.operation].contains(&[0; 32]) {
        return Err(R::InvalidTerms);
    }
    digest(&(signer.clone(), digest(op)?))
}

pub(super) fn replay(receipt: &FacilityReceiptV1, op: &OperationV1, request: Id) -> Result<()> {
    if receipt.operation != op.operation
        || receipt.request != request
        || receipt.business != op.business
        || receipt.mandate != op.mandate
        || receipt.facility != op.facility
    {
        return Err(R::Conflict);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::block::BlockHeader;
    use iroha_primitives::nonzero;

    fn grant(m: &MandateV1) -> AuthorizationV1 {
        AuthorizationV1 {
            root: m.root,
            facility: m.facility,
            sequence: m.sequence,
            mandate: m.id().unwrap(),
            predecessor: m.predecessor,
            action: EconomicActionV1::Grant,
            certificate: [91; 32],
            activated_at: m.starts,
        }
    }

    fn request(m: &MandateV1) -> OperationV1 {
        OperationV1 {
            facility: m.facility,
            business: m.facility,
            mandate: m.id().unwrap(),
            operation: [92; 32],
            prior: 0,
            action: ActionV1::FundAdministration,
        }
    }

    #[test]
    fn retry_is_bound_to_signer_payload_and_parent() {
        let m = sample_mandate();
        let mut op = request(&m);
        op.action = ActionV1::CreateEconomicAttempt {
            proposal: vec![1, 2],
            attempt_sequence: 1,
        };
        let id = request_id(&m.manager, &op).unwrap();
        let receipt = operations::proposal_receipt(&op, &m, None, id, 10).unwrap();
        assert_eq!(receipt.revision, 0);
        assert_eq!(replay(&receipt, &op, id), Ok(()));
        assert_eq!(
            replay(&receipt, &op, request_id(&m.auditor, &op).unwrap()),
            Err(R::Conflict)
        );
        op.prior = 1;
        assert_eq!(
            replay(&receipt, &op, request_id(&m.manager, &op).unwrap()),
            Err(R::Conflict)
        );
        assert_eq!(
            operations::proposal_receipt(&op, &m, None, id, 10),
            Err(R::Stale)
        );
        op.operation = [0; 32];
        assert_eq!(request_id(&m.manager, &op), Err(R::InvalidTerms));
    }

    #[test]
    fn amendment_binds_the_book_revision_independently_of_the_mandate_sequence() {
        let mut terms = sample_mandate();
        let mut book = Book::new(&terms).unwrap();
        book.revision = 8;
        terms.predecessor = Some(terms.id().unwrap());
        terms.sequence += 1;
        let mut op = request(&terms);
        op.prior = book.terms.sequence;
        let receipt = |op: &OperationV1| {
            operations::proposal_receipt(
                op,
                &terms,
                Some(&book),
                request_id(&terms.manager, op).unwrap(),
                21,
            )
        };
        assert_eq!(receipt(&op), Err(R::Stale));
        op.prior = book.revision;
        assert_eq!(receipt(&op).unwrap().revision, book.revision);
        op.mandate = [42; 32];
        assert_eq!(receipt(&op), Err(R::Stale));
    }

    #[test]
    fn records_bind_the_grant_and_refuse_corrupt_or_reused_keys() {
        let state = State::new(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let mut tx = block.transaction();
        let mut terms = sample_mandate();
        terms.root = *tx.network_id().as_bytes();
        let auth = grant(&terms);
        let b = advance(None, &auth, &terms).unwrap();
        assert_eq!(head(&*tx.world, terms.facility).unwrap(), None);
        let mut changes = Changes::default();
        let name = key("book", terms.facility);
        let cert = key("certificate", auth.certificate);
        changes.put(name.clone(), &b).unwrap();
        assert_eq!(changes.put(name.clone(), &b), Err(R::Duplicate));
        changes
            .put(key("mandate", auth.mandate), &(terms.clone(), auth))
            .unwrap();
        changes.put(cert.clone(), &auth.mandate).unwrap();
        assert!(tx.world.economic_records.get(&name).is_none());
        changes.publish(&mut tx.world);
        assert_eq!(
            head(&*tx.world, terms.facility).unwrap(),
            Some((1, auth.mandate))
        );
        assert_eq!(
            current(&*tx.world, terms.facility).unwrap(),
            Some(b.clone())
        );
        let op = request(&terms);
        let mut writes = Changes::default();
        let funded =
            operations::prepare(&tx, &terms.manager, &op, terms.starts, &mut writes).unwrap();
        assert_eq!(
            funded
                .receipt(&op, request_id(&terms.manager, &op).unwrap(), terms.starts)
                .revision,
            1
        );
        assert_eq!(
            current(&*tx.world, terms.facility).unwrap(),
            Some(b.clone())
        );
        let mut next = terms.clone();
        next.sequence = 2;
        next.predecessor = Some(auth.mandate);
        let amendment = AuthorizationV1 {
            sequence: 2,
            action: EconomicActionV1::Suspend,
            predecessor: next.predecessor,
            mandate: next.id().unwrap(),
            certificate: [93; 32],
            ..auth
        };
        assert_eq!(advance(None, &amendment, &next), Err(R::Stale));
        assert_eq!(
            advance(Some(b), &amendment, &next).unwrap().action,
            EconomicActionV1::Suspend
        );
        tx.world.economic_records.remove(cert);
        assert_eq!(
            current(&*tx.world, terms.facility)
                .map_err(crate::execution_attempt::expect_completed_rejection),
            Err(R::Evidence)
        );
        tx.world.economic_records.insert(name, vec![1, 2, 3]);
        assert_eq!(
            head(&*tx.world, terms.facility)
                .map_err(crate::execution_attempt::expect_completed_rejection),
            Err(R::Evidence)
        );
    }

    #[test]
    fn order_preparation_preserves_the_parent_until_publication_and_rejects_stale_updates() {
        let state = State::new(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let mut tx = block.transaction();
        let mut m = sample_mandate();
        m.root = *tx.network_id().as_bytes();
        let auth = grant(&m);
        let mut book = advance(None, &auth, &m).unwrap();
        book.administrator = Some(m.manager.clone());
        book.totals.administration = m.limits.administration;
        book.totals.custody = m.limits.administration;
        let mut setup = Changes::default();
        setup.put(key("book", m.facility), &book).unwrap();
        setup
            .put(key("certificate", auth.certificate), &auth.mandate)
            .unwrap();
        setup
            .put(key("mandate", auth.mandate), &(m.clone(), auth))
            .unwrap();
        setup.publish(&mut tx.world);
        let c = super::super::tests::order(&m);
        let mut op = OperationV1 {
            business: c.order,
            action: ActionV1::Apply(c.clone()),
            ..request(&m)
        };
        let prepare =
            |tx: &StateTransaction<'_, '_>,
             who: &AccountId,
             op: &OperationV1,
             writes: &mut Changes| { operations::prepare(tx, who, op, 12, writes) };
        assert!(matches!(
            prepare(&tx, &m.manager, &op, &mut Changes::default()),
            Err(ExecutionAttemptError::Rejected(R::Unauthorized))
        ));
        let mut writes = Changes::default();
        let opened = prepare(&tx, &c.producer, &op, &mut writes).unwrap();
        assert!(opened.legs.is_empty());
        assert_eq!(opened.book.live, 1);
        let name = key("order", c.order);
        assert!(load::<Loan>(&*tx.world, &name).unwrap().is_none());
        writes.publish(&mut tx.world);
        let previous = load::<Loan>(&*tx.world, &name).unwrap().unwrap();
        assert_eq!((previous.stage, previous.revision), (StageV1::Quoting, 1));
        assert!(matches!(
            prepare(&tx, &c.producer, &op, &mut Changes::default()),
            Err(ExecutionAttemptError::Rejected(R::Duplicate))
        ));
        op.action = ActionV1::Decline;
        op.operation = [94; 32];
        assert!(matches!(
            prepare(&tx, &c.producer, &op, &mut Changes::default()),
            Err(ExecutionAttemptError::Rejected(R::Stale))
        ));
        op.prior = 1;
        let mut writes = Changes::default();
        let declined = prepare(&tx, &c.producer, &op, &mut writes).unwrap();
        assert!(declined.legs.is_empty());
        assert_eq!(declined.book.live, 0);
        assert_eq!(load::<Loan>(&*tx.world, &name).unwrap(), Some(previous));
        writes.publish(&mut tx.world);
        let closed = load::<Loan>(&*tx.world, &name).unwrap().unwrap();
        assert_eq!((closed.stage, closed.revision), (StageV1::Closed, 2));
        assert_eq!(
            current(&*tx.world, m.facility).unwrap().unwrap().totals,
            book.totals
        );
    }

    #[test]
    fn local_decode_limits_defer_commands_and_state_but_malformed_bytes_are_rejected() {
        use norito::core::{DecodeLimits, with_decode_limits_scope};
        let state = State::new(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let mut tx = block.transaction();
        let name = key("test", [77; 32]);
        let value = vec![23_u8; 128];
        let bytes = frame(&value).unwrap();
        tx.world
            .economic_records
            .insert(name.clone(), bytes.clone());
        let narrow = DecodeLimits::new(4096, 4096, 4096, 1, 64);
        assert!(matches!(
            with_decode_limits_scope(narrow, || input::<Vec<u8>>(&bytes)),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert!(matches!(
            with_decode_limits_scope(narrow, || load::<Vec<u8>>(&*tx.world, &name)),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert_eq!(
            load::<Vec<u8>>(&*tx.world, &name).unwrap(),
            Some(value.clone())
        );
        assert_eq!(input::<Vec<u8>>(&bytes).unwrap(), value);
        assert!(matches!(
            input::<Vec<u8>>(&[1, 2]),
            Err(ExecutionAttemptError::Rejected(R::InvalidTerms))
        ));
    }

    #[test]
    fn no_qualified_mandate_or_selected_service_means_no_cash_or_receipt() {
        let state = State::new(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let mut tx = block.transaction();
        let m = sample_mandate();
        let op = request(&m);
        let before = tx.world.economic_records.iter().count();
        assert!(qualification::qualified_record().is_none());
        let mut without_binding = tx.world.runtime_selection().clone();
        without_binding.bindings.clear();
        assert!(!installed(&without_binding));
        let instruction = ExecuteEconomicOperationV1::new(&op).unwrap();
        assert!(instruction.execute(&m.manager, &mut tx).is_err());
        assert_eq!(tx.world.economic_records.iter().count(), before);
        assert!(
            tx.world
                .economic_records
                .get(&key("receipt", op.operation))
                .is_none()
        );
        let mut changes = Changes::default();
        changes.release([25; 32]).unwrap();
        assert_eq!(changes.release([25; 32]), Err(R::Duplicate));
    }
}
