//! Creation of a standalone public referendum by a citizen
//! (`crate::governance::citizen_referendum`).
//!
//! Voting keeps its first instructions, [`crate::isi::governance::CastPlainBallot`] and
//! [`crate::isi::governance::UpdatePlainConviction`].

use super::*;
use iroha_crypto::Hash;

isi! {
    /// Ask the citizens a question.
    ///
    /// The signer must be a citizen at the configured bond and is recorded as the proposer. The
    /// ledger freezes its configured public voting policy in the new referendum.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::citizen_referendum::CreateCitizenReferendumV1")]
    pub struct CreateCitizenReferendumV1 {
        /// Selector of the new referendum.
        pub referendum_id: String,
        /// One-line title.
        pub title: String,
        /// The question that Aye and Nay answer.
        pub question: String,
        /// Digest of a longer document kept off the ledger.
        #[norito(required)]
        pub details_digest: Option<Hash>,
        /// First height at which citizens can vote.
        pub start_height: u64,
        /// Last height at which citizens can vote.
        pub end_height: u64,
    }
}
impl crate::seal::Instruction for CreateCitizenReferendumV1 {}
impl CreateCitizenReferendumV1 {
    /// Stable wire identity.
    pub const WIRE_ID: &'static str = "iroha.governance.citizen_referendum.create.v1";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_round_trips_under_its_wire_identity() {
        for details_digest in [None, Some(Hash::new(b"details"))] {
            let instruction = CreateCitizenReferendumV1 {
                referendum_id: "park-lights".to_owned(),
                title: "Lights".to_owned(),
                question: "On?".to_owned(),
                details_digest,
                start_height: 10,
                end_height: u64::MAX,
            };
            let boxed: InstructionBox = instruction.clone().into();
            let bytes = norito::encode_canonical(&boxed).expect("encode");
            let decoded: InstructionBox = norito::decode_canonical(&bytes).expect("decode");
            assert_eq!(
                decoded.as_any().downcast_ref::<CreateCitizenReferendumV1>(),
                Some(&instruction)
            );
            assert_eq!(
                crate::isi::instruction_wire_id(&decoded),
                Some(CreateCitizenReferendumV1::WIRE_ID)
            );
        }
    }
}
