//! Offline donor and installed projections, using disposable keys only.

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    asset::AssetId,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
};

use super::*;
use crate::{AdoptionRekey, predecessor_id_bytes, retired_literal};

struct Inventory {
    anchor: TairaCheckpoint,
    accounts: AccountTable,
    authorities: Vec<(&'static str, String)>,
    registration: KagemushaWalletLedgerKeyV1,
    source: BpngState<Vec<u8>>,
    installed: BpngState<AccountIdBytes>,
    controllers: BTreeMap<AccountIdBytes, AccountController>,
}

impl Inventory {
    fn prepare(&self) -> Result<BpngCheckpoint, BpngError> {
        let pins: Vec<_> = self
            .authorities
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        BpngCheckpoint::prepare(
            &self.anchor,
            &self.accounts,
            &pins,
            self.registration,
            self.source.clone(),
        )
    }

    fn reconcile(&self, expected: &BpngCheckpoint) -> Result<(), BpngError> {
        expected.reconcile(self.installed.clone(), &self.controllers)
    }
}

fn inventory() -> Inventory {
    let subjects: Vec<_> = (1..=15)
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                .into_parts()
                .0;
            predecessor_id_bytes(&AccountController::single(key)).unwrap()
        })
        .collect();
    let aliases = AUTHORITY_ALIASES
        .into_iter()
        .zip([0, 1, 1, 2, 2, 2, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14])
        .map(|(name, i)| (name, subjects[i].clone()))
        .collect();
    fixture(aliases)
}

fn fixture(aliases: Vec<(&'static str, Vec<u8>)>) -> Inventory {
    let anchor = TairaCheckpoint {
        chain_id: TAIRA_CHAIN_ID_V1.into(),
        network: TAIRA_NETWORK_ID_V1,
        height: 22_291,
        block_hash: [7; 32],
        world_root: [8; 32],
    };
    let route = KinaRoute {
        definition: AssetDefinitionId::parse_address_literal(KINA).unwrap(),
        alias: "kina#bpng".into(),
        registration: hex::decode(REGISTRATION).unwrap().try_into().unwrap(),
        dataspace: DATASPACE,
        lane: 5,
        scale: SCALE,
        policy: AssetBalancePolicy::Global,
    };
    let authorities = aliases
        .iter()
        .map(|(name, id)| (*name, retired_literal(id, PREFIX).unwrap()))
        .collect();
    let accounts = AdoptionRekey::new()
        .account_table(aliases.iter().map(|(_, id)| id.clone()), PREFIX)
        .unwrap();
    let controllers = accounts
        .rows()
        .iter()
        .map(|r| (r.new_id, retired_controller(&r.retired).unwrap()))
        .collect();
    let registration = KagemushaWalletLedgerKeyV1::from_parts(1, [1; 32], [2; 32], [0; 32]);
    let payout = KagemushaWalletLedgerKeyV1::from_parts(4, [1; 32], [3; 32], [0; 32]);
    let source = BpngState {
        predecessor: anchor.clone(),
        owner: aliases[1].1.clone(),
        supply: "12.35".parse().unwrap(),
        balances: [(12, "10.02"), (13, "2.33")]
            .into_iter()
            .map(|(i, n)| {
                (
                    route.definition.clone(),
                    aliases[i].1.clone(),
                    AssetBalanceScope::Global,
                    n.parse().unwrap(),
                )
            })
            .collect(),
        route,
        aliases: aliases
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
        // The comparator treats already authenticated wallet records as opaque bytes.
        wallet: vec![(registration, vec![1]), (payout, vec![2])],
    };
    let installed = BpngState {
        predecessor: anchor.clone(),
        route: source.route.clone(),
        owner: accounts.new_id(&source.owner).unwrap(),
        supply: source.supply.clone(),
        balances: source
            .balances
            .iter()
            .rev()
            .map(|(def, a, s, n)| (def.clone(), accounts.new_id(a).unwrap(), *s, n.clone()))
            .collect(),
        aliases: source
            .aliases
            .iter()
            .map(|(name, a)| (name.clone(), accounts.new_id(a).unwrap()))
            .collect(),
        wallet: source.wallet.iter().rev().cloned().collect(),
    };
    Inventory {
        anchor,
        accounts,
        authorities,
        registration,
        source,
        installed,
        controllers,
    }
}

fn proof(height: u64) -> SumeragiFinalityProof {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../fixtures/sumeragi/taira-adoption/{height}.norito"
    ));
    let bytes = std::fs::read(path).unwrap();
    norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

