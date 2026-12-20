//! Decision labels shared by the instruction and certified World fixtures.
//! These identify Makoto replay outcomes, not Rust wire discriminants.
use iroha_data_model::{
    id::IdBox,
    isi::{InstructionType, error::InstructionExecutionError},
};

/// Classify failures common to the two World exporters. New reasons must
/// be reviewed explicitly instead of falling back to a nearby code.
pub fn instruction_failure(error: &InstructionExecutionError) -> Option<u8> {
    match error {
        InstructionExecutionError::InvariantViolation(reason) => match &**reason {
            "insufficient fee custody balance" => Some(130),
            "asset mint amount must be non-zero" => Some(145),
            _ => None,
        },
        InstructionExecutionError::Repetition(repeated)
            if *repeated.instruction() == InstructionType::Register
                && matches!(repeated.id, IdBox::AccountId(_)) =>
        {
            Some(131)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{account::AccountId, isi::error::RepetitionError};

    use super::*;

    #[test]
    fn zero_mint_and_duplicate_account_have_distinct_replay_codes() {
        let key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
        let duplicate = InstructionExecutionError::Repetition(RepetitionError {
            instruction: InstructionType::Register,
            id: IdBox::AccountId(AccountId::new(key.public_key().clone())),
        });
        let classify = |reason: &str| {
            instruction_failure(&InstructionExecutionError::InvariantViolation(
                reason.into(),
            ))
        };
        assert_eq!(classify("asset mint amount must be non-zero"), Some(145));
        assert_eq!(instruction_failure(&duplicate), Some(131));
        assert_eq!(classify("insufficient fee custody balance"), Some(130));
        assert_eq!(classify("unrecognized rejection"), None);
    }
}
