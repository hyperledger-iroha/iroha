//! Wallet generation change: a Spartan wallet enrolled, admitted and opened beside retained
//! custody of the model-credential generation in the SAME custody root.
//!
//! Every Spartan step is the real owner path of an installed generation: the exclusive
//! provider of the Spartan scheme, `EnrollmentOwnerV1::new_spartan`, the issuer-signed E6 of
//! the admitted parameters and `FutureRuntime` account admission. The retained generation is
//! either a real host custody tree written by an earlier Native build (genuine proofs,
//! simulated hardware key) or custody built here by the real model-credential owner. Hardware
//! is the explicit software simulator: no attestation, Keystore or Secure Enclave claim.
//!
//! Spartan tests require the authenticated program bundle. The orphan-resume tests exercise
//! the model-credential owner directly and run without that bundle.

use super::*;
use crate::kagemusha_spartan_native::{FutureRuntime, native};
use crate::kagemusha_wallet_advance_v1::{
    layout::kagemusha_wallet_slot_dir_v1,
    test_support::{
        BOOT_B, TestOwnerV1, WalletFixtureV1, advance_request, bootstrap_capsule, next_capsule,
        released,
    },
};
use crate::kagemusha_wallet_artifacts_v1::InstallationV1;
use crate::kagemusha_wallet_intake_v1::select_enrolled_source;
use iroha_fs::{CustodyEntryKind, FileSnapshot, OwnerDirectory, PrivateDirectory, PublishMode};
use p256::ecdsa::{Signature as P256Signature, signature::Signer as _};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[path = "generation_coexistence/orphan_resume.rs"]
mod orphan_resume;

type Res<T> = Result<T, String>;
type Slot = KagemushaWalletSlotIdV1;
type Params = Arc<native::AuthenticatedParameters>;
type Provider<F> = NativeProviderV1<F, Hardware>;
type Enrolling<F> = EnrollmentOwnerV1<F, Hardware>;
type Runtime<F> = FutureRuntime<F, Hardware, ()>;

/// The simulated hardware of a root, answering the one question a host OS other than Linux
/// leaves unanswered: memory available to the process, which Spartan proving admission
/// requires. Every key, anchor, storage and clock answer is the shared simulator's own.
#[derive(Clone)]
struct Hardware(FakePlatformV1);
impl KagemushaWalletPlatformV1 for Hardware {
    fn key_enumerate(&self) -> Result<Vec<KagemushaWalletSlotIdV1>, KagemushaWalletUnavailableV1> {
        self.0.key_enumerate()
    }
    fn key_probe(
        &self,
        s: &KagemushaWalletSlotIdV1,
    ) -> KagemushaWalletProbeV1<KagemushaDevicePublicKeyV1> {
        self.0.key_probe(s)
    }
    fn key_generation_binding(
        &self,
        s: &KagemushaWalletSlotIdV1,
    ) -> Result<Option<KagemushaWalletKeyGenerationRequestV1>, KagemushaWalletUnavailableV1> {
        self.0.key_generation_binding(s)
    }
    fn debit_confirmation_key(
        &self,
        slot: &KagemushaWalletSlotIdV1,
    ) -> Result<KagemushaDevicePublicKeyV1, KagemushaWalletUnavailableV1> {
        self.0.debit_confirmation_key(slot)
    }
    fn apple_debit_confirmation_key(
        &self,
        slot: &KagemushaWalletSlotIdV1,
        tag: &[u8; 32],
        create: bool,
    ) -> Result<KagemushaDevicePublicKeyV1, KagemushaWalletUnavailableV1> {
        self.0.apple_debit_confirmation_key(slot, tag, create)
    }
    fn key_attestation_chain(
        &self,
        s: &KagemushaWalletSlotIdV1,
    ) -> KagemushaWalletProbeV1<Vec<Vec<u8>>> {
        self.0.key_attestation_chain(s)
    }
    fn key_generate(
        &self,
        s: &KagemushaWalletSlotIdV1,
        r: &KagemushaWalletKeyGenerationRequestV1,
    ) -> KagemushaWalletKeyGenerationV1 {
        self.0.key_generate(s, r)
    }
    fn key_recover_generation_reply(
        &self,
        s: &KagemushaWalletSlotIdV1,
        r: &KagemushaWalletKeyGenerationRequestV1,
    ) -> Result<Option<KagemushaDevicePublicKeyV1>, KagemushaWalletUnavailableV1> {
        self.0.key_recover_generation_reply(s, r)
    }
    fn key_generation_policy(
        &self,
    ) -> Result<KagemushaWalletKeyGenerationPolicyV1, KagemushaWalletUnavailableV1> {
        self.0.key_generation_policy()
    }
    fn key_generate_fresh(
        &self,
        g: KagemushaWalletFreshGenerationV1<'_>,
    ) -> KagemushaWalletKeyGenerationV1 {
        self.0.key_generate_fresh(g)
    }
    fn key_sign(
        &self,
        s: &KagemushaWalletSlotIdV1,
        m: KagemushaWalletSignMessageV1<'_>,
    ) -> Result<KagemushaWalletPlatformSignatureV1, KagemushaWalletUnavailableV1> {
        self.0.key_sign(s, m)
    }
    fn key_delete(&self, s: &KagemushaWalletSlotIdV1) -> KagemushaWalletRemoveOutcomeV1 {
        self.0.key_delete(s)
    }
    fn anchor_policy(&self) -> KagemushaWalletAnchorPolicyV1 {
        self.0.anchor_policy()
    }
    fn anchor_create(
        &self,
        s: &KagemushaWalletSlotIdV1,
        v: &[u8],
    ) -> KagemushaWalletPublishOutcomeV1 {
        self.0.anchor_create(s, v)
    }
    fn anchor_read(&self, s: &KagemushaWalletSlotIdV1) -> KagemushaWalletProbeV1<Vec<u8>> {
        self.0.anchor_read(s)
    }
    fn anchor_update(
        &self,
        s: &KagemushaWalletSlotIdV1,
        v: &[u8],
    ) -> KagemushaWalletPublishOutcomeV1 {
        self.0.anchor_update(s, v)
    }
    fn storage_state(&self) -> Result<(), KagemushaWalletUnavailableV1> {
        self.0.storage_state()
    }
    fn boot_id(&self) -> Result<[u8; 32], KagemushaWalletUnavailableV1> {
        self.0.boot_id()
    }
    fn monotonic_ms(&self) -> Result<u64, KagemushaWalletUnavailableV1> {
        self.0.monotonic_ms()
    }
    fn live_enrollment_clock_for_test(
        &self,
    ) -> Option<Result<([u8; 32], u128), KagemushaWalletUnavailableV1>> {
        self.0.live_enrollment_clock_for_test()
    }
    fn available_memory(&self) -> Option<u64> {
        Some(8 << 30)
    }
}

/// Request identity of the retained generation's enrollment (the fixtures' constant).
const OLD_ID: [u8; 32] = [11; 32];
const NEW_ID: [u8; 32] = [0x5a; 32];
const NEXT_ID: [u8; 32] = [0x5b; 32];

fn fail<E: std::fmt::Debug>(what: &'static str) -> impl Fn(E) -> String {
    move |error| format!("{what}: {error:?}")
}
fn enc<T: norito::NoritoSerialize>(value: &T) -> Vec<u8> {
    norito::encode_canonical(value).unwrap()
}
fn hex8(bytes: &[u8]) -> String {
    hex::encode(&bytes[..8.min(bytes.len())])
}

// ---------------------------------------------------------------------------------------
// The installed Spartan generation.

/// The isolated public scheme the fixture bundle was signed under.
fn spartan_scheme() -> KagemushaWalletSchemeV1 {
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
    let finality = NativeFinalityFixture::start_with_explicit_parameters("portable-native-fixture");
    KagemushaWalletSchemeV1 {
        version: 1,
        network_id: *finality.network_id().as_bytes(),
        scheme_root_key: public_key(&signing_key(0x11)),
        relation_id: [0x33; 32],
        provider_contract: kagemusha_wallet_provider_contract_v1(),
    }
}

/// Genuinely install the complete signed program bundle once per test process.
fn parameters() -> Params {
    use iroha_data_model::sumeragi_finality::{
        SumeragiCommitVerifierV1, test_fixtures::NativeFinalityFixture,
    };
    static INSTALLED: OnceLock<Params> = OnceLock::new();
    Arc::clone(INSTALLED.get_or_init(|| {
        let begun = std::time::Instant::now();
        let directory = PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS")
                .expect("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS"),
        );
        let read = |name: &str| std::fs::read(directory.join(name)).unwrap();
        let finality = SumeragiCommitVerifierV1::new(
            &NativeFinalityFixture::new_with_explicit_parameters().verifier(),
        )
        .unwrap();
        let manifest = read("parameter-manifest.norito");
        let signature: [u8; 64] = read("parameter-signature.bin").try_into().unwrap();
        let bundle = read("program-bundle.norito");
        let scheme = spartan_scheme();
        let installed = if native::AuthenticatedParameters::is_five_manifest(&manifest) {
            let selected: [u8; 32] = read("world-manifest-digest.bin").try_into().unwrap();
            native::AuthenticatedParameters::install_governed(
                &bundle, &manifest, signature, &selected, &scheme, finality,
            )
        } else {
            native::AuthenticatedParameters::install(
                &bundle, &manifest, signature, &scheme, finality,
            )
        }
        .unwrap_or_else(|error| panic!("Spartan bundle did not install: {error:?}"));
        eprintln!(
            "coexist: installed Spartan parameters {} manifest {} in {:.1} s",
            hex8(installed.id()),
            hex8(installed.manifest_digest()),
            begun.elapsed().as_secs_f64()
        );
        Arc::new(installed)
    }))
}

/// One Spartan enrollment attempt: the engineering fixture moved to the bundle's scheme and
/// generation, optionally bound to the retained wallet's account and asset, under the issuer
/// challenge `nonce`.
struct Gen {
    f: Fixture,
    parameters: Params,
}
fn spartan_gen(identity: Option<(AccountId, KagemushaWalletAssetScopeV1, u8)>, nonce: u8) -> Gen {
    let parameters = parameters();
    let scheme = spartan_scheme();
    let scheme_id = scheme.scheme_id();
    let mut f = fixture();
    f.config.enrollment_certificate = enrollment_certificate(&scheme);
    f.config.scheme = scheme;
    f.config.installation = InstallationV1 {
        scheme_id,
        manifest_digest: *parameters.manifest_digest(),
    };
    f.config.app.scheme_id = scheme_id;
    f.config.policy.scheme_id = scheme_id;
    if let Some((account, asset, seed)) = identity {
        bind_identity(&mut f, account, asset, seed);
    }
    f.config.policy.app_policy = f.config.app.policy_digest().unwrap();
    f.challenge.scheme_id = scheme_id;
    f.challenge.app_policy = f.config.app.policy_digest().unwrap();
    f.challenge.enrollment_policy = f.config.policy.policy_digest().unwrap();
    f.challenge.issuer_nonce = [nonce; 32];
    Gen { f, parameters }
}

const P256_ORDER: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
];
const P256_HALF_ORDER: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0x80, 0x00, 0x00, 0x00, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xde, 0x73, 0x7d, 0x56, 0xd3, 0x8b, 0xcf, 0x42, 0x79, 0xdc, 0xe5, 0x61, 0x7e, 0x31, 0x92, 0xa8,
];
fn low_s(mut raw: [u8; 64]) -> [u8; 64] {
    if raw[32..] > P256_HALF_ORDER[..] {
        let mut borrow = 0_u16;
        for index in (0..32).rev() {
            let subtrahend = u16::from(raw[32 + index]) + borrow;
            let minuend = u16::from(P256_ORDER[index]);
            let (difference, next) = if minuend >= subtrahend {
                (minuend - subtrahend, 0)
            } else {
                (minuend + 256 - subtrahend, 1)
            };
            raw[32 + index] = u8::try_from(difference).unwrap();
            borrow = next;
        }
    }
    raw
}

