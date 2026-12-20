// A frozen settlement snapshot still reproduces its exact bytes, governance digests and
// World root. The account commitment cutover retired its native implementation. Test
// startup refusal separately from the historical data and current-release restore.
//
// `tests/fixtures/private_settlement_rotated_pool_world.json` is the canonical World
// snapshot JSON of a default World holding one governed pool after one rotation (current
// revision 2 with prior revision 1), its pool and root rows, and the World state
// accumulator captured from that World. It was captured at base commit 89748a4b0c by the
// temporary printer patch `core-printer.patch`, sha256 00b99455259d4da3f7d453ecaf16bc9b3c2979ebddf1a33fa4fee49522f4a594, which was never
// committed. The printer ran twice at the base with byte-identical output. No input used
// live entropy: auditor signing keys came from fixed Ed25519 seeds, auditor encryption keys
// from fixed public bytes, and every height, salt, identifier and commitment was fixed. The
// constants below come from the base, including the active instruction implementation.
// The base code computed the audit policy digests over the base policy layout.
//
// Recapture rule: do not regenerate this snapshot at a later revision. Recapture it with
// the saved printer at a new series base only if the zero-drift layout control shows a
// World layout change at that base.
//
// The snapshot is the full `to_json` form of the base World, so it holds every member the
// base had, installed or not. The controller, priced swap, SCCP risk and public padding tables
// are uninstalled under the base selection and absent from the snapshot. The test
// reads each such member as its empty default and re-encodes the World without it, as a
// release reads a snapshot written before the addition (`specs/live_runtime_upgrades.md`
// §5.5).

const BASE_WORLD: &str =
    include_str!("../../tests/fixtures/private_settlement_rotated_pool_world.json");
const BASE_INSTRUCTION_IMPLEMENTATION: &str =
    "5587bdd3551853f2939ab29867d92750c117ce001292fd4fb604ddd62e0088e1";
const BASE_POOL_KEY: &str = "4e525430000011e2759b6a67ce2d302bfa33fcb3bb0d0054000000000000005548b0a0f14b4b4702310908290000000000000005042900000020290862985304ae5405874a56ad9f595928c7fe6322e2f5e78621434c536b7a7f21205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
const BASE_GOVERNANCE_ROW: &str = "4e52543000004ed0528dd8830465dd26a968d67d2a31004a01000000000000cc1cd765c279ee86020101310908290000000000000005042900000020290862985304ae5405874a56ad9f595928c7fe6322e2f5e78621434c536b7a7f21205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a20128721545920052814ebad04402702900490a67092298e853cb5e88692bced35209d06c9a491f1a8fe2b9000acc43dd6f91a9aae7bb06e07e1a2d11740c49a2da30802000000000000001408020000000000000008f4010000000000000100201876733d3268561ecdde293f74add84888b59eac4165561cc9073b022ac8f5157201000000000000006920192ee3eee3256c80820a4145b130132473ba831c14fd1e04a09045998c8cdba90801000000000000001d0801000000000000000805000000000000000a0108f40100000000000020cf344d868e32f0b9b053938a706a4dc5005230f88f5b7c9c4b1a8d2f03479825";
const BASE_POOL_ROW: &str = "4e525430000003bde7af1004efd7b809366cece7b60100f7000000000000002feb9b0ced8d0047020101310908290000000000000005042900000020290862985304ae5405874a56ad9f595928c7fe6322e2f5e78621434c536b7a7f21205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a201876733d3268561ecdde293f74add84888b59eac4165561cc9073b022ac8f51508010000000000000021203d324d0724df83772a6be99b7e9119f6a94be43d64fa7907e0f21447efec954a080100000000000000420140018a01a301b201c601d40103011c01ab01c5010c019301800192017a0183013c01dc01f1012701450119014b012801eb014e017601d90186014101f901130140080000000000000000";
const BASE_ROOT_KEY: &str = "4e5254300000526440b3d77882d171e54fcd30b1d26e008000000000000000bb6143071718113b0254310908290000000000000005042900000020290862985304ae5405874a56ad9f595928c7fe6322e2f5e78621434c536b7a7f21205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a08010000000000000021203d324d0724df83772a6be99b7e9119f6a94be43d64fa7907e0f21447efec954a";
const BASE_ROOT_PROVENANCE: &str = "4e5254300000698dc31d119750579c2eec89793b0ad6002e0000000000000027adfcad522e3f9b020000000020cf344d868e32f0b9b053938a706a4dc5005230f88f5b7c9c4b1a8d2f03479825080500000000000000";
const BASE_HEAD_EPOCH: u64 = 1;
const BASE_HEAD_ROOT: &str = "4e525430000028b4c5bb4e0396c057d3c4220f7fa2c7002100000000000000d7509e8f99288ecb02203d324d0724df83772a6be99b7e9119f6a94be43d64fa7907e0f21447efec954a";
const BASE_FIRST_AUDIT_POLICY_DIGEST: &str =
    "192ee3eee3256c80820a4145b130132473ba831c14fd1e04a09045998c8cdba9";
