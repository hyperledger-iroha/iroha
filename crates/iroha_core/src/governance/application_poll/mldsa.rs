//! Additional admission rules for the separately selected ML-DSA poll owner.
//! Consensus admission authenticates signatures before execution. Bind the
//! precise original instruction here so a nested call cannot borrow that authority.
use super::{AccountId, ENROLL, NetworkId, StateTransaction, WorldReadOnly};
use iroha_crypto::Algorithm;
use iroha_data_model::{
    isi::{InstructionBox, SetKeyValueBox},
    parameter::system::ConsensusMode,
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochContextV1},
    transaction::{Executable, SignedTransaction},
};

pub(super) fn required(world: &impl WorldReadOnly) -> Result<bool, ()> {
    crate::runtime::catalog::single_rebind::mldsa_poll_owner(world.runtime_selection())
        .map_err(|_| ())
}

pub(crate) fn direct_enrollment(
    transaction: &SignedTransaction,
    authority: &AccountId,
    instruction: &InstructionBox,
    network: &NetworkId,
) -> bool {
    let Some(SetKeyValueBox::Account(kv)) = instruction.as_any().downcast_ref::<SetKeyValueBox>()
    else {
        return false;
    };
    kv.key.as_ref() == ENROLL
        && &kv.object == authority
        && transaction.authority() == authority
        && transaction.network_id() == Some(network)
        && authority.single_key_algorithm() == Ok(Algorithm::MlDsa)
        && matches!(transaction.instructions(), Executable::Instructions(items)
            if matches!(items.as_ref(), [sole] if sole == instruction))
}

pub(crate) fn eligible_strict_poll_epoch(
    epoch: &ValidatorEpochContextV1,
    network: &NetworkId,
) -> bool {
    &epoch.network_id == network
        && epoch.mode == ConsensusMode::Npos
        && matches!(
            epoch.authorization.beacon,
            BeaconEpochBindingV1::Bootstrap
                | BeaconEpochBindingV1::Installed(_)
                | BeaconEpochBindingV1::PqV1
        )
        && !epoch.committee.is_empty()
        && epoch
            .committee
            .iter()
            .all(|seat| seat.validator.public_key().try_algorithm().ok() == Some(Algorithm::MlDsa))
}

fn eligible_epoch(epoch: &ValidatorEpochContextV1, network: &NetworkId) -> bool {
    &epoch.network_id == network
        && epoch
            .validator_algorithm()
            .is_ok_and(|v| v == Algorithm::MlDsa)
        && match epoch.mode {
            ConsensusMode::Permissioned => true,
            ConsensusMode::Npos => epoch.authorization.beacon == BeaconEpochBindingV1::PqV1,
        }
}

