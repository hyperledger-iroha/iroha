//! Host-setup snapshots equal the eager World projections they replace.
//!
//! Each test compares the bounded, borrowed or deferred hydration against the
//! complete eager projection over the same State, including the syscall gas a
//! guest observes.

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, State, World, ZkAssetState},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{AccountDetails, AccountValue},
    block::BlockHeader,
    consensus::{FinalizedGlobalThresholdBeaconPulseV1, GlobalThresholdBeaconChainAnchorV1},
    parameter::{Parameter, system::SumeragiNposParameters},
};
use ivm::{IVM, IVMHost, syscalls as ivm_sys};
use ivm_abi::error::VmTrap;

/// Accounts in the fixture World; more than one `CREATE_NFTS_FOR_ALL_USERS` call reads.
const FIXTURE_ACCOUNTS: u32 = 300;
/// Epoch length of the VRF fixture: pulses at heights `3k - 1` close epoch `k`.
const FIXTURE_EPOCH_LENGTH: u64 = 3;

fn seeded_account(index: u32) -> AccountId {
    // Hashing the index yields a distinct, never all-zero Ed25519 seed.
    let seed = Hash::new(index.to_le_bytes()).as_ref().to_vec();
    let (public_key, _) = KeyPair::from_seed(seed, Algorithm::Ed25519).into_parts();
    AccountId::new(public_key)
}

fn insert_fixture_accounts(world: &mut World) {
    for index in 0..FIXTURE_ACCOUNTS {
        world.accounts.insert(
            seeded_account(index),
            AccountValue::new(AccountDetails::default()),
        );
    }
}

fn complete_account_snapshot(world: &impl WorldReadOnly) -> Vec<AccountId> {
    world
        .accounts_iter()
        .map(|entry| entry.id().clone())
        .collect()
}

fn queued_instructions<QS>(host: &CoreHostImpl<'_, '_, QS>) -> Vec<InstructionBox> {
    QueuedEffect::instructions(&host.queued).cloned().collect()
}

#[test]
fn create_nfts_recipient_prefix_reproduces_the_complete_account_snapshot() {
    let mut world = World::default();
    insert_fixture_accounts(&mut world);
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();
    let complete = complete_account_snapshot(view.world());
    assert_eq!(complete.len(), FIXTURE_ACCOUNTS as usize);
    let prefix = create_nfts_for_all_recipient_snapshot(view.world());
    assert_eq!(
        prefix.as_slice(),
        &complete[..CREATE_NFTS_FOR_ALL_MAX_RECIPIENTS]
    );
    assert_eq!(view.accounts_snapshot(), prefix);

    let authority = seeded_account(FIXTURE_ACCOUNTS + 1);
    for nft_seq in [0, 1_000, u64::MAX - 300, u64::MAX - 1, u64::MAX] {
        let mut eager = CoreHost::with_accounts(authority.clone(), Arc::new(complete.clone()));
        let mut bounded = CoreHost::with_accounts(authority.clone(), Arc::clone(&prefix));
        eager.set_nft_seq_base(nft_seq);
        bounded.set_nft_seq_base(nft_seq);
        assert_eq!(
            eager.create_nfts_for_all_preview(),
            bounded.create_nfts_for_all_preview()
        );
        let mut eager_vm = IVM::new(u64::MAX);
        let mut bounded_vm = IVM::new(u64::MAX);
        assert_eq!(
            eager
                .prepare_syscall(
                    ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
                    eager_vm.syscall_quote()
                )
                .expect("quote the complete snapshot"),
            bounded
                .prepare_syscall(
                    ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
                    bounded_vm.syscall_quote()
                )
                .expect("quote the bounded snapshot"),
        );
        let eager_gas = eager
            .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut eager_vm)
            .expect("run on the complete snapshot");
        let bounded_gas = bounded
            .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut bounded_vm)
            .expect("run on the bounded snapshot");
        assert_eq!(eager_gas, bounded_gas);
        // Independently pin the prepared normal-return maximum, including
        // the no-op floor and a sequence with room for just one more pair.
        let recipients = (u64::MAX - nft_seq).min(256);
        assert_eq!(bounded.queued.len() as u64, 2 * recipients);
        assert_eq!(bounded_gas, 16_u64.max(380 * recipients));
        assert_eq!(eager.next_nft_sequence(), bounded.next_nft_sequence());
        assert_eq!(queued_instructions(&eager), queued_instructions(&bounded));
    }
}

#[test]
fn create_nfts_transfer_sources_match_effect_authority() {
    let authority = seeded_account(FIXTURE_ACCOUNTS + 1);
    let recipients = Arc::new(vec![seeded_account(0), seeded_account(1)]);
    let address = ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .expect("canonical fixture network id"),
        &authority,
        48,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let subject = address.subject_id();
    assert_ne!(subject, authority);

    for bound in [false, true] {
        let expected_authority = if bound { &subject } else { &authority };
        let mut host = CoreHost::with_accounts(authority.clone(), Arc::clone(&recipients));
        if bound {
            let authorization = ContractEntrypointAuthorizationSnapshot::new(
                authority.clone(),
                "run".to_owned(),
                iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone,
                &crate::smartcontracts::code::BoundContractIdentity {
                    lifecycle_revision: 1,
                    contract_address: address.clone(),
                    contract_alias: None,
                    contract_alias_binding: None,
                    code_hash: Hash::new(b"NFT source authority regression"),
                },
            );
            host.bind_contract_runtime_context(subject.clone(), authorization);
        }
        let mut vm = IVM::new(1_000_000);
        let quote = host
            .prepare_syscall(
                ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
                vm.syscall_quote(),
            )
            .expect("quote complete NFT effects");
        let expected_gas = host.create_nfts_for_all_gas_quote();
        assert_eq!(quote, 1_000_000, "preparation reserves the available gas");
        let actual = host
            .syscall(ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS, &mut vm)
            .expect("queue NFT effects");
        assert_eq!(actual, expected_gas);
        assert!(actual <= quote);
        assert_eq!(host.next_nft_sequence(), 2);
        let effects = &host.queued;
        assert_eq!(effects.len(), 2 * recipients.len());
        for (pair, recipient) in effects.chunks_exact(2).zip(recipients.iter()) {
            let register_authority = &pair[0].authority;
            let transfer_authority = &pair[1].authority;
            let register = pair[0].instruction().expect("queued registration");
            let transfer = pair[1].instruction().expect("queued transfer");
            assert_eq!(register_authority, expected_authority);
            assert_eq!(transfer_authority, expected_authority);
            let Some(RegisterBox::Nft(register)) = register.as_any().downcast_ref::<RegisterBox>()
            else {
                panic!("expected NFT registration before each transfer");
            };
            let Some(TransferBox::Nft(transfer)) = transfer.as_any().downcast_ref::<TransferBox>()
            else {
                panic!("expected NFT transfer after each registration");
            };
            assert_eq!(&transfer.source, register_authority);
            assert_eq!(&transfer.destination, recipient);
            assert_eq!(&transfer.object, register.object.id());
        }
    }
}

