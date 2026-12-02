//! Account-controlled enrollment in the selected ML-DSA-87 transaction definition.
use super::*;

isi! {
    /// Install, rotate, or revoke the directly signing member's ML-DSA-87 transaction key.
    /// The ordinary single-key controller must sign this instruction as its sole external input.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::mldsa87_transaction_key::SetMlDsa87TransactionKeyV1")]
    pub struct SetMlDsa87TransactionKeyV1 {
        /// Expected last generation, or zero for an account that never enrolled.
        pub expected_generation: u64,
        /// Digest from the governed transaction signer, or absent to revoke.
        #[norito(required)]
        pub key_digest: Option<iroha_crypto::Hash>,
    }
}
impl crate::seal::Instruction for SetMlDsa87TransactionKeyV1 {}
impl SetMlDsa87TransactionKeyV1 {
    /// Stable wire identity of this enrollment operation.
    pub const WIRE_ID: &'static str = "iroha.transaction.mldsa87.key.set.v1";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_and_revoke_roundtrip_under_their_own_wire_identity() {
        for key_digest in [None, Some(iroha_crypto::Hash::new(b"example enrollment"))] {
            let operation = SetMlDsa87TransactionKeyV1 {
                expected_generation: 9,
                key_digest,
            };
            let boxed = InstructionBox::from(operation.clone());
            assert_eq!(
                instruction_wire_id(&boxed),
                Some(SetMlDsa87TransactionKeyV1::WIRE_ID)
            );
            let bytes = norito::encode_canonical(&operation).unwrap();
            assert_eq!(
                norito::decode_canonical::<SetMlDsa87TransactionKeyV1>(&bytes).unwrap(),
                operation
            );
        }
    }
}
