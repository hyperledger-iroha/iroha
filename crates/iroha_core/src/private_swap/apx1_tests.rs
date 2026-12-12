//! The linked APX1 adapter against genuine swap proofs.
//!
//! The book, notes and order are the proof lane's honest four-visit
//! base-input fixture (`iroha_core_privacy`, `private_swap/relation/tests.rs`,
//! `fixture_v1(BaseIn, 4)` over `fixture_from_book_v1`), rebuilt from that
//! crate's public items: the same 64 leaves and blinds, the same ladder
//! (scales 2/2, fee 1234, step 319, first bin -32, four visits), the same
//! 500-atom order, note openings and order blind. The public values the ledger
//! itself derives are the ledger fixture's, not the proof fixture's: the
//! network identity (the proof fixture's `[42; 32]` is not a genesis hash of
//! this ledger), the swap-pool identifier (derived from the owner and creation
//! nonce, not `[11; 32]`), both asset bindings (the fixture's governed note
//! pools, not `binding(1)` and `binding(21)`), the head epoch (0, not 17), the
//! intent digest (the priced intent's proof-binding digest, not `[99; 32]`) and
//! the expiry height (100, not 1,234,567). The interior-node digest of the book
//! is recomputed here from `specs/private_swap.md` section 3, because the proof
//! crate does not export it.

use std::cell::Cell;

use iroha_crypto::Hash;
use iroha_data_model::{
    nexus::{
        LedgerSwapStatementV1, PRIVATE_SWAP_MAX_PROOF_BYTES_V1, PricedPrepareBarrierV1,
        PrivateSettlementRouteV1, SwapAssetBindingV1, SwapBookRootV1, SwapDirectionV1,
        SwapPoolConfigV1, SwapPoolHeadV1, SwapPoolIdV1, SwapRuleV1, SwapSlotV1,
        SwapStatementDigestV1, private_swap_order_commitment_v1, private_swap_proof_digest_v1,
    },
    privacy::PrivacyPoolIdV1,
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_private_swap_math::{Direction, LadderBinV1, LadderStateV1, ladder_swap_v1};
use rand::SeedableRng as _;
use sha2::{Digest as _, Sha256};

use super::{
    planner::{PrivateSwapLedgerErrorV1, plan_priced_prepare_registration_v1},
    protocol::{
        Apx1PrivateSwapProofSystemV1, PrivateSwapProofErrorV1, PrivateSwapProofSystemV1,
        apx1_config_input_v1, apx1_statement_input_v1, check_private_swap_statement_digest_v1,
        verify_private_swap_proof_v1,
    },
    tests::{
        BarrierSpecV1, EXPIRY_HEIGHT, MarketV1, PricedCoreFixtureV1, SwapManifestInputsV1,
        TestLedgerV1, priced_fixture, priced_fixture_with_market,
    },
};
use crate::privacy_engines::{
    ivm_private_note::{PrivateNotePlaintextV1, derive_note_commitment_v1},
    private_swap::{
        PRIVATE_SWAP_DEPTH_V1 as APX1_DEPTH, PrivateSwapAssetBindingV1, PrivateSwapConfigV1,
        PrivateSwapLeafV1, PrivateSwapOrderV1, PrivateSwapSlotV1, PrivateSwapStatementV1,
        PrivateSwapVisitV1, PrivateSwapWitnessV1, ResolvedPrivateSwapStatementV1,
        private_swap_statement_digest_v1, prove_private_swap_stark_v1_with_rng,
    },
};

/// Active rank of the honest book.
const ACTIVE_RANK: u32 = 32;
/// Base atoms the honest order pays in.
const AMOUNT_IN: u128 = 500;
/// Seed of the prover's randomness.
const PROVER_SEED: u64 = 0x4150_5831;
/// The length of every APX1 wire (`SWAP_AIR_PROGRESS.md`, T3).
pub(crate) const APX1_WIRE_BYTES: usize = 2_529_520;

/// The honest book: 64 bins of 700 base and 720 quote atoms with blind
/// `rank + 1`; ranks 32 and 30 hold 20 quote atoms and rank 31 none, so 500
/// base atoms walk four bins.
pub(crate) fn apx1_book_v1() -> Vec<PrivateSwapLeafV1> {
    let mut leaves: Vec<_> = (1..=64_u8)
        .map(|blind| PrivateSwapLeafV1 {
            reserves: LadderBinV1 {
                reserve_base: 700,
                reserve_quote: 720,
            },
            blind: [blind; 32],
        })
        .collect();
    for (index, available) in [(0_u32, 20), (1, 0), (2, 20)] {
        leaves[usize::try_from(ACTIVE_RANK - index).expect("rank fits usize")]
            .reserves
            .reserve_quote = available;
    }
    leaves
}

/// Raw SHA-256 interior node of the book: domain, level byte, both children.
fn node_v1(level: u8, left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"iroha:private-swap:bin-node:v1");
    hash.update([level]);
    hash.update(left);
    hash.update(right);
    hash.finalize().into()
}