#[test]
fn transaction_account_snapshot_stays_bounded_and_pinned_to_its_first_setup() {
    let mut world = World::default();
    insert_fixture_accounts(&mut world);
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let header = BlockHeader::new(
        NonZeroU64::new(1).expect("nonzero height"),
        None,
        None,
        0,
        0,
    );
    let mut block = state.block(header);
    assert_eq!(
        block.accounts_snapshot(),
        create_nfts_for_all_recipient_snapshot(&block.world)
    );
    let mut transaction = block.transaction();
    let pinned = transaction.accounts_snapshot();
    assert_eq!(
        pinned.as_slice(),
        &complete_account_snapshot(&transaction.world)[..CREATE_NFTS_FOR_ALL_MAX_RECIPIENTS]
    );
    // An account that sorts into the observable prefix after the first host
    // setup of this transaction stays invisible to its later setups, exactly
    // as with the complete snapshot cache.
    let late = (FIXTURE_ACCOUNTS..=u32::MAX)
        .map(seeded_account)
        .find(|candidate| candidate < pinned.last().expect("bounded prefix"))
        .expect("a fresh account sorts into the prefix");
    transaction
        .world
        .accounts
        .insert(late.clone(), AccountValue::new(AccountDetails::default()));
    assert!(Arc::ptr_eq(&transaction.accounts_snapshot(), &pinned));
    let fresh = create_nfts_for_all_recipient_snapshot(&transaction.world);
    assert!(fresh.contains(&late));
    assert_eq!(fresh.len(), CREATE_NFTS_FOR_ALL_MAX_RECIPIENTS);
}

#[test]
fn axt_hydration_installs_policy_without_projecting_assets() {
    let state = State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    super::pointer_abi_tests::establish_authenticated_axt_ledger_time(&state, 1);
    let view = state.view();
    let mut host = CoreHost::new(seeded_account(1));
    host.hydrate_axt_state(&view)
        .expect("canonical AXT policy snapshot");
    let expected = view
        .axt_execution_policy_snapshot()
        .unwrap_or_else(|| view.axt_policy_snapshot());
    assert_eq!(host.axt_policy_snapshot.as_ref(), Some(&expected));
    assert_eq!(host.axt_timing, view.nexus().axt);
    assert!(host.axt_issuer_keys.is_empty());
}

#[test]
fn zk_root_snapshot_reads_trees_in_place_like_the_owned_projection() {
    let asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("setupzk", "universal").expect("fixture domain"),
        "asset".parse().expect("fixture asset name"),
    );
    let mut zk_state = ZkAssetState::default();
    zk_state
        .push_commitments(
            &[[0x21; 32], [0x22; 32], [0x23; 32]],
            NonZeroUsize::new(2).expect("non-zero root history cap"),
        )
        .expect("canonical confidential tree");
    zk_state.nullifiers.insert([0x31; 32]);
    let mut world = World::new();
    world.zk_assets.insert(asset.clone(), zk_state.clone());
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();
    let mut borrowed = CoreHost::new(seeded_account(1));
    borrowed
        .set_zk_snapshots_from_world(view.world(), &view.zk)
        .expect("hydrate ZK snapshots");
    let mut owned = CoreHost::new(seeded_account(1));
    owned
        .set_zk_roots_snapshot(&(BTreeMap::from([(asset.clone(), zk_state.clone())])))
        .expect("owned root snapshot");
    assert_eq!(*borrowed.zk_roots, *owned.zk_roots);
    let snapshot = &borrowed.zk_roots[&asset];
    assert_eq!(snapshot.root_history, zk_state.root_history);
    assert_eq!(snapshot.commitment_count, zk_state.commitments.len());
}

fn fixture_network_id() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x93; 32])))
}

fn fixture_block_hash(height: u64) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::new(height.to_be_bytes()))
}

fn beacon_signing_keys() -> Vec<KeyPair> {
    let mut keys = (1_u8..=4)
        .map(|marker| {
            KeyPair::try_from_seed(vec![marker; 32], Algorithm::BlsNormal)
                .expect("deterministic fixture BLS key")
        })
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    keys
}

