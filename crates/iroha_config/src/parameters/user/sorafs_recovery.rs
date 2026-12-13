//! Admission of an optional, provider-independent supplemental replication issuer.

use super::*;
use iroha_data_model::transaction::{FeeChargeKind, FeePaymentIntent};

const fn default_interval_secs() -> u64 {
    defaults::sorafs::repair::RECOVERY_INTERVAL_SECS
}

/// Explicit local recovery authorization. Omit the complete table to disable issuance.
#[derive(Debug, ReadConfig, Clone, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SorafsRecoveryIssuer {
    /// Canonical I105 Ed25519 issuer for the configured chain.
    pub authority: String,
    /// Absolute path to an owner-only software signing credential.
    pub credential: PathBuf,
    /// Absolute directory for durable submission and reconciliation records.
    pub journal_dir: PathBuf,
    /// Exact lowercase manifest-digest/original-provider pairs.
    pub copies: Vec<String>,
    /// First authorized finalized Unix millisecond.
    pub valid_from_unix_ms: u64,
    /// First unauthorized finalized Unix millisecond.
    pub valid_until_unix_ms: u64,
    /// Seconds between checks of finalized outcomes.
    #[config(default = "default_interval_secs()")]
    #[norito(default = "default_interval_secs")]
    pub interval_secs: u64,
    /// Exact Norito JSON authority payment with a positive Nexus fee cap.
    pub fee_payment_json: String,
}

fn digest(literal: &str) -> Option<[u8; 32]> {
    if literal.len() != 64
        || !literal
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut value = [0; 32];
    hex::decode_to_slice(literal, &mut value).ok()?;
    (value != [0; 32]).then_some(value)
}

impl SorafsRecoveryIssuer {
    pub(super) fn parse(self) -> std::result::Result<actual::SorafsRecoveryIssuer, &'static str> {
        let authority = AccountId::parse_encoded(&self.authority)
            .ok()
            .filter(|id| {
                id.to_string() == self.authority
                    && matches!(
                        id.single_key_algorithm(),
                        Ok(iroha_crypto::Algorithm::Ed25519)
                    )
            })
            .ok_or("authority must be a canonical single-key Ed25519 I105 account")?;
        if self.credential == self.journal_dir
            || [&self.credential, &self.journal_dir].iter().any(|path| {
                !path.is_absolute()
                    || path
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
            })
        {
            return Err(
                "credential and journal_dir must be distinct absolute paths without parent traversal",
            );
        }
        if self.valid_from_unix_ms == 0
            || self.valid_until_unix_ms <= self.valid_from_unix_ms
            || self.valid_until_unix_ms == u64::MAX
        {
            return Err(
                "valid_from_unix_ms must be positive and precede a finite valid_until_unix_ms",
            );
        }
        if !(1..=3600).contains(&self.interval_secs) {
            return Err("interval_secs must be within 1..=3600");
        }
        if !(1..=defaults::sorafs::repair::RECOVERY_COPY_LIMIT).contains(&self.copies.len()) {
            return Err("copies must contain 1..=128 entries");
        }
        let mut copies = BTreeSet::new();
        for value in self.copies {
            let pair = value
                .split_once('/')
                .and_then(|(manifest, provider)| Some((digest(manifest)?, digest(provider)?)))
                .ok_or(
                    "copies requires exact nonzero lowercase 32-byte manifest/provider hex pairs",
                )?;
            if !copies.insert(pair) {
                return Err("copies must contain unique manifest/provider pairs");
            }
        }
        let fee_payment = stream_token_signer::parse_native_fee_payment(&self.fee_payment_json)
            .filter(|intent| {
                matches!(intent, FeePaymentIntent::Authority(_))
                    && intent.charge_limits().iter().any(|cap| cap.kind() == FeeChargeKind::Nexus)
            })
            .ok_or(
                "fee_payment_json requires an authority-paid intent with a positive Nexus charge limit",
            )?;
        Ok(actual::SorafsRecoveryIssuer {
            authority,
            credential: self.credential,
            journal_dir: self.journal_dir,
            copies,
            valid_from_unix_ms: self.valid_from_unix_ms,
            valid_until_unix_ms: self.valid_until_unix_ms,
            interval_secs: self.interval_secs,
            fee_payment,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        transaction::{
            FeeChargeKind::{Nexus, PipelineGas},
            FeeChargeLimit,
        },
    };

    fn charge(kind: FeeChargeKind, amount: u32) -> FeeChargeLimit {
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("reserve", "universal").expect("domain"),
            "xor".parse().expect("asset"),
        );
        FeeChargeLimit::new(kind, asset, amount.into())
    }

