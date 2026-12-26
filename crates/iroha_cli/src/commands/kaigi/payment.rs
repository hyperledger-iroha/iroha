//! Tariff, claims, refunds and cleanup of typed calls (`specs/kaigi_sessions.md`).
//!
//! A member pays its deposit and signs vouchers in the application that receives the media,
//! because only that application knows what arrived. These commands cover what a host or an
//! operator does without the media.
use super::{Run, RunContext, parse_call_id};
use clap::Args;
use eyre::{Result, WrapErr, ensure};
use iroha::data_model::{
    asset::AssetDefinitionId,
    isi::{
        InstructionBox,
        kaigi_session::{ClaimKaigiUsageV1, PruneKaigiV1, RefundKaigiUsageV1, SetKaigiTariffV1},
    },
    kaigi::{
        KaigiId,
        session::{KaigiTariffV1, KaigiUsageVoucherV1},
    },
    prelude::Quantity,
};
use std::path::{Path, PathBuf};

/// Largest accepted voucher file. A voucher is a few hundred bytes.
const VOUCHER_FILE_MAX_BYTES: u64 = 1024;

/// Name of one call.
#[derive(Args, Debug)]
pub struct CallArgs {
    /// Domain hosting this call.
    #[arg(long, value_name = "DOMAIN-ID")]
    pub domain: String,
    /// Call name within the domain.
    #[arg(long, value_name = "NAME")]
    pub call_name: String,
}

impl CallArgs {
    fn id(&self) -> Result<KaigiId> {
        parse_call_id(&self.domain, &self.call_name)
    }
}

/// Set what the host charges. The tariff cannot change later.
#[derive(Args, Debug)]
pub struct SetTariffArgs {
    #[command(flatten)]
    pub call: CallArgs,
    /// Asset definition in which members pay.
    #[arg(long, value_name = "ASSET-DEFINITION-ID")]
    pub asset: String,
    /// Price of one minute of acknowledged service.
    #[arg(long, value_name = "AMOUNT")]
    pub price_per_minute: Quantity,
    /// Minutes the host has to claim after a member leaves or the call closes, from 10 to 1440.
    #[arg(long, value_name = "MINUTES", default_value_t = 60)]
    pub claim_window_minutes: u32,
}

impl SetTariffArgs {
    fn instruction(self) -> Result<InstructionBox> {
        let tariff = KaigiTariffV1 {
            asset: AssetDefinitionId::parse_address_literal(&self.asset)
                .wrap_err("invalid asset definition")?,
            price_per_minute: self.price_per_minute,
            claim_window_ms: u64::from(self.claim_window_minutes) * 60_000,
        };
        tariff.check()?;
        Ok(SetKaigiTariffV1 {
            call_id: self.call.id()?,
            tariff,
        }
        .into())
    }
}

impl Run for SetTariffArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        context.finish([self.instruction()?])
    }
}

/// Pay the host for the service that a member's voucher acknowledges.
#[derive(Args, Debug)]
pub struct ClaimArgs {
    #[command(flatten)]
    pub call: CallArgs,
    /// File with the member's newest voucher, as the canonical Norito frame that every SDK hands
    /// over.
    #[arg(long, value_name = "PATH")]
    pub voucher: PathBuf,
}

fn read_voucher(path: &Path) -> Result<KaigiUsageVoucherV1> {
    let size = std::fs::metadata(path)
        .wrap_err_with(|| format!("cannot read voucher file {}", path.display()))?
        .len();
    ensure!(
        size <= VOUCHER_FILE_MAX_BYTES,
        "voucher file exceeds {VOUCHER_FILE_MAX_BYTES} bytes"
    );
    norito::decode_canonical(&std::fs::read(path)?).wrap_err("invalid voucher file")
}

impl Run for ClaimArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let instruction = ClaimKaigiUsageV1 {
            call_id: self.call.id()?,
            voucher: read_voucher(&self.voucher)?,
        };
        context.finish([InstructionBox::from(instruction)])
    }
}

/// Send the rest of a member's deposit back.
///
/// The host can do this at any time and gives up later claims. Anyone can do it after the claim
/// window.
#[derive(Args, Debug)]
pub struct RefundArgs {
    #[command(flatten)]
    pub call: CallArgs,
    /// Account that paid the deposit. After a rekey this is the account's original ID.
    #[arg(long, value_name = "ACCOUNT-ID")]
    pub payer: String,
}

impl Run for RefundArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let instruction = RefundKaigiUsageV1 {
            call_id: self.call.id()?,
            payer: crate::resolve_account_id(context, &self.payer)?,
        };
        context.finish([InstructionBox::from(instruction)])
    }
}

/// Remove a bounded part of a call that closed at least seven days ago. Repeat until it is gone.
#[derive(Args, Debug)]
pub struct PruneArgs {
    #[command(flatten)]
    pub call: CallArgs,
}

impl Run for PruneArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let instruction = PruneKaigiV1 {
            call_id: self.call.id()?,
        };
        context.finish([InstructionBox::from(instruction)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::kaigi::session::KaigiUsageVoucherBodyV1;
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use std::num::NonZeroU64;

    fn call() -> CallArgs {
        CallArgs {
            domain: "kaigi.universal".into(),
            call_name: "daily".into(),
        }
    }

    fn tariff(price: u32, claim_window_minutes: u32) -> SetTariffArgs {
        let asset = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("kaigi", "universal").expect("domain"),
            "credit".parse().expect("name"),
        );
        SetTariffArgs {
            call: call(),
            asset: asset.to_string(),
            price_per_minute: Quantity::from(price),
            claim_window_minutes,
        }
    }

    #[test]
    fn a_tariff_is_checked_before_it_costs_a_fee() {
        let boxed = tariff(3, 60).instruction().expect("valid tariff");
        let set = boxed
            .as_any()
            .downcast_ref::<SetKaigiTariffV1>()
            .expect("tariff instruction");
        assert_eq!(set.call_id, call().id().expect("call"));
        assert_eq!(set.tariff.claim_window_ms, 3_600_000);
        assert!(tariff(0, 60).instruction().is_err());
        assert!(tariff(3, 9).instruction().is_err());
        assert!(tariff(3, 1_441).instruction().is_err());
        let mut unnamed = tariff(3, 60);
        unnamed.asset = "not an asset".into();
        assert!(unnamed.instruction().is_err());
    }

    #[test]
    fn a_voucher_file_is_bounded_and_strict() {
        let key = KeyPair::from_seed(vec![5; 32], Algorithm::Ed25519);
        let voucher = KaigiUsageVoucherBodyV1 {
            network: iroha::data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"network")),
            ),
            instance: Hash::new(b"instance"),
            payer: iroha::data_model::account::AccountId::new(key.public_key().clone()),
            serial: 0,
            cumulative_ms: NonZeroU64::new(1_500).expect("positive"),
        }
        .sign(key.private_key())
        .expect("voucher");
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("voucher.norito");
        let frame = norito::encode_canonical(&voucher).expect("frame");
        std::fs::write(&path, &frame).expect("write");
        assert_eq!(read_voucher(&path).expect("read"), voucher);
        let mut trailing = frame.clone();
        trailing.push(0);
        let json = norito::json::to_json(&voucher).expect("JSON").into_bytes();
        let oversized = usize::try_from(VOUCHER_FILE_MAX_BYTES).expect("small") + 1;
        for other in [&frame[1..], &trailing, &json, &vec![b' '; oversized]] {
            std::fs::write(&path, other).expect("write");
            assert!(read_voucher(&path).is_err());
        }
        assert!(read_voucher(&directory.path().join("absent")).is_err());
    }
}
