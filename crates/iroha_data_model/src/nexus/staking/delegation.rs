//! Validator-authored nomination terms signed by each nominator.

use super::Metadata;

/// A validator opts into nominations by publishing a commission, including zero.
/// The commission is immutable for the registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelegationTerms {
    /// Operator payment out of gross service rewards before sharing the balance.
    pub commission_bps: u16,
}

impl DelegationTerms {
    /// Signed validator service commission field.
    pub const COMMISSION: &'static str = "operator_commission_bps";

    /// An absent commission leaves the validator open to self-stake only.
    ///
    /// # Errors
    /// Rejects obsolete limits and commissions outside the unsigned range 0..=10000.
    pub fn read(metadata: &Metadata) -> Result<Option<Self>, &'static str> {
        // Never reinterpret a signature over bounded exposure as unlimited consent.
        if metadata.get("delegation_limit_xor_minor").is_some() {
            return Err("delegation limits are unsupported");
        }
        let Some(rate) = metadata.get(Self::COMMISSION) else {
            return Ok(None);
        };
        let commission_bps = rate
            .get()
            .parse::<u16>()
            .map_err(|_| "operator commission must be unsigned basis points")?;
        if commission_bps > 10_000 {
            return Err("operator commission cannot exceed 10000 bps");
        }
        Ok(Some(Self { commission_bps }))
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
}
