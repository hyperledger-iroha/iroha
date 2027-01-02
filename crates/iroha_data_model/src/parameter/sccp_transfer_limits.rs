//! The Parliament's limits on one outbound SCCP transfer (§4.4 step 3, §4.14.3).

use std::sync::LazyLock;

use iroha_primitives::json::Json;
use norito::json;

use super::{CustomParameter, CustomParameterId};
use crate::{bridge::SccpNetworkV1, sccp::governance::SccpSetOutboundTransferLimitActionV1};

/// Reserved identifier of the limits. Only an enacted `SetOutboundTransferLimit` writes it.
pub const PARAMETER_ID_STR: &str = "sccp_outbound_transfer_limits";

/// Limit of a route the Parliament has not decided on: 1 000 whole units of its asset.
pub const DEFAULT_MAX_AMOUNT: u128 = 1_000 * 1_000_000_000;

/// The custom-parameter key that holds the enacted limits, one per network in network order.
pub fn parameter_id() -> &'static CustomParameterId {
    static ID: LazyLock<CustomParameterId> =
        LazyLock::new(|| PARAMETER_ID_STR.parse().expect("static parameter identity"));
    &ID
}

/// Read the enacted limits.
///
/// # Errors
/// Rejects a different parameter, malformed JSON, a zero limit or networks out of order.
pub fn enacted(
    parameter: &CustomParameter,
) -> Result<Vec<SccpSetOutboundTransferLimitActionV1>, json::Error> {
    if parameter.id() != parameter_id() {
        return Err(json::Error::Message(
            "expected sccp_outbound_transfer_limits".into(),
        ));
    }
    let limits: Vec<SccpSetOutboundTransferLimitActionV1> =
        json::from_str(parameter.payload().get())?;
    if limits.iter().any(|limit| limit.max_amount == Some(0))
        || limits
            .windows(2)
            .any(|pair| pair[0].network >= pair[1].network)
    {
        return Err(json::Error::Message(
            "sccp_outbound_transfer_limits is not canonical".into(),
        ));
    }
    Ok(limits)
}

/// The limit in force on `network`; `None` when the Parliament removed it.
#[must_use]
pub fn in_force(
    limits: &[SccpSetOutboundTransferLimitActionV1],
    network: SccpNetworkV1,
) -> Option<u128> {
    limits
        .iter()
        .find(|limit| limit.network == network)
        .map_or(Some(DEFAULT_MAX_AMOUNT), |limit| limit.max_amount)
}

/// The parameter after one more enacted decision, which replaces the network's earlier one.
///
/// # Errors
/// Returns the original checked JSON encoding or allocation error.
pub fn after(
    mut limits: Vec<SccpSetOutboundTransferLimitActionV1>,
    decision: SccpSetOutboundTransferLimitActionV1,
) -> Result<CustomParameter, norito::Error> {
    match limits.binary_search_by_key(&decision.network, |limit| limit.network) {
        Ok(index) => limits[index] = decision,
        Err(index) => limits.insert(index, decision),
    }
    Ok(CustomParameter::new(
        parameter_id().clone(),
        Json::try_new(limits)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TON: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
    const ETH: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

    fn decision(
        network: SccpNetworkV1,
        max_amount: Option<u128>,
    ) -> SccpSetOutboundTransferLimitActionV1 {
        SccpSetOutboundTransferLimitActionV1 {
            network,
            max_amount,
        }
    }

    #[test]
    fn decisions_replace_only_their_own_network_and_absence_keeps_the_default() {
        assert_eq!(in_force(&[], TON), Some(DEFAULT_MAX_AMOUNT));
        let raised = after(Vec::new(), decision(TON, Some(5))).unwrap();
        let both = after(enacted(&raised).unwrap(), decision(ETH, Some(7))).unwrap();
        let limits = enacted(&both).unwrap();
        assert_eq!(
            (in_force(&limits, TON), in_force(&limits, ETH)),
            (Some(5), Some(7))
        );
        let removed = enacted(&after(limits, decision(TON, None)).unwrap()).unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(
            (in_force(&removed, TON), in_force(&removed, ETH)),
            (None, Some(7))
        );
    }

    #[test]
    fn xor_and_kusd_on_one_chain_have_separate_limits() {
        const KUSD: SccpNetworkV1 = SccpNetworkV1::TonTestnetKusd;
        let removed = enacted(&after(Vec::new(), decision(KUSD, None)).unwrap()).unwrap();
        assert_eq!(
            (in_force(&removed, TON), in_force(&removed, KUSD)),
            (Some(DEFAULT_MAX_AMOUNT), None)
        );
        let both = enacted(&after(removed, decision(TON, Some(5))).unwrap()).unwrap();
        assert_eq!(
            (in_force(&both, TON), in_force(&both, KUSD)),
            (Some(5), None)
        );
    }

    #[test]
    fn a_foreign_or_noncanonical_parameter_is_refused() {
        let valid = after(Vec::new(), decision(TON, Some(5))).unwrap();
        let foreign = CustomParameter::new("other".parse().unwrap(), valid.payload().clone());
        assert!(enacted(&foreign).is_err());
        for limits in [
            vec![decision(TON, Some(0))],
            vec![decision(TON, None), decision(ETH, None)],
            vec![decision(TON, None), decision(TON, None)],
        ] {
            let parameter =
                CustomParameter::new(parameter_id().clone(), Json::try_new(limits).unwrap());
            assert!(enacted(&parameter).is_err());
        }
        for invalid in ["null", "{}", "[1]"] {
            let parameter =
                CustomParameter::new(parameter_id().clone(), invalid.parse::<Json>().unwrap());
            assert!(enacted(&parameter).is_err(), "{invalid}");
        }
    }
}
