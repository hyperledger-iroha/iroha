//! Non-shipping isolated-device fixture. Its fixed public issuer is never
//! production trust. Actual device custody still performs every hardware receipt.
use super::*;
use ff::{Field, PrimeField};
use iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLoadReceiptV1;
use iroha_data_model::{
    kagemusha::*,
    sumeragi_finality::{SumeragiCommitVerifierV1, test_fixtures::NativeFinalityFixture},
};

/// Public secret of the fixture scheme root; [`scheme`] publishes its point.
/// The root signs only certificates.
const ROOT_SECRET: [u8; 32] = [0x11; 32];
/// Public secret of the fixture's Artifact-role signer, which the root
/// certifies and which signs parameter manifests.
const ARTIFACT_SECRET: [u8; 32] = [0x15; 32];

/// Isolated future scheme on the same deterministic signed genesis used to
/// finalize fixture Loads. Its relation is an explicit fixture identity.
pub fn scheme() -> KagemushaWalletSchemeV1 {
    static SCHEME: std::sync::OnceLock<KagemushaWalletSchemeV1> = std::sync::OnceLock::new();
    SCHEME
        .get_or_init(|| {
            let fixture =
                NativeFinalityFixture::start_with_explicit_parameters("portable-native-fixture");
            let root =
                p256::mul(&p256::generator(), &BigUint::from_bytes_be(&ROOT_SECRET)).unwrap();
            let mut key = [0; 65];
            key[0] = 4;
            key[1..33].copy_from_slice(&crate::certificate::scalar_bytes(&root.x));
            key[33..65].copy_from_slice(&crate::certificate::scalar_bytes(&root.y));
            KagemushaWalletSchemeV1 {
                version: 1,
                network_id: *fixture.network_id().as_bytes(),
                scheme_root_key: KagemushaDevicePublicKeyV1::try_from(key.as_slice()).unwrap(),
                relation_id: [0x33; 32],
                provider_contract: kagemusha_wallet_provider_contract_v1(),
            }
        })
        .clone()
}

pub(crate) fn enrollment_certificate() -> crate::certificate::Certificate {
    static CERT: std::sync::OnceLock<crate::certificate::Certificate> = std::sync::OnceLock::new();
    CERT.get_or_init(|| {
        let issuer = p256::mul(&p256::generator(), &BigUint::from_bytes_be(&[0x26; 32])).unwrap();
        crate::certificate::issue_fixture(
            &scheme().scheme_id(),
            crate::certificate::Role::Enrollment as u8,
            &issuer,
            1,
            &BigUint::from_bytes_be(&ROOT_SECRET),
        )
    })
    .clone()
}

#[cfg(test)]
pub(crate) fn chain(generators: &crate::ipa::Gens<iroha_pasta::Eq>) -> crate::chain_fixture::Chain {
    crate::chain_fixture::for_scope(generators, enrollment_certificate(), scheme().relation_id)
}

/// Authenticate the complete real program bundle under the independent fixture root.
pub fn install(
    bundle: &[u8],
    manifest: &[u8],
    signature: [u8; 64],
) -> Result<AuthenticatedParameters> {
    if let Some(path) = std::env::var_os("KAGEMUSHA_SPARTAN_QUALIFICATION_WORLD_INSTALL") {
        use iroha_data_model::isi::kagemusha_wallet::spartan::InstallKagemushaSpartanProgramsV1 as Install;
        let wire = std::fs::read(path).expect("independent fixture World selection");
        let installed: Install = norito::decode_from_bytes_with_limits(
            &wire,
            norito::canonical_decode_limits(wire.len()),
        )
        .unwrap();
        assert_eq!(installed.scheme, scheme().scheme_id());
        assert_eq!(installed.programs, bundle);
        return install_selected(
            bundle,
            manifest,
            signature,
            Some(&installed.manifest_digest),
        );
    }
    install_selected(bundle, manifest, signature, None)
}

/// Authenticate against the manifest digest supplied by the fixture World installation.
/// A five-program-family manifest requires that independent selection.
pub fn install_selected(
    bundle: &[u8],
    manifest: &[u8],
    signature: [u8; 64],
    selected: Option<&[u8; 32]>,
) -> Result<AuthenticatedParameters> {
    let fixture = NativeFinalityFixture::new_with_explicit_parameters();
    let finality = SumeragiCommitVerifierV1::new(&fixture.verifier())
        .map_err(|e| Error::Rejected(e.to_string()))?;
    let parameters = match selected {
        Some(digest) => AuthenticatedParameters::install_governed(
            bundle,
            manifest,
            signature,
            digest,
            &scheme(),
            finality,
        )?,
        None if AuthenticatedParameters::is_five_manifest(manifest) => {
            return Err(Error::AuthorityMismatch(
                "missing fixture World manifest selection",
            ));
        }
        None => AuthenticatedParameters::install(bundle, manifest, signature, &scheme(), finality)?,
    };
    // Only a host simulation uses the stand-in approval for its primary wallet.
    // On either phone the standard installed custody gate remains mandatory.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let parameters = AuthenticatedParameters {
        confirmation: ConfirmationScope::FixtureSend,
        ..parameters
    };
    Ok(parameters)
}

/// Install the signed fixture with the World selection required by its manifest.
#[cfg(test)]
pub(crate) fn install_test_bundle(path: &std::path::Path) -> Result<AuthenticatedParameters> {
    let read = |name: &str| {
        std::fs::read(path.join(name)).map_err(|error| Error::Rejected(format!("{name}: {error}")))
    };
    let manifest = read("parameter-manifest.norito")?;
    let signature = read("parameter-signature.bin")?
        .try_into()
        .map_err(|_| Error::Malformed("test parameter signature"))?;
    let world = if AuthenticatedParameters::is_five_manifest(&manifest) {
        let bytes: [u8; 32] = read("world-manifest-digest.bin")?
            .try_into()
            .map_err(|_| Error::Malformed("fixture World manifest digest"))?;
        Some(bytes)
    } else {
        None
    };
    install_selected(
        &read("program-bundle.norito")?,
        &manifest,
        signature,
        world.as_ref(),
    )
}

/// Re-issue an authenticated device bundle whose root-signed manifest is in
/// the retired v1 format, for its exact unchanged programs: `source` holds
/// `program-bundle.norito`, `parameter-manifest.norito` and
/// `parameter-signature.bin`; `destination` must be a new empty directory.
/// It receives a byte-identical program bundle and a current-format manifest
/// (same scheme, relation, programs, dimensions and finality scope, plus the
/// generator/table profile and the root-issued Artifact-role certificate)
/// signed by the fixture's Artifact-role key, and the result must install.
/// The source directory is never written.
pub fn reissue_bundle(source: &std::path::Path, destination: &std::path::Path) -> Result<()> {
    let io = |e: std::io::Error| Error::Rejected(e.to_string());
    if std::fs::read_dir(destination).map_err(io)?.next().is_some() {
        return Err(Error::Rejected("re-issue destination is not empty".into()));
    }
    let read = |name: &str| std::fs::read(source.join(name)).map_err(io);
    let bundle = read("program-bundle.norito")?;
    let retired = read("parameter-manifest.norito")?;
    let retired_signature: [u8; 64] = read("parameter-signature.bin")?
        .try_into()
        .map_err(|_| Error::Malformed("retired parameter signature"))?;
    let (manifest, signature) = super::engine::reissue_fixture_manifest(
        &bundle,
        &retired,
        retired_signature,
        &ROOT_SECRET,
        &ARTIFACT_SECRET,
    )?;
    install(&bundle, &manifest, signature)?;
    for (name, bytes) in [
        ("program-bundle.norito", bundle.as_slice()),
        ("parameter-manifest.norito", manifest.as_slice()),
        ("parameter-signature.bin", signature.as_slice()),
    ] {
        std::fs::write(destination.join(name), bytes).map_err(io)?;
    }
    Ok(())
}
fn enrollment_marker(
    challenge: &KagemushaWalletEnrollmentChallengeV1,
    key: &KagemushaDevicePublicKeyV1,
) -> Result<[u8; 32]> {
    KagemushaWalletMarkerV1::enrollment(challenge, *key)
        .and_then(|marker| marker.marker_digest())
        .map_err(|_| Error::AuthorityMismatch("fixture enrollment marker"))
}

fn device_key(q: &p256::Point) -> KagemushaDevicePublicKeyV1 {
    let mut sec1 = [0u8; 65];
    sec1[0] = 4;
    sec1[1..33].copy_from_slice(&crate::certificate::scalar_bytes(&q.x));
    sec1[33..].copy_from_slice(&crate::certificate::scalar_bytes(&q.y));
    KagemushaDevicePublicKeyV1::try_from(sec1.as_slice()).expect("fixture P-256 public point")
}

