//! Durable execution routing context committed by a block header.

use super::{
    OutputFieldRef,
    lane_admission::{RoutingDecision, RoutingPlan},
};
use crate::transaction::signed::TransactionEntrypoint;
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use iroha_crypto::{Hash, HashOf};
use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use norito::core as ncore;
/// Current-only first-release block execution-context bundle layout.
pub const BLOCK_EXECUTION_CONTEXT_BUNDLE_VERSION_V1: u8 = 1;
/// Role of one route leg in an external execution plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, IntoSchema)]
#[norito(tag = "role", content = "detail", rename_all = "snake_case")]
#[derive(DeriveJsonSerialize, DeriveJsonDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::block::execution_context::ExternalExecutionRouteRole")]
pub enum ExternalExecutionRouteRole {
    /// The route coordinates final admission and commit ordering for the plan.
    Coordinator,
    /// The route prepares or commits one dataspace-local leg of the plan.
    Participant,
}
/// Lane/dataspace leg committed as part of an external execution plan.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::block::execution_context::ExternalExecutionRouteLeg")]
pub struct ExternalExecutionRouteLeg {
    /// Lane selected for this leg.
    pub lane_id: LaneId,
    /// Dataspace selected for this leg.
    pub dataspace_id: DataSpaceId,
    /// Role assigned to this leg.
    pub role: ExternalExecutionRouteRole,
}
impl ExternalExecutionRouteLeg {
    /// Construct an execution route leg.
    #[must_use]
    pub const fn new(
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        role: ExternalExecutionRouteRole,
    ) -> Self {
        Self {
            lane_id,
            dataspace_id,
            role,
        }
    }
}
/// Routing context used to execute one external block entrypoint.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::block::execution_context::ExternalExecutionContext")]
pub struct ExternalExecutionContext {
    /// Hash of the external entrypoint this context belongs to.
    pub entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Lane selected for execution.
    pub lane_id: LaneId,
    /// Dataspace selected for execution.
    pub dataspace_id: DataSpaceId,
    /// Deterministic digest of the full routing plan used for execution.
    pub routing_plan_digest: Hash,
    /// Full coordinator/participant route plan used for execution.
    pub routing_plan_legs: Vec<ExternalExecutionRouteLeg>,
}
impl ExternalExecutionContext {
    /// Construct routing context for one external entrypoint.
    #[must_use]
    pub fn new(
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
    ) -> Self {
        let routing_plan_legs = vec![ExternalExecutionRouteLeg::new(
            lane_id,
            dataspace_id,
            ExternalExecutionRouteRole::Coordinator,
        )];
        let routing_plan_digest =
            RoutingPlan::single(RoutingDecision::new(lane_id, dataspace_id)).digest();
        Self {
            entrypoint_hash,
            lane_id,
            dataspace_id,
            routing_plan_digest,
            routing_plan_legs,
        }
    }
    /// Construct routing context with a committed full routing plan.
    #[must_use]
    pub fn with_routing_plan(
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        routing_plan_digest: Hash,
        routing_plan_legs: Vec<ExternalExecutionRouteLeg>,
    ) -> Self {
        Self {
            entrypoint_hash,
            lane_id,
            dataspace_id,
            routing_plan_digest,
            routing_plan_legs,
        }
    }
}
/// Ordered execution context for external entrypoints in a block payload.
#[derive(
    Debug, Clone, PartialEq, Eq, Decode, IntoSchema, DeriveJsonSerialize, DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::block::execution_context::BlockExecutionContextBundle")]
pub struct BlockExecutionContextBundle {
    /// Exact first-release bundle layout. Only version one is supported.
    pub version: u8,
    /// Routing context entries aligned with the block's external entrypoints.
    pub external: Vec<ExternalExecutionContext>,
    /// The lane blocks this global block merges (`specs/sumeragi_lanes.md` §4.2).
    #[norito(required)]
    pub lane_merge: Option<crate::sumeragi_lanes::SumeragiLaneMergeSection>,
}

