//! The authority of one parent-service preparation and the native parent it has proved.
//!
//! One assembly attempt needs the parent relation twice: before the producer copy is made and
//! before that copy is lent. Its cost is one certificate, one signature for each signed row
//! and the payload hash. The first pass leaves a verdict inside the authority that checked it.
//! The verdict answers for that relation alone; the State cut, the physical source slots and
//! the assembly parent are compared again on every lend (`require_complete`,
//! `check_parent_service_original`).

use super::super::funded_authority::FundedAuthorityGraph;
use super::*;
use iroha_data_model::{block::SharedSignedBlock, sumeragi_finality::MeasuredBlockWire};
use iroha_sumeragi::types::HeightConfig;

/// The authority graph of one preparation. A verdict cannot leave it: only
/// [`Self::prove`] writes one, about this graph, and both retire together.
pub(super) struct ParentServiceAuthority {
    graph: FundedAuthorityGraph,
    proved: Option<ProvedParent>,
}

/// The exact inputs of one passed [`verify_native_relation`]. The two shared blocks keep their
/// allocations alive, so no later block can take the address of a proved one.
struct ProvedParent {
    predecessor: SharedSignedBlock,
    parent: SharedSignedBlock,
    instance: Hash32,
    root_scope: SumeragiRootScope,
}

impl From<FundedAuthorityGraph> for ParentServiceAuthority {
    fn from(graph: FundedAuthorityGraph) -> Self {
        Self {
            graph,
            proved: None,
        }
    }
}

impl ParentServiceAuthority {
    pub(super) fn set_availability_pool(&mut self, pool: Option<Arc<rayon::ThreadPool>>) {
        self.graph.set_availability_pool(pool);
    }
    pub(super) fn projection<'a>(
        &'a self,
        material: &'a ValidatorEpochContextV1,
    ) -> AuthorityRef<'a> {
        self.graph.projection(material)
    }
    pub(super) fn config(&self) -> &HeightConfig {
        self.graph.config()
    }

    /// Check the relation of two full native receipts, unless this authority has proved it.
    /// A refusal leaves no verdict. The check charges its scratch to a caller's codec
    /// allowance; a caller with one is left to its own check, so it is charged once as before.
    pub(super) fn prove(
        &mut self,
        context: PrefixVerifierContext,
        predecessor: &CommittedBlock,
        parent: &CommittedBlock,
        measured: Option<&MeasuredBlockWire>,
    ) -> Result<(), ParentServiceError> {
        if !norito::core::unmetered_encode_root() || self.has_proved(context, predecessor, parent) {
            return Ok(());
        }
        let schedule::ScheduledSlot::Ready(scheduled) = &predecessor.commitment().schedule.next
        else {
            unreachable!("original complete authority is ready")
        };
        verify_native_relation(
            context,
            predecessor,
            parent,
            measured,
            self.projection(&scheduled.epoch),
            self.config(),
        )?;
        self.proved = Some(ProvedParent {
            predecessor: predecessor.block().clone(),
            parent: parent.block().clone(),
            instance: context.instance,
            root_scope: context.root_scope,
        });
        Ok(())
    }

    /// Whether this authority has proved exactly these receipts for this instance and scope.
    /// A caller with a codec allowance never uses the verdict.
    pub(super) fn has_proved(
        &self,
        context: PrefixVerifierContext,
        predecessor: &CommittedBlock,
        parent: &CommittedBlock,
    ) -> bool {
        norito::core::unmetered_encode_root()
            && self.proved.as_ref().is_some_and(|proved| {
                cfg!(all(test, sumeragi_core_mutation = "HC1121"))
                    || (SharedSignedBlock::ptr_eq(&proved.predecessor, predecessor.block())
                        && SharedSignedBlock::ptr_eq(&proved.parent, parent.block())
                        && proved.instance == context.instance
                        && proved.root_scope == context.root_scope)
            })
    }
}

/// The certificate, the availability of the signed rows and payload, and the epoch boundary
/// of `current`. The predecessor may be an archived or portable decision.
pub(super) fn verify_native_relation(
    context: PrefixVerifierContext,
    predecessor: &dyn ParentServiceBlock,
    current: &CommittedBlock,
    measured: Option<&MeasuredBlockWire>,
    authority: AuthorityRef<'_>,
    config: &HeightConfig,
) -> Result<(), ParentServiceError> {
    let descriptor = measured.map(|measured| ParentCertificateSource {
        original: current,
        measured,
    });
    context
        .prepare_certificate_source_with_admission(
            descriptor.as_ref().map_or(
                CertificateSource::Original(current),
                CertificateSource::Parent,
            ),
            authority,
            Some(config),
            None,
            &mut query_scratch_admission,
            None,
        )
        .map_err(parent_verification_source)?;
    verify_service_boundary(current, predecessor, authority).map_err(parent_source_failure)
}