/// The shared wallet vectors' canonical asset scope.
#[cfg(test)]
pub(crate) fn vector_asset() -> KagemushaWalletAssetScopeV1 {
    let vectors: norito::json::Value = norito::json::from_str(include_str!(
        "../../../fixtures/kagemusha/wallet_v1_vectors.json"
    ))
    .unwrap();
    let hex = vectors["objects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["type"].as_str() == Some("KagemushaWalletAssetScopeV1"))
        .unwrap()["canonical_hex"]
        .as_str()
        .unwrap();
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

/// Issue the same enrolled fixture wallet to the governed Activation and Unload tests.
#[cfg(test)]
pub(crate) fn registered_bootstrap(
    parameters: &AuthenticatedParameters,
    scope: &KagemushaWalletAssetScopeV1,
    account: &iroha_data_model::account::AccountId,
) -> (crate::full::WalletKey, ExactOperationWitness, [u8; 32]) {
    let key = crate::full::WalletKey::labelled("installed Activation fixture wallet");
    let public = device_key(&key.q);
    let challenge = KagemushaWalletEnrollmentChallengeV1 {
        version: 1,
        scheme_id: scheme().scheme_id(),
        asset_digest: scope.asset_digest(),
        account_digest: kagemusha_wallet_account_digest_v1(account).unwrap(),
        app_policy: [0x61; 32],
        enrollment_policy: [0x62; 32],
        issuer_nonce: [0x63; 32],
    };
    let operation = bootstrap(parameters, &challenge, &public).unwrap();
    let marker = enrollment_marker(&challenge, &public).unwrap();
    (key, operation, marker)
}

/// Issue only fixture-root-authorized future credential bytes for the actual
/// provider's enrolled intent and actual nonexportable public key. The receipt
/// remains unsigned until the provider durably selects its complete capsule.
pub fn bootstrap(
    parameters: &AuthenticatedParameters,
    challenge: &KagemushaWalletEnrollmentChallengeV1,
    key: &KagemushaDevicePublicKeyV1,
) -> Result<ExactOperationWitness> {
    if parameters.inner.scheme != scheme().scheme_id()
        || challenge.scheme_id != parameters.inner.scheme
    {
        return Err(Error::AuthorityMismatch("isolated fixture scheme"));
    }
    let hardware = crate::full::WalletKey {
        d: BigUint::from(1u8),
        q: super::point(key.as_ref())?,
    };
    issue(
        parameters,
        &hardware,
        enrollment_marker(challenge, key)?,
        &[
            (34, challenge.asset_digest),
            (66, challenge.wallet_id(key)),
            (98, challenge.account_digest),
            (404, challenge.app_policy),
            (448, challenge.enrollment_id(key)),
        ],
    )
}

/// Fixture-issuer credential and unsigned Bootstrap inputs for `key`'s public
/// point. Each `(offset, bytes)` replaces one 32-byte credential field before
/// the fixture issuer signs; the state, statement and receipt body follow from
/// the signed bytes.
fn issue(
    parameters: &AuthenticatedParameters,
    key: &crate::full::WalletKey,
    marker: [u8; 32],
    fields: &[(usize, [u8; 32])],
) -> Result<ExactOperationWitness> {
    let (context, mut input) = crate::bootstrap::fixture_with_certificate(
        key,
        &parameters.inner.generators.p,
        enrollment_certificate(),
        scheme().relation_id,
    );
    if context.relation != parameters.id {
        return Err(Error::AuthorityMismatch("fixture relation"));
    }
    let c = &mut input.credential;
    for (offset, bytes) in fields {
        c.body[*offset..*offset + 32].copy_from_slice(bytes);
    }
    c.signature = crate::bootstrap::sign(
        crate::credential::message(c),
        &BigUint::from_bytes_be(&[0x26; 32]),
        "isolated hardware fixture issuer",
    );
    let limbs = |bytes: &[u8]| -> [Fp; 2] {
        [
            crate::certificate::fp(&BigUint::from_bytes_le(&bytes[..16])),
            crate::certificate::fp(&BigUint::from_bytes_le(&bytes[16..])),
        ]
    };
    for (cell, offset) in [(1, 2), (3, 34), (5, 66)] {
        input.core[cell..cell + 2].copy_from_slice(&limbs(&c.body[offset..offset + 32]));
    }
    input.core[7] = crate::credential::digest(c);
    let head = crate::monetary_state::commitment(&input.core, &input.rest);
    input.statement[3..7].copy_from_slice(&input.core[1..5]);
    input.statement[7] = input.core[7];
    input.statement[15] = head;
    input.statement[17..19].copy_from_slice(&limbs(&c.body[448..480]));
    input.statement[19..21].copy_from_slice(&limbs(&marker));
    let operation = iroha_pasta::poseidon::hash_with_domain(
        u64::from_le_bytes(*b"kgwopid1"),
        &[
            input.core[5],
            input.core[6],
            Fp::ONE,
            input.statement[17],
            input.statement[18],
        ],
    );
    input.receipt.body[34..66].copy_from_slice(&c.body[66..98]);
    input.receipt.body[114..146].copy_from_slice(&operation.to_repr());
    input.receipt.body[178..210].copy_from_slice(&head.to_repr());
    let statement =
        iroha_pasta::poseidon::hash_with_domain(u64::from_le_bytes(*b"kgwstmt1"), &input.statement);
    input.receipt.body[210..242].copy_from_slice(&statement.to_repr());
    input.receipt.signature.fill(0);
    Ok(ExactOperationWitness::Bootstrap(Box::new(
        BootstrapWitness {
            scheme: context.root.scheme,
            root: context.root.root,
            relation: context.relation,
            input,
        },
    )))
}

fn unsigned_receipt(c: &Credential, fields: &[Fp; 26], payment: Fp) -> bootstrap::Receipt {
    let mut receipt = bootstrap::Receipt {
        body: [0; 338],
        signature: [0; 64],
    };
    receipt.body[0] = 1;
    for (to, from) in [(2, 2), (34, 66), (66, 259)] {
        receipt.body[to..to + 32].copy_from_slice(&c.body[from..from + 32]);
    }
    receipt.body[98..114].copy_from_slice(&fields[9].to_repr()[..16]);
    let limbs = |at| crate::certificate::fp(&BigUint::from_bytes_le(&c.body[at..at + 16]));
    let operation = iroha_pasta::poseidon::hash_with_domain(
        u64::from_le_bytes(*b"kgwopid1"),
        &[limbs(66), limbs(82), fields[16], fields[17]],
    );
    for (at, value) in [
        (114, operation),
        (146, fields[14]),
        (178, fields[15]),
        (210, crate::statement::digest(fields)),
        (306, payment),
    ] {
        receipt.body[at..at + 32].copy_from_slice(&value.to_repr());
    }
    receipt
}

/// Genuine fixture-genesis BLS finality for a synthetic isolated Load100 event.
/// No production ledger transition or spendable funds are created by this fixture.
pub fn load100(bootstrap: &ExactOperationWitness) -> Result<ExactOperationWitness> {
    let ExactOperationWitness::Bootstrap(boot) = bootstrap else {
        return Err(Error::Malformed("fixture Load requires Bootstrap input"));
    };
    let (receipt, finality) = certified_loads(&[(&boot.input.credential, 1)])?
        .pop()
        .ok_or(Error::Malformed("fixture missing Load event"))?;
    load_from_receipt(
        &boot.input,
        &receipt,
        &finality,
        crate::indexed_map::empty_insert,
    )
}

/// Certify all requested ordinal events in one checkpoint successor. Every
/// ordinal has a distinct transaction/request and its own Merkle inclusion.
fn certified_loads(
    wallets: &[(&Credential, u8)],
) -> Result<Vec<(KagemushaWalletLoadReceiptV1, KagemushaWalletLoadFinalityV1)>> {
    use iroha_data_model::{
        events::{
            EventBox,
            data::{DataEvent, kagemusha::KagemushaLoadCommittedV1},
        },
        prelude::{HashOf, MerkleTree},
        sumeragi_finality::SumeragiCommitCertificateV1,
    };
    let mut consensus =
        NativeFinalityFixture::start_with_explicit_parameters("portable-native-fixture");
    let header = consensus.next_header();
    let height = header.height.get();
    let receipts: Vec<_> = wallets
        .iter()
        .enumerate()
        .flat_map(|(group, &(c, count))| {
            (0..count).map(move |ordinal| {
                let mut request_id = [0x45; 32];
                let mut transaction_hash = [0x56; 32];
                request_id[30] ^= u8::try_from(group).expect("isolated fixture wallet count");
                request_id[31] ^= ordinal;
                transaction_hash[30] ^= u8::try_from(group).expect("isolated fixture wallet count");
                transaction_hash[31] ^= ordinal;
                KagemushaWalletLoadReceiptV1 {
                    version: 1,
                    scheme_id: c.body[2..34].try_into().unwrap(),
                    asset_digest: c.body[34..66].try_into().unwrap(),
                    wallet_id: c.body[66..98].try_into().unwrap(),
                    request_id,
                    ordinal: u128::from(ordinal),
                    amount: 100,
                    online_charge: 0,
                    charge_quote: [0; 32],
                    transaction_hash,
                    block_height: height,
                    payer_account_digest: c.body[98..130].try_into().unwrap(),
                }
            })
        })
        .collect();
    let events: Vec<EventBox> = receipts
        .iter()
        .map(|receipt| {
            KagemushaLoadCommittedV1::from_receipt(receipt)
                .map(|event| EventBox::Data(DataEvent::KagemushaLoadCommitted(event).into()))
                .map_err(|e| Error::Rejected(e.to_string()))
        })
        .collect::<Result<_>>()?;
    let tree: MerkleTree<EventBox> = events.iter().map(HashOf::new).collect();
    let block = consensus.block_with_submitted_work(header);
    let proof = consensus.certify_with_events(block, &events);
    let certificate = SumeragiCommitCertificateV1::from_proof(&proof)
        .map_err(|e| Error::Rejected(e.to_string()))?;
    receipts
        .into_iter()
        .enumerate()
        .map(|(i, receipt)| {
            let finality = KagemushaWalletLoadFinalityV1 {
                version: 1,
                receipt_digest: receipt
                    .receipt_digest()
                    .map_err(|e| Error::Rejected(e.to_string()))?,
                certificate: certificate.clone(),
                event_proof: tree
                    .get_proof(i as u32)
                    .ok_or(Error::Malformed("fixture Load event"))?,
            };
            Ok((receipt, finality))
        })
        .collect()
}

fn load_from_receipt(
    input: &crate::bootstrap::Inputs,
    receipt: &KagemushaWalletLoadReceiptV1,
    finality: &KagemushaWalletLoadFinalityV1,
    insert: impl FnOnce(Fp, Fp) -> (crate::indexed_map::InsertWitness<32>, Fp),
) -> Result<ExactOperationWitness> {
    let c = &input.credential;
    let ordinary = receipt
        .transcript()
        .map_err(|e| Error::Rejected(e.to_string()))?;
    let digest = crate::load::ordinary_digest(&ordinary);
    let recovery_value = iroha_pasta::poseidon::hash_with_domain(
        crate::load::RECOVERY_DOMAIN,
        &[
            Fp::from_u128(receipt.ordinal),
            digest,
            Fp::from_u128(receipt.amount),
        ],
    );
    let (recovery, root) = insert(
        Fp::from_u128(1u128 << 127).double() + Fp::from_u128(receipt.ordinal),
        recovery_value,
    );
    let mut after = input.core;
    after[9] += Fp::from_u128(receipt.amount);
    after[11] += Fp::ONE;
    after[13] += Fp::ONE;
    after[19] = root;
    after[29] += Fp::ONE;
    let mut fields = input.statement;
    fields[8] = after[0];
    fields[9] = after[11];
    fields[10] = after[13];
    fields[11] = after[22];
    fields[12..14].fill(Fp::ZERO);
    fields[14] = crate::monetary_state::commitment(&input.core, &input.rest);
    fields[15] = crate::monetary_state::commitment(&after, &input.rest);
    fields[16] = Fp::from(2);
    fields[17] = digest;
    fields[18] = Fp::from_u128(receipt.ordinal);
    fields[19] = Fp::from_u128(receipt.amount);
    fields[20..].fill(Fp::ZERO);
    Ok(ExactOperationWitness::Load {
        step: Box::new(crate::load::Witness {
            before_core: input.core,
            before_rest: input.rest,
            after_core: after,
            after_rest: input.rest,
            credential: c.clone(),
            ordinary,
            statement: fields,
            receipt: unsigned_receipt(c, &fields, Fp::ZERO),
            recovery,
        }),
        receipt_original: receipt
            .to_canonical_bytes()
            .map_err(|e| Error::Rejected(e.to_string()))?
            .into(),
        finality_original: finality
            .to_canonical_bytes()
            .map_err(|e| Error::Rejected(e.to_string()))?
            .into(),
    })
}

#[cfg(test)]
#[path = "native_control_lifecycle_tests.rs"]
mod control_lifecycle;

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLoadReceiptV1;

    #[test]
    #[ignore = "compares every public fixed-row commitment of the signed device bundle"]
    fn signed_fixed_row_prefixes_match_dense_commitments() {
        use crate::ipa::{Aff, F, Gens};
        use crate::r1cs::Circuit;
        use crate::uniform::UniformCircuit;
        use iroha_pasta::PastaCurve;
        use iroha_pasta::msm::{MemoryBudget, msm_public};

        fn check<C: PastaCurve>(program: &UniformCircuit<F<C>>, gens: &Gens<C>, kind: usize) {
            let shape = &program.shape;
            let count = program.fixed_rows(shape) - program.wallet_rows();
            let active = shape.active_cols();
            let expanded = program.fixed_values(shape);
            assert_eq!(expanded.len(), count * shape.cols());
            let lengths: Vec<_> = (0..count)
                .map(|k| program.fixed_commitment_prefix(shape, k).len())
                .collect();
            let dense = || -> Vec<Aff<C>> {
                expanded
                    .chunks_exact(shape.cols())
                    .map(|row| {
                        msm_public::<C>(&row[..active], &gens.g[..active], MemoryBudget::DEFAULT)
                            .unwrap()
                            .to_affine()
                    })
                    .collect()
            };
            let prefix = || crate::spartan::fixed_commitments(shape, gens, program);
            let time = |f: &dyn Fn() -> Vec<Aff<C>>| {
                let start = std::time::Instant::now();
                let result = f();
                (result, start.elapsed().as_micros())
            };
            for prefix_first in [false, true] {
                let (reference, actual) = if prefix_first {
                    let actual = time(&prefix);
                    (time(&dense), actual)
                } else {
                    (time(&dense), time(&prefix))
                };
                assert_eq!(reference.0, actual.0);
                eprintln!(
                    "signed fixed rows {} kind={kind} rows={count} cols={} active={active} prefix_lengths={lengths:?} prefix_first={prefix_first} dense_us={} prefix_us={}",
                    shape.label,
                    shape.cols(),
                    reference.1,
                    actual.1
                );
            }
        }

        let path = std::path::PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").unwrap(),
        );
        let parameters = install_test_bundle(&path).unwrap();
        for (k, program) in parameters.inner.programs.iter().enumerate() {
            check(&program.primary, &parameters.inner.generators.p, k);
            check(&program.secondary, &parameters.inner.generators.s, k);
        }
    }

    #[test]
    fn load_fixture_verifies_exact_receipt_height_and_event() {
        let chain = chain(&crate::ipa::Gens::<iroha_pasta::Eq>::new(4096));
        let bootstrap = ExactOperationWitness::Bootstrap(Box::new(BootstrapWitness {
            scheme: chain.sender_context.root.scheme,
            root: chain.sender_context.root.root.clone(),
            relation: chain.sender_context.relation,
            input: chain.sender_bootstrap,
        }));
        let load = load100(&bootstrap).expect("actual fixture Load");
        let ExactOperationWitness::Load {
            step,
            receipt_original,
            finality_original,
        } = &load
        else {
            unreachable!()
        };
        let receipt = KagemushaWalletLoadReceiptV1::decode_canonical(&receipt_original).unwrap();
        let evidence = KagemushaWalletLoadFinalityV1::decode_canonical(&finality_original).unwrap();
        let fixture = NativeFinalityFixture::new_with_explicit_parameters();
        let mut verifier = SumeragiCommitVerifierV1::new(&fixture.verifier()).unwrap();
        evidence
            .verify_with(&mut verifier, &receipt)
            .expect("real checkpoint-rooted BLS and exact event inclusion");
        assert_eq!(receipt.block_height, 2);
        assert_eq!(step.ordinary, receipt.transcript().unwrap());
        assert_eq!(step.ordinary, chain.load.ordinary);
        assert_eq!(step.after_core, chain.load.after_core);
        assert_eq!(step.after_rest, chain.load.after_rest);
        let mut changed = receipt;
        changed.block_height += 1;
        let mut changed_evidence = evidence;
        changed_evidence.receipt_digest = changed.receipt_digest().unwrap();
        let mut fresh = SumeragiCommitVerifierV1::new(&fixture.verifier()).unwrap();
        let error = changed_evidence
            .verify_with(&mut fresh, &changed)
            .unwrap_err();
        assert!(
            error.to_string().contains("certificate height differs"),
            "{error}"
        );
    }

    /// `chain_fixture` builds its two-wallet Send independently and its own
    /// tests prove that Send against the complete relation. A fixture Send10
    /// to another wallet must reproduce it: the send chain and the statement
    /// name the Request's receiver wallet, not the payer's.
    #[test]
    fn send10_to_another_wallet_matches_the_independent_chain_fixture() {
        let chain = chain(&crate::ipa::Gens::<iroha_pasta::Eq>::new(4096));
        let bootstrap = ExactOperationWitness::Bootstrap(Box::new(BootstrapWitness {
            scheme: chain.sender_context.root.scheme,
            root: chain.sender_context.root.root.clone(),
            relation: chain.sender_context.relation,
            input: chain.sender_bootstrap.clone(),
        }));
        let load = load100(&bootstrap).unwrap();
        let receiver = &chain.receiver_bootstrap.credential;
        assert_eq!(
            request_to(&load, receiver).unwrap(),
            chain.send.request.body.to_vec()
        );
        let send = send10_to(&load, receiver, chain.send.request.signature).unwrap();
        let ExactOperationWitness::Send(step) = &send else {
            unreachable!()
        };
        assert_eq!(step.request, chain.send.request);
        assert_eq!(step.before_core, chain.send.before_core);
        assert_eq!(step.before_rest, chain.send.before_rest);
        assert_eq!(step.after_core, chain.send.after_core);
        assert_eq!(step.after_rest, chain.send.after_rest);
        // The chain fixture states a wider time interval (upper 120); the
        // controls-off device Send states its single floor (110).
        assert_eq!(step.statement[..25], chain.send.statement[..25]);
        assert_eq!(step.statement[18..20], chain.receiver_bootstrap.core[5..7]);
        assert_ne!(step.statement[18..20], step.before_core[5..7]);
    }

    #[test]
    #[ignore = "requires the three-mode fixed-point signed program bundle"]
    fn signed_time_anchor_review_from_bundle() {
        let path = std::path::PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").unwrap(),
        );
        let read = |name: &str| std::fs::read(path.join(name)).unwrap();
        let parameters = install(
            &read("program-bundle.norito"),
            &read("parameter-manifest.norito"),
            read("parameter-signature.bin").try_into().unwrap(),
        )
        .unwrap();
        let engine = NativeEngine::default();
        let account = iroha_data_model::account::AccountId::new(
            "ed0120D75A980182B10AB7D54BFED3C964073A0EE172F3DAA62325AF021A68F707511A"
                .parse()
                .unwrap(),
        );
        let (key, boot, marker) = registered_bootstrap(&parameters, &vector_asset(), &account);
        let ExactOperationWitness::Bootstrap(b) = &boot else {
            unreachable!()
        };
        let origin = engine.enrollment_origin(b, marker, &parameters).unwrap();
        let prepared = engine.prepare(&boot, &origin, &parameters).unwrap();
        let signed = sign_selected(&prepared, &key.d, "signed floor test bootstrap").unwrap();
        let enrolled = engine.finalize(prepared, &signed, &parameters).unwrap();
        let load = load100(&boot).unwrap();
        let prepared = engine.prepare(&load, enrolled.head(), &parameters).unwrap();
        let signed = sign_selected(&prepared, &key.d, "signed floor test Load100").unwrap();
        let loaded = engine.finalize(prepared, &signed, &parameters).unwrap();
        let ExactOperationWitness::Load {
            step: load_step, ..
        } = &load
        else {
            unreachable!()
        };
        let step = crate::control::tests::recursive_refresh(
            &load_step.after_core,
            &load_step.after_rest,
            loaded.head().profile(),
            &key,
            &b.input,
        );
        let mut changed = step.clone();
        changed.authority.anchor.signature[3] ^= 1;
        assert!(
            engine
                .prepare(
                    &ExactOperationWitness::RefreshTimeAnchor(Box::new(changed)),
                    loaded.head(),
                    &parameters
                )
                .is_err()
        );
        let mut jumped = step.clone();
        jumped.after_core[28] += Fp::ONE;
        assert!(
            engine
                .prepare(
                    &ExactOperationWitness::RefreshTimeAnchor(Box::new(jumped)),
                    loaded.head(),
                    &parameters
                )
                .is_err()
        );
        let expected_anchor = step.after_rest[5].to_repr();
        let expected_floor = step.after_core[28].to_repr();
        let signed_time = crate::time_anchor::issuer_time(&step.authority.anchor);
        let operation = ExactOperationWitness::RefreshTimeAnchor(Box::new(step));
        let original = operation.encode().unwrap();
        assert_eq!(
            ExactOperationWitness::decode(&original)
                .unwrap()
                .encode()
                .unwrap(),
            original
        );
        let mut trailing = original.clone();
        trailing.push(0);
        assert!(ExactOperationWitness::decode(&trailing).is_err());
        let prepared = engine
            .prepare(&operation, loaded.head(), &parameters)
            .unwrap();
        let capsule = prepared.capsule().clone();
        let review = prepared.review_bytes().unwrap();
        assert_eq!(review.len(), 243);
        assert_eq!(&review[..3], &[2, 0, 7]);
        assert_eq!(&review[3..35], capsule.scheme());
        assert_eq!(&review[35..67], capsule.wallet());
        assert_eq!(&review[67..99], capsule.operation_id());
        assert_eq!(&review[99..131], prepared.capsule_digest());
        assert_eq!(&review[131..163], &expected_anchor);
        assert_eq!(&review[163..171], &signed_time.to_le_bytes());
        assert_eq!(&review[171..179], &expected_floor[..8]);
        assert_eq!(&review[179..211], capsule.predecessor());
        assert_eq!(&review[211..243], capsule.successor());
        assert_eq!(
            engine
                .resume(&capsule, &parameters)
                .unwrap()
                .review_bytes()
                .unwrap(),
            review
        );
        engine.before_selection(&capsule, &parameters).unwrap();
        let signed = sign_selected(&prepared, &key.d, "signed floor test refresh").unwrap();
        let completed = engine.finalize(prepared, &signed, &parameters).unwrap();
        assert_eq!(&completed.head().profile()[62..64], &[Fp::ZERO, Fp::ONE]);
        let verified = engine
            .verify_completion(&capsule, completed.completion(), &parameters)
            .unwrap();
        assert_eq!(
            verified.completion().encode().unwrap(),
            completed.completion().encode().unwrap()
        );
        assert!(completed.completion().output_part(1).unwrap().is_empty());
        assert!(
            engine
                .prepare(&operation, completed.head(), &parameters)
                .is_err()
        );
        let ExactOperationWitness::RefreshTimeAnchor(refresh) = &operation else {
            unreachable!()
        };
        engine::test_unload_claim(
            &parameters,
            completed.head(),
            refresh,
            load_step,
            &key,
            account,
        );
        eprintln!(
            "signed TimeAnchor v2 review {} bytes, signed time {}, resulting floor {}, exact completion {} bytes",
            review.len(),
            signed_time,
            u64::from_le_bytes(expected_floor[..8].try_into().unwrap()),
            completed.completion().encode().unwrap().len()
        );
    }

    #[test]
    #[ignore = "requires a signed device bundle and its two-wallet Send and Receive originals"]
    fn software_peer_approval_cannot_authorize_the_device_send() {
        let path = |name: &str| std::path::PathBuf::from(std::env::var_os(name).unwrap());
        let bundle = path("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS");
        let wallet = path("KAGEMUSHA_SPARTAN_DEVICE_ROOT");
        let read = |dir: &std::path::Path, name: &str| std::fs::read(dir.join(name)).unwrap();
        let params = AuthenticatedParameters::install(
            &read(&bundle, "program-bundle.norito"),
            &read(&bundle, "parameter-manifest.norito"),
            read(&bundle, "parameter-signature.bin").try_into().unwrap(),
            &scheme(),
            SumeragiCommitVerifierV1::new(
                &NativeFinalityFixture::new_with_explicit_parameters().verifier(),
            )
            .unwrap(),
        )
        .unwrap();
        let device = NativeEngine::default();
        let software = NativeEngine::default();
        let outgoing = device
            .verify_payment(&read(&wallet, "complete-payment.bin"), &params)
            .unwrap();
        let incoming = software
            .verify_payment(&read(&wallet, "incoming-payment.bin"), &params)
            .unwrap();
        let counterparty = Counterparty::new(&params, outgoing.payer()).unwrap();
        assert!(Arc::ptr_eq(&params.inner, &counterparty.parameters.inner));
        assert!(!Arc::ptr_eq(
            &params.installation,
            &counterparty.parameters.installation
        ));
        let device_capsule = RecoveryCapsule::decode(
            &std::fs::read(path("KAGEMUSHA_SPARTAN_DEVICE_SEND_CAPSULE")).unwrap(),
            &scheme().scheme_id(),
        )
        .unwrap();
        let device_send = device.resume(&device_capsule, &params).unwrap();
        let receipt = HardwareAdvanceReceipt::verify_selected(
            &device_send,
            &outgoing.receipt().body,
            outgoing.receipt().signature,
        )
        .unwrap();
        assert_eq!(device_capsule.kind(), 3);
        assert!(matches!(
            device.recheck_selection(&device_send, &params),
            Err(Error::AuthorityMismatch(
                "protected Send review confirmation unavailable"
            ))
        ));
        assert!(matches!(
            device.require_selected_debit(&device_send, [1; 32], &params),
            Err(Error::AuthorityMismatch(
                "protected Send review confirmation unavailable"
            ))
        ));
        assert!(matches!(
            counterparty.sign(&device_send),
            Err(Error::AuthorityMismatch(
                "software fixture counterparty preparation"
            ))
        ));
        assert!(matches!(
            counterparty.finalize(&software, device_send, &receipt),
            Err(Error::AuthorityMismatch(
                "software fixture counterparty preparation"
            ))
        ));
        let again = device.resume(&device_capsule, &params).unwrap();
        assert!(matches!(
            device.finalize(again, &receipt, &params),
            Err(Error::AuthorityMismatch(
                "protected Send review confirmation unavailable"
            ))
        ));

        let peer_capsule = RecoveryCapsule::decode(
            &read(&wallet, "counterparty-receive-capsule.norito"),
            &scheme().scheme_id(),
        )
        .unwrap();
        let peer_received = software
            .resume(&peer_capsule, &counterparty.parameters)
            .unwrap();
        let record = CompletionRecord::decode(
            &read(&wallet, "counterparty-receive-completion.norito"),
            peer_capsule.wallet(),
        )
        .unwrap();
        let held = software
            .verify_staged_completion(&peer_received, &record, &counterparty.parameters)
            .unwrap();
        let origin =
            SendOrigin::after_receive(&peer_received.witness, held.head().profile()).unwrap();
        let back =
            send10_with_request(&origin, outgoing.payer(), incoming.request().clone()).unwrap();
        let peer_send = software
            .prepare(&back, held.head(), &counterparty.parameters)
            .unwrap();
        let selected = software
            .prepare_selection(peer_send.capsule(), &counterparty.parameters)
            .unwrap();
        software
            .require_selected_debit(&selected, [2; 32], &counterparty.parameters)
            .unwrap();
        assert!(matches!(
            device.recheck_selection(&selected, &params),
            Err(Error::AuthorityMismatch("resumed selection authority"))
        ));
        assert!(matches!(
            device.require_selected_debit(&selected, [2; 32], &params),
            Err(Error::AuthorityMismatch(
                "protected Send review confirmation unavailable"
            ))
        ));
        let receipt = counterparty.sign(&selected).unwrap();
        let peer_review = software
            .resume(selected.capsule(), &counterparty.parameters)
            .unwrap();
        assert!(matches!(
            device.finalize(peer_review, &receipt, &params),
            Err(Error::AuthorityMismatch(
                "protected Send review confirmation unavailable"
            ))
        ));
        let completed = counterparty
            .finalize(&software, selected, &receipt)
            .unwrap();
        let payment = device
            .verify_payment(&completed.completion().output_part(1).unwrap(), &params)
            .unwrap();
        assert_eq!(payment.payer().body, counterparty.credential().body);
        assert_eq!(payment.request().body, incoming.request().body);
    }

    /// Two software-signed wallets independently install the same authenticated
    /// program bundle. A loads 100, sends 10 to B, and receives the 10 back.
    /// Each recipient first sees the released Payment through its own verifier.
    /// The total starts before both installations and ends after A's final Receive.
    #[test]
    #[ignore = "requires the authenticated full-backend-chain/native-device bundle"]
    fn two_wallet_round_trip_from_bundle() {
        two_wallet_round_trip(Flow::Plain);
    }

    struct ProvenExchange {
        payer: iroha_data_model::account::AccountId,
        receiver: iroha_data_model::account::AccountId,
        payer_credential: Vec<u8>,
        receiver_credential: Vec<u8>,
        open: Vec<u8>,
        payment_original: Vec<u8>,
        status: Vec<u8>,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum FirstLeg {
        Report,
        Measure,
    }

    impl FirstLeg {
        fn timed<T>(self, stage: &str, work: impl FnOnce() -> T) -> T {
            if self != Self::Measure {
                return work();
            }
            let start = std::time::Instant::now();
            let result = work();
            self.record(stage, start.elapsed(), None);
            result
        }

        // Sample only after the monotonic timer stops. VmHWM is the process
        // high-water mark since launch, including both installed wallets. Do
        // not reset it between operations or label it as per-proof allocation.
        fn record(self, stage: &str, wall: std::time::Duration, proof: Option<[u128; 3]>) {
            if self != Self::Measure {
                return;
            }
            let sample = crate::prof::measured::sample();
            let peak = match sample.rss_peak {
                0 => "unavailable".to_owned(),
                n => n.to_string(),
            };
            let detail = match proof {
                Some([prepare, sign, finalize]) => format!(
                    " prepare_us={prepare} software_receipt_us={sign} finalize_us={finalize}"
                ),
                None => String::new(),
            };
            eprintln!(
                "spartan_first_leg stage={stage} wall_us={} process_vm_hwm_bytes={peak}{detail}",
                wall.as_micros()
            );
        }
    }

    // Independent installations under the fixture genesis, with a real linked
    // proof on every transition. Only the reproducible report vectors fix entropy.
    fn prove_first_leg(
        release: &std::path::Path,
        scope: &KagemushaWalletAssetScopeV1,
        run: FirstLeg,
    ) -> ProvenExchange {
        use crate::native::engine::test_schedule;
        use iroha_data_model::account::AccountId;
        use std::time::Instant;

        let wallet_a = run.timed("install_payer", || install_test_bundle(release).unwrap());
        // The ignored lib-test uses the same isolated software Send approval
        // as two_wallet_round_trip. An installed app never takes this path.
        #[cfg(target_os = "android")]
        let wallet_a = if run == FirstLeg::Measure {
            AuthenticatedParameters {
                confirmation: ConfirmationScope::FixtureSend,
                ..wallet_a
            }
        } else {
            wallet_a
        };
        let wallet_b = run.timed("install_receiver", || install_test_bundle(release).unwrap());
        let (engine_a, engine_b) = (NativeEngine::default(), NativeEngine::default());
        let advance = |engine: &NativeEngine,
                       parameters: &AuthenticatedParameters,
                       sign: &dyn Fn(&PreparedOperation) -> Result<HardwareAdvanceReceipt>,
                       head: &VerifiedWalletHead,
                       witness: &ExactOperationWitness,
                       label: &str,
                       entropy: &[u8]| {
            let start = Instant::now();
            let prepared = engine.prepare(witness, head, parameters).unwrap();
            let ready = Instant::now();
            let receipt = sign(&prepared).unwrap();
            if run == FirstLeg::Report {
                test_schedule::fix_next_entropy(*blake3::hash(entropy).as_bytes());
            }
            let signed = Instant::now();
            let result = engine
                .finalize_selected(prepared, &receipt, parameters)
                .unwrap();
            let end = Instant::now();
            run.record(
                label,
                end - start,
                Some([
                    (ready - start).as_micros(),
                    (signed - ready).as_micros(),
                    (end - signed).as_micros(),
                ]),
            );
            result
        };

        // A: the payer, enrolled for the registered asset and a canonical
        // account (RFC 8032 test 1 public key; B holds the test 2 key).
        let payer = AccountId::new(
            "ed0120D75A980182B10AB7D54BFED3C964073A0EE172F3DAA62325AF021A68F707511A"
                .parse()
                .unwrap(),
        );
        let receiver = Counterparty::software_account();
        let (a_key, a_bootstrap, a_marker) = run.timed("issue_payer", || {
            registered_bootstrap(&wallet_a, scope, &payer)
        });
        let a_sign = |prepared: &PreparedOperation| {
            sign_selected(
                prepared,
                &a_key.d,
                "installed Activation fixture wallet receipt",
            )
        };
        let ExactOperationWitness::Bootstrap(a_input) = &a_bootstrap else {
            unreachable!()
        };
        let a_origin = engine_a
            .enrollment_origin(a_input, a_marker, &wallet_a)
            .unwrap();
        let (_, a_enrolled) = advance(
            &engine_a,
            &wallet_a,
            &a_sign,
            &a_origin,
            &a_bootstrap,
            "bootstrap_payer",
            b"report vectors A Bootstrap",
        );
        let a_load = run.timed("certify_load", || load100(&a_bootstrap).unwrap());
        let (_, a_loaded) = advance(
            &engine_a,
            &wallet_a,
            &a_sign,
            a_enrolled.head(),
            &a_load,
            "load",
            b"report vectors A Load100",
        );

        // B: the receiver under A's scheme and asset makes the Request; A pays it.
        let b = run.timed("issue_receiver", || {
            Counterparty::new(&wallet_b, a_bootstrap.credential()).unwrap()
        });
        let b_sign = |prepared: &PreparedOperation| b.sign(prepared);
        let b_origin = b.origin(&engine_b, &wallet_b).unwrap();
        let (_, b_enrolled) = advance(
            &engine_b,
            &wallet_b,
            &b_sign,
            &b_origin,
            b.bootstrap(),
            "bootstrap_receiver",
            b"report vectors B Bootstrap",
        );
        let (open, request_signature) = run.timed("issue_request", || {
            let request = request_to(&a_load, b.credential()).unwrap();
            let signature = b.sign_request(&request).unwrap();
            (b.open_request_wire(&request, signature).unwrap(), signature)
        });
        let quote = run.timed("verify_request", || {
            engine_a
                .authenticate_open_request_peer(&open, &wallet_a)
                .unwrap()
        });
        let send = run.timed("send_witness", || {
            send10_to(&a_load, b.credential(), request_signature).unwrap()
        });
        let (_, sent) = advance(
            &engine_a,
            &wallet_a,
            &a_sign,
            a_loaded.head(),
            &send,
            "send",
            b"report vectors A Send10 to B",
        );
        let payment_original = sent.completion().output_part(1).unwrap();

        // B verifies the exact Payment, receives it and releases its CreditStatus.
        let payment = run.timed("verify_incoming_payment", || {
            engine_b
                .verify_payment(&payment_original, &wallet_b)
                .unwrap()
        });
        let receive = run.timed("receive_witness", || {
            receive_from(
                b.bootstrap(),
                b.bootstrap(),
                b_enrolled.head().profile(),
                &payment,
            )
            .unwrap()
        });
        let (b_receive, received) = advance(
            &engine_b,
            &wallet_b,
            &b_sign,
            b_enrolled.head(),
            &receive,
            "receive",
            b"report vectors B Receive",
        );
        let status = run.timed("encode_credit_status", || {
            engine_b
                .encode_credit_status_peer(
                    b_receive.capsule(),
                    received.completion(),
                    &open,
                    &payment,
                    &wallet_b,
                )
                .unwrap()
        });

        let original =
            |credential: &Credential| [credential.body.as_slice(), &credential.signature].concat();
        let payer_credential = original(a_bootstrap.credential());
        let receiver_credential = original(b.credential());
        assert!(original(payment.payer()) == payer_credential);
        assert!(quote.receiver_credential == receiver_credential);
        let sent_payment = run.timed("verify_outgoing_payment", || {
            engine_a
                .verify_payment(&payment_original, &wallet_a)
                .unwrap()
        });
        let verdict = run.timed("verify_credit_status", || {
            engine_a
                .verify_credit_status_peer(&status, &open, &sent_payment, &wallet_a)
                .unwrap()
        });
        assert_eq!(verdict, VerifiedCreditStatus::Credited);
        ProvenExchange {
            payer,
            receiver,
            payer_credential,
            receiver_credential,
            open,
            payment_original,
            status,
        }
    }

    // Both modes produce the same real, fresh proofs. Only the export test
    // writes public originals. The measurement excludes file output.
    fn measured_first_leg(release: &std::path::Path) -> ProvenExchange {
        // Exclude the test allocator's accounting overhead, as in measurement_run.
        crate::prof::counted::stop();
        let run = FirstLeg::Measure;
        eprintln!("spartan_first_leg approvals=software_fixture proof_entropy=os wallets=2");
        let exchange = run.timed("total", || {
            let scope = run.timed("asset_scope", vector_asset);
            prove_first_leg(release, &scope, run)
        });
        eprintln!(
            "spartan_first_leg credited=true request_bytes={} payment_bytes={} status_bytes={}",
            exchange.open.len(),
            exchange.payment_original.len(),
            exchange.status.len()
        );
        exchange
    }

    /// Run alone in a fresh process. This measures native Spartan linked proofs
    /// and verification, with test-only funding and software approval. The
    /// independent ML-DSA measurements and protected custody are outside it.
    #[test]
    #[ignore = "proves five operations in memory using an isolated signed test bundle"]
    fn measure_spartan_pq_first_leg() {
        let release = std::path::PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").unwrap(),
        );
        drop(measured_first_leg(&release));
    }

    /// Produce public IPM1 originals for the separate native ML-DSA integration
    /// test. The fixture issuer, Load event and software signing keys are test
    /// inputs. Neither private keys nor any custody frames cross this boundary.
    #[test]
    #[ignore = "requires signed four-kind test artifacts and a new PQ originals directory"]
    fn export_spartan_pq_exchange() {
        use std::{fs, io::Write as _, path::PathBuf};

        let release =
            PathBuf::from(std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").unwrap());
        let output = PathBuf::from(std::env::var_os("KAGEMUSHA_SPARTAN_PQ_ORIGINALS").unwrap());
        fs::create_dir(&output).expect("new PQ originals directory");
        let manifest = fs::read(release.join("parameter-manifest.norito")).unwrap();
        assert!(!AuthenticatedParameters::is_five_manifest(&manifest));
        let exchange = measured_first_leg(&release);
        let scope = vector_asset();
        for (credential, account) in [
            (&exchange.payer_credential, &exchange.payer),
            (&exchange.receiver_credential, &exchange.receiver),
        ] {
            let fields = NativeEngine::credential_original_fields(credential).unwrap();
            assert_eq!(fields.scheme_id, scheme().scheme_id());
            assert_eq!(fields.asset_digest, scope.asset_digest());
            assert_eq!(
                fields.account_digest,
                kagemusha_wallet_account_digest_v1(account).unwrap()
            );
        }

        // Reframe the opposite verdict with valid IPM1 hashes. A new endorsement
        // cannot turn the real credited membership proof into a burn proof.
        let mut altered = crate::payment_wire::decode_peer_payload(
            4,
            &exchange.status,
            MAX_EXCHANGE_REPORT_CREDIT_STATUS_BYTES,
        )
        .unwrap()
        .to_vec();
        assert_eq!(altered[8], 0);
        altered[8] = 1;
        let invalid = crate::payment_wire::encode_peer_payload(4, &altered);
        for (name, bytes) in [
            ("request.bin", exchange.open),
            ("payment.bin", exchange.payment_original),
            ("credit-status.bin", exchange.status),
            ("invalid-credit-status.bin", invalid),
            ("payer.credential", exchange.payer_credential),
            ("receiver.credential", exchange.receiver_credential),
        ] {
            let mut file = fs::File::create_new(output.join(name)).expect(name);
            file.write_all(&bytes).unwrap();
            file.sync_all().unwrap();
            eprintln!("public Spartan original {name}: {} B", bytes.len());
        }
    }

    /// Public test vectors for a service that verifies offline exchange reports
    /// (`ExchangeReportVerifier`): the first leg of the two-wallet round trip,
    /// with A enrolled for the release's registered asset and a canonical account.
    ///
    /// `KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS` names the output folder of
    /// `qualify_wallet_program_release_from_compiled_bundle` (it also holds the
    /// device-bundle files). A loads 100 and sends 10 to B; B verifies the
    /// Payment and receives it. `KAGEMUSHA_SPARTAN_TEST_OUTPUT`, a new folder,
    /// receives B's open Request, the Payment and B's CreditStatus exactly as
    /// the wallets hold them, both parties' Taira I105 account literals and the
    /// release's public scheme, asset scope and World installation. Each
    /// finalization runs under a fixed entropy, as in the measured round trips.
    /// Before anything is written, the vectors must pass the service verifier
    /// built from that World installation alone.
    #[test]
    #[ignore = "requires a signed five-kind release folder; writes exchange report vectors"]
    fn exports_one_exchange_for_report_verifiers() {
        use crate::native::{
            CredentialIssuerParameters, ExchangeReportDelivery, ExchangeReportVerifier,
            ProgramProfileV2,
        };
        use iroha_data_model::{
            account::AccountId, isi::kagemusha_wallet::spartan::InstallKagemushaSpartanProgramsV1,
        };
        let env = |name: &str| {
            std::path::PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name}")))
        };
        let release = env("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS");
        let output = env("KAGEMUSHA_SPARTAN_TEST_OUTPUT");
        let read = |name: &str| std::fs::read(release.join(name)).expect(name);

        // The release's public originals: the fixture scheme, the shared
        // vectors' asset scope and the World installation of this bundle.
        let scheme = scheme();
        let scope = vector_asset();
        let asset = scope.asset_digest();
        let world_original = read("selected-world-install.norito");
        let world: InstallKagemushaSpartanProgramsV1 = norito::decode_from_bytes_with_limits(
            &world_original,
            norito::canonical_decode_limits(world_original.len()),
        )
        .unwrap();
        assert_eq!(
            read("registered-scheme.norito"),
            scheme.to_canonical_bytes().unwrap()
        );
        assert_eq!(
            read("asset-scope.norito"),
            norito::encode_canonical(&scope).unwrap()
        );
        assert_eq!(
            (world.scheme, world.asset),
            (scheme.scheme_id(), asset),
            "the World installation's scope"
        );
        assert!(
            world.programs == read("program-bundle.norito"),
            "the World programs"
        );
        assert_eq!(world.manifest, read("parameter-manifest.norito"));
        assert_eq!(world.signature.as_slice(), read("parameter-signature.bin"));
        assert_eq!(
            world.manifest_digest.as_slice(),
            read("world-manifest-digest.bin")
        );

        let ProvenExchange {
            payer,
            receiver,
            open,
            payment_original,
            status,
            ..
        } = prove_first_leg(&release, &scope, FirstLeg::Report);

        // The service verifier built from the World installation alone
        // authenticates both reports and their signed facts.
        let header = ProgramProfileV2::authenticate_manifest_header(
            &world.manifest,
            &world.signature,
            &world.manifest_digest,
            &scheme,
        )
        .unwrap();
        let issuer = CredentialIssuerParameters::from_five_manifest(&header, &scheme).unwrap();
        let verifier =
            ExchangeReportVerifier::from_five_programs(&issuer, &header, &scheme, &world.programs)
                .unwrap();
        let receipt = verifier
            .verify(&asset, &open, &payment_original, Some(&status))
            .unwrap();
        let account = |id: &AccountId| kagemusha_wallet_account_digest_v1(id).unwrap();
        assert_eq!(
            receipt.delivery(),
            ExchangeReportDelivery::ReceiverSignedReceive
        );
        assert_eq!((receipt.amount(), receipt.fee()), (10, 0));
        assert_eq!(receipt.payer_account_digest(), &account(&payer));
        assert_eq!(receipt.receiver_account_digest(), &account(&receiver));
        assert_eq!(receipt.receiver_account(), &receiver);
        let paid = verifier
            .verify(&asset, &open, &payment_original, None)
            .unwrap();
        assert_eq!(paid.delivery(), ExchangeReportDelivery::NotReported);
        assert_eq!(paid.credit_id(), receipt.credit_id());

        std::fs::create_dir_all(&output).unwrap();
        for (name, bytes) in [
            ("request.bin", open),
            ("payment.bin", payment_original),
            ("credit-status.bin", status),
            (
                "payer-account.txt",
                payer.to_i105_for_discriminant(369).unwrap().into_bytes(),
            ),
            (
                "receiver-account.txt",
                receiver.to_i105_for_discriminant(369).unwrap().into_bytes(),
            ),
            (
                "registered-scheme.norito",
                scheme.to_canonical_bytes().unwrap(),
            ),
            (
                "asset-scope.norito",
                norito::encode_canonical(&scope).unwrap(),
            ),
            ("selected-world-install.norito", world_original),
        ] {
            use std::io::Write as _;
            let mut file = std::fs::File::create_new(output.join(name)).expect(name);
            file.write_all(&bytes).unwrap();
            file.sync_all().unwrap();
            eprintln!(
                "report vector {name}: {} B, blake3 {}",
                bytes.len(),
                blake3::hash(&bytes).to_hex()
            );
        }
    }

    /// Two wallets at once on one installation's programs, each through its
    /// Bootstrap and its Load: a Load wires while the other may have let
    /// the installed tapes go, and every operation releases the bytes it
    /// releases alone.
    #[test]
    #[ignore = "requires a signed five-kind native-device bundle"]
    fn concurrent_finalizations_on_one_installation_release_their_own_bytes() {
        fn one(parameters: &AuthenticatedParameters, who: u8) -> Result<[Vec<u8>; 2]> {
            use crate::native::engine::test_schedule;
            let engine = NativeEngine::default();
            let key = crate::full::WalletKey::labelled(if who == 0 {
                "concurrent fixture wallet 0"
            } else {
                "concurrent fixture wallet 1"
            });
            let challenge = KagemushaWalletEnrollmentChallengeV1 {
                version: 1,
                scheme_id: scheme().scheme_id(),
                asset_digest: [0xa1; 32],
                account_digest: [0xb2 + who; 32],
                app_policy: [0xa3; 32],
                enrollment_policy: [0xa4; 32],
                issuer_nonce: [0xa5; 32],
            };
            let sign = |prepared: &PreparedOperation| {
                sign_selected(prepared, &key.d, "concurrent fixture receipt")
            };
            let boot = bootstrap(parameters, &challenge, &device_key(&key.q))?;
            let ExactOperationWitness::Bootstrap(input) = &boot else {
                unreachable!()
            };
            let origin = engine.enrollment_origin(
                input,
                enrollment_marker(&challenge, &device_key(&key.q))?,
                parameters,
            )?;
            let prepared = engine.prepare(&boot, &origin, parameters)?;
            let receipt = sign(&prepared)?;
            test_schedule::fix_next_entropy([0x5c + who; 32]);
            let (_, enrolled) = engine.finalize_selected(prepared, &receipt, parameters)?;
            let load = load100(&boot)?;
            let prepared = engine.prepare(&load, enrolled.head(), parameters)?;
            let receipt = sign(&prepared)?;
            test_schedule::fix_next_entropy([0x6c + who; 32]);
            let (_, loaded) = engine.finalize_selected(prepared, &receipt, parameters)?;
            Ok([
                enrolled.completion().encode()?,
                loaded.completion().encode()?,
            ])
        }
        let path = std::path::PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").expect("the bundle's folder"),
        );
        let parameters = install_test_bundle(&path).unwrap();
        let alone = [0, 1].map(|who| one(&parameters, who).unwrap());
        assert_ne!(alone[0], alone[1]);
        for round in 0..2 {
            let together = std::thread::scope(|scope| {
                let first = scope.spawn(|| one(&parameters, 0));
                let second = scope.spawn(|| one(&parameters, 1));
                [
                    first.join().unwrap().unwrap(),
                    second.join().unwrap().unwrap(),
                ]
            });
            assert!(together == alone, "round {round}");
        }
        // Every tape is back in memory; each of the six Loads restored the
        // five primary tapes at least once.
        let restores: usize = parameters
            .inner
            .programs
            .iter()
            .flat_map(|program| {
                [
                    program.primary.mounted_program(),
                    program.secondary.mounted_program(),
                ]
            })
            .map(|tape| {
                let (resident, _, restored) = tape.expect("an installed tape");
                assert!(resident);
                restored
            })
            .sum();
        eprintln!("concurrent finalizations: {restores} tape restores over six Loads");
        assert!(restores >= 2 * 5);
    }

    /// How [`two_wallet_round_trip`] finalizes.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Flow {
        /// Once, under the operating system's entropy.
        Plain,
        /// Once, under an entropy fixed by the operation's label, with its
        /// memory, CPU and released bytes reported; then A's ArchiveSent.
        Fixed,
        /// As `Fixed`, and a second time in the earlier configuration, whose
        /// completion must be the same bytes.
        Compare,
        /// Once, under the fixed entropy, on the system allocator with
        /// nothing counted or traced: the system's own account of the
        /// process around each Prepare and each finalization.
        Measured,
    }

    /// A measurement run's switches ([`crate::prof::measured`]): the
    /// allocations go uncounted to the system allocator, each request for
    /// free pages is timed, and `KAGEMUSHA_SPARTAN_NO_PAGE_REQUESTS` leaves
    /// the requests out (what they are worth; and the base's behaviour on
    /// Android, where it asks for none).
    fn measurement_run() {
        crate::prof::counted::stop();
        crate::prof::measured::time_page_requests();
        crate::prof::measured::set_page_requests(
            std::env::var_os("KAGEMUSHA_SPARTAN_NO_PAGE_REQUESTS").is_none(),
        );
        // (Android: the allocator's decay time of an application, or of a
        // shell's process, whichever the run is to stand for.)
        if let Some(seconds) = std::env::var("KAGEMUSHA_SPARTAN_DECAY_TIME")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
        {
            eprintln!(
                "measurement: allocator decay time {seconds} s, taken: {}",
                crate::prof::measured::set_decay_time(seconds)
            );
        }
    }

    /// The file of an operation's capsule in a measurement's output folder.
    fn capsule_file(label: &str) -> String {
        format!("capsule-{}.norito", label.replace(' ', "-"))
    }

    /// The round trip on the system allocator, without the memory trace
    /// (which asks for free pages itself) and without the counting: per
    /// operation the system's account of the process (resident set, its
    /// anonymous part, footprint; the kernel's own high-water marks) around
    /// Prepare and around the finalization, the requests for free pages and
    /// their time, and the digest of the completion released under the
    /// fixed entropy. With `KAGEMUSHA_SPARTAN_TEST_OUTPUT` it keeps each
    /// operation's capsule for
    /// [`a_resumed_operation_first_in_its_process_reports_the_process_memory`].
    #[test]
    #[ignore = "a measurement: requires a signed five-kind native-device bundle"]
    fn finalizations_under_fixed_entropy_report_the_process_memory() {
        two_wallet_round_trip(Flow::Measured);
    }

    /// One of wallet A's operations as a phone runs it after a restart, the
    /// first of its process: a fresh installation resumes the capsule the
    /// measured round trip kept (`KAGEMUSHA_SPARTAN_TEST_OUTPUT`; the
    /// operation is named by `KAGEMUSHA_SPARTAN_FIRST_OPERATION`, A's
    /// ArchiveSent by default) and finalizes it under the round trip's
    /// entropy for it, so it releases the round trip's bytes.
    #[test]
    #[ignore = "a measurement: requires a bundle and the capsules of the measured round trip"]
    fn a_resumed_operation_first_in_its_process_reports_the_process_memory() {
        use crate::prof::measured::Reading;
        measurement_run();
        let label = std::env::var("KAGEMUSHA_SPARTAN_FIRST_OPERATION")
            .unwrap_or_else(|_| "A ArchiveSent".to_owned());
        let kept = std::path::PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_TEST_OUTPUT").expect("the kept capsules' folder"),
        );
        let bundle = std::path::PathBuf::from(
            std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").expect("the bundle's folder"),
        );
        let reading = Reading::start();
        let parameters = install_test_bundle(&bundle).unwrap();
        eprintln!("measured installation: {}", reading.finish());
        let engine = NativeEngine::default();
        if label == "A Receive" {
            // (As the wallet does before it receives: its own verifier
            // accepts the Payment.)
            let payment = std::fs::read(kept.join("two-wallet-return-payment.ipm1")).unwrap();
            engine.verify_payment(&payment, &parameters).unwrap();
        }
        let capsule = RecoveryCapsule::decode(
            &std::fs::read(kept.join(capsule_file(&label))).unwrap(),
            &scheme().scheme_id(),
        )
        .unwrap();
        let reading = Reading::start();
        let prepared = engine.resume(&capsule, &parameters).unwrap();
        let kind = prepared.capsule().kind();
        eprintln!(
            "measured {label} (kind {kind}) resume: {}",
            reading.finish()
        );
        let key = crate::full::WalletKey::labelled("two-wallet fixture wallet A");
        let receipt =
            sign_selected(&prepared, &key.d, "two-wallet fixture wallet A receipt").unwrap();
        crate::native::engine::test_schedule::fix_next_entropy(
            *blake3::hash(label.as_bytes()).as_bytes(),
        );
        let reading = Reading::start();
        let finalized = engine.finalize_selected(prepared, &receipt, &parameters);
        let reading = reading.finish();
        let (_, completed) = finalized.unwrap();
        let bytes = completed.completion().encode().unwrap();
        eprintln!(
            "finalization {label} (kind {kind}): completion {} B, blake3 {}",
            bytes.len(),
            blake3::hash(&bytes).to_hex()
        );
        eprintln!("measured {label} (kind {kind}) finalize first in its process: {reading}");
    }

    /// The round trip under fixed entropies, each operation finalized once:
    /// its accounted memory by phase, its process CPU and instructions for
    /// Prepare and for Finalize, and the digest of the completion it
    /// releases. Two builds of this crate run on the same bundle release the
    /// same completions exactly when their provers are the same function of
    /// the witness and the entropy. (`ZKS_PROF=1`.)
    #[test]
    #[ignore = "requires a signed five-kind native-device bundle and ZKS_PROF=1"]
    fn finalizations_under_fixed_entropy_report_memory_cost_and_bytes() {
        two_wallet_round_trip(Flow::Fixed);
    }

    /// The round trip above on a signed five-kind bundle, then A's ArchiveSent
    /// of its delivered Send, with memory tracing on (`ZKS_PROF=1`).
    ///
    /// Every operation (two Bootstraps, a Load, two Sends, two Receives and
    /// the ArchiveSent) is finalized twice under one fixed entropy: as a
    /// wallet finalizes it now, and in the configuration every build had
    /// before (templates left in the builder's form, 32 MiB M-plan groups).
    /// Both runs must release byte-identical completions (both proofs, the
    /// head and any Payment).
    ///
    /// The first run's memory is accounted exactly ([`crate::prof::counted`]):
    /// per phase, the high-water mark of the live bytes over those at the
    /// start of the finalization, and the same with freed small blocks held
    /// until the engine asks the allocator to return them. On top of the
    /// largest resident set a phone had at the start of any operation
    /// ([`PHONE_WARM_START`]) the live figure must stay
    /// [`PHONE_MARGIN_PER_MILLE`] under the phone's process limit.
    #[test]
    #[ignore = "requires a signed five-kind native-device bundle and ZKS_PROF=1; proves eight operations twice"]
    fn finalizations_release_the_same_bytes_within_the_phone_limit() {
        two_wallet_round_trip(Flow::Compare);
    }

    /// The process limit of a phone (0.68 GiB resident).
    const PHONE_LIMIT_BYTES: u64 = 730_144_440;

    /// The largest resident set at the start of an Execute or finalization
    /// in the Pixel 6 run of 2026-11-29 (bundle 1353a03a…): its fourth
    /// proving operation of one process, a Receive. Operations in a fresh
    /// process started between 348.6 and 373.6 MB.
    const PHONE_WARM_START: u64 = 410_636_288;

    /// The share of the limit kept free above the accounted peak.
    const PHONE_MARGIN_PER_MILLE: u64 = 60;

    /// One finalization's growth by phase, from its trace: the exact
    /// high-water marks of the four accounts of [`crate::prof::counted`],
    /// each over its own level at the start. Live: allocated and not freed,
    /// a dense witness by the pages written. Held: live, with freed small
    /// blocks counted until the engine asks the allocator to return them.
    /// Whole: held, with every dense witness counted whole. Kept: live, with
    /// freed small blocks counted until the operation ends.
    fn accounted_growth(
        stage: &crate::prof::recorded::StageRecord,
    ) -> Vec<(&'static str, [u64; 4])> {
        stage
            .phases
            .iter()
            .map(|phase| {
                (
                    phase.name,
                    std::array::from_fn(|account| {
                        phase.peaks[account].saturating_sub(stage.start[account])
                    }),
                )
            })
            .collect()
    }

    /// The wallet-owned pending-outgoing tree of a payer with one pending
    /// Send: ArchiveSent stages both of its removals here.
    struct OnePending(iroha_data_model::kagemusha::KagemushaWalletIndexedTreeV1);
    impl crate::native::SpartanWalletMaps for OnePending {
        fn member_or_low(
            &mut self,
            _: crate::native::SpartanWalletMap,
            _: [u8; 32],
            _: [u8; 32],
        ) -> Result<(
            iroha_data_model::kagemusha::KagemushaWalletIndexedLeafV1,
            iroha_data_model::kagemusha::KagemushaWalletIndexedOpeningV1,
        )> {
            Err(Error::AuthorityMismatch("fixture credit route"))
        }
        fn insert(
            &mut self,
            _: crate::native::SpartanWalletMap,
            _: [u8; 32],
            _: [u8; 32],
            _: [u8; 32],
        ) -> Result<iroha_data_model::kagemusha::KagemushaWalletIndexedInsertV1> {
            Err(Error::AuthorityMismatch("fixture stages no insertion"))
        }
        fn remove(
            &mut self,
            map: crate::native::SpartanWalletMap,
            root: [u8; 32],
            key: [u8; 32],
        ) -> Result<iroha_data_model::kagemusha::KagemushaWalletIndexedRemoveV1> {
            if map != crate::native::SpartanWalletMap::Pending || root != self.0.root() {
                return Err(Error::AuthorityMismatch("fixture pending root"));
            }
            // Staging never changes the selected tree.
            self.0
                .clone()
                .remove(&key)
                .map_err(|_| Error::AuthorityMismatch("fixture pending removal"))
        }
    }

    fn two_wallet_round_trip(flow: Flow) {
        fn run(flow: Flow) -> Result<()> {
            use std::time::Instant;
            // (A run for instruction counts alone leaves the allocations
            // uncounted: its accounts mean nothing.)
            if std::env::var_os("KAGEMUSHA_SPARTAN_UNCOUNTED").is_some() {
                crate::prof::counted::stop();
            }
            if flow == Flow::Measured {
                measurement_run();
            }
            if matches!(flow, Flow::Fixed | Flow::Compare) {
                assert!(
                    crate::prof::memory_enabled(),
                    "the accounted peaks come from the memory trace: ZKS_PROF=1"
                );
            }
            // Per capsule kind, the largest accounted growth of a
            // finalization (live, held), and what the runs fail.
            let peaks = std::cell::RefCell::new(std::collections::BTreeMap::<u8, [u64; 4]>::new());
            let failed = std::cell::RefCell::new(Vec::new());
            let started = Instant::now();
            let path = std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("output/full-backend-chain/native-device")
                });
            struct Wallet {
                engine: NativeEngine,
                parameters: AuthenticatedParameters,
            }
            let install = || -> Result<Wallet> {
                let parameters = install_test_bundle(&path)?;
                // (A test image run on an Android emulator takes the host's
                // stand-in for the Send approval too; the fixture a phone
                // installs keeps the standard custody gate.)
                #[cfg(any(target_os = "android", target_os = "ios"))]
                let parameters = AuthenticatedParameters {
                    confirmation: ConfirmationScope::FixtureSend,
                    ..parameters
                };
                Ok(Wallet {
                    engine: NativeEngine::default(),
                    parameters,
                })
            };
            let installing = crate::prof::process_instructions();
            let reading = (flow == Flow::Measured).then(crate::prof::measured::Reading::start);
            let wallet_a = install()?;
            eprintln!(
                "two-wallet cost of one installation: {} instructions",
                crate::prof::process_instructions().saturating_sub(installing)
            );
            if let Some(reading) = reading {
                eprintln!("measured installation: {}", reading.finish());
            }
            let install_a = started.elapsed();
            let begun = Instant::now();
            let wallet_b = install()?;
            let install_b = begun.elapsed();
            eprintln!(
                "two-wallet timing install: {:.3}s",
                started.elapsed().as_secs_f64()
            );
            eprintln!(
                "two-wallet parameter installations: A={:.3}s B={:.3}s",
                install_a.as_secs_f64(),
                install_b.as_secs_f64()
            );
            assert!(!Arc::ptr_eq(
                &wallet_a.parameters.installation,
                &wallet_b.parameters.installation
            ));
            assert_eq!(
                wallet_a.parameters.manifest_digest(),
                wallet_b.parameters.manifest_digest()
            );
            // Process CPU seconds and instructions retired around `work`.
            fn metered<T>(work: impl FnOnce() -> T) -> (T, f64, u64) {
                let (cpu, instructions) = (
                    crate::prof::process_cpu_seconds(),
                    crate::prof::process_instructions(),
                );
                let out = work();
                (
                    out,
                    crate::prof::process_cpu_seconds() - cpu,
                    crate::prof::process_instructions().saturating_sub(instructions),
                )
            }
            let advance = |wallet: &Wallet,
                           label: &str,
                           sign: &dyn Fn(&PreparedOperation) -> Result<HardwareAdvanceReceipt>,
                           head: &VerifiedWalletHead,
                           witness: &ExactOperationWitness|
             -> Result<(PreparedOperation, CompletedOperation)> {
                // Wall-clock bounds let an external RSS sampler attribute
                // its samples to this operation.
                let unix_ms = || {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis())
                };
                let from = unix_ms();
                let begun = Instant::now();
                let reading = (flow == Flow::Measured).then(crate::prof::measured::Reading::start);
                let (prepared, prepare_cpu, prepare_instructions) =
                    metered(|| wallet.engine.prepare(witness, head, &wallet.parameters));
                let reading = reading.map(crate::prof::measured::Reading::finish);
                let prepared = prepared?;
                let prepare = begun.elapsed().as_secs_f64();
                let receipt = sign(&prepared)?;
                let begun = Instant::now();
                let kind = prepared.capsule().kind();
                let (prepared, completed) = if flow == Flow::Measured {
                    eprintln!(
                        "measured {label} (kind {kind}) prepare: {}",
                        reading.unwrap_or_default()
                    );
                    if let Some(output) = std::env::var_os("KAGEMUSHA_SPARTAN_TEST_OUTPUT") {
                        std::fs::write(
                            std::path::PathBuf::from(output).join(capsule_file(label)),
                            prepared.capsule().encode()?,
                        )
                        .map_err(|e| Error::Rejected(e.to_string()))?;
                    }
                    crate::native::engine::test_schedule::fix_next_entropy(
                        *blake3::hash(label.as_bytes()).as_bytes(),
                    );
                    let reading = crate::prof::measured::Reading::start();
                    let (finalized, cpu, instructions) = metered(|| {
                        wallet
                            .engine
                            .finalize_selected(prepared, &receipt, &wallet.parameters)
                    });
                    let reading = reading.finish();
                    let (prepared, completed) = finalized?;
                    let bytes = completed.completion().encode()?;
                    eprintln!(
                        "finalization {label} (kind {kind}): completion {} B, blake3 {}\n  prepare CPU s / instructions: {prepare_cpu:.2} / {prepare_instructions}\n  finalize CPU s / instructions: now {cpu:.2} / {instructions}",
                        bytes.len(),
                        blake3::hash(&bytes).to_hex()
                    );
                    eprintln!("measured {label} (kind {kind}) finalize: {reading}");
                    (prepared, completed)
                } else if flow != Flow::Plain {
                    use crate::native::engine::test_schedule;
                    use crate::prof::{counted, recorded};
                    let key = *blake3::hash(label.as_bytes()).as_bytes();
                    // Once in the run, a restore is refused at the output,
                    // after the proofs exist and the tapes have left memory:
                    // the finalization ends in the engine's own refusal, the
                    // installation is as it was once the refusal is lifted,
                    // and the operation, prepared again, releases the bytes
                    // it releases anywhere.
                    let (prepared, receipt) = if flow == Flow::Compare && label == "A Send10 to B" {
                        let tape =
                            &wallet.parameters.inner.programs[crate::full::ARCHIVE_SENT].primary;
                        tape.refuse_program_restores(1);
                        test_schedule::fix_next_entropy(key);
                        let refused =
                            wallet
                                .engine
                                .finalize_selected(prepared, &receipt, &wallet.parameters);
                        assert!(matches!(refused, Err(Error::ResourceLimit)));
                        assert_eq!(tape.mounted_program().map(|tape| tape.0), Some(false));
                        tape.refuse_program_restores(0);
                        let prepared = wallet.engine.prepare(witness, head, &wallet.parameters)?;
                        let receipt = sign(&prepared)?;
                        (prepared, receipt)
                    } else {
                        (prepared, receipt)
                    };
                    let tapes = |wallet: &Wallet| -> usize {
                        wallet
                            .parameters
                            .inner
                            .programs
                            .iter()
                            .flat_map(|program| {
                                [
                                    program.primary.mounted_program(),
                                    program.secondary.mounted_program(),
                                ]
                            })
                            .map(|tape| tape.map_or(0, |tape| tape.2))
                            .sum()
                    };
                    let (purges, restores) = (counted::purges().0, tapes(wallet));
                    let traced = |earlier: bool, prepared| {
                        let _ = recorded::take();
                        let _ = counted::take_region_readings();
                        test_schedule::set_builder_templates(earlier);
                        crate::uniform::test_build::set_m_plan_group(earlier.then_some(32 << 20));
                        test_schedule::fix_next_entropy(key);
                        let (finalized, cpu, instructions) = metered(|| {
                            wallet
                                .engine
                                .finalize_selected(prepared, &receipt, &wallet.parameters)
                        });
                        test_schedule::set_builder_templates(false);
                        crate::uniform::test_build::set_m_plan_group(None);
                        let (prepared, completed) = finalized?;
                        let stages = recorded::take();
                        let stage = stages
                            .iter()
                            .rev()
                            .find(|stage| stage.label.starts_with("finalize "))
                            .expect("a traced finalization");
                        // (macOS: the largest physical footprint sampled.)
                        let footprint = stage.phases.iter().map(|p| p.footprint).max();
                        Ok::<_, Error>((
                            prepared,
                            completed,
                            accounted_growth(stage),
                            (counted::take_region_readings(), footprint.unwrap_or(0)),
                            cpu,
                            instructions,
                        ))
                    };
                    // As a wallet finalizes it first: that run pays whatever
                    // a first run of this operation pays (a cold fold table,
                    // the tapes' stored forms).
                    let (prepared, completed, now, (witness_pages, footprint), cpu, instructions) =
                        traced(false, prepared)?;
                    let (purges, restores) =
                        (counted::purges().0 - purges, tapes(wallet) - restores);
                    eprintln!("  requests for free pages {purges}, tape restores {restores}");
                    if flow == Flow::Compare {
                        // The start, the primary wiring, each build's pack,
                        // the primary build, the secondary's program check
                        // and the three proof stages ask for free pages; the
                        // five primary tapes are restored for the output,
                        // except a Bootstrap's, which never left.
                        // (After the refused restore above, the tape it
                        // left out comes back at this finalization's start.)
                        let restored = match (kind, label) {
                            (1, _) => 0,
                            (_, "A Send10 to B") => 6,
                            _ => 5,
                        };
                        assert_eq!((purges, restores), (9, restored), "{label}");
                    }
                    let (prepared, earlier, cpu_earlier, instructions_earlier) =
                        if flow == Flow::Compare {
                            let (prepared, reference, earlier, _, cpu, instructions) =
                                traced(true, prepared)?;
                            assert_eq!(
                                completed.completion().encode()?,
                                reference.completion().encode()?,
                                "{label}: the completion's bytes are the earlier configuration's"
                            );
                            assert_eq!(completed.head().profile(), reference.head().profile());
                            (prepared, earlier, cpu, instructions)
                        } else {
                            (prepared, Vec::new(), 0.0, 0)
                        };
                    let peak = |phases: &[(&'static str, [u64; 4])]| {
                        phases.iter().fold([0; 4], |peak, p| {
                            std::array::from_fn(|model| peak[model].max(p.1[model]))
                        })
                    };
                    let mb = |bytes: [u64; 4]| {
                        bytes
                            .map(|bytes| format!("{:.1}", bytes as f64 / 1e6))
                            .join("/")
                    };
                    let list = |phases: &[(&'static str, [u64; 4])]| {
                        phases
                            .iter()
                            .map(|(name, bytes)| format!("{name} {}", mb(*bytes)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    eprintln!(
                        "finalization {label} (kind {kind}): completion {} B, blake3 {}\n  growth MB live/held/whole/kept, now:     peak {}; {}\n  growth MB live/held/whole/kept, earlier: peak {}; {}\n  dense witness pages (resident over counted, most resident): {witness_pages:?}; largest footprint sample {footprint} B\n  prepare CPU s / instructions: {prepare_cpu:.2} / {prepare_instructions}\n  finalize CPU s / instructions: now {cpu:.2} / {instructions}, earlier {cpu_earlier:.2} / {instructions_earlier}",
                        completed.completion().encode()?.len(),
                        blake3::hash(&completed.completion().encode()?).to_hex(),
                        mb(peak(&now)),
                        list(&now),
                        mb(peak(&earlier)),
                        list(&earlier),
                    );
                    eprintln!(
                        "  freed and kept MB by size class at its end: {}",
                        crate::prof::counted::kept_report()
                    );
                    let mut peaks = peaks.borrow_mut();
                    let worst = peaks.entry(kind).or_insert([0; 4]);
                    *worst = std::array::from_fn(|model| worst[model].max(peak(&now)[model]));
                    (prepared, completed)
                } else {
                    let (finalized, cpu, instructions) = metered(|| {
                        wallet
                            .engine
                            .finalize_selected(prepared, &receipt, &wallet.parameters)
                    });
                    eprintln!(
                        "two-wallet cost {label} (kind {kind}): prepare CPU {prepare_cpu:.2} s, {prepare_instructions} instructions; finalize CPU {cpu:.2} s, {instructions} instructions"
                    );
                    finalized?
                };
                eprintln!(
                    "two-wallet timing {label}: prepare={prepare:.3}s finalize={:.3}s unix_ms={from}..{}",
                    begun.elapsed().as_secs_f64(),
                    unix_ms()
                );
                Ok((prepared, completed))
            };

            let verify_incoming = |wallet: &Wallet, label: &str, bytes: &[u8]| -> Result<_> {
                assert!(
                    !wallet
                        .engine
                        .has_accepted_payment(bytes, &wallet.parameters),
                    "{label} must independently verify its incoming Payment"
                );
                let begun = Instant::now();
                let payment = wallet.engine.verify_payment(bytes, &wallet.parameters)?;
                eprintln!(
                    "two-wallet timing {label} verifies Payment: {:.3}s",
                    begun.elapsed().as_secs_f64()
                );
                assert_eq!(payment.exact_bytes(), bytes);
                Ok(payment)
            };

            // Wallet A, issued as on a device from an enrollment challenge and
            // a public payment key. Its asset differs from the vector's.
            let a_key = crate::full::WalletKey::labelled("two-wallet fixture wallet A");
            let a_sign = |prepared: &PreparedOperation| {
                sign_selected(prepared, &a_key.d, "two-wallet fixture wallet A receipt")
            };
            let challenge = KagemushaWalletEnrollmentChallengeV1 {
                version: 1,
                scheme_id: scheme().scheme_id(),
                asset_digest: [0xa1; 32],
                account_digest: [0xa2; 32],
                app_policy: [0xa3; 32],
                enrollment_policy: [0xa4; 32],
                issuer_nonce: [0xa5; 32],
            };
            let a_bootstrap = bootstrap(&wallet_a.parameters, &challenge, &device_key(&a_key.q))?;
            let ExactOperationWitness::Bootstrap(a_input) = &a_bootstrap else {
                unreachable!()
            };
            let a_origin = wallet_a.engine.enrollment_origin(
                a_input,
                enrollment_marker(&challenge, &device_key(&a_key.q))?,
                &wallet_a.parameters,
            )?;
            let (_, a_enrolled) =
                advance(&wallet_a, "A Bootstrap", &a_sign, &a_origin, &a_bootstrap)?;
            let a_load = load100(&a_bootstrap)?;
            let (_, a_loaded) =
                advance(&wallet_a, "A Load100", &a_sign, a_enrolled.head(), &a_load)?;

            // Wallet B, the software counterparty under A's scheme and asset.
            let b = Counterparty::new(&wallet_b.parameters, a_bootstrap.credential())?;
            let b_sign = |prepared: &PreparedOperation| b.sign(prepared);
            let b_origin = b.origin(&wallet_b.engine, &wallet_b.parameters)?;
            let (_, b_enrolled) =
                advance(&wallet_b, "B Bootstrap", &b_sign, &b_origin, b.bootstrap())?;

            // B makes the Request; A pays it.
            let request = request_to(&a_load, b.credential())?;
            let send = send10_to(&a_load, b.credential(), b.sign_request(&request)?)?;
            let (a_send, sent) =
                advance(&wallet_a, "A Send10 to B", &a_sign, a_loaded.head(), &send)?;
            let bytes = sent.completion().output_part(1)?;
            eprintln!(
                "two-wallet complete Payment: {} B, blake3 {}",
                bytes.len(),
                blake3::hash(&bytes).to_hex()
            );
            if let Some(output) = std::env::var_os("KAGEMUSHA_SPARTAN_TEST_OUTPUT") {
                let output = std::path::PathBuf::from(output);
                std::fs::create_dir_all(&output).map_err(|e| Error::Rejected(e.to_string()))?;
                std::fs::write(output.join("two-wallet-payment.ipm1"), &bytes)
                    .map_err(|e| Error::Rejected(e.to_string()))?;
            }

            // B verifies the exact Payment bytes and receives them.
            let payment = verify_incoming(&wallet_b, "B", &bytes)?;
            let receive = receive_from(
                b.bootstrap(),
                b.bootstrap(),
                b_enrolled.head().profile(),
                &payment,
            )?;
            let (b_receive, received) =
                advance(&wallet_b, "B Receive", &b_sign, b_enrolled.head(), &receive)?;

            // Back: A makes the Request, B pays it from what it received, and
            // A receives after its own Send.
            let b_origin = SendOrigin::after_receive(&receive, received.head().profile())?;
            let back_request = CompletedRequest {
                body: request_from(&b_origin, a_bootstrap.credential())
                    .try_into()
                    .map_err(|_| Error::Malformed("fixture Request body"))?,
                signature: [0; 64],
            };
            let a_request_signature = bootstrap::sign(
                crate::request::commitments(&back_request)
                    .map_err(Error::Malformed)?
                    .message,
                &a_key.d,
                "two-wallet fixture wallet A Request",
            );
            let back = send10_from(&b_origin, a_bootstrap.credential(), a_request_signature)?;
            let (_, b_sent) = advance(&wallet_b, "B Send10 to A", &b_sign, received.head(), &back)?;
            let back_bytes = b_sent.completion().output_part(1)?;
            eprintln!(
                "two-wallet complete return Payment: {} B, blake3 {}",
                back_bytes.len(),
                blake3::hash(&back_bytes).to_hex()
            );
            if let Some(output) = std::env::var_os("KAGEMUSHA_SPARTAN_TEST_OUTPUT") {
                std::fs::write(
                    std::path::PathBuf::from(output).join("two-wallet-return-payment.ipm1"),
                    &back_bytes,
                )
                .map_err(|e| Error::Rejected(e.to_string()))?;
            }
            let back_payment = verify_incoming(&wallet_a, "A", &back_bytes)?;
            let a_receive =
                receive_from(&a_bootstrap, &send, sent.head().profile(), &back_payment)?;
            let (a_receive_selected, a_received) =
                advance(&wallet_a, "A Receive", &a_sign, sent.head(), &a_receive)?;
            eprintln!(
                "two-wallet timing total: {:.3}s",
                started.elapsed().as_secs_f64()
            );

            let ExactOperationWitness::Send(sent_step) = &send else {
                unreachable!()
            };
            let ExactOperationWitness::Receive {
                step: received_step,
                ..
            } = &receive
            else {
                unreachable!()
            };
            let a_wallet = &a_bootstrap.credential().body[66..98];
            let b_wallet = &b.credential().body[66..98];
            assert_ne!(a_wallet, b_wallet, "two distinct wallets");
            assert_eq!(&payment.request().body[66..98], a_wallet, "A pays");
            assert_eq!(&payment.request().body[130..162], b_wallet, "B is paid");
            assert_eq!(
                payment.payer().body[34..66],
                [0xa1; 32],
                "A's enrolled asset"
            );
            assert_eq!(sent_step.after_core[9], Fp::from(90), "A keeps 90");
            assert_eq!(received_step.after_core[9], Fp::from(10), "B holds 10");
            let lineage = crate::bootstrap_context::LINEAGE_IO;
            let burned = lineage + crate::bootstrap_context::BURNED_TOTAL;
            let credit = lineage + crate::bootstrap_context::CREDIT_ROOT;
            assert_eq!(sent.head().profile()[burned], Fp::ZERO, "A burned nothing");
            assert_eq!(
                received.head().profile()[burned],
                Fp::ZERO,
                "B credited the Payment without Burn"
            );
            assert_ne!(
                received.head().profile()[credit],
                b_enrolled.head().profile()[credit],
                "B recorded the credit"
            );
            assert_eq!(
                received.head().profile()[crate::full::HEAD_IO],
                received_step.statement[15],
                "B's head is its Receive successor"
            );
            assert!(
                received.completion().output_part(1)?.is_empty(),
                "Receive emits no Payment"
            );

            let ExactOperationWitness::Send(back_step) = &back else {
                unreachable!()
            };
            let ExactOperationWitness::Receive {
                step: a_received_step,
                ..
            } = &a_receive
            else {
                unreachable!()
            };
            assert_eq!(&back_payment.request().body[66..98], b_wallet, "B pays");
            assert_eq!(
                &back_payment.request().body[130..162],
                a_wallet,
                "A is paid"
            );
            assert_eq!(back_step.after_core[9], Fp::ZERO, "B spent its 10");
            assert_eq!(
                a_received_step.after_core[9],
                Fp::from(100),
                "A holds 90 + 10"
            );
            assert_eq!(
                b_sent.head().profile()[burned],
                Fp::ZERO,
                "B burned nothing"
            );
            assert_eq!(
                a_received.head().profile()[burned],
                Fp::ZERO,
                "A credited the return Payment without Burn"
            );
            require_credited(sent.head().profile(), a_received.head().profile())?;
            require_credited(b_enrolled.head().profile(), received.head().profile())?;
            assert_eq!(
                a_received.head().profile()[crate::full::HEAD_IO],
                a_received_step.statement[15],
                "A's head is its Receive successor"
            );
            assert!(
                a_received.completion().output_part(1)?.is_empty(),
                "Receive emits no Payment"
            );
            for (label, payment) in [("A to B", &bytes), ("B to A", &back_bytes)] {
                assert!(
                    payment.len() <= crate::payment_wire::QR_BUDGET,
                    "complete Payment {label} {} exceeds {} bytes",
                    payment.len(),
                    crate::payment_wire::QR_BUDGET
                );
            }
            if flow != Flow::Plain {
                // A archives its delivered Send at its latest head: B's
                // CreditStatus for its released Receive under B's own open
                // Request, and A's pending-outgoing tree with that one Send.
                wallet_a.parameters.require_archive_sent_program()?;
                let open = b.open_request_wire(&request, b.sign_request(&request)?)?;
                let status = wallet_b.engine.encode_credit_status_peer(
                    b_receive.capsule(),
                    received.completion(),
                    &open,
                    &payment,
                    &wallet_b.parameters,
                )?;
                let descriptor = &payment.statement()[17..24];
                let mut pending = iroha_data_model::kagemusha::KagemushaWalletIndexedTreeV1::new();
                pending
                    .insert(
                        descriptor[0].to_repr(),
                        iroha_pasta::poseidon::hash_with_domain(
                            crate::send_maps::PENDING_DOMAIN,
                            descriptor,
                        )
                        .to_repr(),
                    )
                    .map_err(|_| Error::Malformed("fixture pending descriptor"))?;
                crate::native::engine::test_schedule::fix_next_state_nonce(
                    *blake3::hash(b"A ArchiveSent state nonce").as_bytes(),
                );
                let archive = wallet_a.engine.wallet_archive_sent_witness(
                    &a_receive_selected,
                    a_received.head(),
                    &a_send.capsule().encode()?,
                    &sent.completion().encode()?,
                    &open,
                    &status,
                    &mut OnePending(pending),
                    &wallet_a.parameters,
                )?;
                let (_, archived) = advance(
                    &wallet_a,
                    "A ArchiveSent",
                    &a_sign,
                    a_received.head(),
                    &archive,
                )?;
                assert!(
                    archived.completion().output_part(1)?.is_empty(),
                    "ArchiveSent emits no Payment"
                );
                if flow == Flow::Measured {
                    return Ok(());
                }
                let peaks = peaks.borrow();
                assert_eq!(
                    peaks.len(),
                    5,
                    "Bootstrap, Load, Send, Receive and ArchiveSent each accounted"
                );
                let target = PHONE_LIMIT_BYTES / 1000 * (1000 - PHONE_MARGIN_PER_MILLE);
                // The installed tapes' stored forms stay with the process
                // once made: memory a phone's measured start does not hold.
                let stored: u64 = [&wallet_a, &wallet_b]
                    .into_iter()
                    .map(|wallet| {
                        wallet
                            .parameters
                            .inner
                            .programs
                            .iter()
                            .flat_map(|program| {
                                [
                                    program.primary.mounted_program(),
                                    program.secondary.mounted_program(),
                                ]
                            })
                            .map(|tape| tape.map_or(0, |tape| tape.1 as u64))
                            .sum::<u64>()
                    })
                    .max()
                    .unwrap_or(0);
                for (kind, [live, held, whole, kept]) in peaks.iter() {
                    // The engine admits the kind only above this much
                    // available memory (from the programs' shapes).
                    let floor = wallet_a
                        .parameters
                        .minimum_proving_memory_bytes(match *kind {
                            1 => crate::full::BOOTSTRAP,
                            2 => crate::full::CONTROL,
                            3 => crate::full::SEND,
                            4 => crate::full::RECEIVE,
                            _ => crate::full::ARCHIVE_SENT,
                        })?;
                    let warm = PHONE_WARM_START + stored + live;
                    eprintln!(
                        "accounted peak kind {kind}: growth live {live} B, held {held} B, whole {whole} B, kept {kept} B, over a start that holds {stored} B of stored tapes (admission floor {floor} B); on a warm phone start {PHONE_WARM_START} B: {warm} B live, {} B held, {} B whole, {} B kept, of {PHONE_LIMIT_BYTES} B (target {target} B)",
                        PHONE_WARM_START + stored + held,
                        PHONE_WARM_START + stored + whole,
                        PHONE_WARM_START + stored + kept,
                    );
                    if warm > target && std::env::var_os("KAGEMUSHA_SPARTAN_ACCOUNT_ONLY").is_none()
                    {
                        failed.borrow_mut().push(format!(
                            "kind {kind}: {warm} B accounted on a warm start, over the target {target} B"
                        ));
                    }
                }
                assert!(
                    failed.borrow().is_empty(),
                    "accounted peaks: {:?}",
                    failed.borrow()
                );
            }
            Ok(())
        }
        run(flow).unwrap();
    }

    /// Native q on the installed bundle: the batched matrix evaluations that
    /// `deferral::restrict` runs when an operation folds four claims, on both
    /// curves, at random public points. Per kind it prints the program's size,
    /// instruction profile and live registers, the process CPU per
    /// instruction and point on one thread at each lane width, and the time of
    /// its `kind_degree + 1` evaluations on the pool. Paired runs compare word
    /// multiplication with full field multiplication at the same points. It then
    /// times `restrict` for random claims and for claims that keep `c2` zero,
    /// under an honest mask, and for `c2`-zero claims under a mask that keeps
    /// `c2` zero, which skips ArchiveSent. On the repeated points of one-proof
    /// steps it times the fold's restriction under an honest mask against two
    /// controls: the same restriction under a zero mask and the unmasked
    /// cubic taken from the affine line through the pair.
    #[test]
    #[ignore = "requires KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS, an authenticated five-family bundle"]
    fn native_q_on_the_installed_bundle() {
        use crate::deferral::{Claim, MatPoly};
        use crate::prof::process_cpu_seconds;
        use crate::uniform::UniformCircuit;
        fn timed<T>(f: impl FnOnce() -> T) -> (T, f64, f64) {
            let (wall, cpu) = (std::time::Instant::now(), process_cpu_seconds());
            let out = f();
            (
                out,
                wall.elapsed().as_secs_f64(),
                process_cpu_seconds() - cpu,
            )
        }
        fn side<F: crate::fs::Scalar>(
            name: &str,
            poly: &MatPoly<F>,
            programs: &[&UniformCircuit<F>],
        ) {
            let one = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .expect("a one-thread pool");
            let mut rng = crate::fs::SpikeRng::new(b"native q on the installed bundle");
            let (mut pool_cpu, mut pool_wall) = (0.0, 0.0);
            for (k, (kind, c)) in poly.kinds.iter().zip(programs).enumerate() {
                assert_eq!(
                    (kind.sx, kind.sz),
                    (c.shape.sx, c.shape.sz()),
                    "kind {k} is its program"
                );
                let ((muls, scales, ops), (registers, slots)) =
                    (c.plan_stats(), c.plan_registers());
                let m = poly.kind_degree(k) + 1;
                let points: Vec<(Vec<F>, Vec<F>, Vec<F>)> = (0..m)
                    .map(|_| {
                        (
                            (0..2).map(|_| rng.scalar()).collect(),
                            (0..kind.sx).map(|_| rng.scalar()).collect(),
                            (0..kind.sz).map(|_| rng.scalar()).collect(),
                        )
                    })
                    .collect();
                let refs: Vec<(&[F], &[F], &[F])> = points
                    .iter()
                    .map(|(ch, rx, ry)| (&ch[..], &rx[..], &ry[..]))
                    .collect();
                let many = kind.eval_many.as_ref().expect("a uniform kind");
                let probe = &refs[..16.min(m)];
                let reference: Vec<(F, F, F)> = probe
                    .iter()
                    .map(|(ch, rx, ry)| (kind.eval)(ch, rx, ry))
                    .collect();
                println!(
                    "native q {name} kind {k}: sx {} sz {} deg {:?}; {ops} instructions ({muls} products, {scales} by constants), {registers} registers for {slots} slots ({} MiB per lane); {m} points",
                    kind.sx,
                    kind.sz,
                    kind.deg,
                    (registers * std::mem::size_of::<F>()) >> 20,
                );
                let (scale_classes, rest) = c.plan_op_profile();
                println!(
                    "  by constants below 2^16 / 2^32 / 2^64 / other powers of two / other (or negated): {scale_classes:?}; adds, subs, constant loads, squares: {rest:?}; rewrites (const products, scale of scale, sum of equal scales, unit scales, product of a scale): {:?}",
                    c.plan_rewrite_profile()
                );
                // One thread over the first 16 points: CPU per instruction
                // and point at each lane width. Then the pool over every
                // point at the default width.
                for lanes in [4, 8, 16] {
                    crate::uniform::set_q_lanes(lanes);
                    let (a, wall1, cpu1) = timed(|| one.install(|| many(probe)));
                    assert!(
                        a == reference,
                        "kind {k}: batched lanes equal scalar evaluations"
                    );
                    println!(
                        "  {lanes:>2} lanes, one thread, {} points: {wall1:.3} s wall {cpu1:.3} s CPU, {:.2} ns CPU per instruction and point",
                        probe.len(),
                        cpu1 * 1e9 / (ops * probe.len()) as f64,
                    );
                }
                // Compare the installed evaluator against full field products on
                // exactly the same program, lane width, worker and points. Alternate
                // execution order to reduce bias from load and clock changes.
                crate::uniform::set_q_lanes(4);
                let mut samples = [[0.0; 4]; 2];
                for round in 0..4 {
                    for variant in [round % 2, 1 - round % 2] {
                        let (values, _, cpu) = timed(|| {
                            one.install(|| match variant {
                                0 => c.evals_many(probe),
                                _ => many(probe),
                            })
                        });
                        assert_eq!(values, reference);
                        samples[variant][round] = cpu;
                    }
                }
                let [full, word] = samples.map(|mut cpu| {
                    cpu.sort_by(f64::total_cmp);
                    (cpu[1] + cpu[2]) / 2.0
                });
                println!(
                    "  4 lanes, median of four CPU samples: full products {full:.4} s, word products {word:.4} s"
                );
                crate::uniform::set_q_lanes(0);
                let (b, wall, cpu) = timed(|| many(&refs));
                assert!(
                    b[..probe.len()] == reference[..],
                    "kind {k}: the pool equals the scalar evaluations"
                );
                println!(
                    "  pool of {}, {m} points: {wall:.3} s wall {cpu:.3} s CPU",
                    rayon::current_num_threads(),
                );
                pool_cpu += cpu;
                pool_wall += wall;
            }
            // Random claims select every kind; claims that keep c2 zero (a
            // history without ArchiveSent: every fresh claim of the other
            // kinds and every accumulator folded from them) do not select
            // ArchiveSent at the curve's four nodes. An honest mask is random
            // in every coordinate, so past the nodes it selects ArchiveSent
            // too; only a mask that keeps c2 zero leaves the skip in place.
            let n = poly.n();
            let c2 = poly.c2_at();
            for (archive, honest) in [(true, true), (false, true), (false, false)] {
                let claims: [Claim<F>; 4] = std::array::from_fn(|_| {
                    let mut point: Vec<F> = (0..n).map(|_| rng.scalar()).collect();
                    if let (false, Some(j)) = (archive, c2) {
                        point[j] = F::ZERO;
                    }
                    Claim {
                        point,
                        value: F::ZERO,
                    }
                });
                let mut mask: Vec<F> = (0..n).map(|_| rng.scalar()).collect();
                if let (false, Some(j)) = (honest, c2) {
                    mask[j] = F::ZERO;
                }
                let (q, wall, cpu) = timed(|| crate::deferral::restrict(poly, &claims, &mask));
                println!(
                    "native q {name}, {} claims, {} mask: degree {} ({} coefficients); restrict on the pool {wall:.3} s wall {cpu:.3} s CPU; every kind on the pool: {pool_cpu:.3} s CPU, {pool_wall:.3} s wall",
                    if archive { "random" } else { "c2 = 0" },
                    if honest { "honest" } else { "c2 = 0" },
                    poly.degree(),
                    q.len()
                );
            }
            for (step, k) in [
                ("first Load", crate::full::BOOTSTRAP),
                ("later Send", crate::full::RECEIVE),
            ] {
                let inherited = if k == crate::full::BOOTSTRAP {
                    poly.empty_claim()
                } else {
                    let mut point: Vec<F> = (0..n).map(|_| rng.scalar()).collect();
                    point[c2.expect("five installed kinds")] = F::ZERO;
                    Claim {
                        point,
                        value: F::ZERO,
                    }
                };
                let kind = &poly.kinds[k];
                let rx: Vec<_> = (0..kind.sx).map(|_| rng.scalar()).collect();
                let ry: Vec<_> = (0..kind.sz).map(|_| rng.scalar()).collect();
                let challenges = [rng.scalar(), rng.scalar()];
                let fresh = Claim {
                    point: poly.fresh_point(k, rng.scalar(), &challenges, &rx, &ry),
                    value: F::ZERO,
                };
                let claims = [inherited.clone(), fresh.clone(), inherited, fresh];
                // The fold's restriction under an honest mask (0) and the same
                // restriction under a zero mask (1), which commits the unmasked
                // cubic of the one-proof layout followed by zeros.
                let honest: Vec<F> = (0..n).map(|_| rng.scalar()).collect();
                let zero = vec![F::ZERO; n];
                let cubic = 3 * poly.degree() / crate::deferral::CURVE_DEGREE;
                let mut samples = [[0.0; 2]; 2];
                for round in 0..2 {
                    let order = if round == 0 { [0, 1] } else { [1, 0] };
                    let mut outputs: [Vec<F>; 2] = Default::default();
                    for variant in order {
                        let (q, _, cpu) = timed(|| match variant {
                            0 => crate::deferral::restrict(poly, &claims, &honest),
                            _ => crate::deferral::restrict(poly, &claims, &zero),
                        });
                        samples[variant][round] = cpu;
                        outputs[variant] = q;
                    }
                    let [masked, unmasked] = &outputs;
                    assert_eq!(masked.len(), poly.degree() + 1);
                    assert!(
                        unmasked[cubic + 1..].iter().all(|v| *v == F::ZERO),
                        "{name} {step}: no quartic part without a mask"
                    );
                    assert_ne!(
                        masked[..=cubic],
                        unmasked[..=cubic],
                        "{name} {step}: a masked fold leaves the unmasked cubic"
                    );
                }
                let [masked, unmasked] = samples.map(|[a, b]| (a + b) / 2.0);
                println!(
                    "native q {name}, one-proof {step}: mean CPU across two alternating runs, masked quartic {masked:.3} s, zero-mask quartic {unmasked:.3} s"
                );
            }
        }
        let path = std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS")
            .map(std::path::PathBuf::from)
            .expect("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS names the bundle directory");
        let parameters = install_test_bundle(&path).unwrap();
        let set = &parameters.inner;
        let primary: Vec<&UniformCircuit<Fp>> = set.programs.iter().map(|p| &*p.primary).collect();
        let secondary: Vec<&UniformCircuit<crate::verifier::Fq>> =
            set.programs.iter().map(|p| &*p.secondary).collect();
        side("P", &set.generators.defer_p, &primary);
        side("S", &set.generators.defer_s, &secondary);
    }

    /// The canonical provider's dispatch order for every operation of an
    /// ordinary Send and its Receive: reconstruct the selected capsule,
    /// finalize it, then check the completion it staged. That check gets the
    /// head finalization verified. Another owner verifies the output itself,
    /// and so does a cold recovery from the retained capsule and completion.
    #[test]
    #[ignore = "requires the authenticated five-family native-device bundle; proves five operations"]
    fn staged_completion_reuses_the_finalized_output_for_send_and_receive() {
        fn run() -> Result<()> {
            use std::time::Instant;
            let path = std::path::PathBuf::from(
                std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS").unwrap(),
            );
            let parameters = install_test_bundle(&path)?;
            let engine = NativeEngine::default();
            let same = |a: &VerifiedWalletHead, b: &VerifiedWalletHead| {
                a.profile == b.profile
                    && a.pair[..] == b.pair[..]
                    && a.custody_digest == b.custody_digest
            };
            let advance = |label: &str,
                           sign: &dyn Fn(&PreparedOperation) -> Result<HardwareAdvanceReceipt>,
                           head: &VerifiedWalletHead,
                           witness: &ExactOperationWitness|
             -> Result<CompletedOperation> {
                let refused = |what: &str| Error::Rejected(format!("{label}: {what}"));
                let mut prepared = engine.prepare(witness, head, &parameters)?;
                if matches!(witness, ExactOperationWitness::Receive { .. }) {
                    engine::check_signed_receive_inputs(&engine, &mut prepared, &parameters)?;
                }
                let receipt = sign(&prepared)?;
                let capsule = prepared.capsule().clone();
                drop(prepared);

                let begun = Instant::now();
                let prepared = engine.resume(&capsule, &parameters)?;
                let resume = begun.elapsed().as_secs_f64();
                let begun = Instant::now();
                let (prepared, completed) =
                    engine.finalize_selected(prepared, &receipt, &parameters)?;
                let finalize = begun.elapsed().as_secs_f64();
                // The record as it is read back from storage.
                let record =
                    CompletionRecord::decode(&completed.completion().encode()?, capsule.wallet())?;
                let begun = Instant::now();
                let staged = engine.verify_staged_completion(&prepared, &record, &parameters)?;
                let same_owner = begun.elapsed().as_secs_f64();
                if !Arc::ptr_eq(&completed.head.pair, &staged.head.pair)
                    || !same(&completed.head, &staged.head)
                    || staged.completion().encode()? != completed.completion().encode()?
                {
                    return Err(refused("the staged check did not get the finalized head"));
                }

                // A second owner reconstructs the same capsule; its staged
                // check verifies the output in full. So does a cold recovery.
                let second = NativeEngine::default();
                let reconstructed = second.resume(&capsule, &parameters)?;
                let begun = Instant::now();
                let independent =
                    second.verify_staged_completion(&reconstructed, &record, &parameters)?;
                let other_owner = begun.elapsed().as_secs_f64();
                let begun = Instant::now();
                let recovered =
                    NativeEngine::default().verify_completion(&capsule, &record, &parameters)?;
                let recovery = begun.elapsed().as_secs_f64();
                for other in [&independent, &recovered] {
                    if Arc::ptr_eq(&completed.head.pair, &other.head.pair)
                        || !same(&completed.head, &other.head)
                    {
                        return Err(refused("another owner did not verify the output itself"));
                    }
                }

                // The owner that holds the output refuses an altered one,
                // inside a released Payment too, and still holds the original.
                let payment = record.output_part(1)?;
                let length = record.frame.output.len();
                let mut places = vec![length / 3, length - 1];
                if !payment.is_empty() {
                    let at = record
                        .frame
                        .output
                        .windows(payment.len())
                        .position(|window| window == payment.as_slice())
                        .ok_or(Error::Malformed("released Payment in the output"))?;
                    places.push(at + payment.len() / 2);
                }
                for at in places {
                    let mut altered = record.clone();
                    altered.frame.output[at] ^= 1;
                    if engine
                        .verify_staged_completion(&prepared, &altered, &parameters)
                        .is_ok()
                    {
                        return Err(refused("an altered output passed the staged check"));
                    }
                }
                let again = engine.verify_staged_completion(&prepared, &record, &parameters)?;
                if !Arc::ptr_eq(&completed.head.pair, &again.head.pair) {
                    return Err(refused("a refusal displaced the held output"));
                }
                eprintln!(
                    "output reuse {label}: resume={resume:.3}s finalize={finalize:.3}s \
                     staged_same_owner={same_owner:.3}s staged_other_owner={other_owner:.3}s \
                     cold_recovery={recovery:.3}s output_bytes={length} payment_bytes={}",
                    payment.len()
                );
                Ok(completed)
            };

            // Wallet A, issued as on a device, then loaded.
            let a_key = crate::full::WalletKey::labelled("two-wallet fixture wallet A");
            let a_sign = |prepared: &PreparedOperation| {
                sign_selected(prepared, &a_key.d, "two-wallet fixture wallet A receipt")
            };
            let challenge = KagemushaWalletEnrollmentChallengeV1 {
                version: 1,
                scheme_id: scheme().scheme_id(),
                asset_digest: [0xa1; 32],
                account_digest: [0xa2; 32],
                app_policy: [0xa3; 32],
                enrollment_policy: [0xa4; 32],
                issuer_nonce: [0xa5; 32],
            };
            let a_bootstrap = bootstrap(&parameters, &challenge, &device_key(&a_key.q))?;
            let ExactOperationWitness::Bootstrap(a_input) = &a_bootstrap else {
                unreachable!()
            };
            let a_origin = engine.enrollment_origin(
                a_input,
                enrollment_marker(&challenge, &device_key(&a_key.q))?,
                &parameters,
            )?;
            let a_enrolled = advance("A Bootstrap", &a_sign, &a_origin, &a_bootstrap)?;
            let a_load = load100(&a_bootstrap)?;
            let a_loaded = advance("A Load100", &a_sign, a_enrolled.head(), &a_load)?;

            // Wallet B, the software counterparty under A's scheme and asset.
            let b = Counterparty::new(&parameters, a_bootstrap.credential())?;
            let b_sign = |prepared: &PreparedOperation| b.sign(prepared);
            let b_origin = b.origin(&engine, &parameters)?;
            let b_enrolled = advance("B Bootstrap", &b_sign, &b_origin, b.bootstrap())?;

            // B makes the Request; A pays it; B verifies the exact Payment and receives it.
            let request = request_to(&a_load, b.credential())?;
            let send = send10_to(&a_load, b.credential(), b.sign_request(&request)?)?;
            let sent = advance("A Send10 to B", &a_sign, a_loaded.head(), &send)?;
            let bytes = sent.completion().output_part(1)?;
            let payment = engine.verify_payment(&bytes, &parameters)?;
            let receive = receive_from(
                b.bootstrap(),
                b.bootstrap(),
                b_enrolled.head().profile(),
                &payment,
            )?;
            let received = advance("B Receive", &b_sign, b_enrolled.head(), &receive)?;

            let ExactOperationWitness::Send(sent_step) = &send else {
                unreachable!()
            };
            let ExactOperationWitness::Receive {
                step: received_step,
                ..
            } = &receive
            else {
                unreachable!()
            };
            assert_eq!(sent_step.after_core[9], Fp::from(90), "A keeps 90");
            assert_eq!(received_step.after_core[9], Fp::from(10), "B holds 10");
            assert!(!bytes.is_empty(), "Send releases a Payment");
            assert!(
                received.completion().output_part(1)?.is_empty(),
                "Receive emits no Payment"
            );
            require_credited(b_enrolled.head().profile(), received.head().profile())?;
            Ok(())
        }
        run().unwrap();
    }
}

/// The exact wallet state a fixture Send10 spends from: the Core and Rest its
/// predecessor committed, that predecessor's statement (only the fixed context
/// fields are reused), the payer credential, and the adjusted burned total the
/// predecessor's head exposes as public lineage. The Send relation reads that
/// total from the verified predecessor, never from the Core, so the builder
/// must be given it: it becomes the statement's burned value and the
/// successor Core's burn field. This is witness material only; it confers no
/// authority.
#[derive(Clone, Copy)]
pub struct SendOrigin<'a> {
    core: &'a [Fp; 30],
    rest: &'a [Fp; 6],
    statement: &'a [Fp; 26],
    credential: &'a crate::credential::Credential,
    burned: Fp,
}
impl<'a> SendOrigin<'a> {
    /// The fixture Load100 that follows Bootstrap: nothing has been burned.
    pub fn after_load(load: &'a ExactOperationWitness) -> Result<Self> {
        let ExactOperationWitness::Load { step, .. } = load else {
            return Err(Error::Malformed("fixture Send origin requires Load"));
        };
        Ok(Self {
            core: &step.after_core,
            rest: &step.after_rest,
            statement: &step.statement,
            credential: &step.credential,
            burned: Fp::ZERO,
        })
    }
    /// A completed Receive under `head`, the public profile of the head that
    /// Receive produced. A Receive that burned an invalid Payment credited its
    /// Core balance and added the same amount to the head's burned total.
    pub fn after_receive(receive: &'a ExactOperationWitness, head: &[Fp; 64]) -> Result<Self> {
        let ExactOperationWitness::Receive { step, .. } = receive else {
            return Err(Error::Malformed("fixture Send origin requires Receive"));
        };
        Self::after_received(step, head)
    }
    pub(crate) fn after_received(
        step: &'a crate::receive::Witness,
        head: &[Fp; 64],
    ) -> Result<Self> {
        use crate::bootstrap_context::{BURNED_TOTAL, LINEAGE_IO, PENDING_ROOT};
        if head[crate::full::HEAD_IO] != step.statement[15]
            || head[LINEAGE_IO + PENDING_ROOT] != step.after_core[18]
        {
            return Err(Error::AuthorityMismatch("fixture Send predecessor head"));
        }
        Ok(Self {
            core: &step.after_core,
            rest: &step.after_rest,
            statement: &step.statement,
            credential: &step.credential,
            burned: head[LINEAGE_IO + BURNED_TOTAL],
        })
    }
}