    fn fixture() -> SorafsRecoveryIssuer {
        let key = KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Ed25519).unwrap();
        let root = if cfg!(windows) {
            "C:/runtime"
        } else {
            "/runtime"
        };
        SorafsRecoveryIssuer {
            authority: AccountId::new(key.public_key().clone()).to_string(),
            credential: format!("{root}/issuer.key").into(),
            journal_dir: format!("{root}/records").into(),
            copies: vec![format!("{}/{}", "ab".repeat(32), "cd".repeat(32))],
            valid_from_unix_ms: 100,
            valid_until_unix_ms: 101,
            interval_secs: default_interval_secs(),
            fee_payment_json: norito::json::to_json(&FeePaymentIntent::authority(
                vec![charge(Nexus, 7)],
                None,
            ))
            .unwrap(),
        }
    }

    #[test]
    fn recovery_accepts_only_bounded_unique_exact_copy_pairs() {
        let mut config = fixture();
        let manifest = "ab".repeat(32);
        let provider = "cd".repeat(32);
        let pair = config.copies[0].clone();
        for invalid in [
            Vec::new(),
            vec![pair.clone(), pair.clone()],
            vec![pair.to_uppercase()],
            vec![format!("{manifest}/{}", provider.to_uppercase())],
            vec![format!("{manifest}/{provider} ")],
            vec![format!("{manifest}/{}", "00".repeat(32))],
            vec![format!("{}/{provider}", "00".repeat(32))],
            vec![format!("{manifest}:{provider}")],
            vec![format!("{manifest}/{provider}/")],
            vec![format!("{manifest}/ab")],
        ] {
            config.copies = invalid;
            assert!(config.clone().parse().unwrap_err().starts_with("copies"));
        }
        config.copies = (1..=128_u8)
            .map(|id| format!("{manifest}/{}", hex::encode([id; 32])))
            .collect();
        let copies = config.clone().parse().unwrap().copies;
        assert_eq!(copies.len(), 128);
        assert!(copies.contains(&([0xab; 32], [128; 32])));
        config.copies.push(pair);
        assert!(config.parse().unwrap_err().starts_with("copies"));
    }

    #[test]
    fn recovery_requires_explicit_direct_ed25519_identity_and_safe_paths() {
        let mut config = fixture();
        let key = KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Ed25519).unwrap();
        let policy = MultisigPolicy::new(
            1,
            vec![MultisigMember::new(key.public_key().clone(), 1).unwrap()],
        )
        .unwrap();
        let other = KeyPair::try_from_seed(vec![0x72; 32], Algorithm::MlDsa).unwrap();
        for authority in [
            format!(" {}", config.authority),
            AccountId::new_multisig(policy).to_string(),
            AccountId::new(other.public_key().clone()).to_string(),
            "invalid".to_owned(),
        ] {
            let mut invalid = config.clone();
            invalid.authority = authority;
            assert!(invalid.parse().unwrap_err().starts_with("authority"));
        }
        for path in [
            PathBuf::from("relative"),
            config.credential.clone(),
            config.journal_dir.join("../records"),
        ] {
            let mut invalid = config.clone();
            invalid.journal_dir = path;
            assert!(invalid.parse().unwrap_err().starts_with("credential"));
        }
        config.credential = "relative".into();
        assert!(config.parse().unwrap_err().starts_with("credential"));
    }

    #[test]
    fn recovery_window_and_poll_interval_are_never_clamped() {
        let mut config = fixture();
        for interval in [1, 3600] {
            config.interval_secs = interval;
            assert_eq!(config.clone().parse().unwrap().interval_secs, interval);
        }
        for interval in [0, 3601] {
            let mut invalid = config.clone();
            invalid.interval_secs = interval;
            assert!(invalid.parse().unwrap_err().starts_with("interval_secs"));
        }
        for (from, until) in [(0, 1), (10, 10), (11, 10), (10, u64::MAX)] {
            config.valid_from_unix_ms = from;
            config.valid_until_unix_ms = until;
            assert!(
                config
                    .clone()
                    .parse()
                    .unwrap_err()
                    .starts_with("valid_from")
            );
        }
    }

    #[test]
    fn recovery_refuses_sponsorship_and_missing_or_invalid_native_caps() {
        let mut config = fixture();
        let sponsor = FeeSponsorProgramId::new(
            AccountId::parse_encoded(&config.authority).unwrap(),
            "sponsor".parse().unwrap(),
        );
        for intent in [
            FeePaymentIntent::sponsor(sponsor, 1, vec![charge(Nexus, 1)], None),
            FeePaymentIntent::authority(vec![], None),
            FeePaymentIntent::authority(vec![charge(Nexus, 0)], None),
            FeePaymentIntent::authority(vec![charge(Nexus, 1), charge(Nexus, 2)], None),
            FeePaymentIntent::authority(vec![charge(PipelineGas, 1)], None),
        ] {
            config.fee_payment_json = norito::json::to_json(&intent).unwrap();
            assert!(
                config
                    .clone()
                    .parse()
                    .unwrap_err()
                    .starts_with("fee_payment_json")
            );
        }
        config.fee_payment_json = "not-json".into();
        assert!(config.parse().unwrap_err().starts_with("fee_payment_json"));
    }
}
