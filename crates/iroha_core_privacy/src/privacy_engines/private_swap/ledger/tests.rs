//! Ledger statement resolution, shared ledger digest vectors and refusals.

use super::*;
use crate::privacy_engines::private_swap::relation::tests::fixture_v1;

/// The ledger adapter's field-for-field conversion, applied to an in-memory
/// statement. The adapter itself reads the same fields from the ledger types.
pub(crate) fn ledger_inputs_v1(
    s: &PrivateSwapStatementV1,
) -> (
    PrivateSwapLedgerStatementInputV1,
    PrivateSwapPoolConfigInputV1,
) {
    let ladder = s.config.ladder;
    let config = PrivateSwapPoolConfigInputV1 {
        pool_id: s.pool_id,
        base: s.config.base,
        quote: s.config.quote,
        base_scale: ladder.base_scale,
        quote_scale: ladder.quote_scale,
        fee_pips: ladder.fee_pips,
        bin_step: ladder.bin_step,
        first_bin_id: ladder.first_bin_id,
        depth: u8::try_from(ladder.bin_count.trailing_zeros()).expect("depth fits u8"),
        max_visits: u8::try_from(ladder.max_visits).expect("visit bound fits u8"),
        rule: PrivateSwapRuleV1::LadderV1,
    };
    let statement = PrivateSwapLedgerStatementInputV1 {
        protocol: s.protocol,
        profile: s.profile,
        network_id: s.chain_id,
        pool_id: s.pool_id,
        config_digest: s.config_digest,
        direction: direction_tag_v1(s.direction),
        old: PrivateSwapPoolHeadInputV1 {
            epoch: s.old_epoch,
            active_rank: s.active_rank,
            root: s.old_root,
        },
        new_active_rank: s.new_active_rank,
        new_root: s.new_root,
        paying: s.paying,
        delivering: s.delivering,
        order_cm: s.order_cm,
        intent_digest: s.intent_digest,
        expiry_height: s.expiry_height,
    };
    (statement, config)
}

#[test]
fn ledger_inputs_resolve_to_the_same_statement() {
    for direction in [Direction::BaseIn, Direction::QuoteIn] {
        for visits in 1..=PROFILE_MAX_VISITS_V1 {
            let (s, _) = fixture_v1(direction, visits);
            let (statement, config) = ledger_inputs_v1(&s);
            let resolved =
                resolve_private_swap_statement_v1(&statement, &config).expect("fixture resolves");
            assert_eq!(resolved.statement(), &s);
            assert_eq!(resolved.visit_count(), visits);
            assert_eq!(Ok(resolved), ResolvedPrivateSwapStatementV1::new(s.clone()));
        }
    }
}

#[test]
fn resolution_refuses_every_inconsistent_public_field() {
    use PrivateSwapRelationErrorV1::Statement;
    // Base input over ranks 32, 31 and 30 with a visit bound of four.
    let (s, _) = fixture_v1(Direction::BaseIn, 3);
    let (statement, config) = ledger_inputs_v1(&s);
    assert!(resolve_private_swap_statement_v1(&statement, &config).is_ok());
    let statement_cases: [(&str, fn(&mut PrivateSwapLedgerStatementInputV1)); 10] = [
        ("protocol", |x| x.protocol = 2),
        ("profile", |x| x.profile = *b"APZ1"),
        ("pool id", |x| x.pool_id[0] ^= 1),
        ("configuration digest", |x| x.config_digest[0] ^= 1),
        ("direction byte", |x| x.direction = 2),
        ("direction against the rank move", |x| x.direction = 0),
        ("old rank outside the book", |x| x.old.active_rank = 64),
        ("new rank outside the book", |x| x.new_active_rank = 64),
        ("rank move against base input", |x| {
            x.new_active_rank = x.old.active_rank + 1
        }),
        ("five visits", |x| x.new_active_rank = x.old.active_rank - 4),
    ];
    for (name, edit) in statement_cases {
        let mut changed = statement;
        edit(&mut changed);
        assert_eq!(
            resolve_private_swap_statement_v1(&changed, &config),
            Err(Statement),
            "{name}"
        );
    }
    // A changed configuration no longer reproduces the certified digest.
    let config_cases: [(&str, fn(&mut PrivateSwapPoolConfigInputV1)); 12] = [
        ("pool id", |c| c.pool_id[0] ^= 1),
        ("base binding", |c| c.base.lane_id += 1),
        ("quote binding", |c| c.quote.note_pool_id[0] ^= 1),
        ("base scale", |c| c.base_scale += 1),
        ("quote scale", |c| c.quote_scale += 1),
        ("fee", |c| c.fee_pips += 1),
        ("step", |c| c.bin_step += 1),
        ("first bin", |c| c.first_bin_id += 1),
        ("visit bound", |c| c.max_visits = 3),
        ("depth", |c| c.depth = 5),
        ("scale above 28", |c| c.base_scale = 29),
        ("endpoint price above 20000", |c| {
            c.bin_step = 100_000;
            c.first_bin_id = 41;
        }),
    ];
    for (name, edit) in config_cases {
        let mut changed = config;
        edit(&mut changed);
        assert_eq!(
            resolve_private_swap_statement_v1(&statement, &changed),
            Err(Statement),
            "{name}"
        );
    }
    // Configurations outside the profile or price domain are refused even
    // when the statement carries their recomputed digest.
    let recommitted_cases: [(&str, fn(&mut PrivateSwapPoolConfigInputV1), bool); 4] = [
        ("visit bound below the interval", |c| c.max_visits = 2, true),
        ("visit bound above the profile", |c| c.max_visits = 5, false),
        ("depth five", |c| c.depth = 5, false),
        (
            "endpoint price above 20000",
            |c| {
                c.bin_step = 100_000;
                c.first_bin_id = 41;
            },
            false,
        ),
    ];
    for (name, edit, admitted) in recommitted_cases {
        let mut changed = config;
        edit(&mut changed);
        let mut recommitted = statement;
        match changed.resolve() {
            Ok(resolved) => recommitted.config_digest = resolved.digest(&changed.pool_id),
            Err(error) => assert_eq!(error, Statement),
        }
        assert_eq!(changed.resolve().is_ok(), admitted, "{name}");
        assert_eq!(
            resolve_private_swap_statement_v1(&recommitted, &changed),
            Err(Statement),
            "{name}"
        );
    }
}

