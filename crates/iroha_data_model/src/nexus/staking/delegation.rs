//! Validator-authored nomination terms signed by each nominator.

use super::{Metadata, Quantity};

/// The entire agreement signed by a validator and every nominator for its tenure.
/// The selected registration rule determines whether a capacity is required.
/// A later rule change cannot remove a limit on an existing tenure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelegationContract {
    /// Maximum active and pending nominations together, in billionths of XOR.
    pub limit_xor_minor: Option<u64>,
    /// Operator payment out of gross service rewards before sharing the balance.
    pub commission_bps: u16,
}

impl DelegationContract {
    /// Signed nomination capacity field.
    pub const LIMIT: &'static str = "delegation_limit_xor_minor";
    /// Signed validator service commission field.
    pub const COMMISSION: &'static str = "operator_commission_bps";

    /// Read the signed fields of a retained registration or nomination exactly.
    /// Absence of both fields restricts the validator to self-stake.
    ///
    /// # Errors
    /// Rejects missing commission, malformed amounts and rates outside the contract.
    pub fn read(metadata: &Metadata) -> Result<Option<Self>, &'static str> {
        let limit = metadata.get(Self::LIMIT);
        let Some(rate) = metadata.get(Self::COMMISSION) else {
            return if limit.is_none() {
                Ok(None)
            } else {
                Err("delegation requires both capacity and operator commission")
            };
        };
        let limit_xor_minor = limit
            .map(|value| value.get().parse::<u64>())
            .transpose()
            .map_err(|_| "delegation capacity must be an unsigned XOR minor-unit count")?;
        let commission_bps = rate
            .get()
            .parse::<u16>()
            .map_err(|_| "operator commission must be unsigned basis points")?;
        if limit_xor_minor == Some(0) || (limit_xor_minor.is_some() && commission_bps >= 10_000) {
            return Err("delegation requires positive capacity and commission below 10000 bps");
        }
        if commission_bps > 10_000 {
            return Err("operator commission cannot exceed 10000 bps");
        }
        Ok(Some(Self {
            limit_xor_minor,
            commission_bps,
        }))
    }

    /// Compare the full principal with the signed limit without rounding or narrowing it.
    #[must_use]
    pub fn covers(self, amount: &Quantity) -> bool {
        self.limit_xor_minor.is_none_or(|limit| {
            !amount
                .cmp_mul_u64(1_000_000_000, &Quantity::from(limit), 1)
                .is_gt()
        })
    }
}

/// Commission-only terms for clients targeting the commission-only registration rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelegationTerms {
    /// Operator payment in basis points, including zero and full commission.
    pub commission_bps: u16,
}

impl DelegationTerms {
    /// Signed validator service commission field.
    pub const COMMISSION: &'static str = DelegationContract::COMMISSION;

    /// An absent commission leaves the validator open to self-stake only.
    ///
    /// # Errors
    /// Refuses to turn bounded consent into unlimited consent.
    pub fn read(metadata: &Metadata) -> Result<Option<Self>, &'static str> {
        let Some(contract) = DelegationContract::read(metadata)? else {
            return Ok(None);
        };
        if contract.limit_xor_minor.is_some() {
            return Err("delegation limits are unsupported");
        }
        Ok(Some(Self {
            commission_bps: contract.commission_bps,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commission_alone_opts_in_and_survives_wire_roundtrip() {
        let mut data = Metadata::default();
        data.insert("purpose".parse().unwrap(), "validator");
        assert_eq!(DelegationTerms::read(&data), Ok(None));
        for commission_bps in [0_u16, 525, 9_999, 10_000] {
            data.insert(
                DelegationTerms::COMMISSION.parse().unwrap(),
                u32::from(commission_bps),
            );
            let bytes = norito::encode_canonical(&data).unwrap();
            let decoded: Metadata = norito::decode_canonical(&bytes).unwrap();
            assert_eq!(
                DelegationTerms::read(&decoded),
                Ok(Some(DelegationTerms { commission_bps }))
            );
        }
    }

    #[test]
    fn rejects_invalid_commission_and_obsolete_limits() {
        for bad in ["10001", "65536", "-1", "null", "true", r#""25""#] {
            let text = format!(r#"{{"operator_commission_bps":{bad}}}"#);
            let data: Metadata = norito::json::from_str(&text).unwrap();
            assert!(DelegationTerms::read(&data).is_err(), "{bad}");
        }
        let mut data = Metadata::default();
        data.insert("delegation_limit_xor_minor".parse().unwrap(), 1_u64);
        assert!(DelegationTerms::read(&data).is_err());
        data.insert(DelegationTerms::COMMISSION.parse().unwrap(), 0_u32);
        assert!(DelegationTerms::read(&data).is_err());
    }

    #[test]
    fn nomination_limit_survives_wire_roundtrip_and_exact_comparison() {
        let mut data = Metadata::default();
        data.insert(DelegationContract::COMMISSION.parse().unwrap(), 525_u32);
        let unlimited = DelegationContract::read(&data).unwrap().unwrap();
        assert!(unlimited.covers(&Quantity::from(u64::MAX)));
        for limit in [
            100_000_000_000_u64,
            1_000_000_000_000,
            9_007_199_254_740_993,
        ] {
            data.insert(DelegationContract::LIMIT.parse().unwrap(), limit);
            let bytes = norito::encode_canonical(&data).unwrap();
            let decoded = norito::decode_canonical(&bytes).unwrap();
            let bounded = DelegationContract::read(&decoded).unwrap().unwrap();
            assert_eq!(bounded.limit_xor_minor, Some(limit));
            assert_eq!(bounded.commission_bps, 525);
            assert_ne!(bounded, unlimited);
            assert!(DelegationTerms::read(&decoded).is_err());
            let principal = |n: u64| {
                format!("{}.{:09}", n / 1_000_000_000, n % 1_000_000_000)
                    .parse::<Quantity>()
                    .unwrap()
            };
            assert!(bounded.covers(&principal(limit)));
            assert!(!bounded.covers(&principal(limit + 1)));
        }
    }

    #[test]
    fn nomination_capacity_requires_exact_unsigned_consent_and_a_partial_commission() {
        for bad in [
            "0",
            "-1",
            "1.5",
            "18446744073709551616",
            "null",
            "true",
            r#""25""#,
        ] {
            let text =
                format!(r#"{{"delegation_limit_xor_minor":{bad},"operator_commission_bps":0}}"#);
            let data: Metadata = norito::json::from_str(&text).unwrap();
            assert!(DelegationContract::read(&data).is_err(), "{bad}");
        }
        let mut data = Metadata::default();
        assert_eq!(DelegationContract::read(&data), Ok(None));
        data.insert(DelegationContract::LIMIT.parse().unwrap(), 1_u64);
        assert!(DelegationContract::read(&data).is_err());
        data.insert(DelegationContract::COMMISSION.parse().unwrap(), 10_000_u32);
        assert!(DelegationContract::read(&data).is_err());
        data.insert(DelegationContract::COMMISSION.parse().unwrap(), 9_999_u32);
        assert_eq!(
            DelegationContract::read(&data)
                .unwrap()
                .unwrap()
                .commission_bps,
            9_999
        );
    }
}