/// Exact Request body paying 10 from the Load-shaped payer state to `receiver`
/// (its wallet, account and credential digest). Confers no authority.
pub fn request_to(
    load: &ExactOperationWitness,
    receiver: &crate::credential::Credential,
) -> Result<Vec<u8>> {
    Ok(request_from(&SendOrigin::after_load(load)?, receiver))
}

/// Exact Request body paying 10 from `origin` to `receiver`. The receiver's
/// payment key signs it; the Send relation does not verify that signature.
pub fn request_from(origin: &SendOrigin<'_>, receiver: &crate::credential::Credential) -> Vec<u8> {
    let mut body = [0u8; 418];
    body[0] = 1;
    body[2..130].copy_from_slice(&origin.credential.body[2..130]);
    body[130..194].copy_from_slice(&receiver.body[66..130]);
    body[194..210].copy_from_slice(&origin.core[12].to_repr()[..16]);
    body[210..242].copy_from_slice(&crate::credential::digest(receiver).to_repr());
    body[242..258].copy_from_slice(&10u128.to_le_bytes());
    body[258..290].copy_from_slice(&origin.rest[2].to_repr());
    body[306..314].copy_from_slice(&origin.core[27].to_repr()[..8]);
    body[314..346].copy_from_slice(&origin.rest[1].to_repr());
    body[346..354].copy_from_slice(&110u64.to_le_bytes());
    body[354..386].copy_from_slice(
        &crate::request::certificate_set_digest(&[crate::certificate::certificate_digest(
            &enrollment_certificate(),
        )])
        .to_repr(),
    );
    body[386..418].fill(0x66);
    body.to_vec()
}

