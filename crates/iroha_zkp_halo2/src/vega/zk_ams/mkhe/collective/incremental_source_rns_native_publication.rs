//! One native40 coefficient source, publisher and authenticated reader.
//!
//! This private path owns the key, repeatable opening snapshot and all 3,520
//! publication receipts. It provides no live correspondence or release authority.

#![allow(
    dead_code,
    reason = "private native40 publication awaits governed correspondence"
)]

#[cfg(test)]
use super::super::super::rns_native_source::{
    ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1, ZkAmsMkheRnsNativeSourceReceiptV1,
};
#[cfg(test)]
use super::super::super::{
    direct_object_transport::{
        ZkAmsMkheDirectObjectCasPublicationV1, ZkAmsMkheDirectObjectPublicationReceiptV1,
        ZkAmsMkheDirectObjectReadAtProviderV1,
    },
    rns_native_profile::ZK_AMS_MKHE_RNS_NATIVE_LIMBS_V1,
    rns_native_public_polynomial_publisher::{
        RnsNativePublicPolynomialReaderHandoffV1, RnsNativePublicationKeyV1,
        publish_rns_native_openings_v1,
    },
    rns_native_public_polynomial_reader::{
        RnsNativePublicPolynomialEvaluationV1, RnsNativePublicPolynomialReadReceiptV1,
    },
    rns_native_qpcs_prefix::RnsNativeQpcsRelationScheduleV1,
};

#[cfg(test)]
const QPCS_REPETITIONS_V2: usize = 5;
#[cfg(test)]
const QPCS_EVALUATIONS_V2: usize = ZK_AMS_MKHE_RNS_NATIVE_LIMBS_V1 * QPCS_REPETITIONS_V2;

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
enum RnsNativePublicationErrorV2 {
    Publication,
    Reader,
    Statement,
    ResourceCeiling,
    Poisoned,
    InvalidOrder,
    Incomplete,
}

#[cfg(test)]
struct RnsNativeWholePublicationOwnersV2 {
    lifecycle_digest: [u8; 32],
    receipts: Box<[ZkAmsMkheDirectObjectPublicationReceiptV1]>,
}

#[cfg(test)]
struct RnsNativeExistingReaderBridgeV2<P: ZkAmsMkheDirectObjectReadAtProviderV1> {
    reader: RnsNativePublicPolynomialReaderHandoffV1<P>,
    epoch: u64,
    governed_roster_digest: [u8; 32],
    receipt: ZkAmsMkheRnsNativeSourceReceiptV1,
}

/// Keep the snapshot by value throughout publication and pre-transcript
/// validation. The later qPCS step still requires the original budgeted
/// opening owner. An error drops the complete owner.
#[cfg(test)]
fn publish_and_prepare_native_statement_v1<P, S>(
    key: RnsNativePublicationKeyV1,
    mut source: S,
    publisher: P,
) -> Result<
    pretranscript_public_statement_v2::RnsNativePreTranscriptPublicStatementV2<P, S>,
    RnsNativePublicationErrorV2,
>
where
    P: ZkAmsMkheDirectObjectCasPublicationV1,
    S: ZkAmsMkheRnsNativeRepeatableSourceSnapshotV1,
{
    let receipt = key.receipt();
    let epoch = key.epoch();
    let governed_roster_digest = key.roster_digest();
    let reader = publish_rns_native_openings_v1(key, &mut source, publisher)
        .map_err(|_| RnsNativePublicationErrorV2::Publication)?
        .into_reader_handoff_v1()
        .map_err(|_| RnsNativePublicationErrorV2::Reader)?;
    let bridge = RnsNativeExistingReaderBridgeV2 {
        reader,
        epoch,
        governed_roster_digest,
        receipt,
    };
    pretranscript_public_statement_v2::prepare_existing_reader_inner_v2(bridge, source)
        .map_err(|_| RnsNativePublicationErrorV2::Statement)
}

/// One owned relation schedule threaded through exactly 40*5 reader outputs.
#[cfg(test)]
struct RnsNativeSingleQpcsScheduleBatchV2<P>
where
    P: ZkAmsMkheDirectObjectReadAtProviderV1,
{
    bridge: RnsNativeExistingReaderBridgeV2<P>,
    schedule: Option<RnsNativeQpcsRelationScheduleV1>,
    evaluations: Vec<RnsNativePublicPolynomialEvaluationV1>,
    next_evaluation: usize,
    poisoned: bool,
}

