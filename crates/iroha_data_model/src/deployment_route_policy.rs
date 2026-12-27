//! A governed, explicit physical application route for a single restricted
//! data space owner's native deployment. Zeroes disable the additional route.
//! Activation always writes that inert value before it recognizes the policy.

use crate::parameter::{CustomParameter, CustomParameterId};
use iroha_primitives::json::Json;

crate::scalar_policy_record::scalar_policy_record! {
    /// All fields bind a single owner generation and physical lane.
    DeploymentRoutePolicyV1, "deployment route", "iroha_data_model::deployment_route_policy::DeploymentRoutePolicyV1",
    {
        /// Exact canonical data space ID, never the universal ID when active.
        dataspace_id: u64,
        /// Exact application profile selected in the physical lane catalog.
        physical_lane: u32,
        /// Active SNS root lease ownership generation.
        ownership_generation: u64,
    }
}

impl DeploymentRoutePolicyV1 {
    /// Custom parameter reserved while this definition is active.
    pub const PARAMETER_ID_STR: &'static str = "deployment_route_policy_v1";

    /// No additional deployment route at activation.
    #[must_use]
    pub const fn protocol_default() -> Self {
        Self {
            dataspace_id: 0,
            physical_lane: 0,
            ownership_generation: 0,
        }
    }

    /// Validate the complete target or the all-zero disabled form.
    ///
    /// # Errors
    /// Refuses partial selections and universal routing.
    pub fn validate(&self) -> Result<(), &'static str> {
        if *self != Self::protocol_default()
            && (self.dataspace_id == 0 || self.physical_lane == 0 || self.ownership_generation == 0)
        {
            return Err(
                "a deployment route requires a nonzero data space, physical lane and owner generation",
            );
        }
        Ok(())
    }

    /// The canonical parameter identifier.
    ///
    /// # Panics
    /// Only if the source declares an invalid constant identifier.
    #[must_use]
    pub fn parameter_id() -> CustomParameterId {
        Self::PARAMETER_ID_STR
            .parse()
            .expect("valid deployment route parameter identifier")
    }

    /// Store the policy in a custom parameter.
    #[must_use]
    pub fn into_custom_parameter(self) -> CustomParameter {
        CustomParameter::new(Self::parameter_id(), Json::new(self))
    }

    /// Decode an exact typed value for parameter admission and installation.
    ///
    /// # Errors
    /// Refuses a different parameter, malformed JSON or an invalid policy.
    pub fn from_custom_parameter(custom: &CustomParameter) -> Result<Self, String> {
        if custom.id() != &Self::parameter_id() {
            return Err("wrong deployment route parameter".into());
        }
        let route =
            norito::json::from_str::<Self>(custom.payload().get()).map_err(|e| e.to_string())?;
        route.validate()?;
        Ok(route)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_and_json_preserve_the_complete_target() {
        for route in [
            DeploymentRoutePolicyV1::protocol_default(),
            DeploymentRoutePolicyV1 {
                dataspace_id: u64::MAX,
                physical_lane: 11,
                ownership_generation: 2,
            },
        ] {
            route.validate().unwrap();
            let wire = norito::encode_canonical(&route).unwrap();
            assert_eq!(
                norito::decode_canonical::<DeploymentRoutePolicyV1>(&wire).unwrap(),
                route
            );
            assert_eq!(
                DeploymentRoutePolicyV1::from_custom_parameter(&route.into_custom_parameter()),
                Ok(route)
            );
        }
    }

    #[test]
    fn no_partial_activation_or_ambiguous_json() {
        for bits in 1u32..7 {
            let partial = DeploymentRoutePolicyV1 {
                dataspace_id: u64::from(bits & 1),
                physical_lane: bits & 2,
                ownership_generation: u64::from(bits & 4),
            };
            assert!(
                DeploymentRoutePolicyV1::from_custom_parameter(&partial.into_custom_parameter())
                    .is_err()
            );
        }
        for text in [
            r#"{"dataspace_id":1,"physical_lane":2,"ownership_generation":1,"extra":0}"#,
            r#"{"dataspace_id":1,"physical_lane":2,"physical_lane":3,"ownership_generation":1}"#,
            r#"{"dataspace_id":1,"ownership_generation":1}"#,
        ] {
            assert!(norito::json::from_str::<DeploymentRoutePolicyV1>(text).is_err());
        }
        assert!(
            DeploymentRoutePolicyV1::from_custom_parameter(&CustomParameter::new(
                "other".parse().unwrap(),
                Json::new(DeploymentRoutePolicyV1::protocol_default())
            ))
            .is_err()
        );
    }
}
