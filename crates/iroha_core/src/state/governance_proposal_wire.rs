//! Closed proposal table schema and readers. The State API shares the wider
//! proposal enum with the Parliament reducer, so writers check membership.

use iroha_data_model::{
    account::AccountId,
    governance::types::{ProposalKind, baseline},
};
use norito::{
    Archived, DeserializePayload, SerializePayload,
    core::{Encoder, PayloadRef},
    json::{self, JsonDeserialize},
};

use super::{GovernanceProposalRecord as Record, GovernanceProposalStatus};

#[derive(iroha_schema::IntoSchema, DeserializePayload, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct GovernanceProposalRecord {
    proposer: AccountId,
    kind: baseline::ProposalKind,
    #[norito(json = "super::first_release_exact_json_u64_number")]
    created_height: u64,
    status: GovernanceProposalStatus,
}

impl From<GovernanceProposalRecord> for Record {
    fn from(value: GovernanceProposalRecord) -> Self {
        Self {
            proposer: value.proposer,
            kind: value.kind.into(),
            created_height: value.created_height,
            status: value.status,
        }
    }
}

// The common tags have identical payloads. Borrow them so that counting and
// streaming a proposal never clone a runtime change set.
#[derive(SerializePayload)]
struct Fields<'a> {
    proposer: PayloadRef<'a, AccountId>,
    kind: PayloadRef<'a, ProposalKind>,
    created_height: u64,
    status: GovernanceProposalStatus,
}

impl Record {
    fn fields(&self) -> Result<Fields<'_>, norito::Error> {
        baseline::check(&self.kind).map_err(|reason| norito::Error::Message(reason.into()))?;
        Ok(Fields {
            proposer: PayloadRef(&self.proposer),
            kind: PayloadRef(&self.kind),
            created_height: self.created_height,
            status: self.status,
        })
    }
}

impl SerializePayload for Record {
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

impl<'de> DeserializePayload<'de> for Record {
    fn deserialize(archived: &'de Archived<Self>) -> Self {
        GovernanceProposalRecord::deserialize(archived.cast()).into()
    }

    fn try_deserialize(archived: &'de Archived<Self>) -> Result<Self, norito::Error> {
        GovernanceProposalRecord::try_deserialize(archived.cast()).map(Into::into)
    }
}

impl JsonDeserialize for Record {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        GovernanceProposalRecord::json_deserialize(parser).map(Into::into)
    }
}