/// Send10 witness material paying `receiver`; `request_signature` signs the
/// body from [`request_to`] with the same receiver. It confers no authority:
/// the actual native preparation and hardware-selected proof validate every
/// field.
pub fn send10_to(
    load: &ExactOperationWitness,
    receiver: &crate::credential::Credential,
    request_signature: [u8; 64],
) -> Result<ExactOperationWitness> {
    send10_from(&SendOrigin::after_load(load)?, receiver, request_signature)
}

/// Send10 witness material spending from `origin` and paying `receiver`;
/// `request_signature` signs the body from [`request_from`] with the same
/// origin and receiver. The statement and successor Core carry the origin's
/// adjusted burned total, and the send chain and statement name the Request's
/// receiver wallet, exactly as the Send relation derives them.
pub fn send10_from(
    origin: &SendOrigin<'_>,
    receiver: &crate::credential::Credential,
    request_signature: [u8; 64],
) -> Result<ExactOperationWitness> {
    let request = CompletedRequest {
        body: request_from(origin, receiver).try_into().unwrap(),
        signature: request_signature,
    };
    send10_with_request(origin, receiver, request)
}

/// Complete the independently issued open Request with the payer's actual wallet,
/// account and next send ordinal. Only the isolated no-fee ten-unit scenario is admitted.
pub fn send10_from_open(
    origin: &SendOrigin<'_>,
    receiver: &crate::credential::Credential,
    wire: &[u8],
) -> Result<ExactOperationWitness> {
    let open = super::decode_open_request_peer(wire)?;
    if open.receiver_credential[..532] != receiver.body
        || open.receiver_credential[532..] != receiver.signature
        || !open.fee_schedule.is_empty()
        || open.request[242..258] != 10u128.to_le_bytes()
    {
        return Err(Error::AuthorityMismatch("fixture return Request terms"));
    }
    let mut request = CompletedRequest::from_tape(open.request).map_err(Error::Malformed)?;
    request.body[66..130].copy_from_slice(&origin.credential.body[66..130]);
    request.body[194..210].copy_from_slice(&origin.core[12].to_repr()[..16]);
    send10_with_request(origin, receiver, request)
}

