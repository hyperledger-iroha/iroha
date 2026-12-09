//! Offline engineering issuer for one disposable signed genesis and enrolled account.

use super::*;
use iroha_core_zk::kagemusha_wallet_artifacts_v1::producer_inventory::spartan;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::kagemusha::kagemusha_wallet_v1::*;
use iroha_fs::PrivateDirectory;
use native::{Engine as _, ExactOperationWitness, HardwareAdvanceReceipt};
use p256::ecdsa::{Signature, SigningKey, signature::Signer as _};
use rand::TryRng as _;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

const PROGRAM_HASH: &str = "1353a03a6fe5ba0beb5f42f563c890d42fabc56cc79d60f946ebb632290338c7";

fn fresh_secret() -> Result<SigningKey> {
    for _ in 0..16 {
        let mut bytes = Zeroizing::new([0; 32]);
        rand::rngs::SysRng
            .try_fill_bytes(bytes.as_mut())
            .map_err(|_| eyre!("fixture entropy unavailable"))?;
        if let Ok(key) = SigningKey::from_slice(bytes.as_ref()) {
            return Ok(key);
        }
    }
    Err(eyre!("disposable key generation failed"))
}

fn public(key: &SigningKey) -> Result<KagemushaDevicePublicKeyV1> {
    Ok(KagemushaDevicePublicKeyV1::from_sec1_bytes(
        key.verifying_key().to_sec1_point(false).as_bytes(),
    )?)
}

fn sig(key: &SigningKey, message: &[u8]) -> [u8; 64] {
    let s: Signature = key.sign(message);
    s.normalize_s().to_bytes().into()
}

fn transcript(cert: &KagemushaWalletSignerCertificateV1) -> Vec<u8> {
    let mut bytes = cert.body.transcript();
    bytes.extend_from_slice(AsRef::<[u8]>::as_ref(&cert.signature));
    bytes
}

struct Issuer {
    cert: KagemushaWalletSignerCertificateV1,
    key: SigningKey,
}

impl Issuer {
    fn new(
        root: &SigningKey,
        scheme: &KagemushaWalletSchemeV1,
        role: KagemushaWalletSignerRoleV1,
        serial: u64,
    ) -> Result<Self> {
        let key = fresh_secret()?;
        let body = KagemushaWalletSignerCertificateBodyV1 {
            version: 1,
            scheme_id: scheme.scheme_id(),
            role,
            key: public(&key)?,
            serial,
        };
        let cert = KagemushaWalletSignerCertificateV1::sign(
            body,
            scheme,
            KagemushaWalletSignerOutputV1::Raw(sig(root, &body.signing_message())),
        )?;
        Ok(Self { cert, key })
    }
}

pub(super) struct LocalWallet {
    pub(super) account: KeyPair,
    pub(super) beneficiary: AccountId,
    pub(super) scheme: KagemushaWalletSchemeV1,
    payment: SigningKey,
    artifact: Issuer,
    enrollment: Issuer,
    policy: Issuer,
}

impl LocalWallet {
    pub(super) fn new(network: iroha_data_model::NetworkId) -> Result<Self> {
        let root = fresh_secret()?;
        let scheme = KagemushaWalletSchemeV1 {
            version: 1,
            network_id: *network.as_bytes(),
            scheme_root_key: public(&root)?,
            relation_id: hex::decode(PROGRAM_HASH)?
                .try_into()
                .map_err(|_| eyre!("program digest extent"))?,
            provider_contract: kagemusha_wallet_provider_contract_v1(),
        };
        scheme.validate()?;
        Ok(Self {
            // Native enrollment and charged Unload both require single Ed25519 account originals.
            account: KeyPair::try_random_with_algorithm(Algorithm::Ed25519)?,
            beneficiary: AccountId::new(
                KeyPair::try_random_with_algorithm(Algorithm::Ed25519)?
                    .public_key()
                    .clone(),
            ),
            payment: fresh_secret()?,
            artifact: Issuer::new(&root, &scheme, KagemushaWalletSignerRoleV1::Artifact, 1)?,
            enrollment: Issuer::new(&root, &scheme, KagemushaWalletSignerRoleV1::Enrollment, 2)?,
            policy: Issuer::new(
                &root,
                &scheme,
                KagemushaWalletSignerRoleV1::RegulatoryPolicy,
                3,
            )?,
            scheme,
        })
    }

