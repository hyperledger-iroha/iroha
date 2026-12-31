//! Rules that only economic attempts have.
//!
//! - An assembly on a constitutional motion seats at most a third of the voter roll, in all
//!   its bodies and draws together. Its frozen sizes are fitted to the roll
//!   ([`AnonymousParliamentAttemptStateV1::fit_assembly_to_roll`]), and the pulse of each
//!   draw picks the people who may be invited, so nobody can choose them in advance.
//! - A jury of such an assembly starts with at least four people
//!   ([`AnonymousParliamentAttemptStateV1::least_jury`]).
//! - An attempt whose next draw nobody requests for
//!   [`REQUEST_WINDOW_MS_V1`] ends by itself. The baseline kinds wait forever, and their
//!   definitions may be live, so the rule reads the proposal kind.
//!
//! Execution and restore call the same functions.

use std::{borrow::Cow, collections::BTreeSet};

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::MIN_SEALED_SEATS_V1,
        economics::{
            authority::{EconomicProposalV1, EconomicStageV1},
            roll::{REQUEST_WINDOW_MS_V1, ROBUST_JURY_SEATS_V1, RollSizeV1},
        },
        types::{GovernanceAttemptStatusV1, ParliamentBody, ProposalKind},
    },
};
use norito::{
    codec::{Decode, Encode},
    derive::{JsonDeserialize, JsonSerialize},
};

use super::{
    AnonymousAttemptRejectionV1, AnonymousGenerationStatusV1, AnonymousGenerationV1,
    AnonymousParliamentAttemptStateV1, AnonymousParliamentErrorV1 as Error,
    AnonymousRegistrationV1, restore::no_roster_height, stage_for_body,
};
use crate::governance::draw::assembly_pool_checked_v1;

/// The draw request nobody made.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    JsonSerialize,
    JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_core::governance::parliament_anonymous::AnonymousRequestLapseV1")]
#[derive(iroha_schema::IntoSchema)]
pub struct AnonymousRequestLapseV1 {
    /// The body whose draw nobody requested.
    pub body: ParliamentBody,
    /// Anchor of the `LapseRequest` item that ended the attempt.
    pub at: GovernanceAnchorV1,
}

impl AnonymousParliamentAttemptStateV1 {
    /// The economic proposal of this attempt, if it is one.
    #[must_use]
    pub fn economic_proposal(&self) -> Option<&EconomicProposalV1> {
        match &self.proposal {
            ProposalKind::EconomicMandate(proposal) => Some(proposal),
            _ => None,
        }
    }

    /// Whether this attempt is one of the two assemblies of a constitutional motion.
    fn is_constitutional_assembly(&self) -> bool {
        self.economic_proposal().is_some_and(|proposal| {
            matches!(
                proposal.stage,
                EconomicStageV1::FirstAssembly | EconomicStageV1::SecondAssembly(_)
            )
        })
    }

    /// The fewest people a jury of this attempt may vote with. Three keep a ballot secret, but
    /// a count needs all three, so one absent person could stop it. Both assemblies of a
    /// constitutional motion therefore need four. With fewer, the body is drawn again.
    #[must_use]
    pub(super) fn least_jury(&self) -> usize {
        usize::from(if self.is_constitutional_assembly() {
            ROBUST_JURY_SEATS_V1
        } else {
            MIN_SEALED_SEATS_V1
        })
    }

    /// Whether the next step is the first draw request, as
    /// [`Self::register_initial_sortition`] checks it. The rules of a roll come after it, so
    /// a request at the wrong stage says so.
    ///
    /// # Errors
    /// [`Error::Stage`], [`Error::SortitionRegistered`] or an inactive attempt.
    pub(crate) fn ensure_first_request(&self) -> Result<(), Error> {
        self.ensure_active(self.attempt.id)?;
        self.ensure_stage(self.first_stage()?)?;
        if self.generations.is_empty() {
            Ok(())
        } else {
            Err(Error::SortitionRegistered)
        }
    }

    /// Fit the frozen sizes of the first assembly to the roll its first draw request takes.
    /// The later stages fit theirs at admission, when the roll exists.
    ///
    /// # Errors
    /// [`Error::Stage`] or [`Error::SortitionRegistered`] when the attempt is not at its
    /// first request, and the refusal of a roll or of the resulting sizes.
    pub(crate) fn fit_assembly_to_roll(&mut self, roll: RollSizeV1) -> Result<(), Error> {
        self.ensure_first_request()?;
        let mut policy = self.policy.clone();
        roll.fit_assembly(&mut policy)?;
        self.policy = policy;
        self.validate_attempt_capacity()
    }