/// Archived Norito representation of the execution-context bundle.
pub type ArchivedBlockExecutionContextBundle = ncore::Archived<BlockExecutionContextBundle>;

/// Encode-only projection. Keep the ordinary field order, prefixes and depth
/// accounting. Only the external sequence can share repeated routing bytes.
#[derive(Encode)]
struct BundleFields<'a> {
    version: u8,
    external: ExternalRows<'a>,
    lane_merge: OutputFieldRef<'a, Option<crate::sumeragi_lanes::SumeragiLaneMergeSection>>,
}

impl<'a> From<&'a BlockExecutionContextBundle> for BundleFields<'a> {
    fn from(bundle: &'a BlockExecutionContextBundle) -> Self {
        let BlockExecutionContextBundle {
            version,
            external,
            lane_merge,
        } = bundle;
        Self {
            version: *version,
            external: ExternalRows(external),
            lane_merge: OutputFieldRef(lane_merge),
        }
    }
}

impl ncore::SerializePayload for BlockExecutionContextBundle {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        BundleFields::from(self).serialize(writer)
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        BundleFields::from(self).encoded_len_hint()
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        BundleFields::from(self).encoded_len_exact()
    }
}

/// The full bundle or only the original proposal prefix, before any merged rows.
#[derive(PartialEq, Eq)]
pub(super) struct ExternalRows<'a>(pub(super) &'a [ExternalExecutionContext]);

impl ncore::SerializePayload for ExternalRows<'_> {
    fn encoded_len_hint(&self) -> Option<usize> {
        ncore::sequence_encoded_len_hint(self.0)
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        ncore::sequence_encoded_len_exact(self.0)
    }

    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        // Only reuse an actual Norito row from this immutable sequence. Check
        // every routing field, including the supplied digest and the legs
        // separately. Neither a valid route nor a matching digest is assumed.
        let [first, rest @ ..] = self.0 else {
            return ncore::write_element_slice(writer, self.0);
        };
        if rest.is_empty()
            || ncore::encode_work_accounting_active()
            || ncore::decode_limits_active()
            || ncore::effective_decode_flags().is_some_and(|f| f != ncore::default_encode_flags())
            || !rest.iter().all(|row| {
                let ExternalExecutionContext {
                    entrypoint_hash: _,
                    lane_id,
                    dataspace_id,
                    routing_plan_digest,
                    routing_plan_legs,
                } = row;
                *lane_id == first.lane_id
                    && *dataspace_id == first.dataspace_id
                    && *routing_plan_digest == first.routing_plan_digest
                    && *routing_plan_legs == first.routing_plan_legs
            })
        {
            return ncore::write_element_slice(writer, self.0);
        }

        // The first field is the length-prefixed, fixed-width entrypoint hash.
        // Its replacement changes no length. Retain the original row encoder
        // on a scratch miss, before emitting even the sequence count.
        let mut row = [0u8; 256];
        let Ok(Some(used)) = norito::codec::encode_adaptive_into_scratch(first, &mut row) else {
            return ncore::write_element_slice(writer, self.0);
        };
        let offset = ncore::len_prefix_len(Hash::LENGTH);
        let hash = offset..offset + Hash::LENGTH;
        let row = &mut row[..used];
        if row.get(hash.clone()) != Some(first.entrypoint_hash.as_ref().as_slice()) {
            return ncore::write_element_slice(writer, self.0);
        }

        ncore::write_seq_len(
            writer,
            u64::try_from(self.0.len()).map_err(|_| ncore::Error::LengthMismatch)?,
        )?;
        for context in self.0 {
            row[hash.clone()].copy_from_slice(context.entrypoint_hash.as_ref());
            ncore::write_len(writer, used as u64)?;
            writer.write_all(row)?;
        }
        Ok(())
    }
}