/// The issuer's real Spartan E6 for `request` (the exact body of the admitted generation,
/// signed low-S by the fixture Enrollment key). Cached by the exact E5 bytes.
fn spartan_e6(g: &Gen, request_bytes: &[u8]) -> Res<Vec<u8>> {
    static ISSUED: Mutex<BTreeMap<Vec<u8>, Vec<u8>>> = Mutex::new(BTreeMap::new());
    if let Some(bytes) = ISSUED.lock().unwrap().get(request_bytes) {
        return Ok(bytes.clone());
    }
    let request = RequestV1::decode(request_bytes).map_err(fail("E5 decode"))?;
    let f = &g.f;
    let evidence = IssuerEvidenceV1::Android {
        certificates: vec![b"original leaf".to_vec(), b"original CA".to_vec()],
    };
    let kind = KagemushaWalletEvidenceKindV1::AndroidKeyMintTee;
    let event = KagemushaWalletEvidenceV1 {
        digest: evidence.digest(&request.body, kind).unwrap(),
        time_ms: 1000,
        facts: KAGEMUSHA_WALLET_ANDROID_REQUIRED_FACTS_V1,
        os_patch_level: 202_608,
        vendor_patch_level: 202_608,
        boot_patch_level: 202_608,
    };
    let key = request.body.marker.payment_key;
    let fields = KagemushaWalletCredentialBodyV1 {
        version: 1,
        scheme_id: f.config.scheme.scheme_id(),
        asset_digest: f.asset.asset_digest(),
        wallet_id: request.body.marker.wallet_id,
        account_digest: f.challenge.account_digest,
        payment_key: key,
        provider_contract: f.config.scheme.provider_contract,
        evidence_kind: kind,
        enrollment_evidence: event,
        fresh_evidence: event,
        app_policy: f.challenge.app_policy,
        regulatory_policy: f.config.policy.regulatory_policy,
        enrollment_id: request.body.challenge.enrollment_id(&key),
        issued_at_ms: 2000,
        renewal_sequence: 0,
        lease_expires_at_ms: 0,
        issuer_certificate: f.config.enrollment_certificate.certificate_digest(),
    };
    let body = g
        .parameters
        .credential_body_for_issuance(&fields)
        .map_err(fail("credential body"))?;
    let signature: P256Signature =
        signing_key(79).sign(&native::credential_signing_message_for_body(&body));
    let mut raw = [0; 64];
    raw.copy_from_slice(&signature.to_bytes());
    let mut credential = body.to_vec();
    credential.extend_from_slice(&low_s(raw));
    let bytes = ResultV1 {
        version: 1,
        credential,
        certificates: enc(&KagemushaWalletCertificateSetV1::new(vec![
            f.config.enrollment_certificate,
        ])
        .unwrap()),
        evidence,
    }
    .encode()
    .map_err(fail("E6 encode"))?;
    ISSUED
        .lock()
        .unwrap()
        .insert(request_bytes.to_vec(), bytes.clone());
    Ok(bytes)
}

// ---------------------------------------------------------------------------------------
// Custody roots: the simulator, and a real host directory.

trait Root {
    type Fs: KagemushaWalletFsV1;
    fn fs(&self) -> Res<Self::Fs>;
    fn platform(&self) -> Hardware;
}
impl Root for DeviceV1 {
    type Fs = KagemushaWalletSimFsV1;
    fn fs(&self) -> Res<Self::Fs> {
        Ok(self.fs.clone())
    }
    fn platform(&self) -> Hardware {
        Hardware(self.platform.clone())
    }
}
struct HostRoot {
    custody: PathBuf,
    platform: FakePlatformV1,
}
impl Root for HostRoot {
    type Fs = KagemushaWalletStdFsV1;
    fn fs(&self) -> Res<Self::Fs> {
        KagemushaWalletStdFsV1::open(self.custody.clone()).map_err(fail("open host custody"))
    }
    fn platform(&self) -> Hardware {
        Hardware(self.platform.clone())
    }
}

fn provider<R: Root>(root: &R, scheme: [u8; 32]) -> Res<Provider<R::Fs>> {
    NativeProviderV1::open(root.fs()?, root.platform(), scheme, test_options())
        .map_err(fail("provider open"))
}

// ---------------------------------------------------------------------------------------
// Spartan owner steps. Every step answers a `Result`, so crash schedules never panic here.

fn spartan_owner<R: Root>(root: &R, g: &Gen) -> Res<Enrolling<R::Fs>> {
    // Real hardware never generates one key twice. The simulator derives every key from a
    // single seed, so each Spartan owner draws from the next one: no Spartan key equals a
    // retained key or the key of another Spartan attempt.
    root.platform()
        .0
        .with(|state| state.next_key_seed = state.next_key_seed.wrapping_add(1));
    EnrollmentOwnerV1::new_spartan(
        provider(root, g.f.config.scheme.scheme_id())?,
        g.f.config.clone(),
        SpartanCredentialProfileV1::new(Arc::clone(&g.parameters)),
    )
    .map_err(|(_, error)| format!("new_spartan: {error:?}"))
}

/// E1–E4 of request `id`: retain the Client, admit the issuer permit, authorize with the
/// existing account and reach the durable generation-zero marker.
fn e1_e4<F: KagemushaWalletFsV1>(
    owner: &mut Enrolling<F>,
    f: &Fixture,
    id: &[u8; 32],
) -> Res<EnrollmentProgressV1> {
    let dispatch = PreKeyDispatchV1::decode(
        &owner
            .begin(
                id,
                &enc(&f.account),
                &f.account_public_key(),
                &enc(&f.asset),
            )
            .map_err(fail("begin"))?,
    )
    .map_err(fail("dispatch"))?;
    let message = owner
        .accept_permit(&permit(f, &dispatch).encode_canonical().unwrap())
        .map_err(fail("accept_permit"))?;
    owner
        .authorize(&f.account_public_key(), &sign(f, &message))
        .map_err(fail("authorize"))
}

/// E5 then E6: the account-authorized request, the issuer's Spartan result, and the
/// originals a wallet opens from. Returns the exact retained E6.
fn e5_e6<F: KagemushaWalletFsV1>(owner: &mut Enrolling<F>, g: &Gen) -> Res<Vec<u8>> {
    let request = match owner
        .prepare_request(&g.f.evidence)
        .map_err(fail("prepare_request"))?
    {
        RequestPreparationV1::AccountChallenge(message) => owner
            .retain_request(&g.f.account_public_key(), &sign(&g.f, &message))
            .map_err(fail("retain_request"))?,
        RequestPreparationV1::Retained(bytes) => bytes,
    };
    let offered = spartan_e6(g, &request)?;
    let retained = owner
        .accept_credential(&offered)
        .map_err(fail("accept_credential"))?;
    if retained != offered {
        return Err("another E6 is retained for this request".into());
    }
    let originals = owner.open_originals().map_err(fail("open_originals"))?;
    if originals[0].len() != SPARTAN_CREDENTIAL_BYTES_V1 {
        return Err("opened credential is not the Spartan original".into());
    }
    Ok(retained)
}

/// The whole enrollment of request `id`; returns the new slot and its exact E6.
fn enroll<R: Root>(root: &R, g: &Gen, id: &[u8; 32]) -> Res<(Slot, Vec<u8>)> {
    let mut owner = spartan_owner(root, g)?;
    let slot = match e1_e4(&mut owner, &g.f, id)? {
        EnrollmentProgressV1::Evidence { slot, .. } => KagemushaWalletSlotIdV1(slot),
        other => return Err(format!("enrollment stopped at {}", progress_name(&other))),
    };
    let e6 = e5_e6(&mut owner, g)?;
    Ok((slot, e6))
}

/// The issuer's signed statement that the E1 deadline of the permit retained by the resumed
/// `dispatch` has passed. It states deadline passage only; Native establishes the custody.
fn expiry_proof(f: &Fixture, dispatch: &PreKeyDispatchV1) -> Vec<u8> {
    let accepted = dispatch.previous_permit.as_ref().expect("resumed dispatch");
    let retained = KagemushaEnrollmentPermitV1::decode_canonical(
        accepted,
        &f.config.scheme,
        &f.config.enrollment_certificate,
    )
    .unwrap();
    let body = KagemushaEnrollmentExpiryProofBodyV1::new(
        dispatch.request_id,
        Sha256::digest(dispatch.encode().unwrap()).into(),
        Sha256::digest(accepted).into(),
        retained.body.attempt_id,
        retained.body.challenge.challenge_digest(),
        retained.body.expires_at_ms,
        retained.body.expires_at_ms + 1,
    );
    let signature: P256Signature = signing_key(79).sign(&body.signing_message().unwrap());
    enc(&KagemushaEnrollmentExpiryProofV1 {
        body,
        signature: KagemushaDeviceSignatureV1::from_der_normalizing_low_s(
            signature.to_der().as_bytes(),
        )
        .unwrap(),
    })
}

fn progress_name(progress: &EnrollmentProgressV1) -> &'static str {
    match progress {
        EnrollmentProgressV1::Evidence { .. } => "Evidence",
        EnrollmentProgressV1::Pending => "Pending",
        EnrollmentProgressV1::Abandoned => "Abandoned",
        EnrollmentProgressV1::BootstrapSelected => "BootstrapSelected",
    }
}

/// Cold open: a fresh exclusive provider of the Spartan scheme, the installed parameters,
/// account admission from the complete E6 and the account's signature over its challenge.
fn admit<R: Root>(root: &R, g: &Gen, e6: &[u8]) -> Res<(Runtime<R::Fs>, Slot)> {
    let mut runtime = FutureRuntime::from_installed(
        provider(root, g.f.config.scheme.scheme_id())?,
        Arc::clone(&g.parameters),
        g.f.config.scheme,
        (),
    );
    let challenge = runtime
        .begin_account_result(
            e6,
            &enc(&g.f.account),
            &g.f.account_public_key(),
            &enc(&g.f.asset),
            &g.f.config.enrollment_certificate,
        )
        .map_err(fail("begin_account_result"))?;
    let slot = runtime
        .authorize_account(&g.f.account_public_key(), &sign(&g.f, &challenge))
        .map_err(fail("authorize_account"))?;
    Ok((runtime, KagemushaWalletSlotIdV1(slot)))
}

/// The wallet-owned Bootstrap of an admitted enrolled slot: one real proof, selected and
/// released through the canonical provider transaction.
fn bootstrap<F: KagemushaWalletFsV1>(runtime: &mut Runtime<F>, slot: &Slot) -> Res<()> {
    let prepared = runtime
        .prepare(slot, b"KSO1\x01", &[])
        .map_err(fail("prepare Bootstrap"))?;
    match runtime
        .advance(slot, prepared)
        .map_err(fail("advance Bootstrap"))?
    {
        KagemushaWalletAdvanceOutcomeV1::Released { .. } => Ok(()),
        KagemushaWalletAdvanceOutcomeV1::NotPerformed(reason) => {
            Err(format!("Bootstrap not performed: {reason:?}"))
        }
        KagemushaWalletAdvanceOutcomeV1::Pending { .. } => Err("Bootstrap pending".into()),
        _ => Err("Bootstrap answered a historical outcome".into()),
    }
}

// ---------------------------------------------------------------------------------------
// Byte snapshots of a whole custody root.