/// Signed pulses keyed by height: every listed height anchors to the canonical
/// block one height earlier, except `bad_anchor_height`.
fn signed_fixture_pulses(
    heights: &[u64],
    bad_anchor_height: u64,
    budget: &iroha_allocation::AllocationBudget,
) -> (
    crate::beacon::RetainedFinalizedGlobalThresholdBeaconSessionV1,
    BTreeMap<u64, FinalizedGlobalThresholdBeaconPulseV1>,
) {
    let anchors = heights
        .iter()
        .map(|height| {
            let anchor_height = height - 1;
            let block_hash = if *height == bad_anchor_height {
                fixture_block_hash(anchor_height + 1_000)
            } else {
                fixture_block_hash(anchor_height)
            };
            (
                GlobalThresholdBeaconChainAnchorV1 {
                    height: anchor_height,
                    block_hash,
                },
                crate::beacon::pulse_context_fixture_v1(),
            )
        })
        .collect::<Vec<_>>();
    let (key_record, pulses) = crate::beacon::signed_pulses_fixture_for_roster_and_anchors(
        fixture_network_id(),
        &beacon_signing_keys(),
        &anchors,
        budget,
    );
    let pulses = pulses
        .into_iter()
        .map(|pulse| (pulse.height, pulse))
        .collect();
    (key_record, pulses)
}

/// A committed State holding `pulses`, canonical hashes up to `height` and
/// `NPoS` epochs of [`FIXTURE_EPOCH_LENGTH`] blocks.
fn vrf_fixture_state(
    key_record: &crate::beacon::RetainedFinalizedGlobalThresholdBeaconSessionV1,
    pulses: impl IntoIterator<Item = FinalizedGlobalThresholdBeaconPulseV1>,
    height: u64,
) -> State {
    let mut world = World::new();
    insert_fixture_accounts(&mut world);
    let session_id = key_record.session.session_id;
    world
        .global_beacon_key_sessions
        .insert(session_id, key_record.clone());
    world
        .global_beacon_active_session
        .insert(GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, session_id);
    let mut latest = None;
    for pulse in pulses {
        // A deliberately corrupted signature has no canonical link; the cursor
        // keeps the latest well-formed pulse, which the projection never reads.
        if let Ok(link) = crate::beacon::validate_persisted_global_threshold_beacon_pulse_v1(&pulse)
        {
            latest = Some(link);
        }
        world.global_beacon_pulses.insert(pulse.pulse_id, pulse);
    }
    if let Some(latest) = latest {
        world
            .global_beacon_latest_pulse
            .insert(GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, latest);
    }
    world
        .rebuild_global_beacon_pulse_slots()
        .expect("unique fixture pulse slots");
    {
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("funded parameter fixture block");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(
                SumeragiNposParameters {
                    epoch_length_blocks: NonZeroU64::new(FIXTURE_EPOCH_LENGTH)
                        .expect("non-zero fixture epoch"),
                    // The evidence and slashing windows must fit three epochs.
                    evidence_horizon_blocks: FIXTURE_EPOCH_LENGTH,
                    slashing_delay_blocks: 1,
                    ..SumeragiNposParameters::default()
                }
                .into_custom_parameter(),
            ),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture NPoS parameters");
        parameters.commit();
    }
    let mut state = State::new_with_chain_and_network_id_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        "vrf-setup-snapshot".parse().expect("fixture chain id"),
        fixture_network_id(),
    );
    for block_height in 1..=height {
        state.push_block_hash_for_testing(fixture_block_hash(block_height));
    }
    state
}

/// The eager projection the host used before deferring verification, kept
/// verbatim as the oracle.
fn eager_vrf_epoch_seed_oracle(state: &impl StateReadOnly) -> BTreeMap<u64, [u8; 32]> {
    let Some(epoch_length) = state
        .world()
        .sumeragi_npos_parameters()
        .expect("canonical NPoS parameters")
        .map(|params| params.epoch_length_blocks().get())
    else {
        return BTreeMap::new();
    };
    let maximum_height = u64::try_from(state.height()).unwrap_or(u64::MAX);
    let mut projected = BTreeMap::new();
    let mut conflicted = BTreeSet::new();
    for (_, candidate) in state.world().global_beacon_pulses().iter() {
        let Some(boundary_height) = candidate.height.checked_add(1) else {
            continue;
        };
        if candidate.height > maximum_height
            || boundary_height % epoch_length != 0
            || candidate.finalized_chain_anchor.height.checked_add(1) != Some(candidate.height)
        {
            continue;
        }
        let Some(anchor_index) = candidate
            .finalized_chain_anchor
            .height
            .checked_sub(1)
            .and_then(|height| usize::try_from(height).ok())
        else {
            continue;
        };
        if state.block_hashes().get(anchor_index)
            != Some(&candidate.finalized_chain_anchor.block_hash)
        {
            continue;
        }
        let Ok(pulse) = crate::beacon::verified_persisted_global_threshold_beacon_pulse_v1(
            state.world(),
            state.network_id(),
            candidate,
        ) else {
            continue;
        };
        let successor_epoch = boundary_height / epoch_length;
        let seed = crate::beacon::global_threshold_beacon_npos_successor_seed_v1(
            &pulse,
            boundary_height,
            successor_epoch,
        );
        if projected.insert(successor_epoch, seed).is_some() {
            conflicted.insert(successor_epoch);
        }
    }
    for epoch in conflicted {
        projected.remove(&epoch);
    }
    projected
}

/// Read one epoch through the syscall pair, returning quote, gas and seed.
fn read_vrf_epoch_seed<QS: QueryStateAccess + Default>(
    host: &mut CoreHostImpl<'_, '_, QS>,
    epoch: u64,
) -> (u64, u64, Option<[u8; 32]>) {
    let mut vm = IVM::new(10_000);
    vm.set_register(10, epoch);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, vm.syscall_quote())
        .expect("quote VRF epoch seed");
    let gas = host
        .syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &mut vm)
        .expect("read VRF epoch seed");
    let seed = match vm.register(10) {
        0 => None,
        pointer => Some(
            <[u8; 32]>::try_from(vm.validate_tlv(pointer).expect("seed TLV").payload)
                .expect("32-byte seed"),
        ),
    };
    (quote, gas, seed)
}