#[test]
fn shared_configuration_digest_vector_matches_the_ledger() {
    // The ledger data model's independent vector (`vector_config`), with every
    // byte spelled out; a binding's lane id equals its data space id.
    let binding =
        |dataspace: u64, incarnation: u8, pool: u8, asset: u8| PrivateSwapAssetBindingV1 {
            dataspace_id: dataspace,
            lane_id: u32::try_from(dataspace).expect("fixture lane fits u32"),
            lane_incarnation: [incarnation; 32],
            note_pool_id: [pool; 32],
            asset_binding_commitment: [asset; 32],
        };
    let config = PrivateSwapPoolConfigInputV1 {
        pool_id: [0x50; 32],
        base: binding(1, 0x11, 0x01, 0x41),
        quote: binding(2, 0x13, 0x02, 0x43),
        base_scale: 2,
        quote_scale: 6,
        fee_pips: 3_000,
        bin_step: 25,
        first_bin_id: -32,
        depth: 6,
        max_visits: 4,
        rule: PrivateSwapRuleV1::LadderV1,
    };
    let digest = |config: PrivateSwapPoolConfigInputV1| {
        hex::encode(
            config
                .resolve()
                .expect("vector configuration is admitted")
                .digest(&config.pool_id),
        )
    };
    assert_eq!(
        digest(config),
        "ebed348f0ec33d5e8460c2bafca4985bffe2f886a782a47ac0350dc59db8bda6"
    );
    let mut other_fee = config;
    other_fee.fee_pips = 3_001;
    assert_eq!(
        digest(other_fee),
        "8ca6fa4b8ecc594fc1f05232cd4b1fd700b4095b60a082564a054c3481798b12"
    );
}

#[test]
fn shared_order_commitment_vectors_match_the_ledger() {
    let commit = |direction, blind: u8| {
        hex::encode(
            PrivateSwapOrderV1 {
                pool_id: [0x50; 32],
                direction,
                amount_in: 1_000_000,
                min_out: 990_000,
                payee_authority: [0x44; 32],
                expiry: 100,
                blind: [blind; 32],
            }
            .commitment(),
        )
    };
    assert_eq!(
        commit(Direction::BaseIn, 0x45),
        "f52562750ecb406227eee8ade6ea58b4ad2517def0d97ded2d7bed4d54330141"
    );
    assert_eq!(
        commit(Direction::BaseIn, 0x46),
        "93746f3962e64f1457f7ce725ce4265bc54595d6a3f5d07af0c0a23d72415c7c"
    );
    assert_eq!(
        commit(Direction::QuoteIn, 0x45),
        "ba09fc8eb595c5d5efdf5e765aa354242fc7df0b7c1d49f4872aaf42df5f5ea6"
    );
    assert_eq!(
        commit(Direction::QuoteIn, 0x46),
        "d92bebdf7b68e1d53bce75c57cdae0825f1b5c3c36614c41e148efcf03b8c813"
    );
}
