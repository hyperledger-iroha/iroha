//! Commit D3/D5 through ordinary parameter authority and draft the separate Spartan successor.

use std::time::Duration;

use super::{Fixture, bootstrap};
use crate::{fee, selection, tip};
use eyre::{Result, ensure, eyre};
use iroha::client::TransactionWaitOptions;
use iroha_core::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1;
use iroha_data_model::{
    governance::{
        anonymous_ballot::{FrozenLifecyclePolicyV1, FrozenParliamentAttemptPolicyV1},
        types::ParliamentBody,
    },
    isi::{InstructionBox, SetParameter, kagemusha_wallet::KagemushaWalletLedgerV1},
    parameter::{
        Parameter, ParliamentBallotParametersV1, ParliamentLifecycleParametersV1,
        runtime_upgrade_policy::RuntimeUpgradePolicyV1,
    },
    runtime::lifecycle::{ChangeSetV1, RuntimeNoticeV1, SelectionTransitionV1},
};

const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;

pub(super) struct CampaignPolicy {
    pub(super) epoch: u64,
    lifecycle: ParliamentLifecycleParametersV1,
    ballot: ParliamentBallotParametersV1,
    pub(super) notice: RuntimeNoticeV1,
}

impl CampaignPolicy {
    fn for_epoch(epoch: u64) -> Result<Self> {
        ensure!(
            matches!(epoch, 8 | 3600),
            "unexpected campaign NPoS epoch {epoch}"
        );
        let t3 = epoch == 3600;
        let window = if t3 { 5 * MINUTE } else { SECOND };
        let mut lifecycle = ParliamentLifecycleParametersV1::default();
        lifecycle.lifecycle = FrozenLifecyclePolicyV1 {
            qualification_window_ms: window,
            invitation_window_ms: if t3 { window } else { 10 * MINUTE },
            orientation_window_ms: window,
            evidence_window_ms: if t3 { HOUR } else { window },
            questions_window_ms: window,
            responses_window_ms: window,
            deliberation_window_ms: window,
            public_finding_window_ms: if t3 { window } else { 3 * MINUTE },
            enactment_delay_ms: if t3 { MINUTE } else { window },
        };
        for sizing in &mut lifecycle.body_sizes {
            sizing.target_seats = match sizing.body {
                ParliamentBody::PolicyJury | ParliamentBody::ConfirmationJury => 9,
                _ => 5,
            };
            sizing.alternate_cap = 0;
        }
        let ballot = ParliamentBallotParametersV1 {
            vote_notice_ms: if t3 { 15 * MINUTE } else { SECOND },
            casting_window_ms: if t3 { 3 * HOUR } else { 30 * MINUTE },
            ..Default::default()
        };
        let notice = if t3 {
            RuntimeNoticeV1 {
                blocks: 100,
                ms: 24 * HOUR,
                approval_cushion_ms: HOUR,
            }
        } else {
            RuntimeNoticeV1 {
                blocks: 12,
                ms: MINUTE,
                approval_cushion_ms: 10 * SECOND,
            }
        };
        Ok(Self {
            epoch,
            lifecycle,
            ballot,
            notice,
        })
    }

    pub(super) fn driver_timeout(&self) -> Duration {
        Duration::from_secs(if self.epoch == 3600 {
            24 * 3600
        } else {
            3 * 3600
        })
    }

    /// The protocol fixes six public bodies and the two (one conditional) binding juries.
    pub(super) fn check_frozen(&self, state: &AnonymousParliamentAttemptStateV1) -> Result<()> {
        use ParliamentBody::*;
        let expected = FrozenParliamentAttemptPolicyV1::freeze_v1(
            &[
                RulesCommittee,
                AgendaCouncil,
                InterestPanel,
                ReviewPanel,
                CoordinationCouncil,
                OversightCommittee,
                PolicyJury,
                ConfirmationJury,
            ],
            &self.lifecycle,
            Some(&self.ballot),
            SECOND,
            self.epoch,
        )?;
        ensure!(
            state.policy() == &expected,
            "admitted Parliament policy differs from D3"
        );
        Ok(())
    }

    pub(super) fn slot(&self, request: u64) -> Result<u64> {
        let earliest = request
            .checked_add(self.lifecycle.sortition.pulse_delay_blocks)
            .ok_or_else(|| eyre!("sortition delay overflows height"))?;
        earliest
            .checked_add(self.epoch - 1 - earliest % self.epoch)
            .ok_or_else(|| eyre!("sortition slot overflows height"))
    }

    fn effective_height(&self, head: u64) -> Result<u64> {
        // A full epoch above the estimated first slot also covers a request crossing that slot.
        // T2 is an otherwise idle lane: budget 256 signed/clock blocks and 256 unrelated blocks
        // during deliberation, then the four attestations and notice. T3 allows 26 hours of
        // uninterrupted one-second blocks above the slot; it also tolerates long idle windows.
        let remaining = if self.epoch == 3600 { 26 * 3600 } else { 512 };
        self.slot(head)?
            .checked_add(self.epoch + remaining + self.notice.blocks + 4)
            .ok_or_else(|| eyre!("Spartan activation height overflows"))
    }
}

/// Reserve full capacity for one attempt at a time with the ordinary
/// verification budget and stamp.
pub(super) fn upgrade_policy() -> Result<CampaignPolicy> {
    let mut policy = CampaignPolicy::for_epoch(8)?;
    policy.lifecycle.lifecycle.invitation_window_ms = 5 * MINUTE;
    for sizing in &mut policy.lifecycle.body_sizes {
        sizing.target_seats = 3;
    }
    policy.ballot.max_nonterminal_attempts = 1;
    policy.ballot.casting_window_ms = 12 * MINUTE;
    policy.lifecycle.validate()?;
    policy.ballot.validate(SECOND)?;
    Ok(policy)
}