/// Visible bytes and inode of every file under the simulated root.
fn sim_snapshot(d: &DeviceV1) -> BTreeMap<String, (Vec<u8>, u64)> {
    fn visit(
        d: &DeviceV1,
        dir: &KagemushaWalletCustodyDirV1,
        files: &mut BTreeMap<String, (Vec<u8>, u64)>,
    ) {
        for name in d.fs.visible_names(dir) {
            if let Some(bytes) = d.fs.visible_file(dir, &name) {
                let inode = d.fs.inode_of(dir, &name).unwrap();
                files.insert(format!("{}/{name}", dir.label()), (bytes, inode));
            } else {
                let child = dir.child(&KagemushaWalletEntryNameV1::new(&name).unwrap());
                assert!(d.fs.visible_dir(&child), "only files and directories");
                visit(d, &child, files);
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(d, &KagemushaWalletCustodyDirV1::root(), &mut files);
    files
}

/// Content, size and identity of one file on the host filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskFile {
    sha256: [u8; 32],
    len: u64,
    // Includes the full native volume/object identity, timestamps and custody metadata.
    native: FileSnapshot,
}
fn disk_snapshot(root: &Path) -> BTreeMap<String, DiskFile> {
    fn visit(dir: &PrivateDirectory, prefix: &str, files: &mut BTreeMap<String, DiskFile>) {
        use std::io::Read as _;

        for name in dir.entries(usize::MAX).unwrap() {
            let path = format!("{prefix}{}", name.to_str().unwrap());
            match dir.custody_entry_kind(&name).unwrap() {
                CustodyEntryKind::Directory => {
                    visit(&dir.open_child(&name).unwrap(), &format!("{path}/"), files);
                    continue;
                }
                CustodyEntryKind::File => {}
                CustodyEntryKind::Other => panic!("only files and directories: {path}"),
            }
            // A provider may still own the writable lock. A private reader shares that
            // handle on Windows. Hash precisely the observed length (zero for the lock)
            // and check both the original descriptor and its name after the read.
            let mut file = dir.open_read(&name).unwrap();
            let native = FileSnapshot::of(&file, true).unwrap();
            let len = native.local_parts().2;
            let mut hash = sha2::Sha256::new();
            let mut buffer = zeroize::Zeroizing::new([0_u8; 8192]);
            let mut remaining = usize::try_from(len).unwrap();
            while remaining != 0 {
                let n = remaining.min(buffer.len());
                file.read_exact(&mut buffer[..n]).unwrap();
                hash.update(&buffer[..n]);
                remaining -= n;
            }
            assert_eq!(FileSnapshot::of(&file, true).unwrap(), native);
            let named = dir.open_read(&name).unwrap();
            assert_eq!(FileSnapshot::of(&named, true).unwrap(), native);
            files.insert(
                path,
                DiskFile {
                    sha256: hash.finalize().into(),
                    len,
                    native,
                },
            );
        }
        dir.revalidate().unwrap();
    }
    let mut files = BTreeMap::new();
    visit(&PrivateDirectory::open(root).unwrap(), "", &mut files);
    files
}

/// Every path of `before` that is missing or different in `after`.
fn changed<V: PartialEq>(before: &BTreeMap<String, V>, after: &BTreeMap<String, V>) -> Vec<String> {
    before
        .iter()
        .filter(|(path, value)| after.get(*path) != Some(*value))
        .map(|(path, _)| path.clone())
        .collect()
}
/// Retained files whose bytes changed or that were rewritten on another inode. The root
/// sentinel is the shared root's own record, not a wallet's: every provider open of either
/// generation republishes its exact bytes on a fresh inode, so only its bytes are compared.
fn sim_changes(
    before: &BTreeMap<String, (Vec<u8>, u64)>,
    after: &BTreeMap<String, (Vec<u8>, u64)>,
) -> Vec<String> {
    before
        .iter()
        .filter(|(path, (bytes, inode))| match after.get(*path) {
            Some((now, now_inode)) => {
                now != bytes || (now_inode != inode && path.as_str() != "./root.norito")
            }
            None => true,
        })
        .map(|(path, _)| path.clone())
        .collect()
}
fn disk_changes(
    before: &BTreeMap<String, DiskFile>,
    after: &BTreeMap<String, DiskFile>,
) -> Vec<String> {
    before
        .iter()
        .filter(|(path, file)| match after.get(*path) {
            Some(now) => {
                (now.sha256, now.len) != (file.sha256, file.len)
                    || (now != *file && path.as_str() != "root.norito")
            }
            None => true,
        })
        .map(|(path, _)| path.clone())
        .collect()
}
fn bytes_only(snapshot: &BTreeMap<String, (Vec<u8>, u64)>) -> BTreeMap<String, Vec<u8>> {
    snapshot
        .iter()
        .map(|(path, (bytes, _))| (path.clone(), bytes.clone()))
        .collect()
}
fn content_only(snapshot: &BTreeMap<String, DiskFile>) -> BTreeMap<String, ([u8; 32], u64)> {
    snapshot
        .iter()
        .map(|(path, file)| (path.clone(), (file.sha256, file.len)))
        .collect()
}

// ---------------------------------------------------------------------------------------
// What the retained generation's own owner reads from its wallet.

/// Answers of the retained generation's provider, enrollment owner and opening selector for
/// its own slot. Compared before and after everything the Spartan owner does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ClassicView {
    slots: Vec<Slot>,
    status: String,
    marker_file_digest: [u8; 32],
    payment_key: KagemushaDevicePublicKeyV1,
    credential: Option<Vec<u8>>,
    request: Option<Vec<u8>>,
    e6: Option<Vec<u8>>,
    head_capsule_sha256: Option<[u8; 32]>,
    head_lookup: String,
    selected_source: String,
}
fn classic_view<R: Root>(root: &R, scheme: [u8; 32], slot: &Slot) -> Res<ClassicView> {
    let mut provider = provider(root, scheme)?;
    let slots = provider.slots().map_err(fail("classic slots"))?;
    let status = provider.status(slot).map_err(fail("classic status"))?;
    let name = match &status {
        KagemushaWalletSlotStatusV1::Empty => "Empty",
        KagemushaWalletSlotStatusV1::IntentOnly => "IntentOnly",
        KagemushaWalletSlotStatusV1::Enrollment(_) => "Enrollment",
        KagemushaWalletSlotStatusV1::Pending(_) => "Pending",
        KagemushaWalletSlotStatusV1::Released(_) => "Released",
        KagemushaWalletSlotStatusV1::SlotAbandoned => "SlotAbandoned",
        KagemushaWalletSlotStatusV1::Terminal(_) => "Terminal",
    };
    let record = status
        .marker()
        .ok_or_else(|| format!("classic slot has no marker: {name}"))?
        .clone();
    let credential = provider
        .credential(slot, 0)
        .map_err(fail("classic credential"))?;
    let request = provider
        .enrollment_record(slot)
        .map_err(fail("classic request"))?
        .map(|record| record.request);
    let e6 = match &request {
        Some(request) => {
            let key = kagemusha_wallet_enrollment_result_key_v1(request);
            provider
                .with_archive(slot, |archive| archive.read_record(&key, RESULT_MAX_BYTES))
                .map_err(fail("classic E6"))?
                .map(|bytes| bytes.as_slice().to_vec())
        }
        None => None,
    };
    let capsule = provider
        .current_capsule(slot)
        .map_err(fail("classic head capsule"))?;
    let (head_capsule_sha256, head_lookup) = match &capsule {
        Some(capsule) => {
            let bytes = capsule.encode_frame().map_err(fail("capsule frame"))?;
            let lookup = match provider
                .lookup(slot, &capsule.operation_id())
                .map_err(fail("classic lookup"))?
            {
                KagemushaWalletLookupV1::Retained(_) => "Retained",
                KagemushaWalletLookupV1::SelectedUnsigned { .. } => "SelectedUnsigned",
                KagemushaWalletLookupV1::Archived(_) => "Archived",
                KagemushaWalletLookupV1::DeliveryDataLoss => "DeliveryDataLoss",
                KagemushaWalletLookupV1::Unknown => "Unknown",
            };
            (Some(sha2::Sha256::digest(&bytes).into()), lookup.to_owned())
        }
        None => (None, "no head".to_owned()),
    };
    // The opening selector of the retained generation, after its credential authentication.
    let selected_source = match credential.as_deref().map(|bytes| {
        (
            bytes,
            KagemushaWalletCredentialV1::decode_canonical(bytes, &scheme),
        )
    }) {
        Some((bytes, Ok(decoded))) => {
            match select_enrolled_source(&mut provider, &decoded, bytes, None) {
                Ok(pinned) => {
                    let again =
                        select_enrolled_source(&mut provider, &decoded, bytes, Some(pinned));
                    format!(
                        "{}:{} pinned {}",
                        hex8(&pinned.0.0),
                        hex8(&pinned.1),
                        again.is_ok()
                    )
                }
                Err(error) => format!("refused: {error:?}"),
            }
        }
        Some((_, Err(error))) => format!("credential: {error:?}"),
        None => "no credential".to_owned(),
    };
    Ok(ClassicView {
        slots,
        status: name.to_owned(),
        marker_file_digest: *record.marker_file_digest(),
        payment_key: *record.payment_key(),
        credential,
        request,
        e6,
        head_capsule_sha256,
        head_lookup,
        selected_source,
    })
}

/// The retained generation's enrollment owner reopening its completed enrollment: the
/// resumed dispatch, the exact E6 winner and the four originals its wallet opens from.
fn classic_owner_view<R: Root>(
    root: &R,
    config: &EnrollmentConfigV1,
    account: &AccountId,
    account_public_key: &iroha_crypto::PublicKey,
    asset: &KagemushaWalletAssetScopeV1,
) -> Res<(bool, Option<Vec<u8>>, [Vec<u8>; 4])> {
    let account_public_key: [u8; 32] = account_public_key
        .to_bytes()
        .1
        .try_into()
        .map_err(|_| "classic account key".to_owned())?;
    let mut owner =
        EnrollmentOwnerV1::new(provider(root, config.scheme.scheme_id())?, config.clone())
            .map_err(|(_, error)| format!("classic owner: {error:?}"))?;
    let dispatch = PreKeyDispatchV1::decode(
        &owner
            .begin(&OLD_ID, &enc(account), &account_public_key, &enc(asset))
            .map_err(fail("classic begin"))?,
    )
    .map_err(fail("classic dispatch"))?;
    let result = owner
        .retained_result()
        .map_err(fail("classic retained E6"))?;
    let originals = owner.open_originals().map_err(fail("classic originals"))?;
    Ok((dispatch.previous_permit.is_some(), result, originals))
}

// ---------------------------------------------------------------------------------------
// Retained custody of the model-credential generation, built by its real owner.

/// The (anchor policy, key generation policy) pair of each platform family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// No keychain anchor; a loaded attempt never regains a generation grant.
    Android,
    /// Keychain anchor and key enumeration; definitive key absence.
    Apple,
}
impl Family {
    fn device(self, seed: u8) -> DeviceV1 {
        let (anchor, generation) = match self {
            Self::Android => (
                KagemushaWalletAnchorPolicyV1::NotRequired,
                KagemushaWalletKeyGenerationPolicyV1::FreshEnrollmentOnly,
            ),
            Self::Apple => (
                KagemushaWalletAnchorPolicyV1::Keychain,
                KagemushaWalletKeyGenerationPolicyV1::DefinitiveAbsence,
            ),
        };
        let d = DeviceV1::new(anchor, seed);
        d.platform.with(|state| {
            state.generation_policy = generation;
            // The simulator's signing guard decodes markers under its own fixed test scheme.
            state.guard = None;
        });
        d
    }
}

/// States an earlier generation can leave in the shared root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Residue {
    /// Completed E6 and a funded journal: Bootstrap and two later released heads.
    Funded,
    /// Completed E6, never bootstrapped.
    Enrolled,
    /// E4 reached (durable generation-zero marker), no E5.
    MarkerOnly,
    /// E4 reached, then abandoned by its holder: terminal marker and signed Abandonment.
    MarkerAbandoned,
    /// Slot selected, E2 never started (no slot directory).
    SlotSelected,
    /// Slot selected, E2 never started, then abandoned by its holder (no intent).
    SlotAbandoned,
    /// Intent durable, key never generated.
    IntentOnly,
    /// Intent durable, key never generated, then abandoned by its holder.
    IntentAbandoned,
    /// Intent selected by the phase and the slot directories created; the intent not written.
    IntentUnwritten,
    /// Issuer permit accepted, no slot selected.
    AcceptedOnly,
    /// Client retained, then cancelled by its holder before any permit.
    Cancelled,
    /// A surviving payment key with no application file at all (reinstalled application).
    KeyOnlyOrphan,
}

struct Old {
    f: Fixture,
    d: DeviceV1,
    /// The slot its attempt selected, when one exists on disk or in the key store.
    slot: Option<Slot>,
}

fn begin_old(f: &Fixture, owner: &mut Owner) -> [u8; 32] {
    let dispatch = PreKeyDispatchV1::decode(
        &owner
            .begin(
                &OLD_ID,
                &enc(&f.account),
                &f.account_public_key(),
                &enc(&f.asset),
            )
            .unwrap(),
    )
    .unwrap();
    owner
        .accept_permit(&permit(f, &dispatch).encode_canonical().unwrap())
        .unwrap()
}

fn old_phase(f: &Fixture, d: &DeviceV1) -> Option<KagemushaWalletEnrollmentPhaseStateV1> {
    let mut reopened = owner(f, d);
    let state = reopened.test_provider().enrollment_phase(&OLD_ID).unwrap();
    drop(reopened);
    d.fs.restart();
    state
}

