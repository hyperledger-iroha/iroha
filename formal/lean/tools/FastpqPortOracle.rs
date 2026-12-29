//! Emit the compiled balance keys, their indices in both sorted tables
//! and the two leaf updates of an ordinary execution-effect transfer.
//! The fixtures supply their own context and expectations. This compares preparation
//! of a single typed transfer, without claiming source authentication.

use std::fmt::Write as _;

use fastpq_prover::gadgets::public_transfer_statement::{
    TransferSmtBuildLimits, decode_quantity_units_v1, encode_quantity_units_v1,
    execution_effect::{
        ExecutionEffectExpectations, ExecutionEffectLimits, PreparedExecutionEffects,
        materialization_allocation_bytes, materialize_source_execution_effect_statement,
        preparation_allocation_bytes, prepare_source_execution_effect_view,
    },
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, AccountIdBytes},
    asset::{AssetBalanceScope, AssetDefinitionId},
    fastpq::{
        FastpqExecutionAssetV1, FastpqExecutionBalanceV1, FastpqExecutionEffectContextV1,
        FastpqExecutionEffectKindV1, FastpqExecutionEffectV1, FastpqExecutionEffectsV1,
        FastpqExecutionQuantityKeyV1, FastpqExecutionTransferV1,
        FastpqOrdinarySourceStatementLeafV1, FastpqQuantityUnits, FastpqSourceExecutionEntryV1,
        FastpqSourceExecutionKindV1, FastpqSourceRouteV1, FastpqSourceStatementContextV1,
        execution_effects_digest_v1, execution_quantity_key_v1,
    },
    nexus::AxtAssetIncarnationV1,
};
use iroha_model_base::topology::DataSpaceId;

fn hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(2 * bytes.len());
    for b in bytes {
        write!(result, "{b:02x}").unwrap();
    }
    result
}

fn balance(n: u8, owner: u8, space: Option<u64>) -> FastpqExecutionBalanceV1 {
    let mut account = [owner; 50];
    account[0] = 4;
    account[1] = 1;
    let mut aid = [n; 16];
    aid[6] = 0x40;
    aid[8] = 0x80;
    let mut token = [n; 32];
    token[0] = 7;
    token[31] |= 1;
    FastpqExecutionBalanceV1 {
        asset: FastpqExecutionAssetV1 {
            definition: AssetDefinitionId::from_uuid_bytes(aid).unwrap(),
            incarnation: AxtAssetIncarnationV1::try_from_bytes(token).unwrap(),
        },
        account: AccountId::from_id_bytes(AccountIdBytes::parse(&account).unwrap()),
        scope: space.map_or(AssetBalanceScope::Global, |id| {
            AssetBalanceScope::Dataspace(DataSpaceId::new(id))
        }),
    }
}

fn transfer(n: u8, scale: u32, space: Option<u64>) -> FastpqExecutionTransferV1 {
    let source = balance(n, n, space);
    if scale == 0 {
        let same = n == 0;
        return FastpqExecutionTransferV1 {
            source: source.clone(),
            destination: if same { source } else { balance(n, !n, space) },
            amount: 1u32.into(),
            source_before: (if same { 13u32 } else { 1 }).into(),
            source_after: (if same { 12u32 } else { 0 }).into(),
            destination_before: (if same { 12u32 } else { 0 }).into(),
            destination_after: (if same { 13u32 } else { 1 }).into(),
        };
    }
    // A tiny receiver balance forces the transfer's common scale. The sender's
    // largest positive mantissa then occupies all 19 limbs at scale 28.
    let high = |low| {
        let mut limbs = [0; 19];
        limbs[..15].fill(u32::MAX);
        limbs[0] = low;
        limbs[15] = i32::MAX as u32;
        FastpqQuantityUnits::from_limbs(limbs, 0)
            .unwrap()
            .to_quantity()
            .unwrap()
    };
    let mut one = [0; 19];
    one[0] = 1;
    let tiny = FastpqQuantityUnits::from_limbs(one, scale).unwrap();
    let amount = 1u32.into();
    let unit = FastpqQuantityUnits::from_quantity(&amount, scale).unwrap();
    FastpqExecutionTransferV1 {
        source,
        destination: balance(n, !n, space),
        amount,
        source_before: high(u32::MAX),
        source_after: high(u32::MAX - 1),
        destination_before: tiny.to_quantity().unwrap(),
        destination_after: tiny.checked_add(&unit).unwrap().to_quantity().unwrap(),
    }
}