const PROBED_EPOCHS: [u64; 9] = [0, 1, 2, 3, 4, 5, 6, 7, u64::MAX];

/// Check eager hydration, deferred hydration and the oracle agree on `state`.
fn assert_vrf_projection_matches_oracle<S>(
    state: &S,
    expected_epochs: &[u64],
) -> BTreeMap<u64, [u8; 32]>
where
    S: QueryStateSource + StateReadOnly,
{
    let oracle = eager_vrf_epoch_seed_oracle(state);
    assert_eq!(
        oracle.keys().copied().collect::<Vec<_>>(),
        expected_epochs,
        "fixture epochs"
    );
    let mut eager = CoreHost::new(seeded_account(1));
    eager
        .set_vrf_epoch_seeds_from_state(state)
        .expect("eager VRF hydration");
    let VrfEpochSeedSource::Scanned(projection) = &eager.vrf_epoch_seeds else {
        panic!("state hydration installs a scanned projection");
    };
    assert_eq!(projection.resolved_seeds(), oracle);
    let mut deferred = CoreHostImpl::new(seeded_account(1));
    deferred.set_query_state_with_vrf_epoch_seeds(
        state,
        vrf_epoch_length_from_state(state).expect("committed NPoS parameters"),
    );
    for epoch in PROBED_EPOCHS {
        let expected = oracle.get(&epoch).copied();
        let gas = ivm::vrf::epoch_seed_gas(expected.is_some());
        assert_eq!(read_vrf_epoch_seed(&mut eager, epoch), (gas, gas, expected));
        assert_eq!(
            read_vrf_epoch_seed(&mut deferred, epoch),
            (gas, gas, expected),
            "deferred epoch {epoch}"
        );
    }
    oracle
}

#[test]
fn vrf_epoch_seed_projection_matches_eager_verification_across_state_changes() {
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    // Heights 5, 8, 11 and 17 close epochs 2, 3, 4 and 6; 6 is no boundary and
    // the boundary pulse at 14 anchors to a noncanonical block.
    let (key_record, pulses) = signed_fixture_pulses(&[5, 6, 8, 11, 14, 17], 14, &budget);
    let earlier = pulses
        .iter()
        .filter(|(height, _)| **height < 17)
        .map(|(_, pulse)| *pulse);
    let first = vrf_fixture_state(&key_record, earlier, 16);
    let view = first.view();
    let first_oracle = assert_vrf_projection_matches_oracle(&view, &[2, 3, 4]);

    // A later State adds epoch 6 and carries a pulse whose stored signature no
    // longer verifies, although every State check still accepts it.
    let mut tampered = pulses[&8];
    tampered.signature[0] ^= 0x01;
    let later_pulses = pulses
        .iter()
        .map(|(height, pulse)| if *height == 8 { tampered } else { *pulse });
    let later = vrf_fixture_state(&key_record, later_pulses, 18);
    let later_view = later.view();
    assert!(
        crate::beacon::persisted_global_threshold_beacon_pulse_session_v1(
            later_view.world(),
            later_view.network_id(),
            &tampered,
        )
        .is_ok()
    );
    let later_oracle = assert_vrf_projection_matches_oracle(&later_view, &[2, 4, 6]);
    assert_eq!(first_oracle[&2], later_oracle[&2]);
    assert_eq!(first_oracle[&4], later_oracle[&4]);

    // The deferred scan dispatches every query-state kind to the same
    // projection; a lightweight query view observes the same seeds.
    let query_view = later.query_view();
    assert_vrf_projection_matches_oracle(&query_view, &[2, 4, 6]);
}

/// M.3 host differential, independent of the unregistered invocation prover.
/// Compare cold and warm reads against the full eager scan on both sides of
/// an intervening State change. All 10,000 cases are replayable from SEED.
#[test]
fn vrf_epoch_seed_differential_denies_cross_epoch_fallback() {
    const SEED: u64 = 0xb1f0_37c0_6000_007e;
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    let (key_record, pulses) = signed_fixture_pulses(&[5, 6, 8, 11, 14, 17], 14, &budget);
    let mut corrupt = pulses[&8];
    corrupt.signature[0] ^= 1;
    let first = vrf_fixture_state(&key_record, pulses.range(..17).map(|(_, pulse)| *pulse), 16);
    let second = vrf_fixture_state(
        &key_record,
        pulses
            .iter()
            .map(|(height, pulse)| if *height == 8 { corrupt } else { *pulse }),
        18,
    );
    let mut cursor = SEED;
    let mut comparisons = 0;
    for (state, epochs, expected_hits) in [(&first, [2, 3, 4], 893), (&second, [2, 4, 6], 894)] {
        let view = state.view();
        let oracle = eager_vrf_epoch_seed_oracle(&view);
        assert_eq!(oracle.keys().copied().collect::<Vec<_>>(), epochs);
        let mut host = CoreHostImpl::new(seeded_account(1));
        host.set_query_state_with_vrf_epoch_seeds(
            &view,
            vrf_epoch_length_from_state(&view).expect("committed NPoS parameters"),
        );
        let mut hits = 0;
        // Bound live guest allocation and exercise repeated r10 publication.
        for _ in 0..50 {
            let mut vm = IVM::new(u64::MAX);
            for case in 0..100 {
                cursor ^= cursor << 13;
                cursor ^= cursor >> 7;
                cursor ^= cursor << 17;
                let epoch = match case {
                    0..=7 => case,
                    8 => u64::MAX,
                    9 => u64::MAX - 1,
                    _ if case % 2 == 0 => cursor % 9,
                    _ => cursor,
                };
                let expected = oracle.get(&epoch);
                let gas = ivm::vrf::epoch_seed_gas(expected.is_some());
                vm.set_register(10, epoch);
                vm.set_register(11, cursor);
                let quote = host
                    .prepare_syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, vm.syscall_quote())
                    .unwrap();
                let charged = host
                    .syscall(ivm_sys::SYSCALL_VRF_EPOCH_SEED, &mut vm)
                    .unwrap();
                assert_eq!(
                    (quote, charged),
                    (gas, gas),
                    "seed={SEED:x} case={comparisons}"
                );
                assert_eq!(vm.register(11), cursor, "seed={SEED:x} case={comparisons}");
                if let Some(seed) = expected {
                    let result = vm.validate_tlv(vm.register(10)).expect("seed TLV");
                    assert_eq!(result.type_id, ivm::PointerType::Blob);
                    assert_eq!(
                        result.payload,
                        seed.as_slice(),
                        "seed={SEED:x} case={comparisons}"
                    );
                    hits += 1;
                } else {
                    assert_eq!(
                        vm.register(10),
                        0,
                        "seed={SEED:x} case={comparisons} epoch={epoch}"
                    );
                }
                comparisons += 1;
            }
        }
        assert_eq!(hits, expected_hits);
    }
    assert_eq!(comparisons, 10_000);
}