const BASE_FIRST_GOVERNANCE_DIGEST: &str =
    "cf344d868e32f0b9b053938a706a4dc5005230f88f5b7c9c4b1a8d2f03479825";
const BASE_SECOND_AUDIT_POLICY_DIGEST: &str =
    "9d06c9a491f1a8fe2b9000acc43dd6f91a9aae7bb06e07e1a2d11740c49a2da3";
const BASE_SECOND_GOVERNANCE_DIGEST: &str =
    "1876733d3268561ecdde293f74add84888b59eac4165561cc9073b022ac8f515";
const BASE_FIRST_GOVERNANCE_RECORD: &str = "4e52543000008829e8a5acfad0a4c6796e3d3ae08249002401000000000000d7ae0a5f20a743cc0281020101310908290000000000000005042900000020290862985304ae5405874a56ad9f595928c7fe6322e2f5e78621434c536b7a7f21205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a200105010e016801ba016d019a0147019401a7015f0169013101ff01590135012f205b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b20128721545920052814ebad04402702900490a67092298e853cb5e88692bced3520192ee3eee3256c80820a4145b130132473ba831c14fd1e04a09045998c8cdba90801000000000000001d0801000000000000000805000000000000000a0108f40100000000000020cf344d868e32f0b9b053938a706a4dc5005230f88f5b7c9c4b1a8d2f03479825";
const BASE_SECOND_GOVERNANCE_RECORD: &str = "4e52543000008829e8a5acfad0a4c6796e3d3ae08249001b01000000000000da1ffceea42506f602f8010101310908290000000000000005042900000020290862985304ae5405874a56ad9f595928c7fe6322e2f5e78621434c536b7a7f21205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a200105010e016801ba016d019a0147019401a7015f0169013101ff01590135012f205b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b5b20128721545920052814ebad04402702900490a67092298e853cb5e88692bced35209d06c9a491f1a8fe2b9000acc43dd6f91a9aae7bb06e07e1a2d11740c49a2da30802000000000000001408020000000000000008f4010000000000000100201876733d3268561ecdde293f74add84888b59eac4165561cc9073b022ac8f515";
const BASE_WORLD_ENTRIES: u64 = 808;
const BASE_WORLD_ROOT: &str = "4d54beb08ed06e4d68d1684da754ac254581902417bb79ec4b767679a71bd369";

