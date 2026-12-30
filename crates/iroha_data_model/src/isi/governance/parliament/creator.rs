//! The generic Parliament creator uses the closed proposal set in its schema,
//! archived decoder, direct slice decoder and JSON reader.

use super::CreateParliamentGovernanceAttemptV1 as Attempt;
use crate::governance::types::{ProposalKind, baseline};
use norito::{
    Archived, DeserializePayload, SerializePayload,
    core::{Encoder, PayloadRef},
    json::{self, JsonDeserialize},
};

#[derive(iroha_schema::IntoSchema, DeserializePayload, crate::DeriveJsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct CreateParliamentGovernanceAttemptV1 {
    proposal: baseline::ProposalKind,
    attempt_sequence: u32,
}

impl From<CreateParliamentGovernanceAttemptV1> for Attempt {
    fn from(value: CreateParliamentGovernanceAttemptV1) -> Self {
        Self {
            proposal: value.proposal.into(),
            attempt_sequence: value.attempt_sequence,
        }
    }
}

// Borrow the validated payload to avoid cloning a runtime change set.
#[derive(SerializePayload)]
struct Fields<'a> {
    proposal: PayloadRef<'a, ProposalKind>,
    attempt_sequence: u32,
}

impl Attempt {
    fn fields(&self) -> Result<Fields<'_>, norito::Error> {
        baseline::check(&self.proposal).map_err(|reason| norito::Error::Message(reason.into()))?;
        Ok(Fields {
            proposal: PayloadRef(&self.proposal),
            attempt_sequence: self.attempt_sequence,
        })
    }
}

impl SerializePayload for Attempt {
    fn serialize(&self, encoder: &mut Encoder<'_>) -> Result<(), norito::Error> {
        self.fields()?.serialize(encoder)
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        self.fields().ok()?.encoded_len_hint()
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        self.fields().ok()?.encoded_len_exact()
    }
}

impl<'de> DeserializePayload<'de> for Attempt {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("canonical Parliament creator")
    }

    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, norito::Error> {
        CreateParliamentGovernanceAttemptV1::try_deserialize(archived.cast()).map(Into::into)
    }
}

impl JsonDeserialize for Attempt {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        CreateParliamentGovernanceAttemptV1::json_deserialize(parser).map(Into::into)
    }
}
