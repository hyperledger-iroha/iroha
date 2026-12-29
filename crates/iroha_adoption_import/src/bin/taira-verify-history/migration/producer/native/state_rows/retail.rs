//! Re-key the rules of a daily retail limit, with the digest that joins its two rows.
//!
//! Any owner of an asset in a data space can make these rows. `archive` keeps the two kinds that
//! need the issuer's signature over an original account ID.
use super::{
    Checked, Rekey,
    sorafs::{framed, join, payload, split},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::retail_daily_limit::{
        RETAIL_ACTIVATION_STATE_PREFIX_V1 as ACTIVATION, RETAIL_POLICY_STATE_PREFIX_V1 as POLICY,
        RetailDailyActivationV1, RetailDailyLimitPolicyV1, retail_activation_state_path_v1,
        retail_policy_state_path_v1,
    },
    isi::retail_daily_limit::RetailMonetaryMovementV1,
};
use iroha_model_base::state_path::StatePath;

/// Mints and burns. No account is in them, so they go on as they are.
const MOVEMENT: &str = "retail_day_monetary_operation_v1/";

impl Rekey<'_> {
    /// The issuer, the monetary issuer and the reserve move.
    fn retail_policy(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<9>(payload::<RetailDailyLimitPolicyV1>(raw)?)?;
        for at in [4, 6, 7] {
            self.id_field(&mut fields[at])?;
        }
        let (policy, bytes) = framed::<RetailDailyLimitPolicyV1>(&join(&fields))?;
        let key =
            retail_policy_state_path_v1(&policy.asset_definition_id, policy.physical_dataspace);
        // The first release knows no exception, and one would hold an account.
        if key != *path || !policy.institutional_exceptions.is_empty() {
            return Err(1626);
        }
        Ok(bytes)
    }

    /// Learn how the digest of a policy moves. Call this for both images before any other row is
    /// converted.
    pub(super) fn learn_retail_policy(&mut self, path: &StatePath, raw: &[u8]) -> Checked<()> {
        if !path.as_ref().starts_with(POLICY) {
            return Ok(());
        }
        // A row that no rule can read refuses the State later, with its path.
        let Ok(bytes) = self.retail_policy(path, raw) else {
            return Ok(());
        };
        let [old, new] = [raw, &bytes].map(|bytes| <[u8; 32]>::from(Hash::new(bytes)));
        if self
            .retail_policies
            .insert(old, new)
            .is_some_and(|previous| previous != new)
        {
            return Err(1626);
        }
        Ok(())
    }

    /// The marker names its policy by digest, and every opening of the State compares the two.
    fn retail_activation(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<5>(payload::<RetailDailyActivationV1>(raw)?)?;
        let old: [u8; 32] = fields[2].as_slice().try_into().map_err(|_| 1626u32)?;
        let new = self.retail_policies.get(&old).ok_or(1626u32)?;
        fields[2] = new.to_vec();
        let (activation, bytes) = framed::<RetailDailyActivationV1>(&join(&fields))?;
        if retail_activation_state_path_v1(&activation.asset_definition_id) != *path {
            return Err(1626);
        }
        Ok(bytes)
    }

    /// Re-key one row of a retail limit. `None` means that no rule applies.
    pub(super) fn retail(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Option<Vec<u8>>> {
        let text = path.as_ref();
        let value = if text.starts_with(POLICY) {
            self.retail_policy(path, raw)
        } else if text.starts_with(ACTIVATION) {
            self.retail_activation(path, raw)
        } else if text.starts_with(MOVEMENT) {
            movement(raw)
        } else {
            return Ok(None);
        };
        value.map(Some).map_err(|_| 1626)
    }
}

/// `archive` took every movement with a retail account out before.
fn movement(raw: &[u8]) -> Checked<Vec<u8>> {
    let fields = split::<5>(payload::<RetailMonetaryMovementV1>(raw)?)?;
    if fields[2] != [0] {
        return Err(1626);
    }
    Ok(raw.to_vec())
}
