//! Native selected institutional protocol dispatch; all authority checks live in its service.
use crate::{
    smartcontracts::{Execute, isi::Error},
    state::StateTransaction,
};
use iroha_data_model::{account::AccountId, isi::institutional_fee::*};
macro_rules! handler {
    ($ty:ty, $handler:ident) => {
        impl Execute for $ty {
            fn execute(
                self,
                authority: &AccountId,
                state: &mut StateTransaction<'_, '_>,
            ) -> Result<(), Error> {
                crate::institutional_fee::$handler(self, authority, state)
            }
        }
    };
}
handler!(ProposeInstitutionalPaymentV1, propose);
handler!(ApproveInstitutionalPaymentV1, approve);
handler!(CancelInstitutionalPaymentV1, cancel);