fn pin(s: &str) -> [u8; 32] {
    hex::decode(s).unwrap().try_into().unwrap()
}

fn original_cut() -> TairaCheckpoint {
    TairaCheckpoint {
        chain_id: TAIRA_CHAIN_ID_V1.into(),
        network: TAIRA_NETWORK_ID_V1,
        height: 2,
        block_hash: pin("e5001af7e0019d6c2082c614e6ff446565275828751024ae656c248a9aea60dd"),
        world_root: pin("e53f91b49a3f3f6255d9377da8a4662021d581d42d27caccc6367da652ad5fbf"),
    }
}

fn check_cut(
    anchor: &TairaCheckpoint,
    next: &SumeragiFinalityProof,
) -> Result<PublishedTairaCut, BpngError> {
    let mut walk = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    walk.advance(&proof(2)).unwrap();
    anchor.verify_published(
        walk,
        pin("49b89168da28902aaa0cbef25949b8d406d9d446ebbca4cd8279b54f12207fab"),
        next,
        pin("8d4d0dc92f7c8762b7cf5bebb162dae2e240293e442b275a76cb419d70d5d113"),
        pin("6895d28e7179cf4b9a5a84bbf4f677dadd5beb5f3b2192ac0cfb921a606cfa9e"),
    )
}

#[test]
fn publication_needs_the_exact_predecessor_and_authenticated_successor() {
    let mut bad = original_cut();
    bad.world_root[0] ^= 1;
    assert_eq!(
        check_cut(&bad, &proof(3)).err(),
        Some(BpngError::Checkpoint)
    );
    let mut bad = original_cut();
    bad.block_hash[0] ^= 1;
    assert_eq!(
        check_cut(&bad, &proof(3)).err(),
        Some(BpngError::Checkpoint)
    );
    let mut successor = proof(3);
    successor.committee.swap(0, 1);
    assert_eq!(
        check_cut(&original_cut(), &successor).err(),
        Some(BpngError::Checkpoint)
    );
    assert_eq!(
        check_cut(&original_cut(), &proof(31)).err(),
        Some(BpngError::Checkpoint)
    );
}

#[test]
fn stages_typed_buckets_and_preserves_originals_before_separate_read_back() {
    // Exercise the real 1..3 archive boundary with a synthetic ledger projection.
    // No historical BPNG state or deployment authority is asserted by this test.
    let anchor = original_cut();
    let cut = check_cut(&anchor, &proof(3)).unwrap();
    let mut rows = inventory();
    let pins: Vec<_> = rows
        .authorities
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    let stage = |source| cut.stage_bpng(&rows.accounts, &pins, rows.registration, source);
    assert_eq!(
        stage(rows.source.clone()).err(),
        Some(BpngError::Checkpoint)
    );
    rows.source.predecessor = anchor.clone();
    rows.installed.predecessor = anchor;
    let mut duplicate = rows.source.clone();
    duplicate.wallet.push(duplicate.wallet[0].clone());
    assert_eq!(stage(duplicate).err(), Some(BpngError::Wallet));
    let mut broken = rows.source.clone();
    broken.balances[0].1.clear();
    assert_eq!(stage(broken).err(), Some(BpngError::Controller));

    let staged = stage(rows.source.clone()).unwrap();
    let observed = &rows.installed;
    let (route, owner, supply) = staged.definition();
    assert_eq!(route, &observed.route);
    assert_eq!(owner, AccountId::from_id_bytes(observed.owner));
    assert_eq!(supply, &observed.supply);
    assert_eq!(
        staged.controllers().collect::<BTreeMap<_, _>>(),
        rows.controllers
            .iter()
            .map(|(&id, c)| (AccountId::from_id_bytes(id), c))
            .collect()
    );
    assert_eq!(
        staged.balances().collect::<BTreeMap<_, _>>(),
        observed
            .balances
            .iter()
            .map(|(d, a, s, n)| (
                AssetId::with_scope(d.clone(), AccountId::from_id_bytes(*a), *s),
                n
            ))
            .collect()
    );
    assert_eq!(
        staged.aliases().collect::<BTreeMap<_, _>>(),
        observed
            .aliases
            .iter()
            .map(|(name, id)| (name.as_str(), AccountId::from_id_bytes(*id)))
            .collect()
    );
    assert_eq!(staged.wallet(), &observed.wallet.iter().cloned().collect());
    let expected = staged.into_checkpoint();
    rows.reconcile(&expected).unwrap();
    rows.installed.wallet[0].1.push(0);
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Wallet));
}

