//! Signed entry to the governed SORA Parliament economic service.
use super::*;
use crate::governance::economics::{self, OperationV1, RefusalV1};

isi! {
    /// Carry a bounded, nominally framed operation. An inactive selection has no handler.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1")]
    pub struct ExecuteEconomicOperationV1 {
        /// One complete canonical Norito frame of OperationV1.
        pub payload: Vec<u8>,
    }
}
impl crate::seal::Instruction for ExecuteEconomicOperationV1 {}
impl ExecuteEconomicOperationV1 {
    /// Stable instruction identifier.
    pub const WIRE_ID: &'static str = "iroha.governance.economics.execute.v1";

    /// Prepare a typed operation for an ordinary signed transaction.
    ///
    /// # Errors
    /// Refuses an oversized frame.
    pub fn new(operation: &OperationV1) -> Result<Self, RefusalV1> {
        Ok(Self {
            payload: economics::frame(operation)?,
        })
    }

    /// Decode without allowing extensions or alternative encodings.
    ///
    /// # Errors
    /// Refuses an invalid wire frame.
    pub fn operation(&self) -> Result<OperationV1, RefusalV1> {
        economics::read_frame(&self.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn economics_roundtrip_pins_wire_and_rejects_trailing_data() {
        let op = OperationV1 {
            facility: [1; 32],
            mandate: [2; 32],
            business: [3; 32],
            operation: [4; 32],
            prior: 10,
            action: economics::ActionV1::Repay(125),
        };
        let mut instruction = ExecuteEconomicOperationV1::new(&op).unwrap();
        let boxed: InstructionBox = instruction.clone().into();
        let bytes = norito::encode_canonical(&boxed).unwrap();
        let decoded: InstructionBox = norito::decode_canonical(&bytes).unwrap();
        assert_eq!(
            instruction_wire_id(&decoded),
            Some(ExecuteEconomicOperationV1::WIRE_ID)
        );
        assert_eq!(
            decoded
                .as_any()
                .downcast_ref::<ExecuteEconomicOperationV1>()
                .unwrap()
                .operation(),
            Ok(op)
        );
        instruction.payload.push(0);
        assert_eq!(instruction.operation(), Err(RefusalV1::InvalidTerms));
    }
}