/// Root of `leaves` and the authentication path of `rank`, bottom up.
fn tree_v1(leaves: &[PrivateSwapLeafV1], rank: usize) -> ([u8; 32], [[u8; 32]; APX1_DEPTH]) {
    let mut row: Vec<[u8; 32]> = leaves.iter().map(PrivateSwapLeafV1::digest).collect();
    let mut index = rank;
    let mut path = [[0; 32]; APX1_DEPTH];
    for (level, sibling) in path.iter_mut().enumerate() {
        *sibling = row[index ^ 1];
        let level = u8::try_from(level).expect("six levels");
        row = row
            .chunks_exact(2)
            .map(|pair| node_v1(level, &pair[0], &pair[1]))
            .collect();
        index /= 2;
    }
    assert_eq!(row.len(), 1, "a book of 64 leaves has one root");
    (row[0], path)
}

/// Give the fixture's first market the proof lane's ladder and the honest book.
///
/// The pool identifier and both bindings stay the ledger fixture's.
pub(crate) fn shape_apx1_market_v1(config: &mut SwapPoolConfigV1, head: &mut SwapPoolHeadV1) {
    config.base_scale = 2;
    config.quote_scale = 2;
    config.fee_pips = 1234;
    config.bin_step = 319;
    config.first_bin_id = -32;
    config.max_visits = 4;
    *head = SwapPoolHeadV1 {
        epoch: 0,
        active_rank: ACTIVE_RANK,
        root: SwapBookRootV1::new(tree_v1(&apx1_book_v1(), 0).0),
    };
}

/// One honest APX1 swap on a market: the manifest values it fixes and its witness.
pub(crate) struct Apx1SwapV1 {
    /// Order commitment, both slot-zero outputs and the new book root.
    pub(crate) inputs: SwapManifestInputsV1,
    /// Active rank after the walk.
    pub(crate) new_active_rank: u32,
    /// The prover's witness.
    pub(crate) witness: PrivateSwapWitnessV1,
}