#[test]
fn same_checkpoint_reconciles_in_any_order_but_a_different_cut_fails() {
    let mut rows = inventory();
    let expected = rows.prepare().unwrap();
    rows.reconcile(&expected).unwrap();
    rows.installed.predecessor.world_root[3] ^= 1;
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Checkpoint));
    rows.source.predecessor.height -= 1;
    assert_eq!(rows.prepare().err(), Some(BpngError::Checkpoint));
    rows.anchor = rows.source.predecessor.clone();
    rows.anchor.network[0] ^= 1;
    rows.source.predecessor = rows.anchor.clone();
    assert_eq!(rows.prepare().err(), Some(BpngError::Checkpoint));
}

#[test]
fn rejects_foreign_route_or_holding_and_unrepresentable_or_unbalanced_supply() {
    let mut rows = inventory();
    let pristine = rows.source.clone();
    rows.source.route.lane = 4;
    assert_eq!(rows.prepare().err(), Some(BpngError::Definition));
    rows.source = pristine.clone();
    rows.source.route.policy = AssetBalancePolicy::DataspaceRestricted;
    assert_eq!(rows.prepare().err(), Some(BpngError::Definition));
    rows.source = pristine.clone();
    rows.source.balances[0].2 = AssetBalanceScope::Dataspace(DATASPACE.into());
    assert_eq!(rows.prepare().err(), Some(BpngError::Balance));
    rows.source = pristine.clone();
    rows.source.balances[0].3 = "10.021".parse().unwrap();
    rows.source.supply = "12.351".parse().unwrap();
    assert_eq!(rows.prepare().err(), Some(BpngError::Balance));
    rows.source = pristine.clone();
    rows.source.balances[1].3 = Quantity::zero();
    assert_eq!(rows.prepare().err(), Some(BpngError::Balance));
    rows.source = pristine;
    rows.source.supply = Quantity::zero();
    assert_eq!(rows.prepare().err(), Some(BpngError::Supply));
}

#[test]
fn total_alone_does_not_authorize_redistribution_or_new_buckets() {
    let mut rows = inventory();
    let expected = rows.prepare().unwrap();
    let original = rows.installed.clone();
    rows.installed.balances[0].3 = "2.34".parse().unwrap();
    rows.installed.balances[1].3 = "10.01".parse().unwrap();
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Balance));
    rows.installed = original.clone();
    rows.installed.balances[0].1 = rows.installed.owner;
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Balance));
    rows.installed = original.clone();
    rows.installed.balances.push(original.balances[0].clone());
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Balance));
    rows.installed = original;
    rows.installed.balances.pop();
    rows.installed.supply = "2.33".parse().unwrap();
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Balance));
}

#[test]
fn authority_manifest_and_even_nonholder_controllers_must_match() {
    let mut rows = inventory();
    let expected = rows.prepare().unwrap();
    let original = rows.installed.clone();
    rows.installed.aliases[12].1 = rows.installed.owner;
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Authority));
    rows.installed = original;
    rows.controllers.remove(&rows.installed.aliases[0].1);
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Controller));
    rows.source.aliases[12].1 = rows.source.owner.clone();
    assert_eq!(rows.prepare().err(), Some(BpngError::Authority));
    rows.source.aliases.remove(12);
    rows.authorities.remove(12);
    assert_eq!(rows.prepare().err(), Some(BpngError::Authority));
}