/// Reopen the old attempt as a new process and let its holder abandon it.
fn abandon_old(f: &Fixture, d: &DeviceV1) -> EnrollmentAbandonmentV1 {
    d.fs.restart();
    let mut reopened = owner(f, d);
    reopened
        .begin(
            &OLD_ID,
            &enc(&f.account),
            &f.account_public_key(),
            &enc(&f.asset),
        )
        .unwrap();
    let abandoned = reopened.abandon().unwrap();
    drop(reopened);
    abandoned
}

fn build_old(residue: Residue, family: Family, seed: u8) -> Old {
    let f = fixture();
    let d = family.device(seed);
    let mut slot = None;
    match residue {
        Residue::Funded | Residue::Enrolled | Residue::MarkerOnly | Residue::MarkerAbandoned => {
            let mut current = enrolled(&f, &d);
            let selected = current.test_provider().slots().unwrap()[0];
            slot = Some(selected);
            if matches!(residue, Residue::Funded | Residue::Enrolled) {
                let requested = request(&f, &mut current);
                let issued = issuer_result(&f, &RequestV1::decode(&requested).unwrap())
                    .encode()
                    .unwrap();
                assert_eq!(current.accept_credential(&issued).unwrap(), issued);
            }
            if residue == Residue::Funded {
                // The journal of a used wallet: structurally valid released heads through the
                // canonical provider transaction. Their proofs are stand-ins; the layout,
                // markers, capsule and completion copies are the provider's own.
                let mut journal = current
                    .into_provider()
                    .into_frame_types::<KagemushaWalletRecoveryCapsuleV1, KagemushaWalletCompletionRecordV1>();
                let mut marker = journal.status(&selected).unwrap().marker().unwrap().clone();
                let wallet = WalletFixtureV1 {
                    signing: signing_key(seed),
                    payment_key: *marker.payment_key(),
                    enrollment: *marker.marker(),
                    slot: selected,
                };
                let mut capsule = bootstrap_capsule(&wallet);
                for _ in 0..3 {
                    released(
                        journal
                            .advance(&selected, &TestOwnerV1, &advance_request(&marker, &capsule))
                            .unwrap(),
                    );
                    marker = journal.status(&selected).unwrap().marker().unwrap().clone();
                    capsule = next_capsule(&wallet, &capsule);
                }
            } else if residue == Residue::MarkerAbandoned {
                assert!(matches!(
                    current.abandon().unwrap(),
                    EnrollmentAbandonmentV1::Abandonment(_)
                ));
            }
        }
        Residue::SlotSelected | Residue::SlotAbandoned => {
            let mut current = owner(&f, &d);
            let message = begin_old(&f, &mut current);
            // The clock cut of the pre-key fixture: Slot and PreIntent are durable, E2 and
            // every key effect have not started.
            d.platform.with(|state| {
                state.monotonic_script = [Ok(1000), Err(KagemushaWalletUnavailableV1::Busy)].into();
            });
            assert!(
                current
                    .authorize(&f.account_public_key(), &sign(&f, &message))
                    .is_err()
            );
            d.platform.with(|state| state.monotonic_script.clear());
            drop(current);
            let state = old_phase(&f, &d).expect("selected phase");
            assert!(matches!(
                state.phase,
                KagemushaWalletEnrollmentPhaseV1::PreIntent
            ));
            if residue == Residue::SlotAbandoned {
                assert_eq!(abandon_old(&f, &d), EnrollmentAbandonmentV1::LocalAbandoned);
                slot = Some(KagemushaWalletSlotIdV1(state.binding.slot));
            }
        }
        Residue::IntentOnly | Residue::IntentAbandoned | Residue::IntentUnwritten => {
            let mut current = owner(&f, &d);
            let message = begin_old(&f, &mut current);
            // The key store gives no answer and creates no key: the intent stays alone.
            d.platform
                .with(|state| state.generate_unavailable = Some(false));
            assert!(
                current
                    .authorize(&f.account_public_key(), &sign(&f, &message))
                    .is_err()
            );
            d.platform.with(|state| state.generate_unavailable = None);
            drop(current);
            let state = old_phase(&f, &d).expect("selected phase");
            assert!(matches!(
                state.phase,
                KagemushaWalletEnrollmentPhaseV1::IntentSelected { .. }
            ));
            let selected = KagemushaWalletSlotIdV1(state.binding.slot);
            slot = Some(selected);
            let directory = kagemusha_wallet_slot_dir_v1(&selected);
            assert!(d.fs.visible_file(&directory, "intent.norito").is_some());
            assert_eq!(d.platform.key_of(&selected), None);
            if residue == Residue::IntentAbandoned {
                assert_eq!(abandon_old(&f, &d), EnrollmentAbandonmentV1::LocalAbandoned);
            } else if residue == Residue::IntentUnwritten {
                // Power lost after the slot directories were created and before the intent
                // (and its fresh-generation attempt record) reached the disk.
                for name in d.fs.visible_names(&directory) {
                    if d.fs.visible_file(&directory, &name).is_some() {
                        d.fs.unlink(&directory, &name).unwrap();
                    }
                }
                d.fs.sync_dir(&directory).unwrap();
                assert!(d.fs.visible_file(&directory, "intent.norito").is_none());
            }
        }
        Residue::AcceptedOnly => {
            let mut current = owner(&f, &d);
            begin_old(&f, &mut current);
        }
        Residue::Cancelled => {
            let mut current = owner(&f, &d);
            current
                .begin(
                    &OLD_ID,
                    &enc(&f.account),
                    &f.account_public_key(),
                    &enc(&f.asset),
                )
                .unwrap();
            assert_eq!(
                current.abandon().unwrap(),
                EnrollmentAbandonmentV1::LocalAbandoned
            );
        }
        Residue::KeyOnlyOrphan => {
            // The application's files are gone; the key store still holds the old key and
            // its anchor, as after removing and installing the application again on iOS.
            let mut current = enrolled(&f, &d);
            let selected = current.test_provider().slots().unwrap()[0];
            drop(current);
            let fresh = KagemushaWalletSimFsV1::new();
            let platform = d.platform.fork(None);
            assert!(platform.key_of(&selected).is_some());
            return Old {
                f,
                d: DeviceV1 {
                    fs: fresh,
                    platform,
                },
                slot: Some(selected),
            };
        }
    }
    // Everything the retained generation wrote is durable before the new generation starts.
    d.power_loss(KagemushaWalletSimPowerLossV1::DropUnsynced, BOOT_B);
    Old { f, d, slot }
}

/// Enroll, admit and cold-open a Spartan wallet in `root`; returns its slot and E6.
fn spartan_wallet<R: Root>(root: &R, g: &Gen, id: &[u8; 32]) -> Res<(Slot, Vec<u8>)> {
    let (slot, e6) = enroll(root, g, id)?;
    let (runtime, admitted) = admit(root, g, &e6)?;
    if admitted != slot {
        return Err("admitted another slot".into());
    }
    drop(runtime);
    // A second process: nothing but the durable root and the same E6.
    let (_, reopened) = admit(root, g, &e6)?;
    if reopened != slot {
        return Err("reopened another slot".into());
    }
    Ok((slot, e6))
}

// ---------------------------------------------------------------------------------------
// Tests.

/// (a)(b)(c) on simulated storage, both platform families: a Spartan wallet enrolls, is
/// admitted and reopens beside a funded wallet of the retained generation; no retained file
/// changes or is rewritten; the retained generation's own owner reads exactly what it read
/// before.
#[test]
#[ignore = "requires the authenticated Spartan program bundle"]
fn spartan_wallet_enrolls_and_opens_beside_a_funded_retained_wallet() {
    for family in [Family::Android, Family::Apple] {
        let old = build_old(Residue::Funded, family, 0x31);
        let old_slot = old.slot.unwrap();
        let old_scheme = old.f.config.scheme.scheme_id();
        let view = classic_view(&old.d, old_scheme, &old_slot).unwrap();
        assert_eq!(view.status, "Released", "{family:?}");
        assert_eq!(view.head_lookup, "Retained");
        let owner_view = classic_owner_view(
            &old.d,
            &old.f.config,
            &old.f.account,
            old.f.account_key.public_key(),
            &old.f.asset,
        )
        .unwrap();
        assert!(owner_view.0 && owner_view.1.is_some());
        old.d.fs.restart();
        // Baseline after the retained owner's own adoption of its records.
        let before = sim_snapshot(&old.d);
        eprintln!(
            "coexist fixture files {family:?}: {}",
            before
                .iter()
                .map(|(path, (bytes, _))| format!("{path} ({} B)", bytes.len()))
                .collect::<Vec<_>>()
                .join("; ")
        );
        let old_key = old.d.platform.key_of(&old_slot).unwrap();
        let (signs, deletes) = old.d.platform.with(|s| (s.sign_calls, s.delete_calls));

        let g = spartan_gen(None, 0x61);
        assert_ne!(old_scheme, g.f.config.scheme.scheme_id());
        let (slot, e6) = spartan_wallet(&old.d, &g, &NEW_ID)
            .unwrap_or_else(|error| panic!("{family:?}: {error}"));
        assert_ne!(slot, old_slot);
        assert_ne!(
            old.d.platform.key_of(&slot),
            Some(old_key),
            "{family:?}: distinct keys"
        );
        let after = sim_snapshot(&old.d);
        assert_eq!(
            sim_changes(&before, &after),
            Vec::<String>::new(),
            "{family:?}: retained files changed or were rewritten"
        );
        let added: Vec<_> = after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .collect();
        assert!(
            added
                .iter()
                .all(|path| path.contains(&hex::encode(slot.0))
                    || path.contains(&hex::encode(NEW_ID))),
            "{family:?}: new files outside the new attempt and slot: {added:?}"
        );
        assert_eq!(old.d.platform.key_of(&old_slot), Some(old_key));
        old.d.platform.with(|s| {
            assert_eq!(s.sign_calls, signs, "{family:?}: a payment key signed");
            assert_eq!(s.delete_calls, deletes);
            assert_eq!(s.generate_calls, 2);
        });

        // (c) The retained generation's own owner afterwards.
        old.d.fs.restart();
        let mut expected = view.clone();
        expected.slots = {
            let mut slots = vec![old_slot, slot];
            slots.sort_unstable();
            slots
        };
        assert_eq!(
            classic_view(&old.d, old_scheme, &old_slot).unwrap(),
            expected,
            "{family:?}"
        );
        assert_eq!(
            classic_owner_view(
                &old.d,
                &old.f.config,
                &old.f.account,
                old.f.account_key.public_key(),
                &old.f.asset,
            )
            .unwrap(),
            owner_view,
            "{family:?}"
        );
        // The retained provider never admits the Spartan slot as its own.
        let mut retained = provider(&old.d, old_scheme).unwrap();
        assert!(retained.status(&slot).is_err());
        assert!(retained.read_intent(&slot).is_err());
        drop(retained);
        old.d.fs.restart();
        // And the Spartan wallet still opens after the retained owner ran.
        let (_, reopened) = admit(&old.d, &g, &e6).unwrap();
        assert_eq!(reopened, slot);
        assert_eq!(
            changed(&bytes_only(&before), &bytes_only(&sim_snapshot(&old.d))),
            Vec::<String>::new(),
            "{family:?}"
        );
    }
}