impl Apx1SwapV1 {
    /// The honest walk of 500 base atoms through [`apx1_book_v1`] on `market`,
    /// whose order expires at `expiry_height`.
    #[must_use]
    pub(crate) fn honest(market: &MarketV1, expiry_height: u64) -> Self {
        let config = apx1_config_input_v1(&market.config)
            .resolve()
            .expect("the market resolves under APX1");
        let mut leaves = apx1_book_v1();
        assert_eq!(
            market.initial_head,
            SwapPoolHeadV1 {
                epoch: 0,
                active_rank: ACTIVE_RANK,
                root: SwapBookRootV1::new(tree_v1(&leaves, 0).0),
            },
            "the market starts at the honest book"
        );
        let state = LadderStateV1 {
            active_rank: ACTIVE_RANK,
            bins: leaves.iter().map(|leaf| leaf.reserves).collect(),
        };
        let outcome = ladder_swap_v1(&config.ladder, &state, Direction::BaseIn, AMOUNT_IN, 1)
            .expect("full oracle fill");
        assert_eq!(outcome.visits.len(), 4, "the honest walk visits four bins");
        let paying = PrivateNotePlaintextV1::new(AMOUNT_IN, [2; 32], [3; 32], [4; 32], [5; 32])
            .expect("paying note");
        let delivering = PrivateNotePlaintextV1::new(
            outcome.out,
            crate::privacy_engines::ivm_private_note::derive_note_authority_v1(&[6; 32])
                .expect("delivery authority"),
            [7; 32],
            [8; 32],
            [9; 32],
        )
        .expect("delivering note");
        let order = PrivateSwapOrderV1 {
            pool_id: market.config.pool_id.into_bytes(),
            direction: Direction::BaseIn,
            amount_in: AMOUNT_IN,
            min_out: outcome.out,
            payee_authority: *delivering.spending_authority(),
            expiry: expiry_height,
            blind: [12; 32],
        };
        // The ledger's own order commitment is the APX1 opening's.
        let order_cm = private_swap_order_commitment_v1(
            &market.config.pool_id,
            SwapDirectionV1::BaseIn,
            AMOUNT_IN,
            outcome.out,
            delivering.spending_authority(),
            expiry_height,
            &[12; 32],
        );
        assert_eq!(order_cm.into_bytes(), order.commitment());

        let mut visits = Vec::new();
        for step in outcome.visits {
            let rank = usize::try_from(step.rank).expect("rank fits usize");
            let old = leaves[rank];
            let path = tree_v1(&leaves, rank).1;
            let new = PrivateSwapLeafV1 {
                reserves: step.after,
                blind: if step.used == 0 {
                    old.blind
                } else {
                    [old.blind[0] + 64; 32]
                },
            };
            leaves[rank] = new;
            visits.push(PrivateSwapVisitV1 {
                old,
                new,
                path,
                steps: step.steps,
            });
        }
        let slot = |note: &PrivateNotePlaintextV1| SwapSlotV1 {
            commitment: derive_note_commitment_v1(note).expect("note commitment"),
            memo: *note.memo_digest(),
        };
        Self {
            inputs: SwapManifestInputsV1 {
                order_cm,
                paying: slot(&paying),
                delivering: slot(&delivering),
                new_root: SwapBookRootV1::new(tree_v1(&leaves, 0).0),
            },
            new_active_rank: outcome.active_rank_after,
            witness: PrivateSwapWitnessV1 {
                paying,
                delivering,
                order,
                visits,
            },
        }
    }

    /// The barrier specification of this swap: the fixture's default bundle
    /// moving the book to the walk's last rank.
    pub(crate) fn spec(&self) -> BarrierSpecV1 {
        BarrierSpecV1 {
            new_active_rank: self.new_active_rank,
            ..BarrierSpecV1::new(1)
        }
    }

    /// Prove the swap for `statement` under `config` on four threads.
    pub(crate) fn prove(
        &self,
        statement: &LedgerSwapStatementV1,
        config: &SwapPoolConfigV1,
    ) -> Vec<u8> {
        let resolved = Apx1PrivateSwapProofSystemV1
            .resolve_statement(statement, config)
            .expect("the honest statement resolves");
        let mut rng = rand::rngs::StdRng::seed_from_u64(PROVER_SEED);
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .expect("prover thread pool")
            .install(|| prove_private_swap_stark_v1_with_rng(&resolved, &self.witness, &mut rng))
            .expect("the honest swap proves")
    }
}

/// A barrier both committees certified with `digest` and the digest of `proof`.
pub(crate) fn certified_barrier_v1(
    fixture: &PricedCoreFixtureV1,
    ledger: &TestLedgerV1,
    market: &MarketV1,
    spec: &BarrierSpecV1,
    inputs: &SwapManifestInputsV1,
    digest: SwapStatementDigestV1,
    proof: &[u8],
) -> PricedPrepareBarrierV1 {
    let (mut manifest, deltas) = fixture.manifest_with(ledger, market, spec, Some(inputs));
    manifest.swap_statement_digest = digest;
    manifest.swap_proof_digest = private_swap_proof_digest_v1(proof);
    fixture.seal(market, manifest, deltas, spec.prepare_signers)
}

/// A genuine swap on `fixture`'s first market from the heads in `ledger`.
pub(crate) struct GenuineSwapV1 {
    /// The swap and its witness.
    pub(crate) swap: Apx1SwapV1,
    /// The certified ledger statement.
    pub(crate) statement: LedgerSwapStatementV1,
    /// The APX1 wire.
    pub(crate) proof: Vec<u8>,
    /// The digest `S` the committee check returned for the wire.
    pub(crate) digest: SwapStatementDigestV1,
    /// The barrier both committees certified over `S`.
    pub(crate) barrier: PricedPrepareBarrierV1,
}

