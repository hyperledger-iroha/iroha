//! The historical schedule can execute only as the original committed transaction.
//! The ordinary certificate, roster, catalog, expiry and once-only checks follow
//! this additional gate. Neither the queue nor a subsequent proposal can use it.

use super::{ExecutionAttemptError, SignedTransaction, StateTransaction, ValidationFail, rejected};
use crate::execution_attempt::canonical_decode_attempt_error;

const PARENT: [u8; 32] = [
    0x37, 0xb0, 0xe1, 0xc6, 0x5e, 0xfe, 0x49, 0x6f, 0x21, 0xd0, 0xb4, 0xef, 0xc7, 0xe9, 0x69, 0x01,
    0x8b, 0x9d, 0x11, 0x79, 0x15, 0x2b, 0xbe, 0x1c, 0xd3, 0xe7, 0x43, 0x98, 0x2e, 0xa2, 0x06, 0xd1,
];
const BLOCK: [u8; 32] = [
    0xaf, 0x01, 0xd3, 0x3d, 0xf4, 0x44, 0x65, 0x16, 0xef, 0xbd, 0x1e, 0xea, 0x98, 0x5f, 0x14, 0x07,
    0x35, 0x25, 0xa3, 0xe4, 0x2b, 0xce, 0xee, 0xa6, 0x04, 0x20, 0x9d, 0x6f, 0x47, 0x69, 0x5b, 0x1f,
];
const INTENT: [u8; 32] = [
    0x54, 0xaa, 0xac, 0x22, 0x3e, 0x34, 0xf9, 0x9a, 0x4a, 0x01, 0x18, 0x6e, 0xf6, 0x90, 0x5e, 0xfc,
    0xaf, 0x32, 0x92, 0x5e, 0xec, 0xa8, 0x64, 0x1a, 0x29, 0x24, 0x2e, 0x19, 0xc5, 0xf7, 0xb9, 0xfb,
];
const INSTRUCTION_SHA256: [u8; 32] = [
    0x6e, 0x9d, 0xae, 0x8b, 0x5d, 0x70, 0x9e, 0x24, 0x16, 0x5d, 0x93, 0xb2, 0x8b, 0x38, 0x61, 0x57,
    0xbe, 0x99, 0x58, 0x55, 0x08, 0x54, 0x5c, 0x20, 0x99, 0x5a, 0x9e, 0x1e, 0x96, 0x51, 0x9c, 0x18,
];

fn matches_history(
    height: u64,
    parent: Option<[u8; 32]>,
    block: [u8; 32],
    intent: [u8; 32],
    instruction: [u8; 32],
) -> bool {
    height == 2_282
        && parent == Some(PARENT)
        && block == BLOCK
        && intent == INTENT
        && instruction == INSTRUCTION_SHA256
}

pub(super) fn check(
    state: &StateTransaction<'_, '_>,
    signed: &SignedTransaction,
) -> Result<(), ExecutionAttemptError<ValidationFail>> {
    let instruction = super::sole_instruction(signed.instructions())
        .ok_or_else(|| rejected("expected the sole historical Parliament instruction"))?;
    let (intent, frame) = norito::core::classify_decode_attempt(|| {
        Ok((
            signed.try_hash_as_entrypoint()?,
            norito::encode_canonical(instruction)?,
        ))
    })
    .map_err(|error| {
        canonical_decode_attempt_error(error, |_| rejected("cannot encode Parliament schedule"))
    })?;
    if !matches_history(
        state.block_height(),
        state
            ._curr_block
            .prev_block_hash()
            .map(|hash| *hash.as_ref()),
        *state.curr_block_hash().as_ref(),
        *intent.as_ref(),
        iroha_crypto::sha256(frame),
    ) {
        return Err(rejected("Parliament receipt outside its committed block").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_schedule_matches_the_release_catalog_and_is_excluded_from_the_queue() {
        use super::super::Schedule;
        use crate::runtime::{catalog::additions::PARLIAMENT_ANONYMOUS, release_catalog};
        use iroha_data_model::isi::{
            InstructionBox, taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1,
        };

        let bytes = include_bytes!(
            "../../../../iroha_data_model/src/runtime/taira_parliament_bootstrap/taira-2536-block-2282.nrt"
        );
        let instruction: InstructionBox = norito::decode_canonical(bytes).unwrap();
        let schedule = instruction
            .as_any()
            .downcast_ref::<ScheduleTairaParliamentBootstrapV1>()
            .unwrap();
        assert!(Schedule::ParliamentBootstrap(schedule).committed_parliament());
        schedule.certificate.verify().unwrap();
        let plan = &schedule.certificate.plan;
        let catalog = release_catalog().unwrap();
        let published = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let draft = catalog
            .activation(
                PARLIAMENT_ANONYMOUS.module,
                &catalog.baseline,
                &published,
                plan.network_id,
                plan.change_set.effective_height,
                plan.change_set.qualification,
            )
            .unwrap();
        assert_eq!(draft.id().unwrap(), plan.change_set.id().unwrap());
        assert_eq!(draft, plan.change_set);
    }

    #[test]
    fn committed_schedule_cannot_move_or_change() {
        let bytes = include_bytes!(
            "../../../../iroha_data_model/src/runtime/taira_parliament_bootstrap/taira-2536-block-2282.nrt"
        );
        let digest = iroha_crypto::sha256(bytes);
        assert!(matches_history(2282, Some(PARENT), BLOCK, INTENT, digest));
        assert!(!matches_history(2283, Some(PARENT), BLOCK, INTENT, digest));
        assert!(!matches_history(2282, None, BLOCK, INTENT, digest));
        assert!(!matches_history(2282, Some(BLOCK), BLOCK, INTENT, digest));
        assert!(!matches_history(2282, Some(PARENT), PARENT, INTENT, digest));
        assert!(!matches_history(2282, Some(PARENT), BLOCK, BLOCK, digest));
        assert!(!matches_history(2282, Some(PARENT), BLOCK, INTENT, INTENT));
    }
}