#[test]
fn a_lost_payout_or_substituted_registration_blocks_the_upgrade() {
    let mut rows = inventory();
    let expected = rows.prepare().unwrap();
    let original = rows.installed.clone();
    rows.installed.wallet[0].1[0] ^= 1;
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Wallet));
    rows.installed = original.clone();
    rows.installed.wallet.remove(0);
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Wallet));
    rows.installed = original;
    rows.installed.wallet.push(rows.installed.wallet[0].clone());
    assert_eq!(rows.reconcile(&expected), Err(BpngError::Wallet));
    rows.registration = rows.source.wallet[1].0;
    assert_eq!(rows.prepare().err(), Some(BpngError::Wallet));
    rows.registration = rows.source.wallet[0].0;
    rows.source.wallet.remove(0);
    assert_eq!(rows.prepare().err(), Some(BpngError::Wallet));
}

#[test]
fn runtime_pins_preflight_checks_route_network_and_authority_controllers() {
    let fixture = inventory();
    let mut pins: Vec<_> = fixture
        .authorities
        .iter()
        .map(|(alias, id)| (*alias, id.as_str()))
        .collect();
    let mut route = fixture.source.route;
    let check = |route: &KinaRoute, prefix, pins: &[(&str, &str)]| {
        check_runtime_pins(TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1, prefix, route, pins)
    };
    assert_eq!(check(&route, PREFIX, &pins), Ok(15));
    assert_eq!(check(&route, PREFIX + 1, &pins), Err(BpngError::Checkpoint));
    route.lane += 1;
    assert_eq!(check(&route, PREFIX, &pins), Err(BpngError::Definition));
    route.lane -= 1;
    pins[0] = pins[1];
    assert_eq!(check(&route, PREFIX, &pins), Err(BpngError::Authority));
}

#[test]
fn recovery_rejects_a_generic_published_checkpoint() {
    let cut = check_cut(&original_cut(), &proof(3)).unwrap();
    let rows = inventory();
    let authorities: Vec<_> = rows
        .authorities
        .iter()
        .map(|(a, id)| (*a, id.as_str()))
        .collect();
    assert_eq!(
        cut.stage_bpng_recovery(&rows.accounts, &authorities, rows.source)
            .err(),
        Some(BpngError::Checkpoint)
    );
}

#[test]
fn recovery_binds_both_cuts_even_for_generic_preparation() {
    for (height, block, root) in [
        (
            22_397,
            "748b57ff4d03e11b00c5f345fe09550c32651eeb50d322dedd662834734c1239",
            "5704444c9bb4c97dadd4f3f4ba81ec5f4d5abb121d3c632fefd05cf693344722",
        ),
        (
            22_411,
            "f8368f116da0a56f404a7252cd5590a3d43383c3d864c7c7fc2001cbaacf0dc7",
            "5bfb8016b5a44164e2f499f88000f87226226e7dc2573b09b83b1e8f44823bb8",
        ),
    ] {
        let mut rows = inventory();
        assert_eq!(recovery::selected(&rows.anchor), Ok(false));
        rows.anchor.height = height;
        rows.anchor.block_hash = pin(block);
        rows.anchor.world_root = pin(root);
        rows.source.predecessor = rows.anchor.clone();
        assert_eq!(recovery::selected(&rows.anchor), Ok(true));
        assert_eq!(
            recovery::check_accounts(&rows.source),
            Err(BpngError::Authority)
        );

        // Generic preparation without the recovery check would accept these
        // internally consistent but unrelated, disposable controllers.
        assert_eq!(rows.prepare().err(), Some(BpngError::Authority));
        for n in 19..899 {
            rows.source
                .aliases
                .push((format!("more-{n}@bpng"), rows.source.owner.clone()));
        }
        assert_eq!(rows.prepare().err(), Some(BpngError::Authority));

        rows.anchor.world_root[0] ^= 1;
        assert_eq!(recovery::selected(&rows.anchor), Err(BpngError::Checkpoint));
        rows.anchor.world_root = pin(root);
        rows.anchor.block_hash[0] ^= 1;
        assert_eq!(recovery::selected(&rows.anchor), Err(BpngError::Checkpoint));
        rows.anchor.height -= 1;
        assert_eq!(recovery::selected(&rows.anchor), Err(BpngError::Checkpoint));
        rows.anchor.block_hash = pin(block);
        rows.anchor.world_root[0] ^= 1;
        assert_eq!(recovery::selected(&rows.anchor), Err(BpngError::Checkpoint));
    }
}
