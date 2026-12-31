//! Offline preparation of an exact SORA Parliament economic attempt.

use super::*;
use iroha_data_model::governance::{
    anonymous_ballot::checked_anonymous_governance_attempt_id_v1,
    economics::{
        ActionV1, FundingV1, OperationV1,
        authority::{EconomicProposalV1, EconomicStageV1},
        frame,
    },
    types::{ProposalContentId, ProposalKind},
};

impl AccountClient {
    /// Prepare an unsigned instruction for a reviewed economic motion and vote stage.
    /// Pin the exact `ProposalKind::EconomicMandate` content ID and choose a zero-based
    /// attempt sequence explicitly. Retrying the same content changes its attempt ID.
    /// Supply the exact incumbent mandate from the observed facility for a successor,
    /// or `None` and an absent head for an initial grant.
    ///
    /// This offline draft has no authority. Core checks the live head, the size of the
    /// voter roll, everyone's signed acceptance of their office, prior vote receipts,
    /// retry budget, selected rules and currency registry. See
    /// [`Self::prepare_office_acceptance`]. Preparing the instruction neither signs nor
    /// submits a transaction.
    ///
    /// # Errors
    /// Refuses foreign networks or proposers, changed content, invalid terms or
    /// exclusions, stale predecessors, elapsed enrollment and oversized frames.
    pub fn prepare_economic_attempt(
        &self,
        view: &FacilityReadV1,
        predecessor: Option<&MandateV1>,
        proposal: &EconomicProposalV1,
        reviewed: ProposalContentId,
        attempt_sequence: u32,
    ) -> Result<ExecuteEconomicOperationV1> {
        eyre::ensure!(
            &proposal.motion.proposer == self.authority(),
            "economic attempt requires its proposer"
        );
        let (terms, prior) = self.review_motion(view, predecessor, proposal)?;
        let bytes = frame(proposal).map_err(|e| eyre!("invalid economic proposal frame: {e:?}"))?;
        let kind = ProposalKind::EconomicMandate(Box::new(proposal.clone()));
        let content = ProposalContentId::derive_checked_v1(&kind)
            .map_err(|_| eyre!("cannot derive economic content ID"))?;
        eyre::ensure!(
            content == reviewed,
            "reviewed economic proposal has changed"
        );
        let attempt = checked_anonymous_governance_attempt_id_v1(content, attempt_sequence)
            .map_err(|_| eyre!("cannot derive economic attempt ID"))?;
        ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: view.facility,
            mandate: terms
                .id()
                .map_err(|e| eyre!("invalid economic mandate: {e:?}"))?,
            business: view.facility,
            operation: attempt.into_bytes(),
            prior,
            action: ActionV1::CreateEconomicAttempt {
                proposal: bytes,
                attempt_sequence,
            },
        })
        .map_err(|e| eyre!("invalid economic operation: {e:?}"))
    }

    /// Prepare an unsigned acceptance of the office that a motion gives this account.
    /// Everyone a motion names for a new office signs one before the motion can open,
    /// because the office takes them off the voter roll. `reviewed` pins
    /// [`EconomicMotionV1::digest`](iroha_data_model::governance::economics::authority::EconomicMotionV1::digest).
    /// The acceptance covers all three votes on that exact text in that round, and nothing
    /// else. It cannot be withdrawn. Supply the exact incumbent mandate for a successor.
    /// After the motion opens, its signed nominee cannot delete or replace that
    /// account ID until 90 days after the last opening or the vote ends, whichever is later.
    ///
    /// # Errors
    /// Refuses a motion that gives this account no new office, a changed text, and
    /// everything [`Self::prepare_economic_attempt`] refuses about the motion itself.
    pub fn prepare_office_acceptance(
        &self,
        view: &FacilityReadV1,
        predecessor: Option<&MandateV1>,
        proposal: &EconomicProposalV1,
        reviewed: Id,
    ) -> Result<ExecuteEconomicOperationV1> {
        eyre::ensure!(
            matches!(
                proposal.stage,
                EconomicStageV1::Ordinary | EconomicStageV1::FirstAssembly
            ),
            "an office is accepted before the first vote on the motion"
        );
        let named = self.economic_office_acceptances(view, predecessor, proposal)?;
        let (terms, _) = self.review_motion(view, predecessor, proposal)?;
        let motion = &proposal.motion;
        eyre::ensure!(
            named.binary_search(self.authority()).is_ok(),
            "this motion gives this account no office that it must accept"
        );
        let id = motion
            .digest()
            .map_err(|_| eyre!("cannot derive economic motion ID"))?;
        eyre::ensure!(id == reviewed, "reviewed economic motion has changed");
        ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: view.facility,
            mandate: terms
                .id()
                .map_err(|e| eyre!("invalid economic mandate: {e:?}"))?,
            business: view.facility,
            operation: id,
            prior: 0,
            action: ActionV1::AcceptOffice {
                motion: frame(motion).map_err(|e| eyre!("invalid economic motion frame: {e:?}"))?,
            },
        })
        .map_err(|e| eyre!("invalid economic operation: {e:?}"))
    }

    /// Everyone who must sign an acceptance before the motion can open. An officer who
    /// keeps the same office under a mandate in force does not, and neither does the proposer.
    ///
    /// # Errors
    /// Refuses everything [`Self::prepare_economic_attempt`] refuses about the motion itself.
    pub fn economic_office_acceptances(
        &self,
        view: &FacilityReadV1,
        predecessor: Option<&MandateV1>,
        proposal: &EconomicProposalV1,
    ) -> Result<Vec<AccountId>> {
        let (terms, _) = self.review_motion(view, predecessor, proposal)?;
        let ended = view
            .head
            .as_ref()
            .is_some_and(|head| head.action == EconomicActionV1::Terminate);
        EconomicProposalV1::required_acceptances(
            &proposal.motion.proposer,
            &terms,
            predecessor.filter(|_| !ended),
        )
        .map_err(|e| eyre!("invalid economic offices: {e:?}"))
    }

    /// Check a motion against the observed facility and its incumbent mandate. Returns its
    /// terms and the mandate sequence they follow.
    fn review_motion(
        &self,
        view: &FacilityReadV1,
        predecessor: Option<&MandateV1>,
        proposal: &EconomicProposalV1,
    ) -> Result<(MandateV1, u64)> {
        let motion = &proposal.motion;
        eyre::ensure!(
            view.network == *self.network_id()
                && &view.account == self.authority()
                && &motion.root == self.network_id().as_bytes()
                && motion.facility == view.facility,
            "foreign economic proposal or viewer"
        );
        let terms = proposal
            .checked_mandate()
            .map_err(|_| eyre!("invalid economic proposal"))?;
        eyre::ensure!(
            terms.funding == FundingV1::Subscribed
                || (terms.funding == FundingV1::Productive && terms.currency.scale == 9),
            "unsupported economic loan terms"
        );
        let next = view
            .height
            .checked_add(1)
            .ok_or_else(|| eyre!("invalid economic observation height"))?;
        // Even the earliest inclusion must leave the motion capable of
        // taking effect. Emergency stops remain available after review.
        eyre::ensure!(
            matches!(
                motion.action,
                EconomicActionV1::Suspend | EconomicActionV1::Terminate
            ) || next <= terms.review,
            "economic review deadline has elapsed"
        );
        motion
            .action
            .check_enrollment(&terms, next)
            .map_err(|e| eyre!("invalid economic enrollment: {e:?}"))?;
        let exclusions =
            EconomicProposalV1::required_recusals(&motion.proposer, &terms, predecessor)
                .map_err(|e| eyre!("invalid economic predecessor or recusals: {e:?}"))?;
        eyre::ensure!(exclusions == motion.recusals, "incorrect economic recusals");
        let prior = match (view.head.as_ref(), predecessor) {
            (None, None) if view.claimable == 0 => 0,
            (Some(head), Some(old)) => {
                let projected = FacilityReadV1::project(
                    view.network,
                    view.height,
                    view.facility,
                    view.account.clone(),
                    Some((
                        old.clone(),
                        head.action,
                        head.totals,
                        head.revision,
                        head.exposure,
                    )),
                )
                .map_err(|e| eyre!("invalid economic head: {e:?}"))?;
                eyre::ensure!(
                    projected.head == view.head && old.root == terms.root,
                    "stale or inconsistent economic head"
                );
                check_successor(old, head.action, &terms, motion.action)?;
                // Servicing changes the book revision independently of the mandate.
                head.sequence
            }
            _ => eyre::bail!("economic predecessor does not match observed facility"),
        };
        eyre::ensure!(
            prior.checked_add(1) == Some(terms.sequence),
            "wrong economic mandate sequence"
        );
        Ok((terms, prior))
    }
}

