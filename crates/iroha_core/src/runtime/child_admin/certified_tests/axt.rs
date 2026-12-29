//! Signed adoption of AMX and AXT receipts by an already transacting child data space.

use super::{HOME, action, json_cell};
use crate::{
    runtime::{self, catalog::additions::NATIVE_AMX_CAPTURE},
    state::{World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig, fixture_keys},
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    asset::{AssetBalanceScope, AssetId},
    block::consensus::SumeragiRootScope,
    execution_witness::ExecutionWitnessKeyTagV1,
    isi::{Transfer, child_runtime::AttestChildRuntimeSupportV1},
    runtime::{
        axt_source_receipts,
        child_admin::ChildRuntimeAdminActionV1,
        keyed_state::PROFILE_NAME,
        lifecycle::{ChangeSetStatusV1, RootScopeV1},
    },
};
use iroha_model_base::topology::DataSpaceId;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
use mv::storage::StorageReadOnly;

/// Keep the original issuer records while using the funded, signed child foundation.
pub(crate) fn config(world: World, home: DataSpaceId) -> TestChainConfig {
    assert_ne!(home, DataSpaceId::UNIVERSAL);
    let parent = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"AXT source receipt activation parent",
    )));
    let mut config = super::config_for_root(parent, home);
    config.world = world;
    config
}

fn next_time(chain: &CertifiedTestChain) -> u64 {
    chain.committed(chain.height()).block_time_ms() + 100
}

/// Settle the same paid transfer on either side of the activation boundary.
/// Count the reserved writes in the original execution, including before adoption.
fn transfer(chain: &mut CertifiedTestChain, home: DataSpaceId, expect_receipt: bool) {
    let asset = AssetId::with_scope(
        iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id,
        ALICE_ID.clone(),
        AssetBalanceScope::Dataspace(home),
    );
    let payment = Transfer::asset_quantity(asset, 3_u32, chain.genesis_account().clone());
    let signed = chain.sign(&ALICE_KEYPAIR, [payment.into()], next_time(chain) - 1);
    let proposal = chain.proposal(None, vec![signed]);
    let mut pending = chain
        .begin_proposal(proposal, iroha_sumeragi::types::ControlWitness::default())
        .unwrap();
    pending.prepare(Signers::Quorum).unwrap();
    let committed = pending.publish(Signers::Quorum).unwrap();
    let block = committed.block();
    assert_eq!(block.network_entrypoint_count(), 1);
    let (_, output) = block.network_execution_output_at(0).unwrap();
    assert!(output.result().is_ok(), "{output:?}");
    let source = pending.take_finalized_fastpq_source().unwrap();
    let count = source
        .offered_wire_for_test()
        .writes
        .iter()
        .filter(|row| row.key.first() == Some(&(ExecutionWitnessKeyTagV1::AxtSourceReceipt as u8)))
        .count();
    assert_eq!(count, usize::from(expect_receipt));
}

/// Approve one scoped change with the current administrator nonce. Each validator
/// then signs support for the scheduled successor before the activation block.
fn approve(chain: &mut CertifiedTestChain, home: DataSpaceId, module: &str, marker: u8) {
    let height = chain.height() + 4;
    let change = runtime::draft_addition(
        chain.state().view().world(),
        chain.network_id(),
        module,
        height,
        [marker; 32],
    )
    .unwrap();
    assert_eq!(change.root, RootScopeV1::DataSpace(home));
    let id = change.id().unwrap();
    let instruction = action(
        chain,
        ChildRuntimeAdminActionV1::Schedule {
            change_set: change.clone(),
            provenance: Vec::new(),
        },
    );
    let at = next_time(chain);
    let signed = chain.sign(&ALICE_KEYPAIR, [instruction], at - 1);
    assert_eq!(chain.commit_at(at, vec![signed]), [true], "{module}");
    let committee: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect();
    let at = next_time(chain);
    let support = fixture_keys()
        .iter()
        .map(|key| {
            let attestation = runtime::attestation::sign_support(
                chain.state().view().world(),
                &committee,
                chain.height(),
                id,
                key,
                [marker; 32],
            )
            .unwrap();
            chain.sign(
                &ALICE_KEYPAIR,
                [AttestChildRuntimeSupportV1 { attestation }.into()],
                at - 1,
            )
        })
        .collect();
    assert_eq!(chain.commit_at(at, support), [true; 4], "{module}");
    if module == axt_source_receipts::MODULE {
        transfer(chain, home, false);
    } else {
        chain.commit_at(next_time(chain), Vec::new());
    }
    assert_eq!(chain.height(), height - 1);
    {
        let world = chain.state().world_view();
        let record = world.runtime_change_sets().get(&id).unwrap();
        assert_eq!(record.status, ChangeSetStatusV1::Scheduled);
        assert_eq!(record.attestations.len(), committee.len());
        assert_eq!(world.runtime_selection().id().unwrap(), change.predecessor);
    }
    if module == axt_source_receipts::MODULE {
        transfer(chain, home, true);
    } else {
        chain.commit_at(next_time(chain), Vec::new());
    }
    let world = chain.state().world_view();
    let record = world.runtime_change_sets().get(&id).unwrap();
    assert_eq!(
        record.status,
        ChangeSetStatusV1::Activated(height),
        "{module}"
    );
    assert_eq!(world.runtime_selection().id().unwrap(), change.successor);
}