impl GenuineSwapV1 {
    /// Prove the honest swap, check the wire as a committee does and certify it.
    #[must_use]
    pub(crate) fn certify(fixture: &PricedCoreFixtureV1, ledger: &TestLedgerV1) -> Self {
        let market = &fixture.market;
        let swap = Apx1SwapV1::honest(market, EXPIRY_HEIGHT);
        let spec = swap.spec();
        let (manifest, _) = fixture.manifest_with(ledger, market, &spec, Some(&swap.inputs));
        let statement = manifest.swap_statement;
        let proof = swap.prove(&statement, &market.config);
        let digest = verify_private_swap_proof_v1(
            &Apx1PrivateSwapProofSystemV1,
            &statement,
            &market.config,
            &proof,
        )
        .expect("a committee accepts the genuine wire");
        let barrier =
            certified_barrier_v1(fixture, ledger, market, &spec, &swap.inputs, digest, &proof);
        assert_eq!(barrier.manifest.swap_statement, statement);
        Self {
            swap,
            statement,
            proof,
            digest,
            barrier,
        }
    }

    /// The same registration with one public value changed, still certified
    /// over the honest `S`: the new active rank, the new root or the expiry
    /// height (which also moves the intent digest).
    pub(crate) fn changed_barriers(
        &self,
        fixture: &PricedCoreFixtureV1,
        ledger: &TestLedgerV1,
    ) -> [(&'static str, PricedPrepareBarrierV1); 3] {
        let market = &fixture.market;
        let spec = self.swap.spec();
        let certify = |spec: &BarrierSpecV1, inputs: &SwapManifestInputsV1| {
            certified_barrier_v1(
                fixture,
                ledger,
                market,
                spec,
                inputs,
                self.digest,
                &self.proof,
            )
        };
        let mut new_root = self.swap.inputs;
        new_root.new_root.0[7] ^= 1;
        [
            (
                "new active rank",
                certify(
                    &BarrierSpecV1 {
                        new_active_rank: self.swap.new_active_rank + 1,
                        ..spec
                    },
                    &self.swap.inputs,
                ),
            ),
            ("new root", certify(&spec, &new_root)),
            (
                "expiry height",
                certify(
                    &BarrierSpecV1 {
                        expiry_height: EXPIRY_HEIGHT + 1,
                        ..spec
                    },
                    &self.swap.inputs,
                ),
            ),
        ]
    }
}

/// The adapter, counting how often a wire reaches the APX1 verifier.
#[derive(Default)]
struct CountingApx1V1 {
    verified: Cell<usize>,
}

impl PrivateSwapProofSystemV1 for CountingApx1V1 {
    type Resolved = ResolvedPrivateSwapStatementV1;

    fn resolve_statement(
        &self,
        statement: &LedgerSwapStatementV1,
        config: &SwapPoolConfigV1,
    ) -> Result<Self::Resolved, PrivateSwapProofErrorV1> {
        Apx1PrivateSwapProofSystemV1.resolve_statement(statement, config)
    }

    fn statement_digest(
        &self,
        resolved: &Self::Resolved,
    ) -> Result<SwapStatementDigestV1, PrivateSwapProofErrorV1> {
        Apx1PrivateSwapProofSystemV1.statement_digest(resolved)
    }

    fn proof_wire_bound(
        &self,
        resolved: &Self::Resolved,
    ) -> Result<usize, PrivateSwapProofErrorV1> {
        Apx1PrivateSwapProofSystemV1.proof_wire_bound(resolved)
    }

    fn verify(
        &self,
        resolved: &Self::Resolved,
        proof: &[u8],
    ) -> Result<(), PrivateSwapProofErrorV1> {
        self.verified.set(self.verified.get() + 1);
        Apx1PrivateSwapProofSystemV1.verify(resolved, proof)
    }
}

/// The configuration of the six shared digest vectors, in ledger types.
fn vector_config() -> SwapPoolConfigV1 {
    let binding = |dataspace: u64, incarnation: u8, pool: u8, asset: u8| SwapAssetBindingV1 {
        route: PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(dataspace),
            lane_id: LaneId::new(u32::try_from(dataspace).expect("vector lane fits u32")),
            // Odd fill bytes: `Hash::prehashed` leaves them unchanged.
            lane_incarnation: Hash::prehashed([incarnation; 32]),
        },
        note_pool_id: PrivacyPoolIdV1::new([pool; 32]),
        asset_binding_commitment: Hash::prehashed([asset; 32]),
    };
    SwapPoolConfigV1 {
        pool_id: SwapPoolIdV1::new([0x50; 32]),
        base: binding(1, 0x11, 0x01, 0x41),
        quote: binding(2, 0x13, 0x02, 0x43),
        base_scale: 2,
        quote_scale: 6,
        fee_pips: 3_000,
        bin_step: 25,
        first_bin_id: -32,
        depth: 6,
        max_visits: 4,
        rule: SwapRuleV1::LadderV1,
    }
}

