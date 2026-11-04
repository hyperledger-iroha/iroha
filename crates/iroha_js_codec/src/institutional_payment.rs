//! Strict JSON adapter for the separate selected institutional payment protocol.
//! This boundary authenticates the canonical native wire shape. Current selector, original
//! quorum, verified quote evidence and monetary authority remain the protocol/execution owners.
use super::{CodecError, CodecErrorKind, CodecResult};
use iroha_data_model::isi::{Instruction, InstructionBox, institutional_fee::*};
use norito::json::{self, Value};
fn invalid(reason: impl Into<String>) -> CodecError {
    CodecError::new(CodecErrorKind::InvalidArgument, reason)
}
fn propose(value: &ProposeInstitutionalPaymentV1) -> CodecResult<()> {
    value.terms.validate().map_err(invalid)
}
fn approve(value: &ApproveInstitutionalPaymentV1) -> CodecResult<()> {
    if value.account_id.multisig_policy().is_none() {
        return Err(invalid(
            "institutional approval requires a canonical multisig account",
        ));
    }
    Ok(())
}
fn cancel(value: &CancelInstitutionalPaymentV1) -> CodecResult<()> {
    if value.account_id.multisig_policy().is_none() {
        return Err(invalid(
            "institutional cancellation requires a canonical multisig account",
        ));
    }
    Ok(())
}
macro_rules! instructions {
    ($($ty:ident=>$validate:ident),+$(,)?)=>{
        pub(super) fn from_json(value:&Value)->Option<CodecResult<InstructionBox>> {
            let Value::Object(fields)=value else{return None;};
            let name=fields.keys().find(|name|matches!(name.as_str(),$(stringify!($ty))|+))?;
            if fields.len()!=1 {return Some(Err(invalid("institutional instruction requires exactly one variant")));}
            Some(match name.as_str() {
                $(stringify!($ty)=>super::strict_typed_instruction::<$ty>(&fields[name],name).and_then(|instruction| {$validate(&instruction)?;Ok(instruction.into())}),)+
                _=>Err(invalid("unknown institutional instruction")),
            })
        }
        pub(super) fn is_instruction(instruction:&InstructionBox)->bool {
            let value:&dyn Instruction=&**instruction; $(value.as_any().is::<$ty>())||+
        }
        pub(super) fn to_json(instruction:&InstructionBox)->Option<CodecResult<Value>> {
            let value:&dyn Instruction=&**instruction;
            $(if let Some(typed)=value.as_any().downcast_ref::<$ty>() {
                return Some($validate(typed).and_then(|()|json::to_value(typed).map_err(super::codec_error)).map(|payload|super::instruction_envelope(stringify!($ty),payload)));
            })+
            None
        }
    }
}
instructions! {ProposeInstitutionalPaymentV1=>propose,ApproveInstitutionalPaymentV1=>approve,CancelInstitutionalPaymentV1=>cancel}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::account::{AccountId, MultisigMember, MultisigPolicy};
    fn account() -> AccountId {
        let members = [1, 2]
            .map(|seed| {
                MultisigMember::new(
                    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                        .unwrap()
                        .public_key()
                        .clone(),
                    1,
                )
                .unwrap()
            })
            .to_vec();
        AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap())
    }
    #[test]
    fn exact_native_institutional_approval_and_cancel_roundtrip_and_refuse_alias_fields() {
        let _network = super::super::ChainDiscriminantGuard::enter(0x2f1);
        let proposal = Hash::new(b"retained occurrence");
        let terms = Hash::new(b"exact terms");
        let values: [InstructionBox; 2] = [
            ApproveInstitutionalPaymentV1 {
                account_id: account(),
                proposal_id: proposal,
                terms_hash: terms,
            }
            .into(),
            CancelInstitutionalPaymentV1 {
                account_id: account(),
                proposal_id: proposal,
                terms_hash: terms,
            }
            .into(),
        ];
        for instruction in values {
            let json = super::super::instruction_to_json_value(&instruction).unwrap();
            let text = json::to_json(&json).unwrap();
            let frame = super::super::encode_instruction_frame(&text, 0x2f1).unwrap();
            assert_eq!(
                super::super::decode_instruction_frame(&frame, 0x2f1).unwrap(),
                text
            );
            assert_eq!(
                super::super::value_to_instruction(json.clone()).unwrap(),
                instruction
            );
            let Value::Object(mut fields) = json else {
                panic!()
            };
            fields.insert("Log".into(), Value::Null);
            assert!(super::super::value_to_instruction(Value::Object(fields)).is_err());
            let lower = hex::encode(terms.as_ref());
            assert!(text.contains(&lower));
            assert!(
                super::super::instruction_from_json(&text.replace(&lower, &lower.to_uppercase()))
                    .is_err()
            );
        }
    }
}