/// Every state an earlier generation can leave behind, each beside a complete Spartan
/// enrollment, admission and cold open. The whole matrix runs before any verdict.
#[test]
#[ignore = "requires the authenticated Spartan program bundle"]
fn spartan_wallet_enrolls_beside_every_residue_of_the_retained_generation() {
    let residues = [
        Residue::Funded,
        Residue::Enrolled,
        Residue::MarkerOnly,
        Residue::MarkerAbandoned,
        Residue::SlotSelected,
        Residue::SlotAbandoned,
        Residue::IntentOnly,
        Residue::IntentAbandoned,
        Residue::IntentUnwritten,
        Residue::AcceptedOnly,
        Residue::Cancelled,
        Residue::KeyOnlyOrphan,
    ];
    let mut refused = Vec::new();
    let mut touched = Vec::new();
    for family in [Family::Android, Family::Apple] {
        for (index, residue) in residues.into_iter().enumerate() {
            if residue == Residue::KeyOnlyOrphan && family == Family::Android {
                // An Android key dies with the application; its slots are files only.
                continue;
            }
            let old = build_old(residue, family, 0x40 + u8::try_from(index).unwrap());
            let before = sim_snapshot(&old.d);
            let keys = old.d.platform.with(|s| s.keys.len());
            let g = spartan_gen(None, 0x62);
            let outcome = spartan_wallet(&old.d, &g, &NEW_ID);
            let after = sim_snapshot(&old.d);
            let different = changed(&bytes_only(&before), &bytes_only(&after));
            let rewritten = sim_changes(&before, &after);
            eprintln!(
                "coexist residue {family:?}/{residue:?}: {} | changed {} | rewritten {}",
                match &outcome {
                    Ok(_) => "ok".to_owned(),
                    Err(error) => format!("REFUSED {error}"),
                },
                different.len(),
                rewritten.len()
            );
            if let Err(error) = outcome {
                refused.push(format!("{family:?}/{residue:?}: {error}"));
            }
            if !rewritten.is_empty() {
                touched.push(format!("{family:?}/{residue:?}: {rewritten:?}"));
            }
            assert!(
                different.is_empty(),
                "{family:?}/{residue:?}: {different:?}"
            );
            if let Some(slot) = old.slot {
                // No retained key is removed or replaced, whatever was answered.
                assert_eq!(
                    old.d.platform.key_of(&slot).is_some(),
                    !matches!(
                        residue,
                        Residue::SlotAbandoned
                            | Residue::IntentOnly
                            | Residue::IntentAbandoned
                            | Residue::IntentUnwritten
                    ),
                    "{family:?}/{residue:?}"
                );
            }
            assert!(old.d.platform.with(|s| s.keys.len()) >= keys);
            old.d.platform.with(|s| assert_eq!(s.delete_calls, 0));
        }
    }
    assert!(
        refused.is_empty() && touched.is_empty(),
        "refused:\n{}\nrewritten retained files:\n{}",
        refused.join("\n"),
        touched.join("\n")
    );
}

/// Damaged retained custody that holds no intent is never an ignored inventory entry: each
/// change below keeps the Spartan enrollment refused, generates no key and changes no byte.
#[test]
#[ignore = "requires the authenticated Spartan program bundle"]
fn damaged_retained_custody_without_intent_still_refuses_spartan_enrollment() {
    use crate::kagemusha_wallet_advance_v1::{
        enrollment_phase::{test_decode_phase_record, test_phase_record},
        layout::{kagemusha_wallet_marker_name_v1, kagemusha_wallet_markers_dir_v1},
        prekey_custody::PreKeySlotSelectionV1,
    };
    let prekey = |role: &str| format!("prekey-{}-{role}.norito", hex::encode(OLD_ID));
    let root = KagemushaWalletCustodyDirV1::root();
    let cases = [
        "abandoned record corrupt",
        "journal record beside the abandoned record",
        "marker without intent",
        "generation attempt without intent",
        "accepted permit with an invalid issuer signature",
        "phase advanced to a committed marker",
        "abandoned record under a selected intent",
        "marker phase with its intent lost",
    ];
    let mut answers = Vec::new();
    for (index, case) in cases.into_iter().enumerate() {
        let residue = match index {
            0..=5 => Residue::SlotAbandoned,
            6 => Residue::IntentUnwritten,
            _ => Residue::MarkerOnly,
        };
        let old = build_old(
            residue,
            Family::Android,
            0x50 + u8::try_from(index).unwrap(),
        );
        let slot = old.slot.unwrap();
        let directory = kagemusha_wallet_slot_dir_v1(&slot);
        match index {
            0 => old
                .d
                .fs
                .place_unsynced(&directory, "abandoned.norito", b"corrupt record"),
            1 => old
                .d
                .fs
                .place_unsynced(&directory, "enrollment.norito", b"stray request"),
            2 => old.d.fs.place_unsynced(
                &kagemusha_wallet_markers_dir_v1(&slot),
                kagemusha_wallet_marker_name_v1(0).as_str(),
                b"stray marker",
            ),
            3 => old
                .d
                .fs
                .place_unsynced(&directory, "key-generation.norito", b"stray"),
            4 => {
                // Coherently rebind the phase and Slot selection to a permit whose issuer
                // signature is invalid: self-consistency never replaces authentication.
                let mut accepted = old.d.fs.visible_file(&root, &prekey("accepted")).unwrap();
                *accepted.last_mut().unwrap() ^= 1;
                let digest = kagemusha_wallet_prekey_permit_digest_v1(&accepted);
                let mut phase = test_decode_phase_record(
                    &old.d.fs.visible_file(&root, &prekey("phase")).unwrap(),
                );
                phase.binding.permit_digest = digest;
                let mut selected: PreKeySlotSelectionV1 = norito::decode_canonical(
                    &old.d.fs.visible_file(&root, &prekey("slot")).unwrap(),
                )
                .unwrap();
                selected.permit_digest = digest;
                old.d
                    .fs
                    .place_unsynced(&root, &prekey("accepted"), &accepted);
                old.d
                    .fs
                    .place_unsynced(&root, &prekey("phase"), &test_phase_record(&phase));
                old.d
                    .fs
                    .place_unsynced(&root, &prekey("slot"), &enc(&selected));
            }
            5 => {
                let mut phase = test_decode_phase_record(
                    &old.d.fs.visible_file(&root, &prekey("phase")).unwrap(),
                );
                phase.phase = KagemushaWalletEnrollmentPhaseV1::MarkerCommitted {
                    intent_digest: [1; 32],
                    marker_digest: [2; 32],
                    payment_key: public_key(&signing_key(0x5e)),
                    marker_file_digest: [3; 32],
                };
                old.d
                    .fs
                    .place_unsynced(&root, &prekey("phase"), &test_phase_record(&phase));
            }
            6 => {
                // A holder-abandoned record of another slot of the same scheme.
                let donor = build_old(Residue::SlotAbandoned, Family::Android, 0x7a);
                let record = donor
                    .d
                    .fs
                    .visible_file(
                        &kagemusha_wallet_slot_dir_v1(&donor.slot.unwrap()),
                        "abandoned.norito",
                    )
                    .unwrap();
                old.d
                    .fs
                    .place_unsynced(&directory, "abandoned.norito", &record);
            }
            _ => {
                old.d.fs.unlink(&directory, "intent.norito").unwrap();
            }
        }
        let before = bytes_only(&sim_snapshot(&old.d));
        let generated = old.d.platform.with(|s| s.generate_calls);
        let g = spartan_gen(None, 0x6c);
        let outcome = enroll(&old.d, &g, &NEW_ID);
        old.d.fs.restart();
        let different = changed(&before, &bytes_only(&sim_snapshot(&old.d)));
        answers.push(format!(
            "{case}: {}",
            match &outcome {
                Ok(_) => "ENROLLED".to_owned(),
                Err(error) => error.clone(),
            }
        ));
        eprintln!("coexist damaged | {}", answers.last().unwrap());
        assert!(different.is_empty(), "{case}: {different:?}");
        old.d.platform.with(|s| {
            assert_eq!(
                s.generate_calls, generated,
                "{case}: no key for a refused enrollment"
            );
            assert_eq!(s.delete_calls, 0, "{case}");
        });
    }
    assert!(
        answers.iter().all(|answer| !answer.ends_with("ENROLLED")),
        "{answers:#?}"
    );
}

/// (d) Abandonment, start again and deliberate deletion by the Spartan owner never reach the
/// retained slot, its key or its records.
#[test]
#[ignore = "requires the authenticated Spartan program bundle"]
fn spartan_abandonment_restart_and_deletion_never_reach_the_retained_wallet() {
    // A funded journal (stand-in proofs: its opening selector answers a fixed refusal) and a
    // completed, never bootstrapped enrollment, which its opening selector admits.
    for (family, residue) in [
        (Family::Android, Residue::Funded),
        (Family::Apple, Residue::Enrolled),
        (Family::Android, Residue::Enrolled),
        (Family::Apple, Residue::Funded),
    ] {
        let old = build_old(residue, family, 0x33);
        let family = (family, residue);
        let old_slot = old.slot.unwrap();
        let old_scheme = old.f.config.scheme.scheme_id();
        let view = classic_view(&old.d, old_scheme, &old_slot).unwrap();
        if residue == Residue::Enrolled {
            assert!(
                view.selected_source.contains("pinned true"),
                "{}",
                view.selected_source
            );
        }
        old.d.fs.restart();
        let before = sim_snapshot(&old.d);
        let old_key = old.d.platform.key_of(&old_slot).unwrap();
        let unchanged = |step: &str| {
            assert_eq!(
                sim_changes(&before, &sim_snapshot(&old.d)),
                Vec::<String>::new(),
                "{family:?} after {step}"
            );
            assert_eq!(old.d.platform.key_of(&old_slot), Some(old_key), "{step}");
        };

        // 1. A Client cancelled before any permit.
        let first = spartan_gen(None, 0x63);
        let mut owner = spartan_owner(&old.d, &first).unwrap();
        owner
            .begin(
                &[0x70; 32],
                &enc(&first.f.account),
                &first.f.account_public_key(),
                &enc(&first.f.asset),
            )
            .unwrap();
        assert_eq!(
            owner.abandon().unwrap(),
            EnrollmentAbandonmentV1::LocalAbandoned
        );
        drop(owner);
        old.d.fs.restart();
        unchanged("cancelled Client");

        // 2. A slot selected and abandoned before E2 (no marker).
        let mut owner = spartan_owner(&old.d, &first).unwrap();
        let dispatch = PreKeyDispatchV1::decode(
            &owner
                .begin(
                    &[0x71; 32],
                    &enc(&first.f.account),
                    &first.f.account_public_key(),
                    &enc(&first.f.asset),
                )
                .unwrap(),
        )
        .unwrap();
        let message = owner
            .accept_permit(&permit(&first.f, &dispatch).encode_canonical().unwrap())
            .unwrap();
        old.d.platform.with(|state| {
            state.monotonic_script = [Ok(1000), Err(KagemushaWalletUnavailableV1::Busy)].into();
        });
        assert!(
            owner
                .authorize(&first.f.account_public_key(), &sign(&first.f, &message))
                .is_err()
        );
        old.d.platform.with(|state| state.monotonic_script.clear());
        assert_eq!(
            owner.abandon().unwrap(),
            EnrollmentAbandonmentV1::LocalAbandoned
        );
        drop(owner);
        old.d.fs.restart();
        unchanged("abandoned selected slot");

        // 3. An enrolled marker abandoned in the signed marker form, and its ledger frame.
        let second = spartan_gen(None, 0x64);
        let mut owner = spartan_owner(&old.d, &second).unwrap();
        let EnrollmentProgressV1::Evidence {
            slot: abandoned, ..
        } = e1_e4(&mut owner, &second.f, &[0x72; 32]).unwrap()
        else {
            panic!("{family:?}: second attempt reaches its marker")
        };
        let abandoned = KagemushaWalletSlotIdV1(abandoned);
        assert!(owner.abandonment_ledger_instruction().unwrap().is_some());
        assert!(matches!(
            owner.progress().unwrap(),
            EnrollmentProgressV1::Abandoned
        ));
        drop(owner);
        old.d.fs.restart();
        unchanged("abandoned enrolled marker");

        // 4. Start again: a new issuer challenge completes, is admitted and reopens.
        let third = spartan_gen(None, 0x65);
        let (slot, e6) = spartan_wallet(&old.d, &third, &NEXT_ID)
            .unwrap_or_else(|error| panic!("{family:?} start again: {error}"));
        assert!(slot != old_slot && slot != abandoned);
        old.d.fs.restart();
        unchanged("start again");

        // 5. The Spartan provider refuses every terminal action aimed at the retained slot.
        let mut spartan = provider(&old.d, third.f.config.scheme.scheme_id()).unwrap();
        let aimed = KagemushaWalletDestructiveConfirmationV1 {
            slot: old_slot,
            marker_file_digest: view.marker_file_digest,
        };
        let refusals = [
            format!("{:?}", spartan.delete_custody(&old_slot, &aimed).map(drop)),
            format!("{:?}", spartan.abandon_enrollment(&old_slot).map(drop)),
            format!(
                "{:?}",
                spartan.abandon_unmarked_enrollment(&old_slot, &OLD_ID)
            ),
            format!("{:?}", spartan.status(&old_slot).map(drop)),
        ];
        eprintln!("coexist {family:?}: terminal actions aimed at the retained slot: {refusals:?}");
        assert!(refusals.iter().all(|answer| answer.starts_with("Err(")));
        // 6. Deliberate deletion of the Spartan wallet's own custody.
        let status = spartan.status(&slot).unwrap();
        let confirmation = KagemushaWalletDestructiveConfirmationV1::for_status(slot, &status);
        match confirmation {
            Some(confirmation) => {
                assert!(matches!(
                    spartan.delete_custody(&slot, &confirmation).unwrap(),
                    KagemushaWalletSlotStatusV1::Terminal(_)
                ));
            }
            // An enrolled, never bootstrapped slot is abandoned, not deleted.
            None => {
                spartan.abandon_enrollment(&slot).unwrap();
            }
        }
        drop(spartan);
        old.d.fs.restart();
        unchanged("deletion of the Spartan custody");
        let _ = e6;

        // The retained wallet is exactly as its own owner left it.
        let mut expected = view.clone();
        expected.slots = classic_view(&old.d, old_scheme, &old_slot).unwrap().slots;
        assert!(expected.slots.contains(&old_slot));
        old.d.fs.restart();
        assert_eq!(
            classic_view(&old.d, old_scheme, &old_slot).unwrap(),
            expected,
            "{family:?}: the retained owner after the Spartan owner's abandonments"
        );
    }
}