fn send10_with_request(
    origin: &SendOrigin<'_>,
    receiver: &crate::credential::Credential,
    request: CompletedRequest,
) -> Result<ExactOperationWitness> {
    let terms = crate::request::commitments(&request).map_err(Error::Malformed)?;
    let receiver_wallet = crate::request::word::RECEIVER_WALLET.map(|word| terms.words[word]);
    let before = *origin.core;
    let rest = *origin.rest;
    let floor = u64::from_le_bytes(before[28].to_repr()[..8].try_into().unwrap());
    let accepted = u64::from_le_bytes(request.body[346..354].try_into().unwrap());
    let time = floor.max(accepted);
    let mut fields = *origin.statement;
    fields[9] = before[11] + Fp::ONE;
    fields[10] = before[13];
    fields[11] = before[22];
    fields[12] = origin.burned;
    fields[13] = before[18];
    fields[14] = crate::monetary_state::commitment(&before, &rest);
    fields[16] = Fp::from(3);
    fields[17] = terms.credit;
    fields[18..20].copy_from_slice(&receiver_wallet);
    fields[20] = before[12];
    fields[21] = Fp::from(10);
    fields[22] = Fp::ZERO;
    fields[23] = terms.digest;
    fields[24] = Fp::from(time);
    fields[25] = Fp::from(time);
    let pending_value =
        iroha_pasta::poseidon::hash_with_domain(crate::send_maps::PENDING_DOMAIN, &fields[17..24]);
    let (pending, pending_root) = crate::indexed_map::empty_insert(terms.credit, pending_value);
    if pending.old_root != before[18] {
        return Err(Error::Malformed(
            "fixture Send requires an empty pending map",
        ));
    }
    let fee_value = iroha_pasta::poseidon::hash_with_domain(
        crate::send_maps::FEE_DOMAIN,
        &[terms.credit, Fp::ZERO, Fp::ZERO],
    );
    let (fee, _) = crate::indexed_map::empty_insert(terms.credit, fee_value);
    let mut after = before;
    after[9] -= Fp::from(10);
    after[10] = origin.burned;
    after[11] += Fp::ONE;
    after[12] += Fp::ONE;
    after[15] = iroha_pasta::poseidon::hash_with_domain(
        crate::send_arithmetic::CHAIN_DOMAIN,
        &[
            before[15],
            terms.credit,
            receiver_wallet[0],
            receiver_wallet[1],
            before[12],
            Fp::from(10),
            Fp::ZERO,
            terms.digest,
        ],
    );
    after[18] = pending_root;
    after[28] = Fp::from(time);
    after[29] += Fp::ONE;
    fields[15] = crate::monetary_state::commitment(&after, &rest);
    Ok(ExactOperationWitness::Send(Box::new(
        crate::send::Witness {
            before_core: before,
            before_rest: rest,
            after_core: after,
            after_rest: rest,
            credential: origin.credential.clone(),
            request,
            request_originals: crate::request::Originals {
                receiver: receiver.clone(),
                certificates: vec![enrollment_certificate()],
            },
            fee_schedule: crate::fee_schedule::SignedFeeSchedule {
                body: [0; 191],
                signature: [0; 64],
            },
            quota: crate::send_controls::QuotaWitness::default(),
            lower: time,
            upper: time,
            statement: fields,
            receipt: unsigned_receipt(origin.credential, &fields, Fp::ZERO),
            maps: crate::send_maps::Witness { pending, fee },
        },
    )))
}