#[test]
fn persisted_pulse_halves_compose_to_complete_verification() {
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    let (key_record, pulses) = signed_fixture_pulses(&[5, 8], 0, &budget);
    let mut tampered = pulses[&8];
    tampered.signature[0] ^= 0x01;
    let state = vrf_fixture_state(&key_record, [pulses[&5], tampered], 9);
    let view = state.view();
    let network_id = view.network_id();
    let session = crate::beacon::persisted_global_threshold_beacon_pulse_session_v1(
        view.world(),
        network_id,
        &pulses[&5],
    )
    .expect("stored pulse binds its active session");
    assert!(
        crate::beacon::verify_persisted_global_threshold_beacon_pulse_signature_v1(
            session,
            &pulses[&5],
        )
        .is_ok()
    );
    assert_eq!(
        crate::beacon::verified_persisted_global_threshold_beacon_pulse_v1(
            view.world(),
            network_id,
            &pulses[&5],
        ),
        Ok(pulses[&5])
    );
    let session = crate::beacon::persisted_global_threshold_beacon_pulse_session_v1(
        view.world(),
        network_id,
        &tampered,
    )
    .expect("a stored tampered pulse still passes the State checks");
    assert!(
        crate::beacon::verify_persisted_global_threshold_beacon_pulse_signature_v1(
            session, &tampered,
        )
        .is_err()
    );
    assert!(
        crate::beacon::verified_persisted_global_threshold_beacon_pulse_v1(
            view.world(),
            network_id,
            &tampered,
        )
        .is_err()
    );
    assert!(
        crate::beacon::persisted_global_threshold_beacon_pulse_session_v1(
            view.world(),
            network_id,
            &pulses[&8],
        )
        .is_err(),
        "a pulse that differs from its stored row fails the State checks"
    );
}

#[test]
fn deferred_host_setup_charges_a_representative_contract_identically() {
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    let (key_record, pulses) = signed_fixture_pulses(&[5, 8], 0, &budget);
    let state = vrf_fixture_state(&key_record, pulses.values().copied(), 9);
    let view = state.view();
    let oracle = eager_vrf_epoch_seed_oracle(&view);
    assert_eq!(oracle.keys().copied().collect::<Vec<_>>(), [2, 3]);
    let code = [
        ivm_sys::SYSCALL_VRF_EPOCH_SEED,
        ivm_sys::SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
    ]
    .into_iter()
    .flat_map(|number| ivm::encoding::wide::encode_scall(number).to_le_bytes())
    .chain(ivm::encoding::wide::encode_halt().to_le_bytes())
    .collect::<Vec<_>>();
    let program = build_program(&code);
    let authority = seeded_account(FIXTURE_ACCOUNTS + 1);
    for epoch in [2, 3, 4] {
        // The host as hydrated before: the complete account list and every
        // epoch seed verified up front.
        let mut eager = CoreHost::with_accounts(
            authority.clone(),
            Arc::new(complete_account_snapshot(view.world())),
        );
        for (seed_epoch, seed) in &oracle {
            eager.vrf_epoch_seeds.insert(*seed_epoch, *seed);
        }
        let mut deferred = CoreHostImpl::with_accounts(authority.clone(), view.accounts_snapshot());
        deferred.set_query_state_with_vrf_epoch_seeds(
            &view,
            vrf_epoch_length_from_state(&view).expect("committed NPoS parameters"),
        );
        let mut eager_vm = IVM::new(u64::MAX);
        eager_vm
            .load_program_for_profile(
                &program,
                crate::ivm_test_support::declared_profile(&program),
            )
            .expect("load fixture program");
        eager_vm.set_register(10, epoch);
        eager_vm
            .run_with_host(&mut eager)
            .expect("run with the eager host");
        let mut deferred_vm = IVM::new(u64::MAX);
        deferred_vm
            .load_program_for_profile(
                &program,
                crate::ivm_test_support::declared_profile(&program),
            )
            .expect("load fixture program");
        deferred_vm.set_register(10, epoch);
        deferred_vm
            .run_with_host(&mut deferred)
            .expect("run with the deferred host");
        assert_eq!(eager_vm.remaining_gas(), deferred_vm.remaining_gas());
        assert_eq!(queued_instructions(&eager), queued_instructions(&deferred));
        assert_eq!(eager.next_nft_sequence(), deferred.next_nft_sequence());
    }
}

/// Mean wall time of `run` over `iterations` calls, in microseconds.
fn mean_micros(iterations: u32, mut run: impl FnMut()) -> u128 {
    let start = std::time::Instant::now();
    for _ in 0..iterations {
        run();
    }
    start.elapsed().as_micros() / u128::from(iterations)
}