/// (e) Originals of the retained generation offered to the Spartan owner are refused with a
/// typed reason and change nothing.
#[test]
#[ignore = "requires the authenticated Spartan program bundle"]
fn retained_generation_originals_offered_to_spartan_are_refused_and_change_nothing() {
    let old = build_old(Residue::Funded, Family::Android, 0x35);
    let old_slot = old.slot.unwrap();
    let old_scheme = old.f.config.scheme.scheme_id();
    let view = classic_view(&old.d, old_scheme, &old_slot).unwrap();
    let old_e6 = view.e6.clone().expect("retained E6");
    let old_credential = view.credential.clone().expect("retained credential");
    old.d.fs.restart();
    let before = sim_snapshot(&old.d);
    let g = spartan_gen(None, 0x66);
    let account = enc(&g.f.account);
    let asset = enc(&g.f.asset);
    let issuer = g.f.config.enrollment_certificate;
    let mut answers = Vec::new();

    // No Spartan wallet exists yet: the old E6 is the only enrollment the application holds.
    let mut runtime: Runtime<_> = FutureRuntime::from_installed(
        provider(&old.d, g.f.config.scheme.scheme_id()).unwrap(),
        Arc::clone(&g.parameters),
        g.f.config.scheme,
        (),
    );
    answers.push((
        "E6 to account admission, no Spartan wallet",
        format!(
            "{:?}",
            runtime.begin_account_result(
                &old_e6,
                &account,
                &g.f.account_public_key(),
                &asset,
                &issuer
            )
        ),
    ));
    answers.push((
        "E6 under the retained issuer certificate",
        format!(
            "{:?}",
            runtime.begin_account_result(
                &old_e6,
                &account,
                &g.f.account_public_key(),
                &asset,
                &old.f.config.enrollment_certificate
            )
        ),
    ));
    answers.push((
        "split credential to account admission",
        format!(
            "{:?}",
            runtime.begin_account(
                &old_credential,
                &spartan_signer_certificate_original_v1(&issuer),
                &account,
                &g.f.account_public_key(),
                &asset
            )
        ),
    ));
    assert!(
        runtime
            .authorize_account(&g.f.account_public_key(), &[0; 64])
            .is_err()
    );
    drop(runtime);
    old.d.fs.restart();
    assert_eq!(
        sim_changes(&before, &sim_snapshot(&old.d)),
        Vec::<String>::new()
    );

    // The retained request identity offered to a Spartan enrollment.
    let mut owner = spartan_owner(&old.d, &g).unwrap();
    answers.push((
        "retained request identity to Spartan begin",
        format!(
            "{:?}",
            owner
                .begin(&OLD_ID, &account, &g.f.account_public_key(), &asset)
                .map(drop)
        ),
    ));
    assert!(owner.retained_result().is_err());
    assert!(
        owner.abandon().is_err(),
        "nothing of the retained attempt is abandoned"
    );
    // The old E6 offered as the result of a real Spartan E5.
    let EnrollmentProgressV1::Evidence { .. } = e1_e4(&mut owner, &g.f, &NEW_ID).unwrap() else {
        panic!("Spartan attempt reaches its marker")
    };
    let RequestPreparationV1::AccountChallenge(message) =
        owner.prepare_request(&g.f.evidence).unwrap()
    else {
        panic!("fresh E5")
    };
    let request = owner
        .retain_request(&g.f.account_public_key(), &sign(&g.f, &message))
        .unwrap();
    answers.push((
        "E6 to a Spartan enrollment's accept_credential",
        format!("{:?}", owner.accept_credential(&old_e6).map(drop)),
    ));
    assert!(owner.retained_result().unwrap().is_none());
    let e6 = spartan_e6(&g, &request).unwrap();
    assert_eq!(owner.accept_credential(&e6).unwrap(), e6);
    drop(owner);
    old.d.fs.restart();

    // With a Spartan wallet present, the old E6 still admits nothing.
    let mut runtime: Runtime<_> = FutureRuntime::from_installed(
        provider(&old.d, g.f.config.scheme.scheme_id()).unwrap(),
        Arc::clone(&g.parameters),
        g.f.config.scheme,
        (),
    );
    answers.push((
        "E6 to account admission beside a Spartan wallet",
        format!(
            "{:?}",
            runtime.begin_account_result(
                &old_e6,
                &account,
                &g.f.account_public_key(),
                &asset,
                &issuer
            )
        ),
    ));
    // A refusal retains nothing: the exact Spartan E6 then begins a fresh admission.
    let challenge = runtime
        .begin_account_result(&e6, &account, &g.f.account_public_key(), &asset, &issuer)
        .unwrap();
    runtime
        .authorize_account(&g.f.account_public_key(), &sign(&g.f, &challenge))
        .unwrap();
    drop(runtime);
    old.d.fs.restart();

    for (offer, answer) in &answers {
        eprintln!("coexist refusal | {offer} | {answer}");
        assert!(answer.starts_with("Err("), "{offer}: {answer}");
    }
    assert_eq!(
        sim_changes(&before, &sim_snapshot(&old.d)),
        Vec::<String>::new()
    );
    let mut expected = view;
    expected.slots = classic_view(&old.d, old_scheme, &old_slot).unwrap().slots;
    old.d.fs.restart();
    assert_eq!(
        classic_view(&old.d, old_scheme, &old_slot).unwrap(),
        expected
    );
}

/// The Spartan flow of the crash schedule: enrollment E1–E6, admission and authorization.
fn crash_flow(d: &DeviceV1, g: &Gen) -> Res<()> {
    let (_, e6) = enroll(d, g, &NEW_ID)?;
    admit(d, g, &e6).map(drop)
}

/// After a crash and power loss, what an application does on its next start with the same
/// retained request: ask for the retained request, then resume; or release the request (the
/// holder's abandonment or, for an accepted attempt that selected no slot, the issuer's
/// expiry statement) and start again under a new issuer challenge. A refusal of both resume
/// and release leaves the request blocked.
fn recover_after_crash(d: &DeviceV1, g: &Gen) -> Res<&'static str> {
    let begin = |owner: &mut Enrolling<KagemushaWalletSimFsV1>| {
        PreKeyDispatchV1::decode(
            &owner
                .begin(
                    &NEW_ID,
                    &enc(&g.f.account),
                    &g.f.account_public_key(),
                    &enc(&g.f.asset),
                )
                .map_err(fail("begin"))?,
        )
        .map_err(fail("dispatch"))
    };
    let resumed = (|| {
        let mut owner = spartan_owner(d, g)?;
        let dispatch = begin(&mut owner)?;
        // Every retry first asks for the retained request.
        owner.retained_request().map_err(fail("retained_request"))?;
        let message = owner
            .accept_permit(&permit(&g.f, &dispatch).encode_canonical().unwrap())
            .map_err(fail("accept_permit"))?;
        match owner
            .authorize(&g.f.account_public_key(), &sign(&g.f, &message))
            .map_err(fail("authorize"))?
        {
            EnrollmentProgressV1::Evidence { .. } => {
                let e6 = e5_e6(&mut owner, g)?;
                drop(owner);
                admit(d, g, &e6).map(drop)
            }
            other => Err(format!("resumed attempt is {}", progress_name(&other))),
        }
    })();
    if resumed.is_ok() {
        return Ok("resumed");
    }
    d.fs.restart();
    let released = (|| {
        let mut owner = spartan_owner(d, g)?;
        let dispatch = begin(&mut owner)?;
        match owner.abandon() {
            Ok(_) => Ok(()),
            Err(Error::Phase) if dispatch.previous_permit.is_some() => owner
                .abandon_expired(&expiry_proof(&g.f, &dispatch))
                .map(drop)
                .map_err(fail("abandon_expired")),
            Err(error) => Err(format!("abandon: {error:?}")),
        }
    })();
    d.fs.restart();
    released.map_err(|error| format!("resume: {resumed:?}; release: {error}"))?;
    let again = spartan_gen(None, 0x68);
    spartan_wallet(d, &again, &NEXT_ID)
        .map(|_| "restarted")
        .map_err(|error| format!("resume: {resumed:?}; start again: {error}"))
}