/// Use only signed child actions and native block-start activation. The first
/// two changes adopt the keyed kernel and then its State commitment.
pub(crate) fn activate(chain: &mut CertifiedTestChain) {
    let SumeragiRootScope::Dataspace {
        dataspace_id: home, ..
    } = chain.root_scope()
    else {
        panic!("AXT child upgrade requires the original child authority");
    };
    let network = chain.network_id();
    assert!(!runtime::keyed_state::selected(
        chain.state().world_view().runtime_selection()
    ));
    transfer(chain, home, false);
    approve(chain, home, PROFILE_NAME, 0x51);
    approve(chain, home, PROFILE_NAME, 0x52);
    approve(chain, home, NATIVE_AMX_CAPTURE.module, 0x53);
    approve(chain, home, axt_source_receipts::MODULE, 0x54);
    assert_eq!(chain.network_id(), network);
    let world = chain.state().world_view();
    let selection = world.runtime_selection();
    assert!(runtime::keyed_state::selected(selection));
    assert!(runtime::native_amx_capture::enabled(selection).unwrap());
    assert!(
        axt_source_receipts::selected(
            selection,
            &runtime::change_set::PublishedDefinitions(world.runtime_definitions())
        )
        .unwrap()
    );
    assert_eq!(
        world
            .runtime_child_admin_state()
            .as_ref()
            .unwrap()
            .next_nonce,
        4
    );
}

/// Select the paired host independently, after serial receipt activation.
pub(crate) fn activate_pair(chain: &mut CertifiedTestChain) {
    let SumeragiRootScope::Dataspace {
        dataspace_id: home, ..
    } = chain.root_scope()
    else {
        panic!("AXT host upgrade requires the original child authority");
    };
    let pair = ivm::IvmProfileId::C10_AXT_PAIR;
    let selected = |chain: &CertifiedTestChain| {
        crate::smartcontracts::ivm::profile::resolve_selected(&chain.state().world_view(), pair)
            .is_some()
    };
    assert!(!selected(chain));
    approve(chain, home, runtime::AXT_PAIR_MODULE, 0x55);
    assert!(selected(chain));
    assert_eq!(
        chain
            .state()
            .world_view()
            .runtime_child_admin_state()
            .as_ref()
            .unwrap()
            .next_nonce,
        5
    );
}

#[test]
fn signed_child_activates_receipts_at_the_approved_height_and_replays() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let start = || CertifiedTestChain::start(config(World::new(), HOME)).unwrap();
            let mut chain = start();
            activate(&mut chain);
            activate_pair(&mut chain);
            let mut replay = start();
            replay.replay_from(&chain).unwrap();
            assert_eq!(replay.height(), chain.height());
            assert_eq!(
                replay.committed(replay.height()).result(),
                chain.committed(chain.height()).result()
            );
            assert_eq!(
                replay.state().world_view().runtime_selection(),
                chain.state().world_view().runtime_selection()
            );
            assert_eq!(json_cell(&replay), json_cell(&chain));
        })
        .unwrap()
        .join()
        .unwrap();
}