/// Iterations for cached reads, which take too little time to time in microseconds.
const CACHED_ITERATIONS: u32 = 10_000;

/// Mean wall time of `run` over `iterations` calls, in nanoseconds.
fn mean_nanos(iterations: u32, mut run: impl FnMut()) -> u128 {
    let start = std::time::Instant::now();
    for _ in 0..iterations {
        run();
    }
    start.elapsed().as_nanos() / u128::from(iterations)
}

/// One canonical native verifying-key registry entry.
fn canonical_transfer_key_entry() -> (VerifyingKeyId, VerifyingKeyRecord) {
    let backend = "pipa-r/pasta";
    let key = crate::zk::confidential_v2::confidential_transfer_v2_vk_box()
        .expect("canonical confidential-transfer verifier key");
    let mut record = VerifyingKeyRecord::new_with_owner(
        1,
        crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID.to_owned(),
        None,
        "core",
        iroha_data_model::zk::BackendTag::NativePipaRPasta,
        "vesta",
        Hash::new(crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1)
            .into(),
        crate::zk::hash_vk_bytes(backend, &key.bytes),
    );
    record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    record.max_proof_bytes = 1024 * 1024;
    record.gas_schedule_id = Some("native_pipa_r_default".to_owned());
    record.vk_len = u32::try_from(key.bytes.len()).expect("key length fits u32");
    record.key = Some(key);
    (
        VerifyingKeyId::new(backend, "setup-cost-diagnostic"),
        record,
    )
}

/// Print uncached and cached confidential-root costs for `assets` copies of `template`.
///
/// Each copy retains the newest `retained` roots of the template's history.
fn zk_roots_scaling_diagnostic(template: &ZkAssetState, assets: usize, retained: usize) {
    let mut tree = template.clone();
    tree.root_history
        .drain(..tree.root_history.len() - retained);
    let mut world = World::new();
    for index in 0..assets {
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("setupcost", "universal").expect("fixture domain"),
            format!("asset{index}").parse().expect("fixture asset name"),
        );
        world.zk_assets.insert(asset, tree.clone());
    }
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();
    let uncached = mean_micros(5, || {
        std::hint::black_box(
            crate::state::ivm_zk_roots::project(view.world().zk_assets().iter()).expect("roots"),
        );
    });
    view.ivm_zk_roots_snapshot()
        .expect("warm the view projection");
    let cached_view = mean_nanos(CACHED_ITERATIONS, || {
        std::hint::black_box(view.ivm_zk_roots_snapshot().expect("cached roots"));
    });
    let mut host = CoreHost::new(seeded_account(1));
    let uncached_hydration = mean_micros(5, || {
        host.set_zk_snapshots_from_world(view.world(), &view.zk)
            .expect("uncached hydration");
    });
    let cached_hydration = mean_nanos(CACHED_ITERATIONS, || {
        host.set_zk_snapshots_from_state(&view)
            .expect("cached hydration");
    });
    drop(view);
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(1).expect("first block height"),
        None,
        None,
        0,
        0,
    ));
    let transaction = block.transaction();
    transaction
        .ivm_zk_roots_snapshot()
        .expect("warm the block projection");
    let cached_transaction = mean_nanos(CACHED_ITERATIONS, || {
        std::hint::black_box(transaction.ivm_zk_roots_snapshot().expect("cached roots"));
    });
    println!(
        "zk roots scaling ({assets} assets x {retained} roots): projection uncached {uncached} us, cached view {cached_view} ns, cached transaction {cached_transaction} ns; host ZK hydration uncached {uncached_hydration} us, cached {cached_hydration} ns"
    );
}