/// (f) A Spartan enrollment and admission interrupted before every storage step, followed by
/// power loss: the retained wallet is byte-identical, its own owner reads it exactly as
/// before, and a Spartan wallet can still be set up.
#[test]
#[ignore = "requires the authenticated Spartan program bundle"]
fn interrupted_spartan_enrollment_leaves_the_retained_wallet_identical_and_reopenable() {
    // A funded journal (stand-in proofs, so its opening selector answers a fixed refusal) and
    // a completed, never bootstrapped enrollment (its opening selector admits it).
    let cases = [
        (Family::Android, Residue::Funded),
        (Family::Apple, Residue::Enrolled),
        (Family::Android, Residue::Enrolled),
        (Family::Apple, Residue::Funded),
        // A reinstalled device: no retained file, one surviving key and its anchor.
        (Family::Apple, Residue::KeyOnlyOrphan),
    ];
    let limit: usize = std::env::var("KAGEMUSHA_COEXIST_CRASH_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(cases.len());
    // One case per run keeps each shared-host build-lock window short.
    let only: Option<usize> = std::env::var("KAGEMUSHA_COEXIST_CRASH_ONLY")
        .ok()
        .and_then(|value| value.parse().ok());
    let mut verdicts = Vec::new();
    for (index, (family, residue)) in cases.into_iter().enumerate().take(limit) {
        if only.is_some_and(|only| only != index) {
            continue;
        }
        let family = (family, residue);
        let old = build_old(residue, family.0, 0x37);
        let old_slot = old.slot.unwrap();
        let old_scheme = old.f.config.scheme.scheme_id();
        let view = (residue != Residue::KeyOnlyOrphan)
            .then(|| classic_view(&old.d, old_scheme, &old_slot).unwrap());
        if residue == Residue::Enrolled {
            let source = &view.as_ref().unwrap().selected_source;
            assert!(source.contains("pinned true"), "{source}");
        }
        old.d.fs.restart();
        let before = bytes_only(&sim_snapshot(&old.d));
        let old_key = old.d.platform.key_of(&old_slot).unwrap();
        let old_anchor = old.d.platform.with(|s| s.anchors.get(&old_slot).cloned());
        let g = spartan_gen(None, 0x67);
        let mut reverse = Vec::new();

        let clean = old.d.fork();
        let start = clean.fs.steps();
        crash_flow(&clean, &g).unwrap();
        let steps = clean.fs.steps() - start;
        eprintln!("coexist crash schedule {family:?}: {steps} storage steps");
        let begun = std::time::Instant::now();
        let (mut resumed, mut restarted, mut stuck) = (0_u32, 0_u32, Vec::new());
        let mut completed_despite_crash = 0_u32;
        for step in 0..steps {
            for seeded in [false, true] {
                let d = old.d.fork();
                assert_eq!(d.fs.steps(), start);
                d.fs.inject(start + step, KagemushaWalletSimFaultV1::CrashBefore);
                if crash_flow(&d, &g).is_ok() {
                    completed_despite_crash += 1;
                }
                d.power_loss(
                    if seeded {
                        KagemushaWalletSimPowerLossV1::Seeded(0x5eed_0000 + step)
                    } else {
                        KagemushaWalletSimPowerLossV1::DropUnsynced
                    },
                    [0xc3; 32],
                );
                let label = format!("{family:?} step {step} seeded {seeded}");
                // The retained wallet: byte-identical, same key, same answers to its owner.
                assert_eq!(
                    changed(&before, &bytes_only(&sim_snapshot(&d))),
                    Vec::<String>::new(),
                    "{label}"
                );
                assert_eq!(d.platform.key_of(&old_slot), Some(old_key), "{label}");
                match &view {
                    Some(view) => match classic_view(&d, old_scheme, &old_slot) {
                        Ok(mut after) => {
                            after.slots.clone_from(&view.slots);
                            if after != *view {
                                reverse.push(format!(
                                    "{label}: {} / {} / {}",
                                    after.status, after.head_lookup, after.selected_source
                                ));
                            }
                        }
                        Err(error) => reverse.push(format!("{label}: {error}")),
                    },
                    // The surviving key stays lost custody of its own scheme: never given a
                    // directory, never initialized, its anchor never rewritten.
                    None => {
                        let answer = provider(&d, old_scheme)
                            .and_then(|mut retained| {
                                retained.status(&old_slot).map(drop).map_err(fail("status"))
                            })
                            .unwrap_err();
                        if !answer.contains("LostCustody(KeyWithoutMarker)") {
                            reverse.push(format!("{label}: {answer}"));
                        }
                        assert!(
                            !d.fs.visible_dir(&kagemusha_wallet_slot_dir_v1(&old_slot)),
                            "{label}"
                        );
                    }
                }
                assert_eq!(
                    d.platform.with(|s| s.anchors.get(&old_slot).cloned()),
                    old_anchor,
                    "{label}"
                );
                d.fs.restart();
                // The Spartan side recovers without touching it.
                match recover_after_crash(&d, &g) {
                    Ok("resumed") => resumed += 1,
                    Ok(_) => restarted += 1,
                    Err(error) => stuck.push(format!("{label}: {error}")),
                }
                d.fs.restart();
                assert_eq!(
                    changed(&before, &bytes_only(&sim_snapshot(&d))),
                    Vec::<String>::new(),
                    "{label} after recovery"
                );
                assert_eq!(d.platform.key_of(&old_slot), Some(old_key), "{label}");
                d.platform
                    .with(|s| assert_eq!(s.delete_calls, 0, "{label}"));
            }
        }
        eprintln!(
            "coexist crash schedule {family:?}: {} interruptions in {:.0} s; resumed {resumed}, \
             restarted {restarted}, stuck {}, flow finished before the crash {completed_despite_crash}",
            steps * 2,
            begun.elapsed().as_secs_f64(),
            stuck.len()
        );
        for line in stuck.iter().take(12) {
            eprintln!("coexist stuck | {line}");
        }
        eprintln!(
            "coexist crash schedule {family:?}: retained owner answered differently after {} \
             interruptions",
            reverse.len()
        );
        for line in reverse.iter().take(12) {
            eprintln!("coexist reverse | {line}");
        }
        if !stuck.is_empty() || !reverse.is_empty() {
            verdicts.push(format!(
                "{family:?}: {} stuck Spartan recoveries, {} changed retained-owner answers",
                stuck.len(),
                reverse.len()
            ));
        }
    }
    assert!(verdicts.is_empty(), "{verdicts:?}");
}

/// (a) with one real proof: the Spartan wallet's Bootstrap is selected and released beside
/// the funded retained wallet, and the bootstrapped wallet cold-opens from its released head.
#[test]
#[ignore = "requires the authenticated Spartan program bundle; proves one Bootstrap"]
fn spartan_bootstrap_beside_a_funded_retained_wallet_changes_nothing_of_it() {
    let old = build_old(Residue::Funded, Family::Android, 0x39);
    let old_slot = old.slot.unwrap();
    let old_scheme = old.f.config.scheme.scheme_id();
    let view = classic_view(&old.d, old_scheme, &old_slot).unwrap();
    old.d.fs.restart();
    let before = sim_snapshot(&old.d);
    let g = spartan_gen(None, 0x69);
    let (slot, e6) = enroll(&old.d, &g, &NEW_ID).unwrap();
    let (mut runtime, admitted) = admit(&old.d, &g, &e6).unwrap();
    assert_eq!(admitted, slot);
    let begun = std::time::Instant::now();
    bootstrap(&mut runtime, &slot).unwrap();
    eprintln!(
        "coexist: Spartan Bootstrap proved and released in {:.1} s",
        begun.elapsed().as_secs_f64()
    );
    drop(runtime);
    old.d.fs.restart();
    assert_eq!(
        sim_changes(&before, &sim_snapshot(&old.d)),
        Vec::<String>::new()
    );
    // Cold open from the released head, twice.
    for _ in 0..2 {
        let (runtime, reopened) = admit(&old.d, &g, &e6).unwrap();
        assert_eq!(reopened, slot);
        assert!(!runtime.retained_outputs_only(&slot).unwrap());
        drop(runtime);
        old.d.fs.restart();
    }
    assert_eq!(
        sim_changes(&before, &sim_snapshot(&old.d)),
        Vec::<String>::new()
    );
    let mut expected = view;
    expected.slots = {
        let mut slots = vec![old_slot, slot];
        slots.sort_unstable();
        slots
    };
    assert_eq!(
        classic_view(&old.d, old_scheme, &old_slot).unwrap(),
        expected
    );
}

// ---------------------------------------------------------------------------------------
// A real retained host custody tree written by an earlier Native build.

fn copy_private_tree(from: &PrivateDirectory, to: &Path) {
    fn copy_into(from: &PrivateDirectory, to: &PrivateDirectory) {
        for name in from.entries(usize::MAX).unwrap() {
            match from.custody_entry_kind(&name).unwrap() {
                CustodyEntryKind::Directory => copy_into(
                    &from.open_child(&name).unwrap(),
                    &to.create_child(&name).unwrap(),
                ),
                CustodyEntryKind::File => {
                    let mut source = from.open_retained_private(&name).unwrap();
                    let mut target = to.create_custody_writer(&name).unwrap();
                    let len = source.file().metadata().unwrap().len();
                    let copied = std::io::copy(source.file_mut(), target.file_mut()).unwrap();
                    source.revalidate().unwrap();
                    assert_eq!(copied, len);
                    target.seal().unwrap();
                }
                CustodyEntryKind::Other => panic!("only files and directories: {name:?}"),
            }
        }
        from.revalidate().unwrap();
        to.revalidate().unwrap();
    }
    // Every destination is new and private from creation, including empty directories.
    let parent = OwnerDirectory::open(to.parent().unwrap()).unwrap();
    let target = parent
        .create_private_child(to.file_name().unwrap())
        .unwrap();
    copy_into(from, &target);
}

#[test]
fn host_copy_detects_same_byte_replacement_while_the_wallet_holds_its_lock() {
    let scratch = tempfile::tempdir().unwrap();
    let source = PrivateDirectory::open_or_create(scratch.path().join("original")).unwrap();
    source
        .write_atomic("root.norito", b"root", PublishMode::CreateNew)
        .unwrap();
    source
        .create_child("slots")
        .unwrap()
        .write_atomic("record", b"retained", PublishMode::CreateNew)
        .unwrap();
    let custody = scratch.path().join("copy");
    copy_private_tree(&source, &custody);
    let original = disk_snapshot(source.path());
    assert_eq!(
        content_only(&original),
        content_only(&disk_snapshot(&custody))
    );

    let wallet = KagemushaWalletStdFsV1::open(custody.clone()).unwrap();
    let _lock = wallet.try_lock().unwrap();
    let before = disk_snapshot(&custody);
    assert_ne!(
        original["slots/record"].native.local_parts().1,
        before["slots/record"].native.local_parts().1
    );
    let copy = PrivateDirectory::open(&custody).unwrap();
    copy.write_atomic("root.norito", b"root", PublishMode::Replace)
        .unwrap();
    copy.open_child("slots")
        .unwrap()
        .write_atomic("record", b"retained", PublishMode::Replace)
        .unwrap();
    let after = disk_snapshot(&custody);
    assert_eq!(content_only(&before), content_only(&after));
    assert_eq!(disk_changes(&before, &after), ["slots/record"]);
    copy.write_atomic("root.norito", b"edit", PublishMode::Replace)
        .unwrap();
    assert_eq!(
        disk_changes(&after, &disk_snapshot(&custody)),
        ["root.norito"]
    );
    assert_eq!(original, disk_snapshot(source.path()));
}

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name}")))
}
fn env_seed(name: &str) -> u8 {
    std::env::var(name)
        .unwrap_or_else(|_| panic!("{name}"))
        .parse()
        .unwrap()
}