    /// Whether this attempt is the vote of all citizens on a constitutional motion.
    fn is_assent(&self) -> bool {
        self.economic_proposal()
            .is_some_and(|proposal| matches!(proposal.stage, EconomicStageV1::CitizenAssent(_)))
    }

    /// Whether the roll and its size, frozen as the seats of the Policy Jury, still stand
    /// for the citizens when `present` of its people are among `eligible` citizens.
    fn check_assent_roll(&self, present: usize, eligible: usize) -> Result<(), Error> {
        let seats = self
            .policy
            .required_body(ParliamentBody::PolicyJury)
            .ok_or(Error::UnknownBody {
                body: ParliamentBody::PolicyJury,
            })?
            .target_seats;
        RollSizeV1::new(usize::from(seats))?.check_present(present, eligible)?;
        Ok(())
    }

    /// Register the first draw of the vote of all citizens: `candidates` are the people of
    /// the roll among the `eligible` citizens of now. It keeps that number for restore.
    ///
    /// # Errors
    /// [`Error::Roll`] when the roll no longer stands for the citizens, and as
    /// [`Self::register_initial_sortition`].
    pub(crate) fn register_assent_sortition(
        &mut self,
        network_id: &NetworkId,
        request_height: u64,
        now_ms: u64,
        candidates: Vec<AccountId>,
        eligible: usize,
    ) -> Result<AnonymousRegistrationV1, Error> {
        self.ensure_first_request()?;
        self.check_assent_roll(candidates.len(), eligible)?;
        let eligible = u32::try_from(eligible).map_err(|_| Error::CandidateSnapshot)?;
        let registration = self.register_initial_sortition(
            self.attempt.id,
            network_id,
            request_height,
            now_ms,
            candidates,
        )?;
        if let Some(generation) = self.generations.last_mut() {
            generation.status = AnonymousGenerationStatusV1::AssentAwaitingPulse { eligible };
        }
        Ok(registration)
    }

    /// The count of eligible citizens is there exactly for the first draw of a vote of all
    /// citizens, and the check of that request still passes on it.
    pub(super) fn validate_restored_assent(&self) -> Result<(), Error> {
        for (index, generation) in self.generations.iter().enumerate() {
            match generation.eligible() {
                Some(eligible) if index == 0 && self.is_assent() => {
                    let eligible = usize::try_from(eligible).map_err(|_| Error::Restore {
                        field: "generations",
                    })?;
                    self.check_assent_roll(generation.candidates.len(), eligible)?;
                }
                None if index != 0 || !self.is_assent() => {}
                _ => {
                    return Err(Error::Restore {
                        field: "generations",
                    });
                }
            }
        }
        Ok(())
    }