#[test]
#[ignore = "timing diagnostic for host-setup snapshots; run with --ignored --nocapture"]
fn host_setup_snapshot_cost_diagnostic() {
    const ACCOUNTS: u32 = 20_000;
    const NULLIFIERS: u32 = 100_000;
    let mut world = World::default();
    for index in 0..ACCOUNTS {
        world.accounts.insert(
            seeded_account(index),
            AccountValue::new(AccountDetails::default()),
        );
    }
    let asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("setupcost", "universal").expect("fixture domain"),
        "asset".parse().expect("fixture asset name"),
    );
    let mut full_history = ZkAssetState::default();
    let leaves = (0_u32..1_024)
        .map(|index| {
            // Small outer bytes keep the leaf canonical in either byte order.
            let mut leaf = [0_u8; 32];
            leaf[0] = 0x01;
            leaf[1..5].copy_from_slice(&index.to_le_bytes());
            leaf[31] = 0x01;
            leaf
        })
        .collect::<Vec<_>>();
    full_history
        .push_commitments(
            &leaves,
            NonZeroUsize::new(leaves.len()).expect("non-zero root history cap"),
        )
        .expect("canonical confidential tree");
    // A 64-root cap retains exactly the newest 64 roots of the same appends.
    let mut zk_state = full_history.clone();
    zk_state.root_history.drain(..leaves.len() - 64);
    for index in 0..NULLIFIERS {
        let mut nullifier = [0_u8; 32];
        nullifier[..4].copy_from_slice(&index.to_le_bytes());
        zk_state.nullifiers.insert(nullifier);
    }
    world.zk_assets.insert(asset, zk_state);
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();

    let accounts_before = mean_micros(20, || {
        std::hint::black_box(Arc::new(complete_account_snapshot(view.world())));
    });
    let accounts_after = mean_micros(20, || {
        std::hint::black_box(create_nfts_for_all_recipient_snapshot(view.world()));
    });
    println!("accounts ({ACCOUNTS}): before {accounts_before} us, after {accounts_after} us");

    let roots_before = mean_micros(20, || {
        let owned = view
            .world()
            .zk_assets()
            .iter()
            .map(|(asset_id, state)| (asset_id.clone(), state.clone()))
            .collect::<BTreeMap<_, _>>();
        std::hint::black_box(crate::state::ivm_zk_roots::project(&owned).expect("roots"));
    });
    let roots_after = mean_micros(20, || {
        std::hint::black_box(
            crate::state::ivm_zk_roots::project(view.world().zk_assets().iter()).expect("roots"),
        );
    });
    view.ivm_zk_roots_snapshot()
        .expect("warm the view projection");
    let roots_cached = mean_nanos(CACHED_ITERATIONS, || {
        std::hint::black_box(view.ivm_zk_roots_snapshot().expect("cached roots"));
    });
    println!(
        "zk roots (1024 leaves, 64 roots, {NULLIFIERS} nullifiers): before {roots_before} us, after {roots_after} us, cached {roots_cached} ns"
    );
    for (assets, retained) in [(1, 64), (1, 1_024), (16, 1_024), (64, 1_024)] {
        zk_roots_scaling_diagnostic(&full_history, assets, retained);
    }

    let (id, record) = canonical_transfer_key_entry();
    CoreHost::prepare_verifying_key(&id, &record).expect("prepare the canonical key");
    let key_before = mean_micros(20, || {
        let owned = record.clone();
        std::hint::black_box(
            crate::zk::validate_and_prepare_verifying_key_record_v1(&id, &owned)
                .expect("validate the canonical key"),
        );
    });
    let key_after = mean_micros(20, || {
        std::hint::black_box(
            CoreHost::prepare_verifying_key(&id, &record).expect("memoized canonical key"),
        );
    });
    println!("verifying key (one record): before {key_before} us, after {key_after} us");

    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    let heights = (1_u64..=12).map(|epoch| epoch * 3 + 2).collect::<Vec<_>>();
    let (key_record, pulses) = signed_fixture_pulses(&heights, 0, &budget);
    let vrf_state = vrf_fixture_state(&key_record, pulses.values().copied(), 40);
    let vrf_view = vrf_state.view();
    assert_eq!(eager_vrf_epoch_seed_oracle(&vrf_view).len(), heights.len());
    let vrf_before = mean_micros(3, || {
        std::hint::black_box(eager_vrf_epoch_seed_oracle(&vrf_view));
    });
    let vrf_scan = mean_micros(3, || {
        let mut host = CoreHost::new(seeded_account(1));
        host.set_vrf_epoch_seeds_from_state(&vrf_view)
            .expect("eager VRF scan");
        std::hint::black_box(host);
    });
    let vrf_deferred = mean_micros(3, || {
        let mut host = CoreHostImpl::new(seeded_account(1));
        host.set_query_state_with_vrf_epoch_seeds(
            &vrf_view,
            vrf_epoch_length_from_state(&vrf_view).expect("committed NPoS parameters"),
        );
        std::hint::black_box(host);
    });
    let vrf_one_epoch = mean_micros(3, || {
        let mut host = CoreHostImpl::new(seeded_account(1));
        host.set_query_state_with_vrf_epoch_seeds(
            &vrf_view,
            vrf_epoch_length_from_state(&vrf_view).expect("committed NPoS parameters"),
        );
        std::hint::black_box(host.vrf_epoch_seed(2));
    });
    let vm_syscall_pair = mean_micros(3, || {
        let mut host = CoreHostImpl::new(seeded_account(1));
        host.set_query_state_with_vrf_epoch_seeds(
            &vrf_view,
            vrf_epoch_length_from_state(&vrf_view).expect("committed NPoS parameters"),
        );
        std::hint::black_box(read_vrf_epoch_seed(&mut host, 2));
    });
    println!(
        "vrf ({} boundary pulses): before {vrf_before} us, scanned setup {vrf_scan} us, deferred setup {vrf_deferred} us, deferred setup + one epoch lookup {vrf_one_epoch} us, deferred setup + fresh IVM + quote/execute pair {vm_syscall_pair} us",
        heights.len()
    );
}

#[test]
fn shared_election_hydration_preserves_tally_bytes_and_gas() {
    let mut world = World::new();
    world.elections.insert(
        "election-1".into(),
        crate::state::ElectionState {
            options: 3,
            finalized: true,
            tally: vec![u128::from(u64::MAX) + 1, 2, 0],
            ..crate::state::ElectionState::default()
        },
    );
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();
    let mut eager = CoreHost::new(seeded_account(1));
    eager
        .set_zk_snapshots_from_world(view.world(), &view.zk)
        .expect("standalone projection");
    let mut cached = CoreHost::new(seeded_account(1));
    cached
        .set_zk_snapshots_from_state(&view)
        .expect("cached projection");
    let mut sibling = CoreHost::new(seeded_account(1));
    sibling
        .set_zk_snapshots_from_state(&view)
        .expect("shared projection");
    assert!(Arc::ptr_eq(&cached.zk_elections, &sibling.zk_elections));
    assert_eq!(*eager.zk_elections, *cached.zk_elections);

    for id in ["election-1", "missing"] {
        let read = |host: &mut CoreHost| {
            let mut vm = IVM::new(10_000);
            let payload = norito::to_bytes(&ivm::zk_verify::VoteGetTallyRequest {
                election_id: id.into(),
            })
            .unwrap();
            let ptr = super::tests::store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
            vm.set_register(10, ptr);
            let quote = host
                .prepare_syscall(ivm_sys::SYSCALL_ZK_VOTE_GET_TALLY, vm.syscall_quote())
                .unwrap();
            let gas = host
                .syscall(ivm_sys::SYSCALL_ZK_VOTE_GET_TALLY, &mut vm)
                .unwrap();
            let response = vm.validate_tlv(vm.register(10)).unwrap().payload.to_vec();
            (quote, gas, response)
        };
        assert_eq!(read(&mut eager), read(&mut cached));
        assert_eq!(read(&mut eager), read(&mut sibling));
    }
}