/// Use an ordinary signed parameter transaction and require exact four-seat readback.
pub(super) fn commit(fixture: &Fixture, policy: &CampaignPolicy) -> Result<u64> {
    let network = &fixture.network;
    let client = network.client();
    let notices = RuntimeUpgradePolicyV1 {
        support_window_blocks: std::num::NonZeroU64::MIN,
        activation: policy.notice,
        disable: policy.notice,
    };
    let custom = [
        notices.to_custom_parameter()?,
        policy.lifecycle.to_custom_parameter()?,
        policy.ballot.to_custom_parameter()?,
    ];
    let tx = client.submit_all(
        custom
            .iter()
            .cloned()
            .map(|p| InstructionBox::from(SetParameter::new(Parameter::Custom(p)))),
        fee(),
    )?;
    client.wait_for_transaction_applied(tx, TransactionWaitOptions::default())?;
    let head = tip(&client)?;
    bootstrap::governed::await_height_on_every_peer(network, head)?;
    for peer in network.peers() {
        let parameters = peer.client().client().get_parameters()?;
        for expected in &custom {
            ensure!(
                parameters.custom().get(expected.id()) == Some(expected),
                "parameter readback differs for {}",
                expected.id()
            );
        }
    }
    Ok(head)
}

pub(super) fn commit_and_draft(
    fixture: &Fixture,
    parliament: &ChangeSetV1,
) -> Result<(CampaignPolicy, ChangeSetV1)> {
    commit_and_draft_for(fixture, parliament, 9)
}

pub(super) fn commit_and_draft_for(
    fixture: &Fixture,
    parliament: &ChangeSetV1,
    policy_seats: u16,
) -> Result<(CampaignPolicy, ChangeSetV1)> {
    let network = &fixture.network;
    let client = network.client();
    let params = client.client().get_parameters()?;
    ensure!(
        params.sumeragi().block_cadence_ms.get() == SECOND,
        "one-second cadence required"
    );
    let mut policy = CampaignPolicy::for_epoch(params.sumeragi().epoch_length_blocks.get())?;
    policy
        .lifecycle
        .body_sizes
        .iter_mut()
        .find(|b| b.body == ParliamentBody::PolicyJury)
        .ok_or_else(|| eyre!("missing Policy Jury sizing"))?
        .target_seats = policy_seats;
    let head = commit(fixture, &policy)?;
    let active = selection(&network.peers()[0])?;
    ensure!(
        active.id()? == parliament.successor,
        "Spartan must follow the active Parliament successor"
    );
    let height = policy.effective_height(head)?;
    let change = bootstrap::draft(
        fixture,
        bootstrap::SPARTAN,
        height,
        bootstrap::file_digest(&fixture.source_manifest)?,
    )?;
    let old = active
        .bindings
        .iter()
        .find(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
        .ok_or_else(|| eyre!("predecessor lost the KAGEMUSHA ledger"))?;
    let rebind = change
        .transitions
        .iter()
        .find_map(|t| match t {
            SelectionTransitionV1::Bind(b) if b.wire_id == old.wire_id => Some(b),
            _ => None,
        })
        .ok_or_else(|| eyre!("Spartan did not bind the ledger"))?;
    // Spartan's change set starts from the selection that Parliament's change set produced.
    let parliament_successor = parliament.successor;
    ensure!(
        change.predecessor == parliament_successor
            && change.id()? != parliament.id()?
            && rebind.interface == old.interface
            && rebind.implementation != old.implementation
            && change.effective_height == height,
        "Spartan successor, notice height or ledger rebind differs"
    );
    eprintln!(
        "Spartan {:?}, tip {head}, epoch {}, slot floor {}, effective {height}, notice {:?}, zero alternates",
        change.id()?,
        policy.epoch,
        policy.slot(head)?,
        policy.notice
    );
    Ok((policy, change))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_upgrades_reserve_the_full_ballot_capacity() {
        let p = upgrade_policy().unwrap();
        assert!(
            p.lifecycle
                .body_sizes
                .iter()
                .all(|s| s.target_seats == 3 && s.alternate_cap == 0)
        );
        let capacity = p.ballot.validate(SECOND).unwrap();
        assert_eq!(p.ballot.stamp_difficulty_bits, 28);
        assert_eq!(capacity.ballots_per_block, 2);
        assert_eq!((capacity.capacity, capacity.required), (1438, 1000));
        assert!(p.ballot.validate(1440).is_err());
    }

    #[test]
    fn both_profiles_leave_room_after_the_next_native_pulse() {
        for epoch in [8, 3600] {
            let p = CampaignPolicy::for_epoch(epoch).unwrap();
            let slot = p.slot(2 * epoch - 2).unwrap();
            assert_eq!(slot, 3 * epoch - 1);
            assert!(
                p.effective_height(2 * epoch - 2).unwrap() >= slot + epoch + 4 + p.notice.blocks
            );
            assert_eq!(p.slot(u64::MAX).ok(), None);
            assert_eq!(
                p.lifecycle
                    .body_sizing(ParliamentBody::PolicyJury)
                    .unwrap()
                    .target_seats,
                9
            );
            p.lifecycle.validate().unwrap();
            p.ballot.validate_structure().unwrap();
        }
        assert!(CampaignPolicy::for_epoch(2).is_err());
    }
}