/// Read every member the snapshot's selection does not install and the snapshot leaves out
/// as its empty default, and return those members: the World members added after the base.
fn omit_members_added_after_the_base(map: &mut SnapshotJsonMap<'_>) -> Vec<&'static str> {
    let selection: Cell<iroha_data_model::runtime::definition::RootSelectionV1> = map
        .get("runtime_selection")
        .expect("the base World holds its selection")
        .decode_canonical("runtime_selection")
        .expect("the base selection decodes");
    let uninstalled = crate::runtime::uninstalled_world_members(selection.view().get())
        .expect("the base selection resolves");
    let mut added = Vec::new();
    for member in uninstalled.members {
        if !map.contains_key(member) {
            let default =
                world_member_default(member).expect("an added member has an empty default");
            map.omitted.push((member, default));
            added.push(member);
        }
    }
    added
}

/// `world` as `to_json` writes it, less the top-level members in `added`.
fn written_without(world: &World, added: &[&str]) -> String {
    let encoded = json::to_json(world).expect("re-serialize the restored World");
    let members = json_object_members(&encoded).expect("the World is one JSON object");
    for &member in added {
        let restored = members
            .iter()
            .find_map(|&(key, raw)| (key == member).then_some(raw));
        assert_eq!(
            restored,
            Some(world_member_default(member).expect("an added member has an empty default")),
            "uninstalled {member} must be empty before omission"
        );
    }
    let written: Vec<String> = members
        .iter()
        .filter(|(key, _)| !added.contains(key))
        .map(|(key, raw)| format!("\"{key}\":{raw}"))
        .collect();
    format!("{{{}}}", written.join(","))
}

fn hex32(hash: Hash) -> String {
    hex::encode(<[u8; 32]>::from(hash))
}

fn frame_hex<T: norito::NoritoSerialize>(value: &T) -> String {
    hex::encode(norito::to_bytes(value).expect("canonical frame"))
}

/// Keep the exact frozen World fields available for both startup and data checks.
fn frozen_pool_fields() -> (SnapshotJsonMap<'static>, Vec<&'static str>) {
    let mut map = SnapshotJsonMap::parse_world_fixture(BASE_WORLD).expect("parse the base World");
    let mut added = omit_members_added_after_the_base(&mut map);
    added.sort_unstable();
    // Name every addition after the base, so a new one is reviewed here.
    assert_eq!(
        added,
        [
            "account_controllers",
            "priced_settlement_bundles",
            "private_settlement_padding",
            "private_swap_head_locks",
            "private_swap_pools",
            "private_swap_transitions",
            "sccp_release_at",
            "sccp_risk",
        ],
        "the World members added after the base"
    );
    (map, added)
}

#[test]
fn rotated_pool_startup_refuses_the_retired_native_definition() {
    // iroha.baseline at the series base. The account commitment cutover
    // changes its identity (specs/account_id_commitment.md §9.2).
    const BASE_NATIVE: &str = "5587bdd3551853f2939ab29867d92750c117ce001292fd4fb604ddd62e0088e1";
    let ivm = IVM::new(0);
    let (map, _) = frozen_pool_fields();
    let result = parse_world(
        &iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        map,
        &IvmSeed {
            ivm: &ivm,
            _marker: PhantomData,
        },
    );
    match result {
        Err(StateRestoreError::RuntimeUnsupported(id)) => {
            assert_eq!(hex::encode(id.0), BASE_NATIVE)
        }
        Err(error) => panic!("unexpected refusal of frozen World: {error}"),
        Ok(_) => panic!("retired native definition accepted at startup"),
    }
}

#[test]
fn rotated_pool_world_from_base_replays() {
    let ivm = IVM::new(0);
    let (map, added) = frozen_pool_fields();
    // Only inspect the frozen projection here. Startup support is checked above.
    let mut restored = decode_world_fields(
        &iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        map,
        &IvmSeed {
            ivm: &ivm,
            _marker: PhantomData,
        },
    )
    .map_err(crate::state::deserialize::snapshot_format_error_for_test)
    .expect("the base World fields decode");
    assert!(restored.account_controllers.view().is_empty());
    assert!(restored.private_settlement_padding.view().is_empty());
    assert!(restored.sccp_release_at.view().is_empty());
    assert!(restored.sccp_risk.view().is_empty());
    assert_eq!(
        written_without(&restored, &added),
        BASE_WORLD,
        "the base World re-encodes byte for byte"
    );

    assert_rotated_pool(&restored);

    // The restricted records behind both revisions still self-authenticate: their
    // governance digests recompute to the base values bound in the restored lineage.
    for (record, digest) in [
        (BASE_FIRST_GOVERNANCE_RECORD, BASE_FIRST_GOVERNANCE_DIGEST),
        (BASE_SECOND_GOVERNANCE_RECORD, BASE_SECOND_GOVERNANCE_DIGEST),
    ] {
        let bytes = hex::decode(record).expect("base record hex");
        let decoded: iroha_data_model::nexus::PrivateSettlementPoolGovernanceV1 =
            norito::decode_from_bytes(&bytes).expect("the base restricted record decodes");
        decoded
            .validate()
            .expect("the base restricted record self-authenticates");
        assert_eq!(
            hex32(
                decoded
                    .computed_governance_digest()
                    .expect("recompute the governance digest")
            ),
            digest
        );
        assert_eq!(
            norito::to_bytes(&decoded).expect("re-encode the base record"),
            bytes,
            "the base restricted record re-encodes byte for byte"
        );
    }

    // Recompute the complete World state root from the restored rows.
    let block = restored.block();
    let captured =
        WorldStateAccumulator::capture(&block).expect("cold capture of the restored World");
    assert_eq!(
        &captured,
        block.state_accumulator.get(),
        "the base accumulator still describes the restored World"
    );
    assert_eq!(captured.entries(), BASE_WORLD_ENTRIES);
    assert_eq!(
        hex32(
            captured
                .root(block.runtime_selection.get())
                .expect("World root under the stored selection")
        ),
        BASE_WORLD_ROOT,
        "the World state root of the base snapshot is unchanged"
    );
}

#[test]
fn rotated_pool_world_from_base_replays_with_current_selection() {
    use crate::state::world_projection::WorldStateAccumulator;

    // Start with a fresh World. Only the three pinned settlement tables are test inputs.
    let mut source =
        SnapshotJsonMap::parse_world_fixture(BASE_WORLD).expect("parse the base World");
    let mut current = World::default();
    current.private_settlement_governance =
        take_required(&mut source, "private_settlement_governance").unwrap();
    current.private_settlement_pools =
        take_required(&mut source, "private_settlement_pools").unwrap();
    current.private_settlement_roots =
        take_required(&mut source, "private_settlement_roots").unwrap();
    let captured = WorldStateAccumulator::capture(&current.block()).expect("capture current World");
    current.state_accumulator = Cell::new(captured);
    let encoded = json::to_json(&current).expect("encode supported World");
    let ivm = IVM::new(0);
    let restored = parse_world(
        &iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        SnapshotJsonMap::parse_world_fixture(&encoded).expect("parse supported World"),
        &IvmSeed {
            ivm: &ivm,
            _marker: PhantomData,
        },
    )
    .expect("the current release restores the populated pool");
    assert_rotated_pool(&restored);
    assert_eq!(json::to_json(&restored).unwrap(), encoded);
    let block = restored.block();
    assert_eq!(
        &WorldStateAccumulator::capture(&block).expect("recapture restored World"),
        block.state_accumulator.get()
    );
}

fn assert_rotated_pool(restored: &World) {
    let governance = restored.private_settlement_governance.view();
    let pools = restored.private_settlement_pools.view();
    let roots = restored.private_settlement_roots.view();
    assert_eq!(
        (governance.len(), pools.len(), roots.len()),
        (1, 1, 1),
        "one governed pool, one pool row and one root row"
    );
    let (key, projection) = governance.iter().next().expect("governance row");
    let (pool_key, pool) = pools.iter().next().expect("pool row");
    let (root_key, provenance) = roots.iter().next().expect("root row");
    assert_eq!(frame_hex(key), BASE_POOL_KEY);
    assert_eq!(pool_key, key);
    assert_eq!(frame_hex(projection), BASE_GOVERNANCE_ROW);
    assert_eq!(frame_hex(pool), BASE_POOL_ROW);
    assert_eq!(frame_hex(root_key), BASE_ROOT_KEY);
    assert_eq!(frame_hex(provenance), BASE_ROOT_PROVENANCE);

    // The restored lineage carries the base digests: revision 2 is current and
    // revision 1 is its only prior revision, which also authorized the origin root.
    assert_eq!(projection.lifecycle.governance_revision, 2);
    assert_eq!(
        hex32(projection.audit_policy_digest),
        BASE_SECOND_AUDIT_POLICY_DIGEST
    );
    assert_eq!(
        hex32(projection.governance_digest),
        BASE_SECOND_GOVERNANCE_DIGEST
    );
    assert_eq!(projection.prior_revisions.len(), 1);
    let prior = projection.prior_revisions[0];
    assert_eq!(prior.lifecycle.governance_revision, 1);
    assert_eq!(
        hex32(prior.audit_policy_digest),
        BASE_FIRST_AUDIT_POLICY_DIGEST
    );
    assert_eq!(hex32(prior.governance_digest), BASE_FIRST_GOVERNANCE_DIGEST);
    assert_eq!(
        pool.restricted_pool_policy_digest,
        projection.governance_digest
    );
    assert!(matches!(
        provenance,
        PrivateSettlementRootProvenanceV1::Governance {
            governance_digest,
            admitted_at_height: 5,
        } if *governance_digest == prior.governance_digest
    ));
    let (head_epoch, head_root) = restored
        .view()
        .private_settlement_pool_head_v1(key.route, key.pool_id)
        .expect("restored pool head");
    assert_eq!(head_epoch, BASE_HEAD_EPOCH);
    assert_eq!(frame_hex(&head_root), BASE_HEAD_ROOT);
    drop((governance, pools, roots));

    // The restricted records behind both revisions still self-authenticate: their
    // governance digests recompute to the base values bound in the restored lineage.
    for (record, digest) in [
        (BASE_FIRST_GOVERNANCE_RECORD, BASE_FIRST_GOVERNANCE_DIGEST),
        (BASE_SECOND_GOVERNANCE_RECORD, BASE_SECOND_GOVERNANCE_DIGEST),
    ] {
        let bytes = hex::decode(record).expect("base record hex");
        let decoded: iroha_data_model::nexus::PrivateSettlementPoolGovernanceV1 =
            norito::decode_from_bytes(&bytes).expect("the base restricted record decodes");
        decoded
            .validate()
            .expect("the base restricted record self-authenticates");
        assert_eq!(
            hex32(
                decoded
                    .computed_governance_digest()
                    .expect("recompute the governance digest")
            ),
            digest
        );
        assert_eq!(
            norito::to_bytes(&decoded).expect("re-encode the base record"),
            bytes,
            "the base restricted record re-encodes byte for byte"
        );
    }

    // Recompute the complete World state root from the restored rows.
    let block = restored.block();
    let captured = crate::state::world_projection::WorldStateAccumulator::capture(&block)
        .expect("cold capture of the restored World");
    assert_eq!(
        &captured,
        block.state_accumulator.get(),
        "the base accumulator still describes the restored World"
    );
    assert_eq!(captured.entries(), BASE_WORLD_ENTRIES);
    assert_eq!(
        hex32(
            captured
                .root(block.runtime_selection.get())
                .expect("World root under the stored selection")
        ),
        BASE_WORLD_ROOT,
        "the World state root of the base snapshot is unchanged"
    );
    drop(block);

    // A newly constructed World selects this release. Exercise ordinary restore
    // with the same three settlement tables, without importing any old selection.
    let mut current = World::default();
    std::mem::swap(
        &mut current.private_settlement_governance,
        &mut restored.private_settlement_governance,
    );
    std::mem::swap(
        &mut current.private_settlement_pools,
        &mut restored.private_settlement_pools,
    );
    std::mem::swap(
        &mut current.private_settlement_roots,
        &mut restored.private_settlement_roots,
    );
    {
        let mut block = current.block();
        let captured = crate::state::world_projection::WorldStateAccumulator::capture(&block)
            .expect("capture current World");
        *block.state_accumulator.get_mut() = captured;
        block.commit();
    }
    let reopened = decode_world_component_for_testing(&current)
        .expect("restore rotated pool rows under the current selection");
    assert_eq!(
        json::to_json(&reopened).unwrap(),
        json::to_json(&current).unwrap(),
        "current rotated-pool World re-encodes byte for byte"
    );
}