/// Quote, executed gas or error, and response bytes of one `ZK_ROOTS_GET` call.
type RootsRead = (Result<u64, String>, Result<u64, String>, Option<Vec<u8>>);

fn read_roots(host: &mut CoreHost, asset_id: &str, max: u32) -> RootsRead {
    let mut vm = IVM::new(1_000_000);
    let payload = norito::to_bytes(&ivm::zk_verify::RootsGetRequest {
        asset_id: asset_id.to_owned(),
        max,
    })
    .unwrap();
    let ptr = super::tests::store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
    vm.set_register(10, ptr);
    let quote = host
        .prepare_syscall(ivm_sys::SYSCALL_ZK_ROOTS_GET, vm.syscall_quote())
        .map_err(|error| format!("{error:?}"));
    let gas = host
        .syscall(ivm_sys::SYSCALL_ZK_ROOTS_GET, &mut vm)
        .map_err(|error| format!("{error:?}"));
    let response = gas
        .is_ok()
        .then(|| vm.validate_tlv(vm.register(10)).unwrap().payload.to_vec());
    (quote, gas, response)
}

fn shared_roots_asset(name: &str) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("sharedroots", "universal").expect("fixture domain"),
        name.parse().expect("fixture asset name"),
    )
}

fn shared_roots_tree(leaves: &[[u8; 32]]) -> ZkAssetState {
    let mut tree = ZkAssetState::default();
    tree.push_commitments(
        leaves,
        NonZeroUsize::new(2).expect("non-zero root history cap"),
    )
    .expect("canonical confidential tree");
    tree
}

/// Every request shape reads identical quotes, gas, errors and bytes from both hosts.
fn assert_identical_root_reads(expected: &mut CoreHost, actual: &mut CoreHost) {
    let requests = ["filled", "empty", "added", "missing"]
        .into_iter()
        .map(|name| shared_roots_asset(name).to_string())
        .chain(["not-an-asset-definition".to_owned()]);
    for asset_id in requests {
        for max in [0, 1, 2, u32::MAX] {
            assert_eq!(
                read_roots(expected, &asset_id, max),
                read_roots(actual, &asset_id, max),
                "ZK_ROOTS_GET {asset_id} max={max}"
            );
        }
    }
}

#[test]
fn shared_root_hydration_preserves_root_bytes_and_gas() {
    let mut world = World::new();
    world.zk_assets.insert(
        shared_roots_asset("filled"),
        shared_roots_tree(&[[0x21; 32], [0x22; 32], [0x23; 32]]),
    );
    world
        .zk_assets
        .insert(shared_roots_asset("empty"), ZkAssetState::default());
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let view = state.view();
    let mut eager = CoreHost::new(seeded_account(1));
    eager
        .set_zk_snapshots_from_world(view.world(), &view.zk)
        .expect("standalone projection");
    let mut cached = CoreHost::new(seeded_account(1));
    cached
        .set_zk_snapshots_from_state(&view)
        .expect("cached projection");
    let mut sibling = CoreHost::new(seeded_account(1));
    sibling
        .set_zk_snapshots_from_state(&view)
        .expect("shared projection");
    assert!(Arc::ptr_eq(&cached.zk_roots, &sibling.zk_roots));
    assert_eq!(*eager.zk_roots, *cached.zk_roots);
    assert_identical_root_reads(&mut eager, &mut cached);
    assert_identical_root_reads(&mut eager, &mut sibling);
    drop(view);

    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(1).expect("first block height"),
        None,
        None,
        0,
        0,
    ));
    let mut baseline = CoreHost::new(seeded_account(1));
    baseline
        .set_zk_snapshots_from_state(&block)
        .expect("block projection");
    assert_identical_root_reads(&mut eager, &mut baseline);
    {
        let mut transaction = block.transaction();
        transaction.world.zk_assets.insert(
            shared_roots_asset("filled"),
            shared_roots_tree(&[[0x21; 32], [0x24; 32]]),
        );
        transaction.world.zk_assets.insert(
            shared_roots_asset("added"),
            shared_roots_tree(&[[0x25; 32]]),
        );
        let mut eager_edit = CoreHost::new(seeded_account(1));
        eager_edit
            .set_zk_snapshots_from_world(transaction.world(), transaction.zk())
            .expect("standalone edited projection");
        let mut cached_edit = CoreHost::new(seeded_account(1));
        cached_edit
            .set_zk_snapshots_from_state(&transaction)
            .expect("edited projection");
        assert!(!Arc::ptr_eq(&baseline.zk_roots, &cached_edit.zk_roots));
        assert_eq!(*eager_edit.zk_roots, *cached_edit.zk_roots);
        assert_identical_root_reads(&mut eager_edit, &mut cached_edit);

        // An invalid edit is rejected without replacing the installed snapshot.
        let mut invalid = shared_roots_tree(&[[0x21; 32]]);
        invalid.root_history.insert(0, [0x66; 32]);
        transaction
            .world
            .zk_assets
            .insert(shared_roots_asset("empty"), invalid);
        let installed = Arc::clone(&cached_edit.zk_roots);
        assert!(matches!(
            cached_edit.set_zk_snapshots_from_state(&transaction),
            Err(ivm::VMError::Trap(VmTrap::NoritoInvalid))
        ));
        assert!(Arc::ptr_eq(&installed, &cached_edit.zk_roots));
        // Dropping the transaction rolls every tree edit back.
    }
    let mut restored = CoreHost::new(seeded_account(1));
    restored
        .set_zk_snapshots_from_state(&block)
        .expect("restored block projection");
    assert!(Arc::ptr_eq(&baseline.zk_roots, &restored.zk_roots));
    assert_identical_root_reads(&mut eager, &mut restored);
}
