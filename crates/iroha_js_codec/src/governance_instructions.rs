//! Strict native JSON projections for citizenship, citizen referenda and the lifecycle of a
//! Parliament attempt.
//!
//! The model owns every identifier, root and hash. Heights are full `u64` values and stay raw
//! JSON integer tokens.

use iroha_data_model::{
    governance::{
        anonymous_ballot::{RegisterParliamentCredentialV1, SubmitAnonymousParliamentTransitionV1},
        citizen_referendum::validate_citizen_referendum_text_v1,
    },
    isi::{
        InstructionBox,
        citizen_referendum::CreateCitizenReferendumV1,
        governance::{SubmitParliamentLifecycleTransitionV1, UnregisterCitizen},
    },
};
use norito::json::{self, Value};

use crate::{CodecError, CodecErrorKind, CodecResult};

/// The rules of an instruction that need no ledger state.
trait StaticRules {
    fn check(&self) -> Result<(), String>;
}

impl StaticRules for UnregisterCitizen {
    fn check(&self) -> Result<(), String> {
        Ok(())
    }
}

impl StaticRules for CreateCitizenReferendumV1 {
    fn check(&self) -> Result<(), String> {
        validate_citizen_referendum_text_v1(&self.referendum_id, &self.title, &self.question)
            .map_err(|error| error.to_string())
    }
}

impl StaticRules for SubmitParliamentLifecycleTransitionV1 {
    fn check(&self) -> Result<(), String> {
        self.validate_static().map_err(str::to_owned)
    }
}

impl StaticRules for SubmitAnonymousParliamentTransitionV1 {
    fn check(&self) -> Result<(), String> {
        self.validate_static().map_err(str::to_owned)
    }
}

impl StaticRules for RegisterParliamentCredentialV1 {
    fn check(&self) -> Result<(), String> {
        // The typed registration bounds its proof. Eligibility, authority and proof
        // verification require the committed election and remain Core checks.
        if self.governance_attempt_id.as_bytes() == &[0; 32] {
            return Err("governance attempt id must be non-zero".into());
        }
        if self.election_attempt_id.as_bytes() == &[0; 32] {
            return Err("body election attempt id must be non-zero".into());
        }
        Ok(())
    }
}

macro_rules! governance_codec {
    ($($ty:ident),+ $(,)?) => {
        /// Admit one exact governance envelope, or return `None`.
        pub fn from_json(value: &Value) -> Option<CodecResult<InstructionBox>> {
            let Value::Object(envelope) = value else { return None; };
            $(if let Some(payload) = envelope.get(stringify!($ty)) {
                return Some((|| {
                    crate::require_exact_json_fields(
                        envelope,
                        &[stringify!($ty)],
                        "governance instruction envelope",
                    )?;
                    let typed: $ty = crate::strict_typed_instruction(payload, stringify!($ty))?;
                    typed.check().map_err(|reason| {
                        CodecError::new(
                            CodecErrorKind::InvalidArgument,
                            format!("{}: {reason}", stringify!($ty)),
                        )
                    })?;
                    Ok(typed.into())
                })());
            })+
            None
        }

        /// Render a governance instruction through its exact envelope.
        pub fn to_json(instruction: &InstructionBox) -> Option<CodecResult<Value>> {
            $(if let Some(typed) = instruction.as_any().downcast_ref::<$ty>() {
                return Some(
                    json::to_value(typed)
                        .map(|payload| crate::instruction_envelope(stringify!($ty), payload))
                        .map_err(crate::codec_error),
                );
            })+
            None
        }
    };
}

governance_codec!(
    UnregisterCitizen,
    CreateCitizenReferendumV1,
    SubmitParliamentLifecycleTransitionV1,
    SubmitAnonymousParliamentTransitionV1,
    RegisterParliamentCredentialV1,
);

#[cfg(test)]
#[path = "governance_instruction_tests.rs"]
mod tests;