// The immutable transition constraints of Core's Book::successor can be checked
// against the two documents. Live obligations and capacity remain Core checks.
fn check_successor(
    old: &MandateV1,
    previous: EconomicActionV1,
    terms: &MandateV1,
    action: EconomicActionV1,
) -> Result<()> {
    use EconomicActionV1::{Amend, Grant, Resume, Suspend, Terminate, Transfer};
    let allowed = match action {
        Grant => false,
        Transfer => previous == Terminate,
        Resume => previous == Suspend,
        Suspend | Amend => !matches!(previous, Suspend | Terminate),
        Terminate => previous != Terminate,
    };
    eyre::ensure!(allowed, "invalid economic succession");
    if matches!(action, Suspend | Resume | Terminate) {
        let mut fixed = old.clone();
        fixed.sequence = terms.sequence;
        fixed.predecessor = terms.predecessor;
        eyre::ensure!(&fixed == terms, "economic action changes fixed terms");
    } else {
        eyre::ensure!(
            (terms.manager != old.manager) == (action == Transfer)
                && terms.currency == old.currency
                && terms.starts == old.starts
                && terms.funding == old.funding
                && terms.limits.period == old.limits.period
                && terms.civic_policy == old.civic_policy
                && terms.limits.administration == old.limits.administration
                && terms.limits.replenishment >= old.limits.replenishment,
            "economic successor changes protected terms"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{super::tests::civic_facility, *};
    use crate::client::evidence_http_tests::{base_url, client_with_base_url};
    use iroha_data_model::governance::{
        anonymous_ballot::anonymous_governance_attempt_id_v1,
        economics::{
            authority::{ConstitutionalTermsV1, EconomicFindingsV1, EconomicMotionV1},
            civic::CivicPolicyV1,
        },
    };

    fn funded() -> (AccountClient, MandateV1, FacilityReadV1) {
        let account = client_with_base_url(base_url()).account_client().unwrap();
        let mut m: MandateV1 = read_frame(include_bytes!(
            "../../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        m.root = *account.network_id().as_bytes();
        let view = FacilityReadV1::project(
            *account.network_id(),
            12,
            m.facility,
            account.authority().clone(),
            None,
        )
        .unwrap();
        (account, m, view)
    }

    fn proposal(
        account: &AccountClient,
        m: &MandateV1,
        prior: Option<&MandateV1>,
    ) -> EconomicProposalV1 {
        let (stage, action) = if prior.is_none() {
            (EconomicStageV1::FirstAssembly, EconomicActionV1::Grant)
        } else {
            (EconomicStageV1::Ordinary, EconomicActionV1::Suspend)
        };
        draft(account.authority(), m, prior, stage, action)
    }

    fn draft(
        proposer: &AccountId,
        m: &MandateV1,
        prior: Option<&MandateV1>,
        stage: EconomicStageV1,
        action: EconomicActionV1,
    ) -> EconomicProposalV1 {
        EconomicProposalV1 {
            stage,
            motion: EconomicMotionV1 {
                proposer: proposer.clone(),
                root: m.root,
                facility: m.facility,
                action,
                mandate: frame(m).unwrap(),
                recusals: EconomicProposalV1::required_recusals(proposer, m, prior).unwrap(),
                findings: EconomicFindingsV1 {
                    rules: [1; 32],
                    agenda: [2; 32],
                    interests: [3; 32],
                    review: [4; 32],
                    coordination: [5; 32],
                    coverage_and_loss: [6; 32],
                    custody_and_markets: [7; 32],
                    conflicts_and_appeals: [8; 32],
                },
                constitution: action.constitutional().then_some(ConstitutionalTermsV1 {
                    disposition: [9; 32],
                    funded_alternative: [10; 32],
                    challenges: [11; 32],
                    electorate_review: [12; 32],
                    round: 0,
                    interval_ms: 100,
                    notice_ms: 20,
                }),
                required_upgrade: None,
            },
        }
    }

    fn content(p: &EconomicProposalV1) -> ProposalContentId {
        ProposalContentId::derive_v1(&ProposalKind::EconomicMandate(Box::new(p.clone())))
    }

    #[test]
    fn economic_attempt_review_cutoff_preserves_suspension_and_termination() {
        let (account, prior, mut view) = funded();
        let grant = proposal(&account, &prior, None);
        let prepare = |observed: &FacilityReadV1, incumbent, motion: &EconomicProposalV1| {
            account.prepare_economic_attempt(observed, incumbent, motion, content(motion), 0)
        };
        view.height = prior.review - 1;
        assert!(prepare(&view, None, &grant).is_ok());
        view.height = prior.review;
        assert!(prepare(&view, None, &grant).is_err());
        let mut next = prior.clone();
        next.predecessor = Some(prior.id().unwrap());
        next.sequence += 1;
        for (previous, action, legal) in [
            (EconomicActionV1::Grant, EconomicActionV1::Suspend, true),
            (EconomicActionV1::Grant, EconomicActionV1::Terminate, true),
            (EconomicActionV1::Suspend, EconomicActionV1::Resume, false),
            (EconomicActionV1::Grant, EconomicActionV1::Amend, false),
        ] {
            let observed = FacilityReadV1::project(
                view.network,
                prior.review,
                prior.facility,
                account.authority().clone(),
                Some((
                    prior.clone(),
                    previous,
                    Default::default(),
                    7,
                    Default::default(),
                )),
            )
            .unwrap();
            let mut motion = proposal(&account, &next, Some(&prior));
            motion.motion.action = action;
            if action.constitutional() {
                motion.stage = EconomicStageV1::FirstAssembly;
                motion.motion.constitution = grant.motion.constitution;
            }
            assert_eq!(
                prepare(&observed, Some(&prior), &motion).is_ok(),
                legal,
                "{action:?}"
            );
        }
    }

    #[test]
    fn economic_attempt_retries_share_content_and_name_exact_anonymous_subjects() {
        let (account, terms, view) = funded();
        let p = proposal(&account, &terms, None);
        let reviewed = content(&p);
        let [initial, retry] = [0, 1].map(|sequence| {
            let instruction = account
                .prepare_economic_attempt(&view, None, &p, reviewed, sequence)
                .unwrap();
            let expected = OperationV1 {
                facility: view.facility,
                mandate: terms.id().unwrap(),
                business: view.facility,
                operation: anonymous_governance_attempt_id_v1(reviewed, sequence).into_bytes(),
                prior: 0,
                action: ActionV1::CreateEconomicAttempt {
                    proposal: frame(&p).unwrap(),
                    attempt_sequence: sequence,
                },
            };
            assert_eq!(instruction.payload, frame(&expected).unwrap());
            assert_ne!(&expected.operation, reviewed.as_bytes());
            assert_eq!(instruction.operation(), Ok(expected.clone()));
            expected.operation
        });
        assert_ne!(initial, retry);
    }

    /// The first vote on `action`, proposed by the publisher of `m`.
    fn nomination(
        m: &MandateV1,
        prior: Option<&MandateV1>,
        action: EconomicActionV1,
    ) -> EconomicProposalV1 {
        draft(
            &m.publisher,
            m,
            prior,
            EconomicStageV1::FirstAssembly,
            action,
        )
    }

    #[test]
    fn office_acceptance_binds_the_exact_motion_round_view_and_recusals() {
        let (account, ..) = funded();
        let mut m = civic_facility(account.network_id());
        let view = FacilityReadV1::project(
            *account.network_id(),
            12,
            m.facility,
            account.authority().clone(),
            None,
        )
        .unwrap();
        let grant = |m: &MandateV1| nomination(m, None, EconomicActionV1::Grant);
        let accept = |view: &FacilityReadV1, p: &EconomicProposalV1, pin| {
            account.prepare_office_acceptance(view, None, p, pin)
        };
        let own = |view: &FacilityReadV1, p: &EconomicProposalV1| {
            accept(view, p, p.motion.digest().unwrap())
        };
        // Whoever holds no office in the motion has nothing to accept.
        let refused = own(&view, &grant(&m)).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("no office that it must accept")
        );
        let mut policy: CivicPolicyV1 = read_frame(m.civic_policy.as_ref().unwrap()).unwrap();
        policy.reviewers[0].account = account.authority().clone();
        policy
            .reviewers
            .sort_unstable_by(|a, b| a.account.cmp(&b.account));
        m.civic_policy = Some(frame(&policy).unwrap());
        let p = grant(&m);
        let pin = p.motion.digest().unwrap();
        assert_eq!(
            own(&view, &p).unwrap().operation(),
            Ok(OperationV1 {
                facility: m.facility,
                business: m.facility,
                mandate: m.id().unwrap(),
                operation: pin,
                prior: 0,
                action: ActionV1::AcceptOffice {
                    motion: frame(&p.motion).unwrap(),
                },
            })
        );
        let named = account
            .economic_office_acceptances(&view, None, &p)
            .unwrap();
        assert!(named.binary_search(account.authority()).is_ok());
        assert!(named.binary_search(&p.motion.proposer).is_err());

        let mut round = p.clone();
        round.motion.constitution.as_mut().unwrap().round += 1;
        assert!(accept(&view, &round, pin).is_err());
        assert_ne!(
            own(&view, &round).unwrap().operation().unwrap().operation,
            pin
        );
        let changes: [&dyn Fn(&mut EconomicProposalV1); 5] = [
            &|p| p.motion.findings.review = [66; 32],
            &|p| p.motion.proposer = account.authority().clone(),
            &|p| p.motion.recusals.retain(|a| a != &policy.agenda.account),
            &|p| {
                p.motion
                    .recusals
                    .push(client_with_base_url(base_url()).account);
                p.motion.recusals.sort_unstable();
            },
            // The acceptance comes before the first vote and covers all three.
            &|p| {
                p.stage = EconomicStageV1::SecondAssembly(anonymous_governance_attempt_id_v1(
                    content(p),
                    0,
                ));
            },
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut changed = p.clone();
            change(&mut changed);
            assert!(accept(&view, &changed, pin).is_err(), "{i}");
            assert_eq!(own(&view, &changed).is_err(), i != 0, "{i}");
        }
        let views: [&dyn Fn(&mut FacilityReadV1); 5] = [
            &|view| view.account = m.auditor.clone(),
            &|view| {
                view.network = iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                        b"another network",
                    )),
                );
            },
            &|view| view.facility = [42; 32],
            &|view| view.height = m.review,
            // A facility that does not exist owes nobody anything.
            &|view| view.claimable = 1,
        ];
        for (i, change) in views.into_iter().enumerate() {
            let mut changed = view.clone();
            change(&mut changed);
            assert!(accept(&changed, &p, pin).is_err(), "{i}");
        }
    }

    #[test]
    fn office_acceptance_distinguishes_continuity_reassignment_and_a_terminated_mandate() {
        use EconomicActionV1::{Amend, Grant, Terminate, Transfer};
        let (account, ..) = funded();
        let mut old = civic_facility(account.network_id());
        old.auditor = account.authority().clone();
        let head = |prior: &MandateV1, action| {
            FacilityReadV1::project(
                *account.network_id(),
                12,
                prior.facility,
                account.authority().clone(),
                Some((
                    prior.clone(),
                    action,
                    Default::default(),
                    17,
                    Default::default(),
                )),
            )
            .unwrap()
        };
        let accept = |view: &FacilityReadV1, prior: Option<&MandateV1>, p: &EconomicProposalV1| {
            account.prepare_office_acceptance(view, prior, p, p.motion.digest().unwrap())
        };
        let view = head(&old, Grant);
        let mut next = old.clone();
        next.sequence += 1;
        next.predecessor = Some(old.id().unwrap());
        // An officer who keeps the office signs nothing, and cannot stop a change that way.
        let kept = nomination(&next, Some(&old), Amend);
        let refused = accept(&view, Some(&old), &kept).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("no office that it must accept")
        );
        assert!(
            account
                .economic_office_acceptances(&view, Some(&old), &kept)
                .unwrap()
                .is_empty()
        );
        // An officer who gets another office signs for it.
        std::mem::swap(&mut next.auditor, &mut next.appeal);
        let reassigned = nomination(&next, Some(&old), Amend);
        assert!(accept(&view, Some(&old), &reassigned).is_ok());
        assert!(accept(&view, None, &reassigned).is_err());
        let mut stale = view;
        stale.head.as_mut().unwrap().mandate = [99; 32];
        assert!(accept(&stale, Some(&old), &reassigned).is_err());

        // A termination ends every office, so a transfer needs everyone's signature again.
        let mut ended = old.clone();
        ended.sequence += 1;
        ended.predecessor = Some(old.id().unwrap());
        let terminated = head(&ended, Terminate);
        let mut successor = ended.clone();
        successor.manager = client_with_base_url(base_url()).account;
        successor.predecessor = Some(ended.id().unwrap());
        successor.sequence += 1;
        let mut transfer = nomination(&successor, Some(&ended), Transfer);
        let op = accept(&terminated, Some(&ended), &transfer)
            .unwrap()
            .operation()
            .unwrap();
        assert_eq!((op.prior, op.mandate), (0, successor.id().unwrap()));
        // The former manager stays excluded.
        transfer.motion.recusals.retain(|a| a != &ended.manager);
        assert!(accept(&terminated, Some(&ended), &transfer).is_err());
    }

    #[test]
    fn economic_attempt_refuses_changed_evidence_stage_signer_and_domain() {
        let (account, terms, view) = funded();
        let p = proposal(&account, &terms, None);
        let pin = content(&p);
        let draft = |account: &AccountClient, view: &FacilityReadV1, p: &EconomicProposalV1| {
            account.prepare_economic_attempt(view, None, p, pin, 0)
        };
        assert!(draft(&funded().0, &view, &p).is_err());
        let mut wrong_reader = view.clone();
        wrong_reader.account = terms.manager.clone();
        assert_ne!(&wrong_reader.account, account.authority());
        assert!(draft(&account, &wrong_reader, &p).is_err());
        let mut foreign = view.clone();
        foreign.network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                b"another network",
            )),
        );
        assert!(draft(&account, &foreign, &p).is_err());
        let mut wrong_facility = view.clone();
        wrong_facility.facility = [15; 32];
        assert!(draft(&account, &wrong_facility, &p).is_err());
        let mut changed = p.clone();
        changed.motion.findings.review = [16; 32];
        assert!(changed.checked_mandate().is_ok());
        assert!(draft(&account, &view, &changed).is_err());
        changed = p.clone();
        changed.stage = EconomicStageV1::SecondAssembly(anonymous_governance_attempt_id_v1(pin, 0));
        assert!(changed.checked_mandate().is_ok());
        assert!(draft(&account, &view, &changed).is_err());
        let mut extra = p.clone();
        extra
            .motion
            .recusals
            .push(client_with_base_url(base_url()).account);
        extra.motion.recusals.sort_unstable();
        assert!(extra.checked_mandate().is_ok());
        assert!(
            account
                .prepare_economic_attempt(&view, None, &extra, content(&extra), 0)
                .is_err()
        );
        let mut oversized = p;
        oversized.motion.mandate.resize(MAX_OPERATION_BYTES + 1, 0);
        assert!(
            account
                .prepare_economic_attempt(&view, None, &oversized, content(&oversized), 0)
                .is_err()
        );
    }

    #[test]
    fn economic_attempt_pins_predecessor_sequence_independently_of_book_revision() {
        let (account, prior, empty) = funded();
        let mut view = FacilityReadV1::project(
            empty.network,
            empty.height,
            empty.facility,
            account.authority().clone(),
            Some((
                prior.clone(),
                EconomicActionV1::Grant,
                Default::default(),
                7,
                Default::default(),
            )),
        )
        .unwrap();
        let mut next = prior.clone();
        next.predecessor = Some(prior.id().unwrap());
        next.sequence += 1;
        let p = proposal(&account, &next, Some(&prior));
        let draft =
            |view: &FacilityReadV1, previous: Option<&MandateV1>, p: &EconomicProposalV1| {
                account.prepare_economic_attempt(view, previous, p, content(p), 0)
            };
        let op = draft(&view, Some(&prior), &p).unwrap().operation().unwrap();
        assert_eq!(op.prior, 1);
        assert_eq!(op.mandate, next.id().unwrap());
        assert!(draft(&view, None, &p).is_err());
        assert!(draft(&empty, Some(&prior), &p).is_err());
        assert!(draft(&view, None, &proposal(&account, &prior, None)).is_err());
        let mut changed = next.clone();
        changed.sequence += 1;
        assert!(
            draft(
                &view,
                Some(&prior),
                &proposal(&account, &changed, Some(&prior))
            )
            .is_err()
        );
        changed = next;
        changed.limits.fee += 1;
        assert!(
            draft(
                &view,
                Some(&prior),
                &proposal(&account, &changed, Some(&prior))
            )
            .is_err()
        );
        view.head.as_mut().unwrap().action = EconomicActionV1::Terminate;
        assert!(draft(&view, Some(&prior), &p).is_err());
        view.head.as_mut().unwrap().action = EconomicActionV1::Grant;
        view.head.as_mut().unwrap().mandate = [17; 32];
        assert!(draft(&view, Some(&prior), &p).is_err());
    }
}