    pub(super) fn install(
        &self,
        asset: [u8; 32],
        anchor: SumeragiCommitVerifierV1,
        root: &Path,
    ) -> Result<(Install, AuthenticatedParameters)> {
        let path = PathBuf::from(
            std::env::var_os("TAIRA_PARLIAMENT_SPARTAN_PROGRAMS")
                .ok_or_else(|| eyre!("missing local five-kind public program bundle"))?,
        );
        ensure!(path.is_absolute(), "expected absolute public program path");
        let programs = iroha_fs::read_regular(path, Install::MAX_BYTES)?.to_vec();
        ensure!(
            programs.len() == 6_994_024
                && Sha256::digest(&programs).as_slice() == self.scheme.relation_id,
            "public program identity differs from the reviewed engineering bundle"
        );
        let (manifest, message) = AuthenticatedParameters::prepare_manifest_for_signing(
            &programs,
            &self.scheme,
            &transcript(&self.artifact.cert),
            anchor.clone(),
        )
        .map_err(|e| eyre!("prepare fixture manifest: {e:?}"))?;
        let signature = sig(&self.artifact.key, &message);
        let manifest_digest =
            kagemusha_wallet_poseidon_bytes_v1(u64::from_le_bytes(*b"kgwparm1"), &manifest);
        let install = Install {
            scheme: self.scheme.scheme_id(),
            asset,
            manifest_digest,
            manifest,
            signature,
            programs,
        };
        let params = AuthenticatedParameters::install_governed(
            &install.programs,
            &install.manifest,
            install.signature,
            &install.manifest_digest,
            &self.scheme,
            anchor,
        )
        .map_err(|e| eyre!("verify fixture manifest: {e:?}"))?;
        ensure!(
            params.id() == &self.scheme.relation_id
                && params.manifest_digest() == &install.manifest_digest,
            "installed fixture program identities differ"
        );
        fs::write(root.join("scheme.nrt"), self.scheme.to_canonical_bytes()?)?;
        fs::write(
            root.join("install.nrt"),
            norito::encode_canonical_with_layout(&install, norito::core::WireLayout::Fixed)?,
        )?;
        for (file, issuer) in [
            ("artifact", &self.artifact),
            ("enrollment", &self.enrollment),
            ("regulatory-policy", &self.policy),
        ] {
            fs::write(
                root.join(format!("{file}-certificate.nrt")),
                issuer.cert.to_canonical_bytes()?,
            )?;
        }
        let carrier = PrivateDirectory::open_or_create(root.join("carrier"))?;
        let compiled = spartan::CompiledPrograms::for_manifest(&install.manifest)
            .ok_or_else(|| eyre!("five-kind compiled profile missing"))?;
        ensure!(
            matches!(compiled, spartan::CompiledPrograms::Five(_)),
            "expected five-kind compiled profile"
        );
        let pins = spartan::publish(&install, &self.scheme, &compiled, &carrier)?;
        let restored = spartan::read(
            &carrier,
            pins,
            &self.scheme,
            asset,
            manifest_digest,
            &compiled,
        )?;
        ensure!(
            restored == install,
            "carrier reconstruction differs from World install"
        );
        Ok((install, params))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fixture_issuer_is_local_and_bound_to_its_genesis() -> Result<()> {
        let net = |label: &[u8]| {
            iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(label)),
            )
        };
        let a = LocalWallet::new(net(b"issuer a"))?;
        let b = LocalWallet::new(net(b"issuer b"))?;
        assert_eq!(a.account.public_key().algorithm(), Algorithm::Ed25519);
        assert_eq!(
            a.beneficiary.try_signatory().map(|key| key.algorithm()),
            Some(Algorithm::Ed25519)
        );
        for c in [&a.artifact, &a.enrollment, &a.policy] {
            ensure!(
                c.cert.body.scheme_id == a.scheme.scheme_id() && c.cert.body.key == public(&c.key)?,
                "issuer binding"
            );
            ensure!(
                c.cert.body.scheme_id != b.scheme.scheme_id()
                    && c.cert.body.key != public(&a.payment)?,
                "foreign issuer"
            );
        }
        Ok(())
    }
}

#[path = "approval.rs"]
mod approval;

pub(super) struct Released {
    prepared: native::PreparedOperation,
    completed: native::CompletedOperation,
}

fn release(
    engine: &NativeEngine,
    key: &SigningKey,
    prepared: native::PreparedOperation,
    params: &AuthenticatedParameters,
) -> Result<Released> {
    let selection = engine.prepare_selection(prepared.capsule(), params)?;
    engine.require_selected_debit(&selection, *selection.capsule_digest(), params)?;
    let signed = HardwareAdvanceReceipt::verify_selected(
        &selection,
        selection.receipt_body(),
        sig(key, &selection.signing_message()),
    )?;
    let (prepared, completed) = engine.finalize_selected(selection, &signed, params)?;
    Ok(Released {
        prepared,
        completed,
    })
}