fn prepare(t: FastpqExecutionTransferV1) -> PreparedExecutionEffects {
    let source = FastpqSourceStatementContextV1 {
        network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"network",
        ))),
        height: 7,
    };
    let entry = FastpqSourceExecutionEntryV1 {
        entry_hash: Hash::new(b"source call"),
        execution_kind: FastpqSourceExecutionKindV1::ExecutionCall,
        route: FastpqSourceRouteV1::Unrouted,
        dataspace_id: DataSpaceId::UNIVERSAL,
    };
    let tape = FastpqExecutionEffectsV1 {
        context: FastpqExecutionEffectContextV1 { source, entry },
        effects: vec![FastpqExecutionEffectV1 {
            ordinal: 0,
            authority_digest: Hash::new(b"port fixture"),
            authorization_context: Hash::new(b"operation"),
            kind: FastpqExecutionEffectKindV1::Transfer(t),
        }],
    };
    let effects_digest = execution_effects_digest_v1(&tape).unwrap();
    let leaf = FastpqOrdinarySourceStatementLeafV1 {
        source,
        statement_index: 0,
        entry_index: 0,
        effect_count: 1,
        entry_hash: entry.entry_hash,
        execution_kind: entry.execution_kind,
        route: entry.route,
        dataspace_id: entry.dataspace_id,
        effects_digest: effects_digest.into(),
        slot: 99,
        perm_root: Hash::new(b"permissions").into(),
        tx_set_hash: Hash::new(b"transactions").into(),
    };
    let limits = ExecutionEffectLimits::default();
    let trees = TransferSmtBuildLimits::for_update_limit(2).unwrap();
    let demand = materialization_allocation_bytes(&tape, limits, trees).unwrap();
    let pool = AllocationBudget::new(demand);
    let mut credit = pool.try_reserve_bytes(demand).unwrap();
    let materialized = materialize_source_execution_effect_statement(
        &tape,
        &leaf,
        limits,
        trees,
        &pool,
        &mut credit,
    )
    .unwrap();
    let statement = materialized.statement();
    let expected = ExecutionEffectExpectations {
        effects_digest,
        statement_digest: statement.digest(limits.max_public_bytes).unwrap(),
        public_inputs: statement.public_inputs(),
    };
    let bytes = preparation_allocation_bytes(&tape, limits).unwrap();
    let budget = AllocationBudget::new(bytes);
    let mut reservation = budget.try_reserve_bytes(bytes).unwrap();
    prepare_source_execution_effect_view(
        &statement,
        &leaf,
        expected,
        limits,
        &budget,
        &mut reservation,
    )
    .unwrap()
}

fn main() {
    for (n, scale) in [(0, 0), (1, 0), (7, 8), (137, 17), (255, 28)] {
        for (pos, space) in [None, Some(0), Some(7), Some(u64::MAX)]
            .into_iter()
            .enumerate()
        {
            let t = transfer(n, scale, space);
            let prepared = prepare(t.clone());
            assert_eq!(prepared.rows().len(), 2);
            assert_eq!(prepared.keys().len(), if n == 0 { 1 } else { 2 });
            for (leg, balance) in [t.source, t.destination].into_iter().enumerate() {
                let (position, row) = prepared
                    .rows()
                    .iter()
                    .enumerate()
                    .find(|(_, r)| r.leg == leg)
                    .unwrap();
                assert_eq!(row.effect_ordinal, 0);
                let key = &prepared.keys()[row.key_index];
                assert_eq!(
                    key.key,
                    execution_quantity_key_v1(&FastpqExecutionQuantityKeyV1::Balance(balance))
                        .unwrap()
                );
                assert_eq!(key.path, row.update.path);
                let base = u32::from_le_bytes(key.key_hash[..4].try_into().unwrap());
                for (phase, (units, digest)) in [
                    (row.before, row.update.old_leaf),
                    (row.after, row.update.new_leaf),
                ]
                .into_iter()
                .enumerate()
                {
                    let quantity = encode_quantity_units_v1(&units).unwrap();
                    assert_eq!(decode_quantity_units_v1(&quantity).unwrap(), units);
                    let value =
                        Hash::new_from_chunks(&[b"fastpq:quantity:v1:smt:value|", &quantity]);
                    let leaf = digest.map(u32::to_le_bytes);
                    println!(
                        "{n}\t{pos}\t{leg}\t{phase}\t{}\t{}\t{}\t{}\t{base}\t{}\t{}\t{}\t{position}",
                        hex(&key.key),
                        hex(&quantity),
                        hex(&key.key_hash),
                        hex(value.as_ref()),
                        key.path,
                        hex(leaf.as_flattened()),
                        row.key_index
                    );
                }
            }
        }
    }
}