#[test]
fn the_adapter_reproduces_the_shared_vectors_and_the_apx1_statement_digest() {
    // Configuration digests: the ledger's and the APX1 configuration's, after
    // the adapter's field-for-field conversion, are the shared vectors.
    let mut config = vector_config();
    for (fee, expected) in [
        (
            3_000,
            "ebed348f0ec33d5e8460c2bafca4985bffe2f886a782a47ac0350dc59db8bda6",
        ),
        (
            3_001,
            "8ca6fa4b8ecc594fc1f05232cd4b1fd700b4095b60a082564a054c3481798b12",
        ),
    ] {
        config.fee_pips = fee;
        let apx1 = apx1_config_input_v1(&config)
            .resolve()
            .expect("the vector configuration resolves");
        assert_eq!(hex::encode(apx1.digest(&[0x50; 32])), expected);
        assert_eq!(hex::encode(config.digest().as_bytes()), expected);
    }
    assert_eq!(
        apx1_config_input_v1(&vector_config())
            .resolve()
            .expect("resolves")
            .base,
        PrivateSwapAssetBindingV1 {
            dataspace_id: 1,
            lane_id: 1,
            lane_incarnation: [0x11; 32],
            note_pool_id: [0x01; 32],
            asset_binding_commitment: [0x41; 32],
        }
    );
    // Order commitments: the ledger's function and the APX1 opening agree.
    for (direction, apx1_direction, blind, expected) in [
        (
            SwapDirectionV1::BaseIn,
            Direction::BaseIn,
            0x45,
            "f52562750ecb406227eee8ade6ea58b4ad2517def0d97ded2d7bed4d54330141",
        ),
        (
            SwapDirectionV1::BaseIn,
            Direction::BaseIn,
            0x46,
            "93746f3962e64f1457f7ce725ce4265bc54595d6a3f5d07af0c0a23d72415c7c",
        ),
        (
            SwapDirectionV1::QuoteIn,
            Direction::QuoteIn,
            0x45,
            "ba09fc8eb595c5d5efdf5e765aa354242fc7df0b7c1d49f4872aaf42df5f5ea6",
        ),
        (
            SwapDirectionV1::QuoteIn,
            Direction::QuoteIn,
            0x46,
            "d92bebdf7b68e1d53bce75c57cdae0825f1b5c3c36614c41e148efcf03b8c813",
        ),
    ] {
        let ledger = private_swap_order_commitment_v1(
            &SwapPoolIdV1::new([0x50; 32]),
            direction,
            1_000_000,
            990_000,
            &[0x44; 32],
            100,
            &[blind; 32],
        );
        let apx1 = PrivateSwapOrderV1 {
            pool_id: [0x50; 32],
            direction: apx1_direction,
            amount_in: 1_000_000,
            min_out: 990_000,
            payee_authority: [0x44; 32],
            expiry: 100,
            blind: [blind; 32],
        }
        .commitment();
        assert_eq!(hex::encode(ledger.as_bytes()), expected);
        assert_eq!(hex::encode(apx1), expected);
    }

    // Statement digest: the adapter's `S` is `private_swap_statement_digest_v1`
    // of the APX1 statement built here by hand from the same ledger values.
    let fixture = priced_fixture();
    let market = &fixture.market;
    let barrier = fixture.barrier(&fixture.ledger, market, &BarrierSpecV1::new(1));
    let statement = barrier.manifest.swap_statement;
    let adapter = Apx1PrivateSwapProofSystemV1;
    let resolved = adapter
        .resolve_statement(&statement, &market.config)
        .expect("the fixture statement resolves under APX1");
    let slot = |slot: &SwapSlotV1| PrivateSwapSlotV1 {
        commitment: *slot.commitment.as_bytes(),
        memo: slot.memo,
    };
    let by_hand = PrivateSwapStatementV1 {
        protocol: 1,
        profile: *b"APX1",
        chain_id: *statement.network_id.as_bytes(),
        pool_id: *market.config.pool_id.as_bytes(),
        config: PrivateSwapConfigV1 {
            ladder: iroha_private_swap_math::LadderConfigV1 {
                first_bin_id: market.config.first_bin_id,
                bin_count: 64,
                fee_pips: market.config.fee_pips,
                bin_step: market.config.bin_step,
                base_scale: market.config.base_scale,
                quote_scale: market.config.quote_scale,
                max_visits: u32::from(market.config.max_visits),
            },
            base: apx1_config_input_v1(&market.config).base,
            quote: apx1_config_input_v1(&market.config).quote,
        },
        config_digest: *market.config.digest().as_bytes(),
        direction: Direction::BaseIn,
        old_epoch: statement.old.epoch,
        active_rank: statement.old.active_rank,
        old_root: *statement.old.root.as_bytes(),
        new_active_rank: statement.new_active_rank,
        new_root: *statement.new_root.as_bytes(),
        paying: slot(&statement.paying),
        delivering: slot(&statement.delivering),
        order_cm: *statement.order_cm.as_bytes(),
        intent_digest: *AsRef::<[u8; 32]>::as_ref(&statement.intent_digest),
        expiry_height: statement.expiry_height,
    };
    assert_eq!(resolved.statement(), &by_hand);
    let digest = adapter.statement_digest(&resolved).expect("APX1 digest");
    assert_eq!(
        digest.into_bytes(),
        private_swap_statement_digest_v1(
            &ResolvedPrivateSwapStatementV1::new(by_hand).expect("resolves")
        )
        .expect("digest")
    );
    assert_eq!(apx1_statement_input_v1(&statement).direction, 1);

    // Every public field moves `S`.
    let changes: [fn(&mut LedgerSwapStatementV1); 9] = [
        |s| s.new_root.0[0] ^= 1,
        |s| s.new_active_rank += 1,
        |s| s.expiry_height += 1,
        |s| s.paying.memo[0] ^= 1,
        |s| s.delivering.memo[0] ^= 1,
        |s| s.order_cm.0[0] ^= 1,
        |s| s.old.epoch += 1,
        |s| s.old.root.0[0] ^= 1,
        |s| s.intent_digest = Hash::new(b"another intent"),
    ];
    let mut changed = Vec::new();
    for change in changes {
        let mut moved = statement;
        change(&mut moved);
        let resolved = adapter
            .resolve_statement(&moved, &market.config)
            .expect("still resolves");
        changed.push(adapter.statement_digest(&resolved).expect("digest"));
    }
    for moved in &changed {
        assert_ne!(*moved, digest);
    }
    // A statement under another pool's configuration does not resolve.
    assert_eq!(
        check_private_swap_statement_digest_v1(
            &adapter,
            &statement,
            &fixture.other_market.config,
            &digest
        ),
        Err(PrivateSwapProofErrorV1::Statement)
    );
}