pub(super) fn eligible_schedule(tx: &StateTransaction<'_, '_>) -> bool {
    tx.world
        .consensus_schedule()
        .ready(tx.block_height())
        .is_ok_and(|slot| {
            match crate::runtime::catalog::single_rebind::threshold_poll_owner(
                tx.world.runtime_selection(),
            ) {
                Ok(true) => eligible_strict_poll_epoch(&slot.epoch, &tx.network_id),
                Ok(false) => eligible_epoch(&slot.epoch, &tx.network_id),
                Err(_) => false,
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    use iroha_data_model::{
        isi::SetKeyValue,
        sumeragi_finality::{authenticated_genesis, test_fixtures::NativeFinalityFixture},
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_primitives::json::Json;

    #[test]
    fn strict_polls_bind_the_network_and_every_native_seat_for_both_beacons() {
        let fixture = NativeFinalityFixture::start_mldsa_npos("audit");
        let network = fixture.network_id();
        let (mut epoch, _) = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts();
        assert!(eligible_strict_poll_epoch(&epoch, &network));
        let foreign = NativeFinalityFixture::start("audit");
        let (other, _) = authenticated_genesis(foreign.genesis())
            .unwrap()
            .into_parts();
        assert!(!eligible_strict_poll_epoch(&epoch, &foreign.network_id()));
        assert!(!eligible_strict_poll_epoch(&other, &foreign.network_id()));
        epoch.mode = ConsensusMode::Permissioned;
        assert!(!eligible_strict_poll_epoch(&epoch, &network));
        epoch.mode = ConsensusMode::Npos;
        epoch.authorization.beacon = BeaconEpochBindingV1::PqV1;
        assert!(eligible_strict_poll_epoch(&epoch, &network));
        assert!(!eligible_strict_poll_epoch(&epoch, &foreign.network_id()));
        epoch.authorization.beacon = BeaconEpochBindingV1::Bootstrap;
        epoch.committee[1] = other.committee[1].clone();
        assert!(!eligible_strict_poll_epoch(&epoch, &network));
        epoch.committee.clear();
        assert!(!eligible_strict_poll_epoch(&epoch, &network));
    }

    #[test]
    fn mldsa_poll_epoch_checks_signers_and_beacon() {
        for (fixture, expected) in [
            (NativeFinalityFixture::start("audit"), false),
            (NativeFinalityFixture::start_mldsa_npos("audit"), false),
            (NativeFinalityFixture::start_pq("audit"), true),
            (NativeFinalityFixture::start_pq_beacon("audit"), true),
        ] {
            let (epoch, _) = authenticated_genesis(fixture.genesis())
                .unwrap()
                .into_parts();
            assert_eq!(eligible_epoch(&epoch, &fixture.network_id()), expected);
        }
    }

    #[test]
    fn mldsa_poll_owner_requires_a_direct_write_and_matching_schedule() {
        use crate::{
            runtime::{
                activate_additions_for_testing,
                catalog::additions::{MLDSA_APPLICATION_POLLS, PARLIAMENT_ANONYMOUS},
            },
            state::{State, World},
            sumeragi::schedule::{
                ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig,
                ScheduledSlot,
            },
        };
        use iroha_data_model::{
            block::{BlockHeader, consensus::SumeragiRootScope},
            parameter::system::SumeragiParameters,
        };
        use iroha_model_base::chain::ChainId;
        let fixture = NativeFinalityFixture::start_pq("audit");
        let network = fixture.network_id();
        let (epoch, _) = authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts();
        let params = ChainParamsRecord::from_parameters(&SumeragiParameters::default());
        let schedule = ConsensusSchedule::from_owned_entries(
            (2..=4)
                .map(|height| {
                    ScheduledSlot::Ready(ScheduledConfig {
                        height,
                        epoch: epoch.clone(),
                        params,
                    })
                })
                .collect(),
        )
        .unwrap();
        let world = World::new();
        activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
        activate_additions_for_testing(&world, MLDSA_APPLICATION_POLLS.module).unwrap();
        let mut global = world.block();
        global
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                SumeragiRootScope::Global,
            ))
            .unwrap();
        global
            .set_parameter_for_testing(super::super::test_stamp(22))
            .unwrap();
        global.commit();
        let state = State::new_with_chain_and_network_id_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            ChainId::from("audit"),
            network,
        );
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 100, 0));
        let mut tx = block.try_transaction().unwrap();
        assert!(required(&tx.world).unwrap());
        let key = KeyPair::try_from_seed(vec![41; 32], Algorithm::MlDsa).unwrap();
        let account = AccountId::new(key.public_key().clone());
        let mut payload = [3; 208];
        payload[64..72].copy_from_slice(&200u64.to_be_bytes());
        payload[72..80].copy_from_slice(&300u64.to_be_bytes());
        let value = hex::encode(payload);
        assert!(!eligible_schedule(&tx));
        tx.direct_application_enrollment = true;
        tx.direct_mldsa_poll_enrollment = true;
        assert!(super::super::enroll(&mut tx, &account, &account, &value).is_err());
        *tx.world.consensus_schedule.get_mut() = RetainedConsensusSchedule::admit(
            &schedule,
            &iroha_allocation::AllocationBudget::new(1024 * 1024),
        )
        .unwrap();
        assert!(eligible_schedule(&tx));
        assert!(super::super::enroll(&mut tx, &account, &account, &value).is_err());
        tx.direct_application_enrollment = true;
        tx.direct_mldsa_poll_enrollment = true;
        super::super::enroll(&mut tx, &account, &account, &value).unwrap();
        assert!(!tx.direct_mldsa_poll_enrollment);
    }

    #[test]
    fn mldsa_poll_requires_one_identical_signed_self_write() {
        let network = NativeFinalityFixture::start_pq("audit").network_id();
        let other = NativeFinalityFixture::start_pq_at("audit", 500).network_id();
        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let key = KeyPair::try_from_seed(vec![41; 32], algorithm).unwrap();
            let account = AccountId::new(key.public_key().clone());
            let instruction = |v: u8| -> InstructionBox {
                SetKeyValue::account(
                    account.clone(),
                    ENROLL.parse().unwrap(),
                    Json::new(hex::encode([v; 208])),
                )
                .into()
            };
            let sign = |items: Vec<InstructionBox>| {
                TransactionBuilder::new(
                    network,
                    account.clone(),
                    FeePaymentIntent::authority(vec![], None),
                )
                .with_instructions(items)
                .sign(key.private_key())
            };
            let signed = sign(vec![instruction(1)]);
            signed.verify_signature().unwrap();
            assert_eq!(
                direct_enrollment(&signed, &account, &instruction(1), &network),
                algorithm == Algorithm::MlDsa
            );
            assert!(!direct_enrollment(
                &signed,
                &account,
                &instruction(2),
                &network
            ));
            assert!(!direct_enrollment(
                &signed,
                &account,
                &instruction(1),
                &other
            ));
            let pair = sign(vec![instruction(1), instruction(2)]);
            assert!(!direct_enrollment(
                &pair,
                &account,
                &instruction(1),
                &network
            ));
        }
    }
}
