//! Shared curve identifier registry for account controllers and address payloads.
use super::address::AccountAddressError;
use iroha_crypto::{Algorithm, CryptoOperation, PublicKey};
use thiserror::Error;
/// Stable identifier assigned to a canonical signing algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurveId(u8);
impl CurveId {
    /// Identifier for Ed25519 controllers.
    pub const ED25519: Self = Self(1);
    /// Identifier for secp256k1 controllers.
    pub const SECP256K1: Self = Self(4);
    /// Identifier for BLS12-381 (normal) controllers.
    pub const BLS_NORMAL: Self = Self(3);
    /// Identifier for BLS12-381 (small) controllers.
    pub const BLS_SMALL: Self = Self(5);
    /// Identifier for ML-DSA-65 controllers.
    pub const MLDSA: Self = Self(2);
    /// Identifier for ML-DSA-87 controllers.
    pub const MLDSA87: Self = Self(16);
    /// Identifier for Aigis-Sig2-SM3 controllers.
    pub const AIGIS_SIG2_SM3: Self = Self(17);
    /// Identifier for GOST R 34.10-2012 256-bit curve, param set A.
    pub const GOST_256_A: Self = Self(10);
    /// Identifier for GOST R 34.10-2012 256-bit curve, param set B.
    pub const GOST_256_B: Self = Self(11);
    /// Identifier for GOST R 34.10-2012 256-bit curve, param set C.
    pub const GOST_256_C: Self = Self(12);
    /// Identifier for GOST R 34.10-2012 512-bit curve, param set A.
    pub const GOST_512_A: Self = Self(13);
    /// Identifier for GOST R 34.10-2012 512-bit curve, param set B.
    pub const GOST_512_B: Self = Self(14);
    /// Identifier for SM2 controllers.
    pub const SM2: Self = Self(15);
    /// Convert every canonical algorithm into its published curve identifier.
    ///
    /// This identity mapping never depends on local implementation availability.
    pub const fn from_algorithm(algorithm: Algorithm) -> Self {
        match algorithm {
            Algorithm::Ed25519 => Self::ED25519,
            Algorithm::Secp256k1 => Self::SECP256K1,
            Algorithm::BlsNormal => Self::BLS_NORMAL,
            Algorithm::BlsSmall => Self::BLS_SMALL,
            Algorithm::MlDsa => Self::MLDSA,
            Algorithm::MlDsa87 => Self::MLDSA87,
            Algorithm::AigisSig2Sm3 => Self::AIGIS_SIG2_SM3,
            Algorithm::Gost3410_2012_256ParamSetA => Self::GOST_256_A,
            Algorithm::Gost3410_2012_256ParamSetB => Self::GOST_256_B,
            Algorithm::Gost3410_2012_256ParamSetC => Self::GOST_256_C,
            Algorithm::Gost3410_2012_512ParamSetA => Self::GOST_512_A,
            Algorithm::Gost3410_2012_512ParamSetB => Self::GOST_512_B,
            Algorithm::Sm2 => Self::SM2,
        }
    }
    /// Export the identifier as its canonical byte.
    pub const fn as_u8(self) -> u8 {
        self.0
    }
    /// Convert the identifier back into an [`Algorithm`].
    ///
    /// TODO(account-id cutover): deleted in favour of [`Self::try_algorithm`];
    /// no path from account ID bytes may reach its panic
    /// (`specs/account_id_commitment.md` section 2.3).
    pub fn algorithm(self) -> Algorithm {
        self.try_algorithm()
            .unwrap_or_else(|| unreachable!("unsupported curve id {}", self.0))
    }
    /// The [`Algorithm`] assigned to this identifier, or `None` when none is.
    ///
    /// Total over every byte, so it is the reader for curve bytes taken from
    /// account ID bytes, which parse whether or not their curve is assigned.
    pub const fn try_algorithm(self) -> Option<Algorithm> {
        Some(match self.0 {
            1 => Algorithm::Ed25519,
            4 => Algorithm::Secp256k1,
            3 => Algorithm::BlsNormal,
            5 => Algorithm::BlsSmall,
            2 => Algorithm::MlDsa,
            16 => Algorithm::MlDsa87,
            17 => Algorithm::AigisSig2Sm3,
            10 => Algorithm::Gost3410_2012_256ParamSetA,
            11 => Algorithm::Gost3410_2012_256ParamSetB,
            12 => Algorithm::Gost3410_2012_256ParamSetC,
            13 => Algorithm::Gost3410_2012_512ParamSetA,
            14 => Algorithm::Gost3410_2012_512ParamSetB,
            15 => Algorithm::Sm2,
            _ => return None,
        })
    }
    /// Admit `key` as a public key of this curve without building an account.
    ///
    /// The checks, their order and their errors are those that account
    /// construction applies to a single-key controller's key (the account
    /// codec's key decode in `account/address.rs`): the curve's algorithm must
    /// implement public-key parsing, then the key must decode canonically.
    /// Each algorithm's canonical relation bounds the key at
    /// [`iroha_crypto::MAX_PUBLIC_KEY_PAYLOAD_BYTES`]. Native bridges and SDKs
    /// call this in place of building an account to validate a key
    /// (`specs/account_id_commitment.md` section 6.7, key admission).
    ///
    /// # Errors
    ///
    /// - [`AccountAddressError::UnknownCurve`] for an identifier with no
    ///   assigned algorithm, as `CurveId::try_from` reports it. Only this
    ///   module can make such an identifier.
    /// - [`AccountAddressError::UnsupportedImplementation`] when this build
    ///   cannot parse the algorithm's public keys.
    /// - [`AccountAddressError::InvalidPublicKey`] for a key that is not the
    ///   algorithm's canonical encoding, or a decode-resource variant when an
    ///   active Norito decode budget refuses the retained key.
    pub fn admit_public_key(self, key: &[u8]) -> Result<PublicKey, AccountAddressError> {
        let algorithm = self
            .try_algorithm()
            .ok_or(AccountAddressError::UnknownCurve(self.0))?;
        admit_algorithm_public_key(algorithm, key)
    }
}
/// Admit `key` as a public key of `algorithm`: the one implementation of
/// account key admission, shared by [`CurveId::admit_public_key`] and the
/// account codec's key decode (`account/address/decode.rs`).
///
/// The algorithm must implement public-key parsing, reported with its fixed
/// operation cause before the key is read or anything is allocated; the key
/// must then decode canonically under the active Norito decode budget.
///
/// # Errors
///
/// [`AccountAddressError::UnsupportedImplementation`] for a missing parser;
/// then [`AccountAddressError::InvalidPublicKey`] for a key that is not the
/// algorithm's canonical encoding, or a decode-resource variant when the
/// active decode budget refuses the retained key.
pub(super) fn admit_algorithm_public_key(
    algorithm: Algorithm,
    key: &[u8],
) -> Result<PublicKey, AccountAddressError> {
    algorithm
        .require_implementation(CryptoOperation::ParsePublicKey)
        .map_err(AccountAddressError::UnsupportedImplementation)?;
    PublicKey::from_bytes_for_decode(algorithm, key).map_err(AccountAddressError::from_decode_error)
}
impl TryFrom<u8> for CurveId {
    type Error = CurveRegistryError;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::ED25519),
            4 => Ok(Self::SECP256K1),

            3 => Ok(Self::BLS_NORMAL),

            5 => Ok(Self::BLS_SMALL),
            2 => Ok(Self::MLDSA),
            16 => Ok(Self::MLDSA87),
            17 => Ok(Self::AIGIS_SIG2_SM3),

            10 => Ok(Self::GOST_256_A),

            11 => Ok(Self::GOST_256_B),

            12 => Ok(Self::GOST_256_C),

            13 => Ok(Self::GOST_512_A),

            14 => Ok(Self::GOST_512_B),

            15 => Ok(Self::SM2),
            other => Err(CurveRegistryError::UnknownCurveId(other)),
        }
    }
}
impl From<CurveId> for u8 {
    fn from(value: CurveId) -> Self {
        value.0
    }
}
/// Error raised when a curve identifier lookup fails.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum CurveRegistryError {
    /// An unknown identifier was decoded from canonical bytes.
    #[error("unknown curve identifier: {0}")]
    UnknownCurveId(u8),
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_canonical_algorithm_has_one_feature_independent_curve() {
        let published = [1, 4, 3, 5, 2, 10, 11, 12, 13, 14, 15, 16, 17];
        assert_eq!(Algorithm::ALL.len(), published.len());
        for (&algorithm, expected) in Algorithm::ALL.iter().zip(published) {
            let curve = CurveId::from_algorithm(algorithm);
            assert_eq!(curve.as_u8(), expected);
            assert_eq!(CurveId::try_from(expected).unwrap(), curve);
            assert_eq!(curve.algorithm(), algorithm);
            assert_eq!(curve.try_algorithm(), Some(algorithm));
        }
        for byte in 0..=u8::MAX {
            assert_eq!(CurveId::try_from(byte).is_ok(), published.contains(&byte));
            assert_eq!(
                CurveId(byte).try_algorithm().is_some(),
                published.contains(&byte),
                "curve byte {byte}"
            );
        }
    }

    #[test]
    fn bls_curve_ids_round_trip() {
        let normal = CurveId::from_algorithm(Algorithm::BlsNormal);
        let small = CurveId::from_algorithm(Algorithm::BlsSmall);
        assert_eq!(normal, CurveId::BLS_NORMAL);
        assert_eq!(small, CurveId::BLS_SMALL);
        assert_eq!(CurveId::try_from(u8::from(normal)).unwrap(), normal);
        assert_eq!(CurveId::try_from(u8::from(small)).unwrap(), small);
        assert_eq!(normal.algorithm(), Algorithm::BlsNormal);
        assert_eq!(small.algorithm(), Algorithm::BlsSmall);
    }

    use crate::account::{AccountAddress, AccountId};
    use iroha_crypto::{KeyPair, MAX_PUBLIC_KEY_PAYLOAD_BYTES};

    fn valid_key(algorithm: Algorithm) -> PublicKey {
        KeyPair::from_seed(b"curve key admission".to_vec(), algorithm)
            .public_key()
            .clone()
    }

    /// Today's account construction of a single-key controller: the canonical
    /// address bytes that carry `key` under the curve byte `curve`, parsed into
    /// an account.
    ///
    /// TODO(account-id cutover): the embedded-controller layout is deleted at
    /// the flip (`specs/account_id_commitment.md` section 9.4) and this
    /// reference with it; the explicit expectations of the tests remain.
    fn construct_account(curve: u8, key: &[u8]) -> Result<AccountId, AccountAddressError> {
        parse_account(&single_key_address_bytes(curve, key))
    }

    /// Parse canonical address bytes into an account.
    fn parse_account(bytes: &[u8]) -> Result<AccountId, AccountAddressError> {
        AccountAddress::from_canonical_bytes(bytes)?.to_account_id()
    }

    /// The canonical address bytes of a single-key controller that carry `key`
    /// under the curve byte `curve`.
    fn single_key_address_bytes(curve: u8, key: &[u8]) -> Vec<u8> {
        let header =
            AccountAddress::from_account_id(&AccountId::new(valid_key(Algorithm::Ed25519)))
                .and_then(|address| address.canonical_bytes())
                .expect("single-key address")[0];
        let mut bytes = vec![header];
        if let Ok(length) = u8::try_from(key.len()) {
            bytes.extend([0x00, curve, length]);
        } else {
            let length = u16::try_from(key.len()).expect("key fits the extended controller form");
            bytes.extend([0x02, curve]);
            bytes.extend(length.to_be_bytes());
        }
        bytes.extend_from_slice(key);
        bytes
    }

    /// Admit `key` and check that account construction agrees: the same
    /// account on success, the same error code and text on refusal.
    fn admit_as_account_construction_does(
        curve: CurveId,
        key: &[u8],
    ) -> Result<PublicKey, AccountAddressError> {
        let admitted = curve.admit_public_key(key);
        match (&admitted, construct_account(curve.as_u8(), key)) {
            (Ok(public_key), Ok(account)) => {
                assert_eq!(
                    AccountId::new(public_key.clone()),
                    account,
                    "curve {curve:?}"
                );
            }
            (Err(refusal), Err(construction)) => {
                assert_eq!(refusal.code(), construction.code(), "curve {curve:?}");
                assert_eq!(refusal.to_string(), construction.to_string());
            }
            (admitted, constructed) => {
                panic!("curve {curve:?}: admission {admitted:?}, construction {constructed:?}")
            }
        }
        admitted
    }

    fn expect_invalid_key(result: Result<PublicKey, AccountAddressError>, context: &str) {
        assert!(
            matches!(result, Err(AccountAddressError::InvalidPublicKey)),
            "{context}: {result:?}"
        );
    }

    #[test]
    fn admit_public_key_accepts_each_curves_valid_key() {
        for &algorithm in Algorithm::ALL {
            let key = valid_key(algorithm);
            let curve = CurveId::from_algorithm(algorithm);
            let admitted = admit_as_account_construction_does(curve, key.to_bytes().1)
                .unwrap_or_else(|error| panic!("{algorithm}: {error}"));
            assert_eq!(admitted, key);
            assert_eq!(admitted.algorithm(), algorithm);
        }
    }

    #[test]
    fn admit_public_key_refuses_wrong_length_wrong_algorithm_and_malformed_keys() {
        let keys: Vec<(Algorithm, Vec<u8>)> = Algorithm::ALL
            .iter()
            .map(|&algorithm| (algorithm, valid_key(algorithm).to_bytes().1.to_vec()))
            .collect();
        for (algorithm, valid) in &keys {
            let curve = CurveId::from_algorithm(*algorithm);
            let mut extended = valid.clone();
            extended.push(0);
            let wrong_length = [
                Vec::new(),
                valid[..valid.len() - 1].to_vec(),
                extended,
                vec![1; MAX_PUBLIC_KEY_PAYLOAD_BYTES + 1],
            ];
            for key in &wrong_length {
                expect_invalid_key(
                    admit_as_account_construction_does(curve, key),
                    &format!("{algorithm}, {} bytes", key.len()),
                );
            }
            // All-zero material of the right length is no canonical key of any
            // algorithm: no point, prefix, coefficient or identifier encodes it.
            expect_invalid_key(
                admit_as_account_construction_does(curve, &vec![0; valid.len()]),
                &format!("{algorithm}, zero key"),
            );
            for (other, key) in keys.iter().filter(|(other, _)| other != algorithm) {
                expect_invalid_key(
                    admit_as_account_construction_does(curve, key),
                    &format!("{other} key under the {algorithm} curve"),
                );
            }
        }
    }

    #[test]
    fn admit_public_key_refuses_an_unassigned_curve_as_account_construction_does() {
        let key = valid_key(Algorithm::Ed25519);
        for byte in [0, 6, 9, 18, u8::MAX] {
            let result = admit_as_account_construction_does(CurveId(byte), key.to_bytes().1);
            assert!(
                matches!(result, Err(AccountAddressError::UnknownCurve(found)) if found == byte),
                "curve byte {byte}: {result:?}"
            );
        }
    }

    #[test]
    fn admit_public_key_reports_a_missing_parser_before_the_key() {
        // Every parser is present in the test build, which enables each
        // algorithm's feature; a build without one reports it first.
        for &algorithm in Algorithm::ALL {
            let Err(missing) = algorithm.require_implementation(CryptoOperation::ParsePublicKey)
            else {
                continue;
            };
            let result = CurveId::from_algorithm(algorithm).admit_public_key(&[1; 48]);
            assert!(
                matches!(&result, Err(AccountAddressError::UnsupportedImplementation(found)) if *found == missing),
                "{algorithm}: {result:?}"
            );
        }
    }

    #[test]
    fn admit_public_key_reports_a_refused_key_budget_as_account_construction_does() {
        // No allocation budget: the retained key itself is refused, after the
        // parser and the encoding checks passed.
        let refusing = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
        for &algorithm in Algorithm::ALL {
            let key = valid_key(algorithm);
            let curve = CurveId::from_algorithm(algorithm);
            // Only the admission and the parse run under the budget.
            let address = single_key_address_bytes(curve.as_u8(), key.to_bytes().1);
            let (admitted, constructed) = norito::with_decode_limits_scope(refusing, || {
                (
                    curve.admit_public_key(key.to_bytes().1),
                    parse_account(&address),
                )
            });
            let admitted = admitted.expect_err("the budget refuses the retained key");
            assert!(
                admitted.is_decode_resource_limit(),
                "{algorithm}: {admitted:?}"
            );
            let constructed = constructed.expect_err("the budget refuses the account");
            assert!(
                constructed.is_decode_resource_limit(),
                "{algorithm}: {constructed:?}"
            );
            assert_eq!(admitted.code(), constructed.code(), "{algorithm}");
            // The same refused charge: the key, not an earlier address field.
            assert_eq!(admitted.to_string(), constructed.to_string(), "{algorithm}");
            // The same key outside the budget is admitted.
            let readmitted = curve
                .admit_public_key(key.to_bytes().1)
                .expect("the key is admitted outside the budget");
            assert_eq!(readmitted, key, "{algorithm}");
        }
    }
}