#[test]
fn a_genuine_apx1_wire_passes_the_committee_check_and_its_settlement_moves_the_head() {
    let fixture = priced_fixture_with_market(false, shape_apx1_market_v1);
    let market = &fixture.market;
    let genuine = GenuineSwapV1::certify(&fixture, &fixture.ledger);
    let statement = genuine.statement;

    // The wire is exactly the bound, and a longer or shorter wire is refused
    // before it reaches the verifier.
    let counting = CountingApx1V1::default();
    let resolved = counting
        .resolve_statement(&statement, &market.config)
        .expect("resolves");
    assert_eq!(counting.proof_wire_bound(&resolved), Ok(APX1_WIRE_BYTES));
    assert_eq!(genuine.proof.len(), APX1_WIRE_BYTES);
    const { assert!(APX1_WIRE_BYTES <= PRIVATE_SWAP_MAX_PROOF_BYTES_V1) };
    let mut longer = genuine.proof.clone();
    longer.push(0);
    for wire in [&genuine.proof[..APX1_WIRE_BYTES - 1], longer.as_slice()] {
        assert_eq!(
            verify_private_swap_proof_v1(&counting, &statement, &market.config, wire),
            Err(PrivateSwapProofErrorV1::Proof)
        );
    }
    assert_eq!(
        counting.verified.get(),
        0,
        "no wrong-length wire is verified"
    );
    assert_eq!(
        verify_private_swap_proof_v1(&counting, &statement, &market.config, &genuine.proof),
        Ok(genuine.digest)
    );
    assert_eq!(counting.verified.get(), 1);

    // One flipped wire byte, or one changed public value, is refused by the
    // committee check.
    for index in [4, APX1_WIRE_BYTES / 2, APX1_WIRE_BYTES - 200_000] {
        let mut flipped = genuine.proof.clone();
        flipped[index] ^= 1;
        assert_eq!(
            verify_private_swap_proof_v1(
                &Apx1PrivateSwapProofSystemV1,
                &statement,
                &market.config,
                &flipped
            ),
            Err(PrivateSwapProofErrorV1::Proof),
            "flipped byte {index}"
        );
    }
    let mut other_fee = market.config;
    other_fee.fee_pips += 1;
    let mut fee_statement = statement;
    fee_statement.config_digest = other_fee.digest();
    let mut cases = vec![("config fee", fee_statement, other_fee)];
    let changes: [(&str, fn(&mut LedgerSwapStatementV1)); 3] = [
        ("new active rank", |s| s.new_active_rank += 1),
        ("new root", |s| s.new_root.0[7] ^= 1),
        ("expiry height", |s| s.expiry_height += 1),
    ];
    for (name, change) in changes {
        let mut changed = statement;
        change(&mut changed);
        cases.push((name, changed, market.config));
    }
    for (name, changed, config) in cases {
        assert!(
            Apx1PrivateSwapProofSystemV1
                .resolve_statement(&changed, &config)
                .is_ok(),
            "{name}: the changed statement still resolves"
        );
        assert_eq!(
            verify_private_swap_proof_v1(
                &Apx1PrivateSwapProofSystemV1,
                &changed,
                &config,
                &genuine.proof
            ),
            Err(PrivateSwapProofErrorV1::Proof),
            "{name}"
        );
    }

    // The production registration entry admits the certified barrier, and the
    // two Commit records move the pool head exactly as the statement says.
    let mut ledger = fixture.ledger.clone();
    for (name, barrier) in genuine.changed_barriers(&fixture, &ledger) {
        assert_eq!(
            plan_priced_prepare_registration_v1(
                &ledger,
                &fixture.context((20, 0)),
                &fixture.admission(),
                &fixture.sponsor,
                &barrier,
            ),
            Err(PrivateSwapLedgerErrorV1::Statement),
            "{name}"
        );
    }
    let mut other_fee_market = market.clone();
    other_fee_market.config.fee_pips += 1;
    let fee_barrier = certified_barrier_v1(
        &fixture,
        &ledger,
        &other_fee_market,
        &genuine.swap.spec(),
        &genuine.swap.inputs,
        genuine.digest,
        &genuine.proof,
    );
    assert_eq!(
        plan_priced_prepare_registration_v1(
            &ledger,
            &fixture.context((20, 0)),
            &fixture.admission(),
            &fixture.sponsor,
            &fee_barrier,
        ),
        Err(PrivateSwapLedgerErrorV1::Pool),
        "the pool's authenticated configuration refuses another fee before the seam"
    );
    let plan = plan_priced_prepare_registration_v1(
        &ledger,
        &fixture.context((20, 0)),
        &fixture.admission(),
        &fixture.sponsor,
        &genuine.barrier,
    )
    .expect("the linked adapter admits the genuine registration")
    .expect("a new registration");
    ledger.apply_registration(plan);
    let commits = [1, 0].map(|leg| fixture.commit(&genuine.barrier, leg, [0, 1, 2]));
    assert_eq!(ledger.record(&fixture, (21, 0), &commits[0]), Ok(false));
    assert_eq!(ledger.record(&fixture, (22, 0), &commits[1]), Ok(true));
    let head = ledger.swap_pools[&market.config.pool_id].head;
    assert_eq!(Some(head), statement.successor());
    assert_eq!(
        head,
        SwapPoolHeadV1 {
            epoch: 1,
            active_rank: genuine.swap.new_active_rank,
            root: genuine.swap.inputs.new_root,
        }
    );
    ledger
        .validate(&fixture.network_id)
        .expect("the settled ledger restores");
}
