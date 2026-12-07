//! A single signed fixture debit approval, bound to the reviewed payout and exact capsule.

use super::*;
use std::sync::{Arc, Mutex};

type Reading = (
    KagemushaWalletAnchoredTimeV1,
    KagemushaWalletMonotonicReadingV1,
);

struct Host;

impl native::TimeSource for Host {
    fn available_memory_bytes(&self) -> native::Result<u64> {
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            let output = Command::new("/usr/bin/vm_stat")
                .output()
                .map_err(|e| native::Error::Rejected(e.to_string()))?;
            let report = std::str::from_utf8(&output.stdout)
                .map_err(|_| native::Error::Malformed("vm_stat"))?;
            let lines = report.lines();
            let page_bytes = lines
                .clone()
                .next()
                .and_then(|s| s.split("page size of ").nth(1))
                .and_then(|s| s.split_ascii_whitespace().next())
                .and_then(|s| s.parse::<u64>().ok());
            let pages = |name: &str| {
                lines
                    .clone()
                    .find_map(|s| s.strip_prefix(name))
                    .and_then(|s| s.trim().trim_end_matches('.').parse::<u64>().ok())
            };
            // Free and inactive are disjoint page queues. The native engine enforces its
            // own operation-specific minimum and uses only the remaining space for tables.
            return page_bytes
                .zip(pages("Pages free:"))
                .zip(pages("Pages inactive:"))
                .and_then(|((size, free), inactive)| free.checked_add(inactive)?.checked_mul(size))
                .filter(|n| *n > 0 && output.status.success())
                .ok_or(native::Error::Unavailable("host memory measurement"));
        }
        #[cfg(not(target_os = "macos"))]
        iroha_core_zk::kagemusha_wallet_capacity_v1::kagemusha_wallet_native_available_memory_v1()
            .ok_or(native::Error::Unavailable("host memory measurement"))
    }
    fn prepared(&self, _: &[u8; 32], _: &[u8; 32]) -> native::Result<Reading> {
        Err(native::Error::Unavailable(
            "no time-enabled fixture operation",
        ))
    }
    fn observe(&self, _: &[u8; 32], _: &[u8; 32]) -> native::Result<Reading> {
        Err(native::Error::Unavailable(
            "no time-enabled fixture operation",
        ))
    }
}

#[derive(Clone)]
struct Approved {
    capsule: [u8; 32],
    evidence: native::DebitApprovalEvidence,
    anchored: bool,
}

pub(super) struct Approval {
    signer: SigningKey,
    selected: Mutex<Option<Approved>>,
}

impl Approval {
    pub(super) fn engine() -> Result<(Arc<Self>, NativeEngine)> {
        let owner = Arc::new(Self {
            signer: fresh_secret()?,
            selected: Mutex::new(None),
        });
        let engine = NativeEngine::with_protected_custody(Arc::new(Host), owner.clone());
        Ok((owner, engine))
    }

    pub(super) fn authorize(
        &self,
        prepared: &native::PreparedOperation,
        params: &AuthenticatedParameters,
        wallet: &KagemushaDevicePublicKeyV1,
        wallet_account: &AccountId,
        beneficiary: &AccountId,
        quote: [u8; 32],
    ) -> Result<()> {
        let review = prepared.review_bytes()?;
        // Fixed native v3 Unload review. The engine reconstructs these fields before
        // each debit boundary and verifies the separate P-256 confirmation signature.
        ensure!(
            review.get(..3) == Some([3, 0, 6].as_slice())
                && review.get(211..227) == Some(LOAD.to_le_bytes().as_slice())
                && review.get(227..243) == Some(CHARGE.to_le_bytes().as_slice())
                && review.get(243..259) == Some(PAYOUT.to_le_bytes().as_slice())
                && review.get(259..291) == Some(quote.as_slice())
                && review.get(291..323)
                    == Some(kagemusha_wallet_account_digest_v1(wallet_account)?.as_slice())
                && review.get(323..355)
                    == Some(kagemusha_wallet_account_digest_v1(beneficiary)?.as_slice()),
            "fixture refuses a debit outside its sole authorized charged payout"
        );
        let c = prepared.capsule();
        ensure!(
            c.kind() == 6 && c.payment_key() == wallet.as_ref(),
            "unexpected fixture approval scope"
        );
        let pubkey = public(&self.signer)?;
        let slot =
            Sha256::digest([b"parliament fixture custody slot".as_slice(), c.wallet()].concat())
                .into();
        let nonce = Sha256::digest(
            [
                b"parliament fixture confirmation".as_slice(),
                prepared.capsule_digest(),
            ]
            .concat(),
        )
        .into();
        let message = native::DebitApprovalEvidence::message(
            params.manifest_digest(),
            &slot,
            c.wallet(),
            c.operation_id(),
            prepared.capsule_digest(),
            &Sha256::digest(&review).into(),
            wallet,
            &pubkey,
            &nonce,
        );
        let signature = KagemushaDeviceSignatureV1::from_raw_bytes(&sig(&self.signer, &message))?;
        let approval = Approved {
            capsule: *prepared.capsule_digest(),
            evidence: native::DebitApprovalEvidence {
                slot,
                key: pubkey,
                nonce,
                signature,
            },
            anchored: false,
        };
        let mut selected = self
            .selected
            .lock()
            .map_err(|_| eyre!("fixture selection failed"))?;
        ensure!(selected.is_none(), "fixture already selected a debit");
        *selected = Some(approval);
        Ok(())
    }
}

impl native::DebitAuthorizationSource for Approval {
    fn evidence(
        &self,
        boundary: native::DebitBoundary,
        prepared: &native::PreparedOperation,
        _: &AuthenticatedParameters,
    ) -> native::Result<native::DebitApprovalEvidence> {
        let mut selection = self
            .selected
            .lock()
            .map_err(|_| native::Error::Unavailable("fixture selection"))?;
        let approved = selection
            .as_mut()
            .filter(|a| &a.capsule == prepared.capsule_digest())
            .ok_or(native::Error::AuthorityMismatch("unapproved fixture debit"))?;
        match boundary {
            native::DebitBoundary::BeforeSelection if !approved.anchored => (),
            native::DebitBoundary::AnchoredSelection(checkpoint)
                if !approved.anchored && checkpoint == approved.capsule =>
            {
                approved.anchored = true
            }
            native::DebitBoundary::AfterSelection if approved.anchored => (),
            _ => return Err(native::Error::AuthorityMismatch("fixture selection order")),
        }
        Ok(approved.evidence.clone())
    }
}