impl BlockExecutionContextBundle {
    /// Current supported bundle layout.
    pub const VERSION: u8 = BLOCK_EXECUTION_CONTEXT_BUNDLE_VERSION_V1;
    /// Return whether this bundle advertises the current first-release layout.
    #[must_use]
    pub const fn has_current_version(&self) -> bool {
        self.version == Self::VERSION
    }
    /// Construct an ordered execution context bundle.
    #[must_use]
    pub const fn new(external: Vec<ExternalExecutionContext>) -> Self {
        Self {
            version: Self::VERSION,
            external,
            lane_merge: None,
        }
    }
    /// Returns true when the bundle carries no execution context.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.external.is_empty() && self.lane_merge.is_none()
    }
}
impl Default for BlockExecutionContextBundle {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn entrypoint_hash(label: &[u8]) -> HashOf<TransactionEntrypoint> {
        HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(label))
    }
    #[derive(Encode)]
    struct OrdinaryBundle<'a> {
        version: u8,
        external: OutputFieldRef<'a, Vec<ExternalExecutionContext>>,
        lane_merge: OutputFieldRef<'a, Option<crate::sumeragi_lanes::SumeragiLaneMergeSection>>,
    }

    fn ordinary(bundle: &BlockExecutionContextBundle) -> OrdinaryBundle<'_> {
        OrdinaryBundle {
            version: bundle.version,
            external: OutputFieldRef(&bundle.external),
            lane_merge: OutputFieldRef(&bundle.lane_merge),
        }
    }

    fn repeated_bundle(count: usize) -> BlockExecutionContextBundle {
        BlockExecutionContextBundle::new(
            (0..count)
                .map(|i| {
                    ExternalExecutionContext::new(
                        entrypoint_hash(&i.to_le_bytes()),
                        LaneId::new(7),
                        DataSpaceId::new(99),
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn repeated_routing_preserves_each_hash_and_every_route_field() {
        use ncore::SerializePayload as _;

        let check = |bundle: &BlockExecutionContextBundle| {
            let reference = ordinary(bundle);
            assert_eq!(bundle.encode(), reference.encode());
            for flags in [
                0,
                ncore::default_encode_flags(),
                ncore::WireLayout::Dense.code(),
            ] {
                let _layout = ncore::DecodeFlagsGuard::enter(flags);
                assert_eq!(bundle.encoded_len_hint(), reference.encoded_len_hint());
                assert_eq!(bundle.encoded_len_exact(), reference.encoded_len_exact());
                let stream = |value: &dyn ncore::SerializePayload| {
                    let mut output = Vec::new();
                    value
                        .serialize(&mut ncore::Encoder::new(&mut output))
                        .unwrap();
                    output
                };
                assert_eq!(stream(bundle), stream(&reference));
            }
            let frame = norito::to_bytes(bundle).unwrap();
            let restored: BlockExecutionContextBundle = norito::decode_from_bytes(&frame).unwrap();
            assert_eq!(&restored, bundle);
        };

        for n in [0, 1, 2, 129] {
            check(&repeated_bundle(n));
        }
        let mut bundle = repeated_bundle(4);
        for row in &mut bundle.external {
            row.routing_plan_legs.push(ExternalExecutionRouteLeg::new(
                LaneId::new(12),
                DataSpaceId::new(100),
                ExternalExecutionRouteRole::Participant,
            ));
        }
        check(&bundle);
        for field in 0..4 {
            let mut mixed = bundle.clone();
            let row = &mut mixed.external[3];
            match field {
                0 => row.lane_id = LaneId::new(8),
                1 => row.dataspace_id = DataSpaceId::new(8),
                2 => row.routing_plan_digest = Hash::new(b"different"),
                _ => row.routing_plan_legs.reverse(),
            }
            check(&mixed);
        }
        for row in &mut bundle.external {
            row.routing_plan_legs.resize(64, row.routing_plan_legs[0]);
        }
        check(&bundle);
    }

    #[test]
    fn repeated_routing_keeps_metered_work_and_refusal_points() {
        let bundle = repeated_bundle(8);
        let reference = ordinary(&bundle);
        let measure = |value: &dyn ncore::SerializePayload, operations| {
            let mut budget = ncore::EncodeWorkBudget::new(usize::MAX, operations);
            let limits = ncore::EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: usize::MAX,
            };
            let result = ncore::with_cumulative_encode_work(&mut budget, || {
                ncore::with_bounded_encode_work(limits, || {
                    value.serialize(&mut ncore::Encoder::new(&mut std::io::sink()))
                })
            })
            .unwrap();
            (
                result.is_ok(),
                usize::MAX - budget.remaining_byte_visits(),
                operations - budget.remaining_operations(),
            )
        };
        let observed = measure(&reference, usize::MAX);
        assert!(observed.0 && observed.2 > 0);
        assert_eq!(measure(&bundle, usize::MAX), observed);
        let short = observed.2 - 1;
        let refused = measure(&reference, short);
        assert!(!refused.0);
        assert_eq!(measure(&bundle, short), refused);
    }

    #[test]
    fn external_execution_context_new_commits_single_route_plan() {
        let lane_id = LaneId::new(3);
        let dataspace_id = DataSpaceId::new(7);
        let context =
            ExternalExecutionContext::new(entrypoint_hash(b"entrypoint"), lane_id, dataspace_id);
        assert_eq!(context.lane_id, lane_id);
        assert_eq!(context.dataspace_id, dataspace_id);
        assert_eq!(
            context.routing_plan_digest,
            RoutingPlan::single(RoutingDecision::new(lane_id, dataspace_id)).digest()
        );
        assert_eq!(
            context.routing_plan_legs,
            vec![ExternalExecutionRouteLeg::new(
                lane_id,
                dataspace_id,
                ExternalExecutionRouteRole::Coordinator,
            )]
        );
    }
    #[test]
    fn external_execution_context_with_routing_plan_preserves_full_plan() {
        let lane_id = LaneId::new(1);
        let dataspace_id = DataSpaceId::new(7);
        let routing_plan_digest = Hash::new(b"native-amx-plan");
        let routing_plan_legs = vec![
            ExternalExecutionRouteLeg::new(
                lane_id,
                dataspace_id,
                ExternalExecutionRouteRole::Coordinator,
            ),
            ExternalExecutionRouteLeg::new(
                LaneId::new(2),
                DataSpaceId::new(8),
                ExternalExecutionRouteRole::Participant,
            ),
        ];
        let context = ExternalExecutionContext::with_routing_plan(
            entrypoint_hash(b"native-entrypoint"),
            lane_id,
            dataspace_id,
            routing_plan_digest,
            routing_plan_legs.clone(),
        );
        assert_eq!(context.routing_plan_digest, routing_plan_digest);
        assert_eq!(context.routing_plan_legs, routing_plan_legs);
    }

    #[test]
    fn execution_context_json_requires_every_nullable_slot() {
        let external = ExternalExecutionContext::new(
            entrypoint_hash(b"explicit-route-leg"),
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        );
        let mut unknown_leg = norito::json::to_value(&external.routing_plan_legs[0])
            .expect("serialize external route leg");
        unknown_leg
            .as_object_mut()
            .expect("external route leg JSON object")
            .insert("pre_release_field".to_owned(), norito::json::Value::Null);
        assert!(
            norito::json::from_value::<ExternalExecutionRouteLeg>(unknown_leg).is_err(),
            "the first-release external route leg must reject unknown fields"
        );

        let bundle = BlockExecutionContextBundle::new(Vec::new());
        let mut missing =
            norito::json::to_value(&bundle).expect("serialize block execution context bundle");
        missing
            .as_object_mut()
            .expect("block execution context JSON object")
            .remove("lane_merge");
        assert!(
            norito::json::from_value::<BlockExecutionContextBundle>(missing).is_err(),
            "the first-release block context must require its nullable lane-merge slot"
        );
    }
}

#[cfg(test)]
mod captured_execution_context_schema_tests;