fn uid(label: &[u8], identity: &[u8]) -> [u8; 32] {
    kagemusha_wallet_poseidon_bytes_v1(
        u64::from_le_bytes(*b"parlfix1"),
        &[label, identity].concat(),
    )
}

impl LocalWallet {
    fn authority(&self) -> AccountId {
        AccountId::new(self.account.public_key().clone())
    }

    pub(super) fn activate(
        &self,
        params: &AuthenticatedParameters,
        scope: &KagemushaWalletAssetScopeV1,
        root: &Path,
    ) -> Result<(Released, Activate)> {
        let scheme = self.scheme.scheme_id();
        let payment_key = public(&self.payment)?;
        let enrollment_id = uid(b"engineering enrollment", payment_key.as_ref());
        let wallet =
            kagemusha_wallet_id_v1(&scheme, &scope.asset_digest(), &payment_key, &enrollment_id);
        // The engineering issuer signs its own explicitly synthetic attestation fixture.
        // No production platform attestation, service, certificate or enrollment key is used.
        let evidence_kind = KagemushaWalletEvidenceKindV1::AppleAppAttest;
        let evidence = KagemushaWalletEvidenceV1 {
            digest: uid(b"synthetic fixture evidence", &wallet),
            time_ms: 1_763_400_000_000,
            facts: evidence_kind.required_enrollment_facts(),
            os_patch_level: 0,
            vendor_patch_level: 0,
            boot_patch_level: 0,
        };
        let fields = KagemushaWalletCredentialBodyV1 {
            version: 1,
            scheme_id: scheme,
            asset_digest: scope.asset_digest(),
            wallet_id: wallet,
            account_digest: kagemusha_wallet_account_digest_v1(&self.authority())?,
            payment_key,
            provider_contract: self.scheme.provider_contract,
            evidence_kind,
            enrollment_evidence: evidence,
            fresh_evidence: evidence,
            app_policy: uid(b"engineering fixture application", &wallet),
            regulatory_policy: Default::default(),
            enrollment_id,
            issued_at_ms: evidence.time_ms,
            renewal_sequence: 0,
            lease_expires_at_ms: 0,
            issuer_certificate: self.enrollment.cert.certificate_digest(),
        };
        let body = params.credential_body_for_issuance(&fields)?;
        let mut credential = body.to_vec();
        credential.extend_from_slice(&sig(
            &self.enrollment.key,
            &native::credential_signing_message_for_body(&body),
        ));
        let issuer = transcript(&self.enrollment.cert);
        let marker = uid(b"engineering fixture zero marker", &enrollment_id);
        let engine = NativeEngine::default();
        let boot = engine.bootstrap_from_enrollment(&credential, &issuer, marker, params)?;
        let ExactOperationWitness::Bootstrap(step) = &boot else {
            return Err(eyre!("unexpected enrollment operation"));
        };
        let origin = engine.enrollment_origin(step, marker, params)?;
        let released = release(
            &engine,
            &self.payment,
            engine.prepare(&boot, &origin, params)?,
            params,
        )?;
        let package = engine.bootstrap_activation_package(
            released.prepared.capsule(),
            released.completed.completion(),
            &norito::encode_canonical(&self.authority())?,
            &norito::encode_canonical(scope)?,
            &issuer,
            params,
        )?;
        let control = KagemushaWalletLedgerControlBodyV1 {
            version: 1,
            scheme_id: scheme,
            asset_digest: scope.asset_digest(),
            wallet_id: wallet,
            action: KagemushaWalletLedgerControlActionV1::Activate {
                package_digest: *package.digest(),
            },
            nonce: uid(b"activate", &wallet),
        };
        let signature = sig(&self.payment, &control.signing_message());
        let signed = KagemushaWalletLedgerControlV1::sign(
            control,
            &payment_key,
            KagemushaWalletSignerOutputV1::Raw(signature),
        )?;
        let claim = package.authorize(&signed)?;
        let accepted =
            engine.verify_activation_claim(&claim, params, &scheme, &scope.asset_digest())?;
        ensure!(
            accepted.wallet_id() == &wallet && accepted.account_digest() == &fields.account_digest,
            "activation proof did not authenticate the enrolled account"
        );
        fs::write(root.join("credential-original.bin"), credential)?;
        let tx = Activate {
            scheme,
            asset: scope.asset_digest(),
            manifest_digest: *params.manifest_digest(),
            wallet,
            activation: claim,
        };
        Ok((released, tx))
    }