    /// The people `generation` may be drawn from. An assembly on a constitutional motion
    /// keeps everyone it seated before and fills up to its limit of people with the best
    /// ranked others. Every other attempt draws from its whole snapshot.
    pub(super) fn draw_candidates<'a>(
        &self,
        network_id: &NetworkId,
        generation: &'a AnonymousGenerationV1,
        output: &[u8; 32],
    ) -> Result<Cow<'a, [AccountId]>, Error> {
        if !self.is_constitutional_assembly() {
            return Ok(Cow::Borrowed(&generation.candidates));
        }
        let people = usize::from(RollSizeV1::seated_people(&self.policy)?);
        let seated: BTreeSet<AccountId> = self
            .generations
            .iter()
            .take_while(|earlier| earlier.slot < generation.slot)
            .flat_map(|earlier| &earlier.elections)
            .filter(|election| {
                election
                    .closed
                    .is_some_and(|closed| closed.no_roster.is_none())
            })
            .flat_map(|election| election.seated())
            .map(|seat| seat.member)
            .collect();
        // Someone seated before still counts after leaving, so the total never grows.
        let open = people.saturating_sub(seated.len());
        let (mut pool, others): (Vec<_>, Vec<_>) = generation
            .candidates
            .iter()
            .cloned()
            .partition(|account| seated.contains(account));
        pool.extend(assembly_pool_checked_v1(
            network_id,
            generation.slot,
            output,
            &others,
            open,
        )?);
        pool.sort_unstable();
        Ok(Cow::Owned(pool))
    }

    /// Refuse a new draw of an assembly while an earlier election is open: who still counts
    /// against the limit of people is known only once each has closed.
    pub(super) fn ensure_assembly_elections_closed(&self) -> Result<(), Error> {
        let open = self.generations.iter().any(|generation| {
            generation.elections.iter().any(|election| {
                election.closed.is_none() && generation.no_roster(election).is_none()
            })
        });
        if self.is_constitutional_assembly() && open {
            return Err(Error::ElectionsOpen);
        }
        Ok(())
    }

    /// Restore of [`Self::ensure_assembly_elections_closed`]: every election of an earlier
    /// generation ended no later than the block that registered the next one.
    pub(super) fn validate_restored_assembly_order(&self) -> Result<(), Error> {
        if !self.is_constitutional_assembly() {
            return Ok(());
        }
        let ordered = self.generations.windows(2).all(|pair| {
            pair[0].elections.iter().all(|election| {
                no_roster_height(&pair[0], election)
                    .or_else(|| election.closed.map(|closed| closed.at.height))
                    .is_some_and(|height| height <= pair[1].request_height)
            })
        });
        if ordered {
            Ok(())
        } else {
            Err(Error::Restore {
                field: "generations",
            })
        }
    }

    /// The body whose draw request this economic attempt waits for, and when the wait ends.
    /// `None` while anything else is pending: a draw waits for its pulse, invitations are
    /// open, a body deliberates or votes, exhaustion is due, or no body is left.
    ///
    /// It reads the records only, never the status, so restore repeats it on the attempt
    /// that lapsed.
    ///
    /// # Errors
    /// [`Error::Schedule`] if the deadline cannot be expressed.
    pub(super) fn request_deadline(&self) -> Result<Option<(ParliamentBody, u64)>, Error> {
        if self.economic_proposal().is_none() || self.qualification.ended.is_none() {
            return Ok(None);
        }
        let Some(body) = self
            .policy
            .required_bodies
            .iter()
            .map(|required| required.body)
            .find(|body| stage_for_body(*body) == self.attempt.stage)
        else {
            return Ok(None);
        };
        if self.bodies.contains_key(&body) || self.exhaustion_due_ms()?.is_some() {
            return Ok(None);
        }
        let mut since = self.stage_entry(body).ok_or(Error::Schedule)?.timestamp_ms;
        for generation in &self.generations {
            if let Some(ended_ms) = generation.ended_whole_ms() {
                since = since.max(ended_ms);
                continue;
            }
            for election in &generation.elections {
                // Its pulse, its invitations or its seating are still due.
                let Some(closed) = election.closed else {
                    return Ok(None);
                };
                if closed.no_roster.is_some() {
                    since = since.max(closed.at.timestamp_ms);
                }
            }
        }
        since
            .checked_add(REQUEST_WINDOW_MS_V1)
            .map(|due_ms| Some((body, due_ms)))
            .ok_or(Error::Schedule)
    }

    /// Refuse a draw request in a block at or after the deadline, also when the pass has
    /// not yet applied the item that ends the attempt.
    pub(super) fn ensure_request_in_time(&self, now_ms: u64) -> Result<(), Error> {
        match self.request_deadline()? {
            Some((body, due_ms)) if now_ms >= due_ms => Err(Error::RequestWindowClosed { body }),
            _ => Ok(()),
        }
    }

    /// G2a rank 1 `LapseRequest` at `at`: nobody requested the draw the attempt waited for.
    ///
    /// # Errors
    /// [`Error`] for an inactive attempt, one that waits for no request, or an early item.
    pub(super) fn lapse_request(&mut self, at: GovernanceAnchorV1) -> Result<(), Error> {
        self.ensure_active(self.attempt.id)?;
        self.check_anchor(at)?;
        let (body, due_ms) = self.request_deadline()?.ok_or(Error::NotDue)?;
        let requested_later = self
            .generations
            .last()
            .is_some_and(|generation| at.height <= generation.request_height);
        if at.timestamp_ms < due_ms || requested_later {
            return Err(Error::NotDue);
        }
        self.attempt.status = GovernanceAttemptStatusV1::Rejected;
        self.rejection = Some(AnonymousAttemptRejectionV1::RequestLapsed(
            AnonymousRequestLapseV1 { body, at },
        ));
        Ok(())
    }

    /// A stored lapse names the body the records still wait for, at or after its deadline.
    pub(super) fn validate_restored_lapse(
        &self,
        lapse: &AnonymousRequestLapseV1,
    ) -> Result<(), Error> {
        match self.request_deadline()? {
            Some((body, due_ms)) if body == lapse.body && lapse.at.timestamp_ms >= due_ms => Ok(()),
            _ => Err(Error::Restore { field: "rejection" }),
        }
    }
}