/// Private Receive witness for a wallet's first Receive. `receiver` is that
/// wallet's Bootstrap witness and `latest` its latest completed operation: the
/// Bootstrap itself, a Load or a Send. `receiver_head` is the public profile
/// of the head `latest` produced. The witness is built from that state and the
/// verified incoming Payment alone: the receiver never holds the payer's
/// private Send witness. The receipt stays unsigned until the receiver's
/// payment key signs the selected body.
pub fn receive_from(
    receiver: &ExactOperationWitness,
    latest: &ExactOperationWitness,
    receiver_head: &[Fp; 64],
    payment: &VerifiedIncomingPayment,
) -> Result<ExactOperationWitness> {
    let ExactOperationWitness::Bootstrap(boot) = receiver else {
        return Err(Error::Malformed("fixture Bootstrap kind"));
    };
    let own = latest.credential();
    if own.body != boot.input.credential.body || own.signature != boot.input.credential.signature {
        return Err(Error::AuthorityMismatch("fixture Receive state wallet"));
    }
    // The receiver's current Core and Rest; `from_send` rewrites every
    // statement field after the fixed context it keeps.
    let mut state = boot.input.clone();
    match latest {
        ExactOperationWitness::Bootstrap(_) => {}
        ExactOperationWitness::Load { step, .. } => {
            (state.core, state.rest, state.statement) =
                (step.after_core, step.after_rest, step.statement);
        }
        ExactOperationWitness::RefreshTimeAnchor(step)
        | ExactOperationWitness::Unload { step, .. } => {
            (state.core, state.rest, state.statement) =
                (step.after_core, step.after_rest, step.statement);
        }
        ExactOperationWitness::Send(step) => {
            (state.core, state.rest, state.statement) =
                (step.after_core, step.after_rest, step.statement);
        }
        ExactOperationWitness::Receive { .. } | ExactOperationWitness::ArchiveSent { .. } => {
            return Err(Error::Malformed(
                "fixture Receive builds only a first Receive",
            ));
        }
    }
    let key = crate::full::WalletKey {
        d: BigUint::from(1u8),
        q: super::point(&boot.input.credential.body[130..195])?,
    };
    // `receive_fixture::from_send` reads only the Request, payer credential,
    // statement and receipt, which are the Payment's own originals. The state,
    // map and control fields of this carrier are inert.
    let (pending, _) = crate::indexed_map::empty_insert(Fp::ONE, Fp::ZERO);
    let (fee, _) = crate::indexed_map::empty_insert(Fp::ONE, Fp::ZERO);
    let incoming = crate::send::Witness {
        before_core: [Fp::ZERO; 30],
        before_rest: [Fp::ZERO; 6],
        after_core: [Fp::ZERO; 30],
        after_rest: [Fp::ZERO; 6],
        credential: payment.payer().clone(),
        request: payment.request().clone(),
        request_originals: crate::request::Originals {
            receiver: boot.input.credential.clone(),
            certificates: vec![boot.input.certificate.clone()],
        },
        fee_schedule: crate::fee_schedule::SignedFeeSchedule {
            body: [0; 191],
            signature: [0; 64],
        },
        quota: crate::send_controls::QuotaWitness::default(),
        lower: 0,
        upper: 0,
        statement: *payment.statement(),
        receipt: payment.receipt().clone(),
        maps: crate::send_maps::Witness { pending, fee },
    };
    let mut witness = crate::receive_fixture::from_send(
        &state,
        &key,
        &incoming,
        payment.exact_pair(),
        *receiver_head,
    )
    .map_err(Error::Malformed)?;
    witness.receipt.signature.fill(0);
    Ok(ExactOperationWitness::Receive {
        step: Box::new(witness),
        incoming_payment: payment.exact_bytes().into(),
    })
}