    pub(super) fn unload_claims(
        &self,
        params: &AuthenticatedParameters,
        boot: Released,
        receipt: &iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLoadReceiptV1,
        finality: &KagemushaWalletLoadFinalityV1,
        verified_history: &SumeragiFinalityVerifier,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        // The full signed-genesis verifier has walked every real boundary up through this Load.
        let checkpoint = SumeragiCommitVerifierV1::new(verified_history)?
            .export_epoch_checkpoint(finality.certificate.epoch_id()?)?;
        let (approval, engine) = approval::Approval::engine()?;
        let engine = engine.with_protected_epoch(params, &checkpoint)?;
        let mut recovery = KagemushaWalletIndexedTreeV1::new();
        let mut insert = |root: &[u8; 32], key: &[u8; 32], value: &[u8; 32]| {
            if &recovery.root() != root {
                return Err(native::Error::AuthorityMismatch("fixture recovery root"));
            }
            recovery
                .insert(*key, *value)
                .map_err(|e| native::Error::Rejected(e.to_string()))
        };
        let load = engine.load_from_finality(
            &boot.prepared,
            boot.completed.head(),
            &receipt.to_canonical_bytes()?,
            &finality.to_canonical_bytes()?,
            &mut insert,
            params,
        )?;
        let funded = release(
            &engine,
            &self.payment,
            engine.prepare(&load, boot.completed.head(), params)?,
            params,
        )?;
        ensure!(
            funded.completed.balance(&funded.prepared)?.2 == LOAD,
            "native Load value differs"
        );
        let wallet = receipt.wallet_id;
        let body = KagemushaWalletChargeQuoteBodyV1 {
            version: 1,
            scheme_id: receipt.scheme_id,
            asset_digest: receipt.asset_digest,
            wallet_id: wallet,
            kind: KagemushaWalletChargeKindV1::Unload,
            ordinal: 0,
            net_amount: LOAD,
            online_charge: CHARGE,
            beneficiary_account_digest: kagemusha_wallet_account_digest_v1(&self.beneficiary)?,
            issued_at_ms: 1_763_400_000_001,
            signer_certificate: self.policy.cert.certificate_digest(),
        };
        let quote = KagemushaWalletChargeQuoteV1::sign(
            body,
            &self.policy.cert,
            KagemushaWalletSignerOutputV1::Raw(sig(&self.policy.key, &body.signing_message())),
        )?;
        let quote_digest = quote.charge_quote_digest();
        let dest = native::UnloadDestinations {
            account: self.authority(),
            charge: KagemushaWalletUnloadChargeV1::Quoted {
                quote,
                beneficiary: self.beneficiary.clone(),
            },
            quote_certificate: transcript(&self.policy.cert),
        };
        let witness = engine.unload_from_released(
            &funded.prepared,
            funded.completed.head(),
            LOAD,
            &dest.to_original()?,
            insert,
            params,
        )?;
        let prepared = engine.prepare(&witness, funded.completed.head(), params)?;
        approval.authorize(
            &prepared,
            params,
            &public(&self.payment)?,
            &self.authority(),
            &self.beneficiary,
            quote_digest,
        )?;
        let selected = engine.prepare_selection(prepared.capsule(), params)?;
        engine.require_selected_debit(&selected, *selected.capsule_digest(), params)?;
        let signature = sig(&self.payment, &selected.signing_message());
        let receipt =
            HardwareAdvanceReceipt::verify_selected(&selected, selected.receipt_body(), signature)?;
        let (prepared, paid) = engine.finalize_selected(selected, &receipt, params)?;
        let first = paid.completion().output_part(3)?;
        // Native proof generation uses fresh randomness. Prove the very same signed decision
        // again to exercise a different valid claim under this permanent key with one debit.
        let repeated = engine.finalize(prepared, &receipt, params)?;
        let second = repeated.completion().output_part(3)?;
        let verify = |c: &[u8]| {
            engine.verify_unload_claim(c, params, &self.scheme.scheme_id(), &body.asset_digest)
        };
        let a = verify(&first)?;
        let b = verify(&second)?;
        ensure!(
            a.nullifier() == b.nullifier() && a.digest() != b.digest() && a.amount() == b.amount(),
            "expected distinct verified proofs for one approved Unload"
        );
        Ok((first, second))
    }
}
