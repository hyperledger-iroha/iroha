//! Validator-authored nomination contract. The same terms are signed by each nominator.

use super::*;

/// Reserved fields of the registration and bond metadata, immutable for the tenure.
/// Both are unsigned JSON integers. Omission closes the registration to nominations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelegationTerms {
    /// Hard ceiling on all nominated principal, including pending withdrawals, in 10⁻⁹ XOR.
    pub limit_xor_minor: u64,
    /// Operator payment out of gross service rewards before sharing the balance.
    pub commission_bps: u16,
}

impl DelegationTerms {
    /// Signed nomination capacity field.
    pub const LIMIT: &'static str = "delegation_limit_xor_minor";
    /// Signed validator service commission field.
    pub const COMMISSION: &'static str = "operator_commission_bps";

    /// Decode the two reserved, canonical unsigned scalars without a second JSON decoder.
    ///
    /// # Errors
    /// Rejects partial, malformed or out-of-range contracts.
    pub fn read(metadata: &Metadata) -> Result<Option<Self>, &'static str> {
        let (limit, rate) = (metadata.get(Self::LIMIT), metadata.get(Self::COMMISSION));
        let (limit, rate) = match (limit, rate) {
            (None, None) => return Ok(None),
            (Some(limit), Some(rate)) => (limit, rate),
            _ => return Err("delegation requires both capacity and operator commission"),
        };
        let limit_xor_minor = limit
            .get()
            .parse::<u64>()
            .map_err(|_| "delegation capacity must be an unsigned XOR minor-unit count")?;
        let commission_bps = rate
            .get()
            .parse::<u16>()
            .map_err(|_| "operator commission must be unsigned basis points")?;
        if limit_xor_minor == 0 || commission_bps >= 10_000 {
            return Err("delegation requires positive capacity and commission below 10000 bps");
        }
        Ok(Some(Self {
            limit_xor_minor,
            commission_bps,
        }))
    }

    /// Test the complete exact exposure without narrowing stake to an integer.
    #[must_use]
    pub fn covers(self, amount: &Quantity) -> bool {
        !amount
            .cmp_mul_u64(1_000_000_000, &Quantity::from(self.limit_xor_minor), 1)
            .is_gt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_metadata_preserves_integer_capacity_beyond_binary_float_precision() {
        let data: Metadata = norito::json::from_str(
            r#"{"delegation_limit_xor_minor":9007199254740993,"operator_commission_bps":9999,"purpose":"nomination"}"#,
        ).unwrap();
        let terms = DelegationTerms::read(&data).unwrap().unwrap();
        assert_eq!(terms.limit_xor_minor, 9_007_199_254_740_993);
        assert!(terms.covers(&"9007199.254740993".parse().unwrap()));
        assert!(!terms.covers(&"9007199.254740994".parse().unwrap()));
        for bad in ["0", "-1", "null", "true", r#""25""#] {
            let text =
                format!(r#"{{"delegation_limit_xor_minor":{bad},"operator_commission_bps":0}}"#);
            let metadata: Metadata = norito::json::from_str(&text).unwrap();
            assert!(DelegationTerms::read(&metadata).is_err(), "{bad}");
        }
    }

    #[test]
    fn delegation_contract_is_explicit_bounded_and_signed_in_metadata() {
        let mut data = Metadata::default();
        assert_eq!(DelegationTerms::read(&data), Ok(None));
        data.insert(DelegationTerms::LIMIT.parse().unwrap(), 1_000_000_001_u64);
        assert!(DelegationTerms::read(&data).is_err());
        data.insert(DelegationTerms::COMMISSION.parse().unwrap(), 10_000_u32);
        assert!(DelegationTerms::read(&data).is_err());
        data.insert(DelegationTerms::COMMISSION.parse().unwrap(), 100_u32);
        let bytes = norito::encode_canonical(&data).unwrap();
        let decoded: Metadata = norito::decode_canonical(&bytes).unwrap();
        let terms = DelegationTerms::read(&decoded).unwrap().unwrap();
        assert_eq!(terms.commission_bps, 100);
        assert!(terms.covers(&"1.000000001".parse().unwrap()));
        assert!(!terms.covers(&"1.000000002".parse().unwrap()));
        data.insert(DelegationTerms::LIMIT.parse().unwrap(), "1");
        assert!(DelegationTerms::read(&data).is_err());
    }
}