/// Check that a completed Receive credited its incoming Payment instead of
/// burning it. `before` is the public profile of the Receive's predecessor
/// head and `after` that of the head the Receive produced. Fresh Native admission
/// checks the incoming Payment before selection. A previously selected Receive
/// can carry the relation's Burn outcome. This fixture checks that the adjusted
/// burned total is unchanged and the credit root moved.
pub fn require_credited(before: &[Fp; 64], after: &[Fp; 64]) -> Result<()> {
    use crate::bootstrap_context::{BURNED_TOTAL, CREDIT_ROOT, LINEAGE_IO};
    if after[LINEAGE_IO + BURNED_TOTAL] != before[LINEAGE_IO + BURNED_TOTAL] {
        return Err(Error::Rejected(
            "fixture Receive burned the incoming Payment".into(),
        ));
    }
    if after[LINEAGE_IO + CREDIT_ROOT] == before[LINEAGE_IO + CREDIT_ROOT] {
        return Err(Error::Rejected("fixture Receive recorded no credit".into()));
    }
    Ok(())
}

/// Software stand-in for a fixture wallet's hardware boundary. The engine has
/// already validated and frozen `prepared`; this signs its exact selected
/// receipt message with a public fixture scalar, and Native verifies the result
/// under the prepared wallet's payment key.
fn sign_selected(
    prepared: &PreparedOperation,
    d: &BigUint,
    label: &str,
) -> Result<HardwareAdvanceReceipt> {
    let signature = bootstrap::sign(super::field(&prepared.signing_message())?, d, label);
    HardwareAdvanceReceipt::verify_selected(prepared, prepared.receipt_body(), signature)
}