#[cfg(test)]
impl<P> RnsNativeSingleQpcsScheduleBatchV2<P>
where
    P: ZkAmsMkheDirectObjectReadAtProviderV1,
{
    fn begin_v2(
        bridge: RnsNativeExistingReaderBridgeV2<P>,
        schedule: RnsNativeQpcsRelationScheduleV1,
    ) -> Result<Self, RnsNativePublicationErrorV2> {
        let mut evaluations = Vec::new();
        evaluations
            .try_reserve_exact(QPCS_EVALUATIONS_V2)
            .map_err(|_| RnsNativePublicationErrorV2::ResourceCeiling)?;
        Ok(Self {
            bridge,
            schedule: Some(schedule),
            evaluations,
            next_evaluation: 0,
            poisoned: false,
        })
    }

    fn take_next_evaluation_v2(
        &mut self,
    ) -> Result<RnsNativePublicPolynomialEvaluationV1, RnsNativePublicationErrorV2> {
        if self.poisoned {
            return Err(RnsNativePublicationErrorV2::Poisoned);
        }
        self.poisoned = true;
        if self.next_evaluation >= QPCS_EVALUATIONS_V2 {
            return Err(RnsNativePublicationErrorV2::InvalidOrder);
        }
        let limb = self.next_evaluation / QPCS_REPETITIONS_V2;
        let repetition = self.next_evaluation % QPCS_REPETITIONS_V2;
        let schedule = self
            .schedule
            .as_ref()
            .ok_or(RnsNativePublicationErrorV2::Incomplete)?;
        let evaluation = self
            .bridge
            .reader
            .take_next_evaluation_v1(schedule, limb, repetition)
            .map_err(|_| RnsNativePublicationErrorV2::Reader)?;
        self.evaluations.push(evaluation);
        self.next_evaluation += 1;
        self.poisoned = false;
        Ok(evaluation)
    }

    fn finish_v2(
        mut self,
    ) -> Result<RnsNativeCompletedQpcsSourceReadV2, RnsNativePublicationErrorV2> {
        if self.poisoned {
            return Err(RnsNativePublicationErrorV2::Poisoned);
        }
        self.poisoned = true;
        if self.next_evaluation != QPCS_EVALUATIONS_V2
            || self.evaluations.len() != QPCS_EVALUATIONS_V2
        {
            return Err(RnsNativePublicationErrorV2::Incomplete);
        }
        let completed = self
            .bridge
            .reader
            .finish_v1()
            .map_err(|_| RnsNativePublicationErrorV2::Reader)?;
        let lifecycle_digest = completed.digest_v1();
        let (read_receipt, receipts) = completed.into_parts_v1();
        let owners = RnsNativeWholePublicationOwnersV2 {
            lifecycle_digest,
            receipts,
        };
        let schedule = self
            .schedule
            .take()
            .ok_or(RnsNativePublicationErrorV2::Incomplete)?;
        Ok(RnsNativeCompletedQpcsSourceReadV2 {
            owners,
            schedule,
            evaluations: self.evaluations.into_boxed_slice(),
            read_receipt,
        })
    }
}

/// Exact complete public read plus all 200 ordered values, the same move-only
/// qPCS schedule, and every original publication receipt.
#[cfg(test)]
struct RnsNativeCompletedQpcsSourceReadV2 {
    owners: RnsNativeWholePublicationOwnersV2,
    schedule: RnsNativeQpcsRelationScheduleV1,
    evaluations: Box<[RnsNativePublicPolynomialEvaluationV1]>,
    read_receipt: RnsNativePublicPolynomialReadReceiptV1,
}

#[cfg(test)]
impl RnsNativeCompletedQpcsSourceReadV2 {
    const fn schedule_v2(&self) -> &RnsNativeQpcsRelationScheduleV1 {
        &self.schedule
    }

    fn evaluations_v2(&self) -> &[RnsNativePublicPolynomialEvaluationV1] {
        &self.evaluations
    }

    const fn read_receipt_v2(&self) -> &RnsNativePublicPolynomialReadReceiptV1 {
        &self.read_receipt
    }
}

#[path = "incremental_source_rns_native_publication/pretranscript_public_statement_v2.rs"]
mod pretranscript_public_statement_v2;
#[cfg(test)]
pub(in crate::vega::zk_ams::mkhe) use pretranscript_public_statement_v2::{
    RnsNativeClaimedDirectNumericOriginV2, RnsNativeQpcsCompositeAuthorityV2,
};

#[path = "incremental_source_rns_native_publication/numeric_opening_handoff_v2.rs"]
mod numeric_opening_handoff_v2;
