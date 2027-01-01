//! Emit the ordinary source commitments for byte-by-byte Lean comparison.
//! Include both routes, both execution kinds, skipped entries and ragged trees.
//! Trees of 0 to 65 leaves reach two full groups of 32 and a rest.

use std::fmt::Write;

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{NetworkId, fastpq::*};
use iroha_model_base::topology::{DataSpaceId, LaneId};

fn line(label: &str, i: u32, frame: Vec<u8>) {
    let mut s = String::new();
    for byte in frame {
        write!(s, "{byte:02x}").unwrap();
    }
    println!("{label}\t{i}\t{s}");
}

fn main() {
    let source = FastpqSourceStatementContextV1 {
        network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([7]))),
        height: 0xa101_0203_0000_0405,
    };
    let mut entries = Vec::new();
    let mut leaves = Vec::new();
    for n in 0..=65u32 {
        let count = u32::try_from(entries.len()).unwrap();
        let manifest = build_fastpq_ordinary_source_statement_manifest_v1(
            source, &entries, &leaves, count, count,
        )
        .unwrap();
        line("complete", n, norito::encode_canonical(&manifest).unwrap());
        for i in count..count + 2 {
            let entry = FastpqSourceExecutionEntryV1 {
                entry_hash: Hash::new(i.to_le_bytes()),
                execution_kind: if i % 3 == 0 {
                    FastpqSourceExecutionKindV1::ProtocolPurpose
                } else {
                    FastpqSourceExecutionKindV1::ExecutionCall
                },
                route: if i % 4 < 2 {
                    FastpqSourceRouteV1::Unrouted
                } else {
                    FastpqSourceRouteV1::Lane(FastpqSourceLaneV1 {
                        lane_id: LaneId::new(u32::MAX - i),
                        lane_incarnation: Hash::new([81]),
                    })
                },
                dataspace_id: DataSpaceId::new(u64::MAX - u64::from(i)),
            };
            entries.push(entry);
            line("entry", i, norito::encode_canonical(&entry).unwrap());
            if i % 2 == 0 {
                let leaf = FastpqOrdinarySourceStatementLeafV1 {
                    source,
                    statement_index: n,
                    entry_index: i,
                    effect_count: n + 1,
                    entry_hash: entry.entry_hash,
                    execution_kind: entry.execution_kind,
                    route: entry.route,
                    dataspace_id: entry.dataspace_id,
                    effects_digest: [u8::try_from(n).unwrap(); 32],
                    slot: 19_000_000,
                    perm_root: [65; 32],
                    tx_set_hash: [32; 32],
                };
                leaves.push(leaf);
                let frame = norito::encode_canonical(&leaf).unwrap();
                let payload =
                    norito::canonical_frame_payload::<FastpqOrdinarySourceStatementLeafV1>(
                        &frame,
                        norito::core::WireLayout::Compact.code(),
                    )
                    .unwrap();
                assert_eq!(payload, &frame[40..]);
                line("leaf", n, frame);
            }
        }
    }
}