fn software_bootstrap(
    parameters: &AuthenticatedParameters,
    key: &crate::full::WalletKey,
    asset_digest: [u8; 32],
    account_digest: [u8; 32],
    salt: u8,
) -> Result<(ExactOperationWitness, [u8; 32])> {
    let public = device_key(&key.q);
    let challenge = KagemushaWalletEnrollmentChallengeV1 {
        version: 1,
        scheme_id: scheme().scheme_id(),
        asset_digest,
        account_digest,
        app_policy: [salt; 32],
        enrollment_policy: [salt + 1; 32],
        issuer_nonce: [salt + 2; 32],
    };
    Ok((
        bootstrap(parameters, &challenge, &public)?,
        enrollment_marker(&challenge, &public)?,
    ))
}

/// Second wallet (B) of the isolated two-wallet flow:
/// A Bootstrap, A Load100, B Bootstrap, B-signed Request, A Send10 to B,
/// B Receive, A-signed Request, B Send10 to A, A Receive. A device holds one
/// hardware payment key, so B's key is a public deterministic fixture scalar.
/// B guards nothing and its signatures stand in only for a second device's
/// hardware boundary. B's Bootstrap, Receive and Send are still prepared,
/// proved and verified by the real engine under the installed programs, and
/// each receiver's Request signature is checked inside its Receive relation.
pub struct Counterparty {
    // A distinct installation identity never enters the device's custody provider.
    // Both owners read the same immutable, authenticated programs and generators.
    parameters: AuthenticatedParameters,
    marker: [u8; 32],
    key: crate::full::WalletKey,
    bootstrap: ExactOperationWitness,
}
impl Counterparty {
    fn software_account() -> iroha_data_model::account::AccountId {
        // RFC 8032 public test vector, separate from the phone fixture's account and payment key.
        iroha_data_model::account::AccountId::new(
            "ed01203D4017C3E843895A92B70AA74D1B7EBC9C982CCF2EC4968CC0CD55F12AF4660C"
                .parse()
                .expect("fixture account public key"),
        )
    }
    /// Wallet B, enrolled by the fixture issuer under the payer's scheme and
    /// asset. A Payment between wallets of different assets is burned.
    pub fn new(
        parameters: &AuthenticatedParameters,
        payer: &crate::credential::Credential,
    ) -> Result<Self> {
        if payer.body[2..34] != parameters.inner.scheme {
            return Err(Error::AuthorityMismatch("isolated fixture scheme"));
        }
        let key = crate::full::WalletKey::labelled("isolated fixture counterparty wallet B");
        let asset: [u8; 32] = payer.body[34..66].try_into().unwrap();
        let account = kagemusha_wallet_account_digest_v1(&Self::software_account())
            .map_err(|_| Error::Malformed("fixture counterparty account"))?;
        let (bootstrap, marker) = software_bootstrap(parameters, &key, asset, account, 0x42)?;
        Ok(Self {
            parameters: AuthenticatedParameters {
                installation: Arc::new(()),
                id: parameters.id,
                manifest_digest: parameters.manifest_digest,
                confirmation: ConfirmationScope::FixtureSend,
                inner: Arc::clone(&parameters.inner),
                verified_head: Default::default(),
            },
            key,
            bootstrap,
            marker,
        })
    }
    /// B's unsigned Bootstrap witness; also the state its first Receive spends from.
    pub fn bootstrap(&self) -> &ExactOperationWitness {
        &self.bootstrap
    }
    pub fn credential(&self) -> &crate::credential::Credential {
        self.bootstrap.credential()
    }
    /// B's authenticated enrollment origin, the predecessor of its Bootstrap.
    pub fn origin(
        &self,
        engine: &NativeEngine,
        parameters: &AuthenticatedParameters,
    ) -> Result<VerifiedWalletHead> {
        let ExactOperationWitness::Bootstrap(input) = &self.bootstrap else {
            return Err(Error::Malformed("fixture Bootstrap kind"));
        };
        engine.enrollment_origin(input, self.marker, parameters)
    }
    /// The receiver's wire for an ordinary wallet-owned Send. The original open
    /// signature binds the same terms that appear in the completed fixture witness.
    pub fn open_request_wire(&self, completed: &[u8], signature: [u8; 64]) -> Result<Vec<u8>> {
        let mut body: [u8; 418] = completed
            .try_into()
            .map_err(|_| Error::Malformed("fixture open Request body"))?;
        body[66..130].fill(0);
        body[194..210].fill(0);
        let cert = enrollment_certificate();
        let credential = self.credential();
        let account = norito::encode_canonical(&Self::software_account())
            .map_err(|_| Error::Malformed("fixture counterparty account"))?;
        encode_open_request_peer(
            &[body.as_slice(), &signature].concat(),
            &[credential.body.as_slice(), &credential.signature].concat(),
            &[cert.body.as_slice(), &cert.signature].concat(),
            &[],
            &account,
        )
    }
    /// B makes the Request: its payment key signs the exact body that
    /// [`request_to`] or [`request_from`] built for B's credential.
    pub fn sign_request(&self, body: &[u8]) -> Result<[u8; 64]> {
        let request = CompletedRequest {
            body: body
                .try_into()
                .map_err(|_| Error::Malformed("fixture Request body"))?,
            signature: [0; 64],
        };
        let own = self.credential();
        if request.body[130..194] != own.body[66..130]
            || request.body[210..242] != crate::credential::digest(own).to_repr()
        {
            return Err(Error::AuthorityMismatch("fixture Request receiver"));
        }
        Ok(bootstrap::sign(
            crate::request::commitments(&request)
                .map_err(Error::Malformed)?
                .message,
            &self.key.d,
            "isolated fixture counterparty Request",
        ))
    }
    /// Complete an exact operation of this software wallet. Its fixture approval
    /// and parameter owner are private and never supplied to a device session.
    pub fn finalize(
        &self,
        engine: &NativeEngine,
        prepared: PreparedOperation,
        receipt: &HardwareAdvanceReceipt,
    ) -> Result<CompletedOperation> {
        self.require_own_preparation(&prepared)?;
        engine.finalize(prepared, receipt, &self.parameters)
    }

    fn require_own_preparation(&self, prepared: &PreparedOperation) -> Result<()> {
        let own = self.credential();
        if prepared.credential().body != own.body
            || prepared.credential().signature != own.signature
            || prepared.capsule().payment_key() != &own.body[130..195]
            || prepared.manifest_digest != self.parameters.manifest_digest
        {
            return Err(Error::AuthorityMismatch(
                "software fixture counterparty preparation",
            ));
        }
        Ok(())
    }

    /// B's stand-in hardware signature over an operation the engine prepared
    /// for B. The caller finalizes with the returned receipt.
    pub fn sign(&self, prepared: &PreparedOperation) -> Result<HardwareAdvanceReceipt> {
        self.require_own_preparation(prepared)?;
        sign_selected(
            prepared,
            &self.key.d,
            "isolated fixture counterparty receipt",
        )
    }
}