/// (a)–(e) over a real funded wallet of the retained generation: a host custody tree written
/// by an earlier Native build with genuine proofs (`KAGEMUSHA_COEXIST_RETAINED_ROOT/custody`),
/// its simulated hardware key seed and its account key seed. Every step is followed by a
/// content, size and native identity comparison of every retained file.
#[test]
#[ignore = "requires a retained host custody tree and the authenticated Spartan program bundle"]
fn spartan_wallet_beside_a_real_retained_funded_host_wallet() {
    let source =
        PrivateDirectory::open(env_path("KAGEMUSHA_COEXIST_RETAINED_ROOT").join("custody"))
            .unwrap();
    let scratch = env_path("KAGEMUSHA_COEXIST_SCRATCH");
    let key_seed = env_seed("KAGEMUSHA_COEXIST_RETAINED_KEY_SEED");
    let account_seed = env_seed("KAGEMUSHA_COEXIST_RETAINED_ACCOUNT_SEED");
    let prove = std::env::var_os("KAGEMUSHA_COEXIST_BOOTSTRAP").is_some();
    std::fs::create_dir_all(&scratch).unwrap();
    let work = tempfile::Builder::new()
        .prefix("real-")
        .tempdir_in(&scratch)
        .unwrap();

    // The retained originals, decoded by this build.
    let client = source
        .read(
            format!("prekey-{}-client.norito", hex::encode(OLD_ID)),
            PREKEY_DISPATCH_MAX_BYTES,
        )
        .unwrap();
    let dispatch: PreKeyDispatchV1 = {
        // The pre-key record is the provider's envelope of the exact Client original.
        let pristine = work.path().join("decode");
        copy_private_tree(&source, &pristine);
        let host = HostRoot {
            custody: pristine,
            platform: FakePlatformV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, 0),
        };
        // Any scheme opens the root; the Client original itself names the retained scheme.
        let reader = provider(&host, [0x7e; 32]).unwrap();
        let original = reader
            .prekey_read(&OLD_ID, PreKeyRecordV1::Client)
            .unwrap()
            .expect("retained Client original");
        assert!(client.len() >= original.len());
        PreKeyDispatchV1::decode(&original).expect("retained Client decodes in this build")
    };
    let old_scheme = dispatch.scheme.scheme_id();
    let old_config = EnrollmentConfigV1 {
        scheme: dispatch.scheme,
        app: dispatch.app.clone(),
        policy: dispatch.policy.clone(),
        attestation_root_der: None,
        installation: InstallationV1 {
            scheme_id: old_scheme,
            manifest_digest: dispatch.manifest_digest,
        },
        enrollment_certificate: dispatch.enrollment_certificate,
        service_origin: b"https://issuer.example".to_vec(),
        fi: b"approved FI".to_vec(),
        actor: enc(&dispatch.account),
        release: b"approved release".to_vec(),
        previous_enrollment_releases: Vec::new(),
        session_valid_from_ms: 0,
        session_expires_at_ms: 600_000,
    };
    let old_account_key = require_account_key(&dispatch.account, account_seed);
    let _ = old_account_key;

    // The retained owner's view of a pristine copy, before anything else ran.
    let old_platform = |next: u8, slot: Option<&Slot>| {
        let platform = FakePlatformV1::new(KagemushaWalletAnchorPolicyV1::NotRequired, next);
        if let Some(slot) = slot {
            platform.with(|state| {
                state.keys.insert(*slot, signing_key(key_seed));
            });
        }
        platform
    };
    let old_slot = {
        let names = source
            .open_child("slots")
            .unwrap()
            .entries(usize::MAX)
            .unwrap();
        assert_eq!(names.len(), 1, "one retained slot");
        KagemushaWalletSlotIdV1(
            hex::decode(names[0].to_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    let pristine = HostRoot {
        custody: work.path().join("pristine"),
        platform: old_platform(0, Some(&old_slot)),
    };
    copy_private_tree(&source, &pristine.custody);
    let view = classic_view(&pristine, old_scheme, &old_slot).unwrap();
    eprintln!(
        "coexist real: retained scheme {} slot {} status {} head {} source {} E6 {} bytes",
        hex8(&old_scheme),
        hex8(&old_slot.0),
        view.status,
        view.head_lookup,
        view.selected_source,
        view.e6.as_ref().map_or(0, Vec::len)
    );
    assert_eq!(view.status, "Released");
    assert_eq!(view.head_lookup, "Retained");
    assert_eq!(view.payment_key, public_key(&signing_key(key_seed)));
    assert!(
        !view.selected_source.starts_with("refused"),
        "{}",
        view.selected_source
    );
    let owner_view = classic_owner_view(
        &pristine,
        &old_config,
        &dispatch.account,
        &dispatch.account_public_key,
        &dispatch.asset,
    );
    eprintln!(
        "coexist real: retained enrollment owner reopens: {}",
        match &owner_view {
            Ok((resumed, e6, _)) => format!("resumed {resumed}, E6 {}", e6.is_some()),
            Err(error) => format!("REFUSED {error}"),
        }
    );
    let old_e6 = view.e6.clone().expect("retained E6 winner");
    let old_credential = view.credential.clone().expect("retained credential");

    // The phone after the update: the same root, the old key, and a Spartan build.
    let host = HostRoot {
        custody: work.path().join("custody"),
        platform: old_platform(0x61, Some(&old_slot)),
    };
    copy_private_tree(&source, &host.custody);
    let before = disk_snapshot(&host.custody);
    eprintln!(
        "coexist real: {} retained files, {} bytes",
        before.len(),
        before.values().map(|file| file.len).sum::<u64>()
    );
    let steps = std::cell::Cell::new(0_u32);
    let rewritten = std::cell::RefCell::new(Vec::<String>::new());
    let last = std::cell::RefCell::new(before.clone());
    let unchanged = |step: &str, identity: bool| {
        steps.set(steps.get() + 1);
        let now = disk_snapshot(&host.custody);
        assert_eq!(
            changed(&content_only(&before), &content_only(&now)),
            Vec::<String>::new(),
            "retained bytes changed after {step}"
        );
        // Identity against the previous step, so a rewrite is attributed to its own step.
        let touched: Vec<_> = disk_changes(&last.borrow(), &now)
            .into_iter()
            .filter(|path| before.contains_key(path))
            .collect();
        if identity && !touched.is_empty() {
            rewritten.borrow_mut().push(format!("{step}: {touched:?}"));
        }
        last.replace(now.clone());
        host.platform.with(|state| {
            assert_eq!(
                state.keys.get(&old_slot).map(public_key),
                Some(view.payment_key),
                "{step}"
            );
            assert_eq!(state.delete_calls, 0, "{step}");
        });
        now
    };

    // The same account and asset as the retained wallet, as on a phone.
    let identity = || {
        Some((
            dispatch.account.clone(),
            dispatch.asset.clone(),
            account_seed,
        ))
    };
    let g = spartan_gen(identity(), 0x6a);
    assert_ne!(g.f.config.scheme.scheme_id(), old_scheme);
    let account = enc(&g.f.account);
    let asset = enc(&g.f.asset);
    let issuer = g.f.config.enrollment_certificate;

    // (e) before any Spartan wallet exists.
    let mut answers = Vec::new();
    {
        let mut runtime: Runtime<_> = FutureRuntime::from_installed(
            provider(&host, g.f.config.scheme.scheme_id()).unwrap(),
            Arc::clone(&g.parameters),
            g.f.config.scheme,
            (),
        );
        answers.push((
            "retained E6 to Spartan account admission",
            format!(
                "{:?}",
                runtime.begin_account_result(
                    &old_e6,
                    &account,
                    &g.f.account_public_key(),
                    &asset,
                    &issuer
                )
            ),
        ));
        answers.push((
            "retained credential (split form) to Spartan account admission",
            format!(
                "{:?}",
                runtime.begin_account(
                    &old_credential,
                    &spartan_signer_certificate_original_v1(&issuer),
                    &account,
                    &g.f.account_public_key(),
                    &asset
                )
            ),
        ));
    }
    unchanged("retained originals offered to Spartan admission", true);
    {
        let mut owner = spartan_owner(&host, &g).unwrap();
        answers.push((
            "retained request identity to Spartan begin",
            format!(
                "{:?}",
                owner
                    .begin(&OLD_ID, &account, &g.f.account_public_key(), &asset)
                    .map(drop)
            ),
        ));
    }
    unchanged("retained request identity offered to Spartan begin", true);

    // (a) Enrollment, step by step.
    let mut owner = spartan_owner(&host, &g).unwrap();
    unchanged("Spartan provider and enrollment owner opened", true);
    let dispatch_new = PreKeyDispatchV1::decode(
        &owner
            .begin(&NEW_ID, &account, &g.f.account_public_key(), &asset)
            .unwrap(),
    )
    .unwrap();
    unchanged("E1 Client retained", true);
    let message = owner
        .accept_permit(&permit(&g.f, &dispatch_new).encode_canonical().unwrap())
        .unwrap();
    unchanged("E1 permit accepted", true);
    let EnrollmentProgressV1::Evidence { slot, .. } = owner
        .authorize(&g.f.account_public_key(), &sign(&g.f, &message))
        .unwrap()
    else {
        panic!("Spartan enrollment reaches its marker beside the retained wallet")
    };
    let slot = KagemushaWalletSlotIdV1(slot);
    assert_ne!(slot, old_slot);
    unchanged("E2-E4 slot, intent, key and marker", true);
    let RequestPreparationV1::AccountChallenge(message) =
        owner.prepare_request(&g.f.evidence).unwrap()
    else {
        panic!("fresh E5")
    };
    let request = owner
        .retain_request(&g.f.account_public_key(), &sign(&g.f, &message))
        .unwrap();
    unchanged("E5 request retained", true);
    answers.push((
        "retained E6 to the Spartan enrollment's accept_credential",
        format!("{:?}", owner.accept_credential(&old_e6).map(drop)),
    ));
    unchanged("retained E6 offered to accept_credential", true);
    let e6 = spartan_e6(&g, &request).unwrap();
    assert_eq!(owner.accept_credential(&e6).unwrap(), e6);
    owner.open_originals().unwrap();
    drop(owner);
    unchanged("E6 accepted and originals opened", true);

    // (a) Admission and cold open.
    let (runtime, admitted) = admit(&host, &g, &e6).unwrap();
    assert_eq!(admitted, slot);
    drop(runtime);
    unchanged("account admission", true);
    let (mut runtime, reopened) = admit(&host, &g, &e6).unwrap();
    assert_eq!(reopened, slot);
    answers.push((
        "retained E6 to an admitted Spartan session",
        format!(
            "{:?}",
            runtime.begin_account_result(
                &old_e6,
                &account,
                &g.f.account_public_key(),
                &asset,
                &issuer
            )
        ),
    ));
    unchanged("cold open", true);
    if prove {
        let begun = std::time::Instant::now();
        bootstrap(&mut runtime, &slot).unwrap();
        eprintln!(
            "coexist real: Spartan Bootstrap proved and released in {:.1} s",
            begun.elapsed().as_secs_f64()
        );
        drop(runtime);
        unchanged("Spartan Bootstrap", true);
        let (runtime, reopened) = admit(&host, &g, &e6).unwrap();
        assert_eq!(reopened, slot);
        drop(runtime);
        unchanged("cold open from the released Bootstrap head", true);
    } else {
        drop(runtime);
    }

    // (d) A second attempt abandoned in the marker form, and terminal actions aimed at the
    // retained slot.
    let second = spartan_gen(identity(), 0x6b);
    let mut owner = spartan_owner(&host, &second).unwrap();
    let EnrollmentProgressV1::Evidence {
        slot: abandoned, ..
    } = e1_e4(&mut owner, &second.f, &NEXT_ID).unwrap()
    else {
        panic!("second attempt reaches its marker")
    };
    assert!(abandoned != slot.0 && abandoned != old_slot.0);
    assert!(owner.abandonment_ledger_instruction().unwrap().is_some());
    drop(owner);
    unchanged("second Spartan attempt abandoned", true);
    {
        let mut spartan = provider(&host, g.f.config.scheme.scheme_id()).unwrap();
        let aimed = KagemushaWalletDestructiveConfirmationV1 {
            slot: old_slot,
            marker_file_digest: view.marker_file_digest,
        };
        answers.push((
            "Spartan delete_custody aimed at the retained slot",
            format!("{:?}", spartan.delete_custody(&old_slot, &aimed).map(drop)),
        ));
        answers.push((
            "Spartan abandon_enrollment aimed at the retained slot",
            format!("{:?}", spartan.abandon_enrollment(&old_slot).map(drop)),
        ));
        answers.push((
            "Spartan local abandonment aimed at the retained slot",
            format!(
                "{:?}",
                spartan.abandon_unmarked_enrollment(&old_slot, &OLD_ID)
            ),
        ));
    }
    let now = unchanged("terminal actions aimed at the retained slot", true);
    for (offer, answer) in &answers {
        eprintln!("coexist real refusal | {offer} | {answer}");
        assert!(answer.starts_with("Err("), "{offer}: {answer}");
    }
    for line in rewritten.borrow().iter() {
        eprintln!("coexist real REWRITTEN | {line}");
    }
    let added: Vec<_> = now
        .keys()
        .filter(|path| !before.contains_key(*path))
        .collect();
    eprintln!(
        "coexist real: {} new files; top-level additions: {:?}",
        added.len(),
        added
            .iter()
            .filter(|path| !path.starts_with("slots/"))
            .collect::<Vec<_>>()
    );
    assert!(added.iter().all(
        |path| !path.contains(&hex::encode(old_slot.0)) && !path.contains(&hex::encode(OLD_ID))
    ));
    let (signs, generated) = host.platform.with(|s| (s.sign_calls, s.generate_calls));
    assert_eq!(
        generated, 2,
        "one key per Spartan attempt, none for the retained slot"
    );

    // (c) The retained generation's own owner over the shared root.
    let mut expected = view.clone();
    let after = classic_view(&host, old_scheme, &old_slot).unwrap();
    expected.slots.clone_from(&after.slots);
    assert!(after.slots.contains(&old_slot) && after.slots.contains(&slot));
    assert_eq!(
        after, expected,
        "the retained owner reads its wallet as before"
    );
    let owner_after = classic_owner_view(
        &host,
        &old_config,
        &dispatch.account,
        &dispatch.account_public_key,
        &dispatch.asset,
    );
    assert_eq!(
        owner_after.as_ref().map_err(Clone::clone),
        owner_view.as_ref().map_err(Clone::clone),
        "the retained enrollment owner answers as before"
    );
    {
        let mut retained = provider(&host, old_scheme).unwrap();
        assert!(retained.status(&slot).is_err());
    }
    // The retained owner adopts its own records again; their bytes stay the same.
    unchanged("the retained generation's own owner", false);
    host.platform
        .with(|state| assert_eq!(state.sign_calls, signs, "the retained owner signed nothing"));
    // And the Spartan wallet opens after it.
    let (runtime, reopened) = admit(&host, &g, &e6).unwrap();
    assert_eq!(reopened, slot);
    drop(runtime);
    unchanged("Spartan cold open after the retained owner", false);
    eprintln!(
        "coexist real: {} compared steps, all retained bytes identical",
        steps.get()
    );
    assert!(
        rewritten.borrow().is_empty(),
        "retained files rewritten by the Spartan owner: {:?}",
        rewritten.borrow()
    );
}
